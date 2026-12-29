//! Urllib permits a redirect from HTTP to FTP. The passive data address is
//! always the control socket's peer, never the address in the server reply.
use super::{
    OutError,
    connect::{self, Guard},
    reader::{Budget, IdleIo, control_line, io_error},
};
use hyper::body::Bytes;
use std::net::SocketAddr;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
};
use url::Url;

struct Control {
    io: BufReader<IdleIo<TcpStream>>,
    peer: SocketAddr,
    budget: Budget,
}

struct Reply {
    code: u16,
    text: String,
}

fn bad() -> OutError {
    OutError::Network("FTP exchange failed".into())
}

impl Reply {
    fn success(self) -> Result<Self, OutError> {
        if (200..=299).contains(&self.code) { Ok(self) } else { Err(bad()) }
    }
}

impl Control {
    async fn reply(&mut self) -> Result<Reply, OutError> {
        let head = control_line(&mut self.io, 8192).await?;
        let code = head.get(..3).and_then(|s| std::str::from_utf8(s).ok()).and_then(|s| s.parse().ok()).ok_or_else(bad)?;
        let text = || String::from_utf8_lossy(head.get(4..).unwrap_or_default()).trim_end_matches(['\r', '\n']).to_owned();
        match head.get(3) {
            Some(b' ' | b'\r' | b'\n') => return Ok(Reply { code, text: text() }),
            Some(b'-') => (),
            _ => return Err(bad()),
        }
        for _ in 0..100 {
            let line = control_line(&mut self.io, 8192).await?;
            if line.get(..3) == head.get(..3) && line.get(3) != Some(&b'-') {
                return Ok(Reply { code, text: text() });
            }
        }
        Err(bad())
    }

    async fn command(&mut self, verb: &str, arg: Option<&str>) -> Result<Reply, OutError> {
        let line = match arg {
            Some(arg) if !arg.contains(['\r', '\n', '\0']) => format!("{verb} {arg}\r\n"),
            Some(_) => return Err(OutError::Decode("invalid FTP argument".into())),
            None => format!("{verb}\r\n"),
        };
        let io = self.io.get_mut();
        io.write_all(line.as_bytes()).await.map_err(io_error)?;
        io.flush().await.map_err(io_error)?;
        self.reply().await
    }

    async fn transfer(&mut self, verb: &str, arg: Option<&str>) -> Result<(IdleIo<TcpStream>, Reply), OutError> {
        let port = if self.peer.is_ipv4() {
            let reply = self.command("PASV", None).await?.success()?;
            if reply.code != 227 {
                return Err(bad());
            }
            let (_, rest) = reply.text.split_once('(').ok_or_else(bad)?;
            let (candidate, _) = rest.split_once(')').ok_or_else(bad)?;
            let parts: Vec<u8> = candidate.split(',').map(|part| part.trim().parse()).collect::<Result<_, _>>().map_err(|_why| bad())?;
            let [_, _, _, _, hi, lo] = parts.as_slice() else {
                return Err(bad());
            };
            u16::from_be_bytes([*hi, *lo])
        } else {
            let reply = self.command("EPSV", None).await?.success()?;
            if reply.code != 229 {
                return Err(bad());
            }
            let (_, rest) = reply.text.split_once('(').ok_or_else(bad)?;
            let (candidate, _) = rest.split_once(')').ok_or_else(bad)?;
            let separator = candidate.chars().next().ok_or_else(bad)?;
            let parts: Vec<_> = candidate.split(separator).collect();
            let ["", "", "", port, ""] = parts.as_slice() else {
                return Err(bad());
            };
            port.parse().map_err(|_why| bad())?
        };
        if port == 0 {
            return Err(bad());
        }
        let data = connect::tcp(&self.peer.ip().to_string(), port, Guard::Off, self.budget).await?;
        let mut reply = self.command(verb, arg).await?;
        if (200..=299).contains(&reply.code) {
            reply = self.reply().await?;
        }
        Ok((IdleIo::new(data, self.budget.idle), reply))
    }
}

pub(super) struct Transfer {
    control: Control,
    data: Option<IdleIo<TcpStream>>,
}

impl Transfer {
    pub(crate) async fn read(&mut self, max: usize) -> Result<Option<Bytes>, OutError> {
        let Some(data) = self.data.as_mut() else {
            return Ok(None);
        };
        let mut bytes = vec![0; max.min(64 * 1024)];
        let n = data.read(&mut bytes).await.map_err(io_error)?;
        if n == 0 {
            self.data = None;
            self.control.reply().await?.success()?;
            return Ok(None);
        }
        bytes.truncate(n);
        Ok(Some(bytes.into()))
    }
}

fn unquote(s: &str) -> String {
    percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned()
}

pub(super) async fn open(url: &Url, budget: Budget) -> Result<(Transfer, Vec<(String, String)>), OutError> {
    budget
        .wall(async {
            let host = url.host_str().ok_or_else(bad)?;
            let port = url.port_or_known_default().ok_or_else(bad)?;
            let line = connect::tcp(host, port, Guard::Off, budget).await?;
            let peer = line.peer_addr().map_err(io_error)?;
            let mut control = Control { io: BufReader::new(IdleIo::new(line, budget.idle)), peer, budget };
            let greeting = control.reply().await?;
            if greeting.code == 120 {
                control.reply().await?.success()?;
            } else {
                greeting.success()?;
            }
            let user = if url.username().is_empty() { "anonymous".into() } else { unquote(url.username()) };
            let password = url.password().map_or_else(|| if user == "anonymous" { "anonymous@".into() } else { String::new() }, unquote);
            match control.command("USER", Some(&user)).await?.code {
                230 => (),
                331 => {
                    control.command("PASS", Some(&password)).await?.success()?;
                }
                _ => return Err(bad()),
            }
            let (path, attrs) = url.path().split_once(';').unwrap_or((url.path(), ""));
            let path = path.trim_start_matches('/');
            let (dirs, file) = path.rsplit_once('/').unwrap_or(("", path));
            if !dirs.is_empty() {
                control.command("CWD", Some(&unquote(dirs))).await?.success()?;
            }
            let file = unquote(file);
            let mode = attrs
                .split(';')
                .filter_map(|a| a.split_once('='))
                .find_map(|(key, value)| key.eq_ignore_ascii_case("type").then(|| value.to_ascii_uppercase()));
            let mut result = None;
            if !file.is_empty() && mode.as_deref() != Some("D") {
                control.command("TYPE", Some(if mode.as_deref() == Some("A") { "A" } else { "I" })).await?.success()?;
                let (data, reply) = control.transfer("RETR", Some(&file)).await?;
                if (100..=199).contains(&reply.code) {
                    result = Some((data, reply));
                } else if reply.code != 550 {
                    return Err(bad());
                }
            }
            let (data, reply) = match result {
                Some(result) => result,
                None => {
                    control.command("TYPE", Some("A")).await?.success()?;
                    control.transfer("LIST", (!file.is_empty()).then_some(file.as_str())).await?
                }
            };
            if !(100..=199).contains(&reply.code) {
                return Err(bad());
            }
            let mut headers = Vec::new();
            if reply.code == 150
                && let Some((_, size)) = reply.text.rsplit_once('(')
                && let Some(n) = size.split_ascii_whitespace().next().and_then(|s| s.parse::<u64>().ok())
            {
                headers.push(("Content-length".into(), n.to_string()));
            }
            Ok((Transfer { control, data: Some(data) }, headers))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{Decode, HttpReq, HttpValue, http};
    use std::net::Ipv4Addr;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn follows_ftp_redirect_to_passive_peer() -> Result<(), Box<dyn std::error::Error>> {
        let web = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let control = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let data = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = web.local_addr()?;
        let location = format!("ftp://{}/item", control.local_addr()?);
        let [hi, lo] = data.local_addr()?.port().to_be_bytes();
        let expected = [
            ("USER anonymous", "331 password please\r\n".to_owned()),
            ("PASS anonymous@", "230 logged in\r\n".to_owned()),
            ("TYPE I", "200 binary\r\n".to_owned()),
            ("PASV", format!("227 passive (192,0,2,1,{hi},{lo})\r\n")),
            ("RETR item", "150 opening (4 bytes)\r\n".to_owned()),
        ];
        let server = async {
            let (socket, _) = web.accept().await?;
            let mut socket = BufReader::new(socket);
            loop {
                if control_line(&mut socket, 8192).await? == b"\r\n" {
                    break;
                }
            }
            socket
                .get_mut()
                .write_all(format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n").as_bytes())
                .await?;
            drop(socket);
            let (socket, _) = control.accept().await?;
            let mut socket = BufReader::new(socket);
            socket.get_mut().write_all(b"220 passive FTP\r\n").await?;
            for (verb, reply) in expected {
                assert_eq!(String::from_utf8(control_line(&mut socket, 8192).await?)?.trim_end(), verb);
                socket.get_mut().write_all(reply.as_bytes()).await?;
            }
            let (mut body, _) = data.accept().await?;
            body.write_all(b"file").await?;
            drop(body);
            socket.get_mut().write_all(b"226 transfer complete\r\n").await?;
            Ok::<(), Box<dyn std::error::Error>>(())
        };
        let req =
            HttpReq { url: format!("http://{addr}/").into(), use_proxy: false, timeout_s: 1.0, decode: Decode::Raw, ..HttpReq::default() };
        let (_, response) =
            tokio::time::timeout(std::time::Duration::from_secs(3), async { tokio::try_join!(server, async { Ok(http(req).await?) }) })
                .await??;
        assert!(matches!(response.value, HttpValue::Raw(value) if value == b"file"));
        Ok(())
    }
}
