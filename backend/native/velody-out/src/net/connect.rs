use super::{
    OutError,
    reader::{Budget, IdleIo, io_error},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use dns_lookup::{AddrFamily, AddrInfoHints, SockType, getaddrinfo};
use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use std::{
    env, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    sync::{OnceCell, Semaphore},
};
use tokio_rustls::TlsConnector;
use url::Url;
use velody_logic::sys;

const OUTSIDE: &str = "인터넷에 있는 곳만 볼 수 있다";
static DNS: Semaphore = Semaphore::const_new(32);
/// Whom this computer trusts, read once; lines to the same host greet each other shorter after the first.
static CONFIG: OnceCell<Arc<ClientConfig>> = OnceCell::const_new();

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Guard {
    Off,
    Peer,
    Agent,
    Loopback,
}

pub(super) trait Transport: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Transport for T {}
pub(super) type Line = Box<dyn Transport>;

async fn lookup(host: &str, port: u16, v4: bool) -> Result<Vec<SocketAddr>, OutError> {
    let bad = |why: &dyn std::fmt::Display| OutError::Network(format!("name lookup failed: {why}"));
    let permit = DNS.acquire().await.map_err(|why| bad(&why))?;
    let host = idna::domain_to_ascii(host).map_err(|why| bad(&why))?;
    let port = port.to_string();
    sys::blocking(move || {
        let _permit = permit;
        let hints = AddrInfoHints {
            address: if v4 { AddrFamily::Inet.into() } else { 0 },
            socktype: SockType::Stream.into(),
            ..AddrInfoHints::default()
        };
        getaddrinfo(Some(&host), Some(&port), Some(hints))
            .map_err(|why| bad(&io::Error::from(why)))?
            .map(|item| item.map(|item| item.sockaddr).map_err(|why| bad(&why)))
            .collect()
    })
    .await
    .map_err(|why| bad(&why))?
}

// CPython's ipaddress special-purpose ranges. Multicast is global by that API.
fn global(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => match ip.octets() {
            [192, 0, 0, 9 | 10] => true,
            [0 | 10 | 127 | 240..=255, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 0, 0 | 2, _]
            | [192, 168, ..]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _] => false,
            _ => true,
        },
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return global(mapped.into());
            }
            match ip.segments() {
                [0x2001, 1, 0, 0, 0, 0, 0, 1 | 2] | [0x2001, 3, ..] | [0x2001, 4, 0x112, ..] | [0x2001, 0x20..=0x3f, ..] => true,
                [0, 0, 0, 0, 0, 0, 0, 0 | 1]
                | [0x64, 0xff9b, 1, ..]
                | [0x100, 0, 0, 0, ..]
                | [0x2001, 0..=0x1ff | 0xdb8, ..]
                | [0x2002 | 0xfc00..=0xfdff | 0xfe80..=0xfebf, ..]
                | [0x3fff, 0..=0xfff, ..] => false,
                _ => true,
            }
        }
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    global(ip.into()) && !ip.is_multicast()
}

pub async fn dns_public(host: &str) -> Result<Ipv4Addr, OutError> {
    let absent = || OutError::Refused(format!("그런 곳이 없다: {}", host.chars().take(80).collect::<String>()));
    let budget = Budget::new(8.0, None)?;
    let found = budget.step(lookup(host, 0, true)).await.map_err(|_why| absent())?;
    let mut best = None;
    for addr in found {
        let IpAddr::V4(ip) = addr.ip() else {
            return Err(absent());
        };
        if !public_v4(ip) {
            return Err(OutError::Refused(OUTSIDE.into()));
        }
        let text = ip.to_string();
        if best.as_ref().is_none_or(|(key, _): &(String, Ipv4Addr)| text < *key) {
            best = Some((text, ip));
        }
    }
    best.map(|(_, ip)| ip).ok_or_else(|| OutError::Refused(OUTSIDE.into()))
}

pub(super) async fn tcp(host: &str, port: u16, guard: Guard, budget: Budget) -> Result<TcpStream, OutError> {
    budget
        .step(async {
            let host = host.trim_matches(['[', ']']);
            let line = if guard == Guard::Agent {
                let ip = dns_public(host).await?;
                TcpStream::connect((ip, port)).await
            } else if let Ok(ip) = host.parse::<IpAddr>() {
                TcpStream::connect((ip, port)).await
            } else {
                let addrs = lookup(host, port, false).await?;
                TcpStream::connect(addrs.as_slice()).await
            }
            .map_err(io_error)?;
            // As `http.client` does: a request in two packets would wait for the other side's delayed acknowledgement.
            line.set_nodelay(true).map_err(io_error)?;
            let ip = line.peer_addr().map_err(io_error)?.ip();
            match guard {
                Guard::Agent if !matches!(ip, IpAddr::V4(ip) if public_v4(ip)) => Err(OutError::Refused(OUTSIDE.into())),
                Guard::Peer if !global(ip) => Err(OutError::Forbidden("peer is not on the public internet".into())),
                Guard::Loopback if !ip.to_canonical().is_loopback() => {
                    Err(OutError::Forbidden("credential requires a loopback peer".into()))
                }
                Guard::Off | Guard::Peer | Guard::Agent | Guard::Loopback => Ok(line),
            }
        })
        .await
}

fn trusted() -> io::Result<Arc<ClientConfig>> {
    let mut roots = RootCertStore::empty();
    let loaded = rustls_native_certs::load_native_certs();
    roots.add_parsable_certificates(loaded.certs);
    if roots.is_empty() {
        return Err(io::Error::other(format!("this computer trusts nobody: {:?}", loaded.errors)));
    }
    Ok(Arc::new(
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    ))
}

pub(super) async fn tls(line: Line, host: &str, budget: Budget) -> Result<Line, OutError> {
    let bad = |why: &dyn std::fmt::Display| OutError::Tls(format!("no safe line to {host}: {why}"));
    let name = ServerName::try_from(host.trim_matches(['[', ']']).to_owned()).map_err(|why| bad(&why))?;
    let config = budget
        .step(CONFIG.get_or_try_init(|| async { sys::blocking(trusted).await.map_err(|why| bad(&why))?.map_err(|why| bad(&why)) }))
        .await?;
    let mut secured = budget
        .wall(async {
            TlsConnector::from(Arc::clone(config))
                .connect(name, IdleIo::new(line, budget.idle))
                .await
                .map_err(|e| if e.kind() == std::io::ErrorKind::TimedOut { io_error(e) } else { bad(&e) })
        })
        .await?;
    secured.get_mut().0.disable_timeout();
    Ok(Box::new(secured))
}

fn proxy_var(name: &str) -> Option<String> {
    if let Ok(value) = sys::env_var(name) {
        return (!value.is_empty()).then_some(value);
    }
    if name == "http_proxy" && env::var_os("REQUEST_METHOD").is_some() {
        return None;
    }
    sys::env_var(&name.to_ascii_uppercase()).ok().filter(|value| !value.is_empty())
}

fn bypass(url: &Url, entries: &str) -> bool {
    let Some(host) = url.host_str() else {
        return true;
    };
    let host_port = authority(url);
    entries.split(',').map(|v| v.trim().trim_start_matches('.').to_ascii_lowercase()).any(|v| {
        v == "*"
            || (!v.is_empty()
                && [host, host_port.as_str()].iter().any(|h| *h == v || h.strip_suffix(&v).is_some_and(|prefix| prefix.ends_with('.'))))
    })
}

fn proxy(url: &Url) -> Result<Option<Url>, OutError> {
    if proxy_var("no_proxy").is_some_and(|v| bypass(url, &v)) {
        return Ok(None);
    }
    let value = match url.scheme() {
        // Neither urllib nor the web sockets of Python look at ALL_PROXY.
        "wss" => proxy_var("wss_proxy").or_else(|| proxy_var("https_proxy")),
        "ws" => proxy_var("ws_proxy").or_else(|| proxy_var("https_proxy")).or_else(|| proxy_var("http_proxy")),
        "https" => proxy_var("https_proxy"),
        _ => proxy_var("http_proxy"),
    };
    value
        .map(|v| {
            let proxy = if v.contains("://") { Url::parse(&v) } else { Url::parse(&format!("http://{v}")) };
            proxy
                .ok()
                .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
                .ok_or_else(|| OutError::Network("unsupported proxy address".into()))
        })
        .transpose()
}

pub(super) fn authority(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    url.port().map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"))
}

async fn tunnel(line: Line, target: &str, auth: Option<&str>, budget: Budget) -> Result<Line, OutError> {
    let bad = || OutError::Network("proxy CONNECT failed".into());
    let mut line = IdleIo::new(line, budget.idle);
    let authorization = auth.map_or_else(String::new, |v| format!("Proxy-Authorization: {v}\r\n"));
    let head = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{authorization}\r\n");
    budget
        .wall(async {
            line.write_all(head.as_bytes()).await.map_err(io_error)?;
            line.flush().await.map_err(io_error)?;
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                if head.len() >= 64 * 1024 {
                    return Err(bad());
                }
                head.push(line.read_u8().await.map_err(io_error)?);
            }
            let mut headers = [httparse::EMPTY_HEADER; 128];
            let mut parsed = httparse::Response::new(&mut headers);
            parsed.parse(&head).map_err(|_why| bad())?;
            if !matches!(parsed.code, Some(200..=299)) {
                return Err(bad());
            }
            Ok(line.into_inner())
        })
        .await
}

pub(super) struct Connected {
    pub line: Line,
    pub forward: bool,
    pub proxy_authorization: Option<super::SecretString>,
}

pub(super) async fn open(url: &Url, guard: Guard, use_proxy: bool, budget: Budget) -> Result<Connected, OutError> {
    let bad = || OutError::Network("invalid network address".into());
    let host = url.host_str().ok_or_else(bad)?;
    let port = url.port_or_known_default().ok_or_else(bad)?;
    let secure = matches!(url.scheme(), "https" | "wss");
    let websocket = matches!(url.scheme(), "ws" | "wss");
    let proxy = if use_proxy && guard == Guard::Off { proxy(url)? } else { None };
    let mut forward = false;
    let mut proxy_authorization = None;
    let mut line: Line = if let Some(proxy) = proxy {
        let proxy_host = proxy.host_str().ok_or_else(bad)?;
        let proxy_port = proxy.port_or_known_default().ok_or_else(bad)?;
        let mut line: Line = Box::new(tcp(proxy_host, proxy_port, Guard::Off, budget).await?);
        if proxy.scheme() == "https" {
            line = tls(line, proxy_host, budget).await?;
        }
        let auth = basic_auth(&proxy);
        if secure || websocket {
            tunnel(line, &format!("{host}:{port}"), auth.as_ref().map(super::SecretString::expose_secret), budget).await?
        } else {
            forward = true;
            proxy_authorization = auth;
            line
        }
    } else {
        let connect_budget = if guard == Guard::Agent { Budget { idle: std::time::Duration::from_secs(8), ..budget } } else { budget };
        Box::new(tcp(host, port, guard, connect_budget).await?)
    };
    if secure {
        line = tls(line, host, budget).await?;
    }
    Ok(Connected { line, forward, proxy_authorization })
}

pub(super) fn basic_auth(url: &Url) -> Option<super::SecretString> {
    let user = percent_encoding::percent_decode_str(url.username()).collect::<Vec<_>>();
    let password = url.password().map(|value| percent_encoding::percent_decode_str(value).collect::<Vec<_>>());
    if user.is_empty() && password.is_none() {
        return None;
    }
    let mut credentials = user;
    credentials.push(b':');
    credentials.extend(password.unwrap_or_default());
    Some(format!("Basic {}", STANDARD.encode(credentials)).into())
}
