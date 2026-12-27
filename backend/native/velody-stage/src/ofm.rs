//! Temporary upstream adapter; `fetch` is independent of stage routing and response policy.
use crate::{
    blocking,
    files::{self, Payload},
    http::{self, Answer, Head},
};
use hyper::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use hyper::http::{StatusCode, Uri};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode, utf8_percent_encode};
use regex::Regex;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::timeout;
use ureq::config::Config;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use velody_logic::sys;

const SOURCE: &str = "https://tiles.openfreemap.org/";
const AGENT: &str = "velody/1.1 (https://github.com/yhzion/velody-android; personal assistant)";
const LIMIT: u64 = 60_000_000;
const WAIT: Duration = Duration::from_secs(8);
const QUOTE: &AsciiSet = &CONTROLS.add(b' ');
static FETCHES: Semaphore = Semaphore::const_new(8);
static PATH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\A(?:planet(?:/[\p{L}\p{N}_-]+/\p{Nd}{1,2}/\p{Nd}{1,7}/\p{Nd}{1,7}\.pbf)?|styles/[\p{L}\p{N}_]+",
        r"|fonts/[\p{L}\p{N}_ ,-]+/\p{Nd}{1,5}-\p{Nd}{1,5}\.pbf|sprites/(?:[\p{L}\p{N}_-]+/)*[\p{L}\p{N}_@-]+\.(?:json|png)",
        r"|natural_earth/(?:[\p{L}\p{N}_]+/)*\p{Nd}+\.png)\z"
    ))
    .ok()
});

pub(crate) async fn answer(encoded: &[u8], gzip: bool) -> Answer {
    let path = percent_decode(encoded).decode_utf8_lossy();
    if !PATH.as_ref().is_some_and(|re| re.is_match(&path)) {
        return http::missing();
    }
    let path = path.into_owned();
    let Ok(task) = blocking(&FETCHES, move || fetch_answer(&path, gzip)) else {
        return unavailable();
    };
    match timeout(WAIT, task).await {
        Ok(Ok(Ok(answer))) => Ok(answer),
        Ok(Ok(Err(why))) => {
            sys::report(format_args!("velody-stage: the map's source: {why}"));
            unavailable()
        }
        Ok(Err(_)) | Err(_) => unavailable(),
    }
}

fn fetch_answer(path: &str, gzip: bool) -> Answer {
    let source = sys::env_var("VELODY_OFM_SOURCE").ok().filter(|s| !s.is_empty());
    let target = format!("{}{path}", source.as_deref().unwrap_or(SOURCE));
    let kind = if path.ends_with(".pbf") {
        "application/x-protobuf"
    } else if path.ends_with(".png") {
        "image/png"
    } else {
        "application/json"
    };
    let fresh = path == "planet" || path.starts_with("styles/");
    let mut head = Head::new(StatusCode::OK);
    head.static_field(CONTENT_TYPE, kind);
    head.static_field(CACHE_CONTROL, if fresh { "private, max-age=3600" } else { "private, max-age=604800" });
    let squeeze = gzip && kind != "image/png";
    let payload = fetch(&target, squeeze)?;
    if squeeze {
        files::gzip_headers(&mut head);
    }
    let len = payload.len();
    head.field(CONTENT_LENGTH, &len.to_string())?;
    head.finish(payload.send(0, len)?)
}

fn fetch(url: &str, squeeze: bool) -> io::Result<Payload> {
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    let config = Config::builder().proxy(None).timeout_global(Some(WAIT)).tls_config(tls).build();
    let agent = ureq::Agent::with_parts(config, DefaultConnector::default(), PublicDns);
    let url = utf8_percent_encode(url, QUOTE).to_string();
    let mut reply = agent.get(&url).header("User-Agent", AGENT).header("Accept-Encoding", "identity").call().map_err(io::Error::other)?;
    if !reply.status().is_success() {
        return Err(io::Error::other("upstream status"));
    }
    let mut bytes = reply.body_mut().with_config().limit(LIMIT).reader();
    if squeeze { files::gzip(&mut bytes, 5) } else { Payload::copy(&mut bytes) }
}

fn unavailable() -> Answer {
    http::text(StatusCode::BAD_GATEWAY, "not there\n")
}

#[derive(Debug)]
struct PublicDns;

impl Resolver for PublicDns {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        if !matches!(uri.scheme_str(), Some("http" | "https")) {
            return Err(ureq::Error::HostNotFound);
        }
        let mut public = self.empty();
        for &addr in &DefaultResolver::default().resolve(uri, config, timeout)? {
            if outside(addr.ip()) {
                public.push(addr);
            }
        }
        if public.is_empty() { Err(ureq::Error::HostNotFound) } else { Ok(public) }
    }
}

fn outside(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            const RESERVED: [([u8; 4], u8); 10] = [
                ([0, 0, 0, 0], 8),
                ([100, 64, 0, 0], 10),
                ([192, 0, 0, 0], 24),
                ([192, 0, 2, 0], 24),
                ([192, 88, 99, 0], 24),
                ([198, 18, 0, 0], 15),
                ([198, 51, 100, 0], 24),
                ([203, 0, 113, 0], 24),
                ([240, 0, 0, 0], 4),
                ([224, 0, 0, 0], 4),
            ];
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || RESERVED.iter().any(|(net, bits)| ipnet::Ipv4Net::new(Ipv4Addr::from(*net), *bits).is_ok_and(|net| net.contains(&ip))))
        }
        IpAddr::V6(ip) => {
            // Keep global unicast only; exclude documentation, special-purpose and transition space.
            const RESERVED: [(&str, u8); 4] = [("2001::", 23), ("2001:db8::", 32), ("2002::", 16), ("3fff::", 20)];
            (ip.segments().first().is_some_and(|word| word & 0xe000 == 0x2000))
                && !RESERVED.iter().any(|(net, bits)| {
                    net.parse::<Ipv6Addr>().ok().and_then(|net| ipnet::Ipv6Net::new(net, *bits).ok()).is_some_and(|net| net.contains(&ip))
                })
        }
    }
}
