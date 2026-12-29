use super::{
    Headers, Method, OutError, Redirects, SecretString,
    connect::Guard,
    http::json_body,
    reader::{Budget, deadline, duration, io_error},
    wire::{self, Reply, RequestData},
};
use flate2::{Decompress, FlushDecompress};
use hyper::body::Bytes;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tokio::{
    fs::File,
    io::{AsyncWrite, AsyncWriteExt},
    time::Instant,
};

const FILE_LIMIT: usize = 200 * 1024 * 1024;
const FINDER_AGENT: &str = "velody/1.1 (https://github.com/yhzion/velody-android; personal assistant)";
const REACH_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0 Safari/537.36";
pub(crate) const BROWSER: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36";

#[derive(Clone, Copy, Debug)]
pub enum StrangerMode {
    AgentReach,
    Finder,
    Lookup { stranger: bool },
}

pub struct StrangerReq {
    pub mode: StrangerMode,
    pub url: SecretString,
    pub headers: Headers,
    pub body: Option<Vec<u8>>,
    pub timeout_s: f64,
    pub limit: usize,
    pub into: Option<PathBuf>,
}

pub struct StrangerResp {
    pub url: SecretString,
    pub kind: String,
    pub body: Option<Vec<u8>>,
    pub file_bytes: Option<usize>,
}

fn default_header(headers: &mut Headers, key: &str, value: &str) {
    if !headers.has(key) {
        headers.set(key, value);
    }
}

// A truncated gzip input can yield a useful prefix in Lookup, without a complete footer.
fn gzip_prefix(raw: &[u8], limit: usize) -> Result<Vec<u8>, OutError> {
    use flate2::Status;
    let bad = || OutError::Decode("invalid gzip response".into());
    let mut inflater = Decompress::new_gzip(15);
    let mut out = Vec::new();
    let mut block = [0u8; 64 * 1024];
    while out.len() < limit {
        let cap = limit.saturating_sub(out.len()).min(block.len());
        let at = usize::try_from(inflater.total_in()).map_err(|_why| bad())?;
        let before = inflater.total_out();
        let status = inflater
            .decompress(raw.get(at..).ok_or_else(bad)?, block.get_mut(..cap).ok_or_else(bad)?, FlushDecompress::None)
            .map_err(|_why| bad())?;
        let n = usize::try_from(inflater.total_out().saturating_sub(before)).map_err(|_why| bad())?;
        out.extend_from_slice(block.get(..n).ok_or_else(bad)?);
        if status == Status::StreamEnd || (n == 0 && inflater.total_in() == u64::try_from(at).map_err(|_why| bad())?) {
            break;
        }
    }
    Ok(out)
}

pub async fn stranger(mut req: StrangerReq) -> Result<StrangerResp, OutError> {
    let (guard, proxy, budget) = match req.mode {
        StrangerMode::AgentReach => {
            default_header(&mut req.headers, "User-Agent", REACH_AGENT);
            default_header(&mut req.headers, "Accept-Language", "ko,en;q=0.8");
            (Guard::Agent, false, Budget::new(20.0, None)?)
        }
        StrangerMode::Finder => {
            default_header(&mut req.headers, "User-Agent", FINDER_AGENT);
            (Guard::Peer, false, Budget::new(req.timeout_s, Some(req.timeout_s))?)
        }
        StrangerMode::Lookup { stranger } => {
            default_header(&mut req.headers, "User-Agent", BROWSER);
            default_header(&mut req.headers, "Accept-Language", "ko-KR,ko;q=0.9,en;q=0.7");
            default_header(&mut req.headers, "Accept-Encoding", "gzip");
            if let Some(raw) = &req.body {
                let json = json_body(raw)?;
                if json.is_null() || json.as_object().is_some_and(serde_json::Map::is_empty) {
                    req.body = None;
                } else {
                    default_header(&mut req.headers, "Content-Type", "application/json");
                }
            }
            // Its whole time is looked at between two parts of the body, not inside the waiting for one.
            (if stranger { Guard::Peer } else { Guard::Off }, !stranger, Budget::new(req.timeout_s, None)?)
        }
    };
    let ends = deadline(duration(req.timeout_s)?)?;
    let url = wire::address(&req.url, guard)?;
    let original = url.clone();
    let mut call = RequestData {
        url,
        method: if req.body.is_some() { Method::Post } else { Method::Get },
        headers: req.headers,
        body: req.body.map(Bytes::from),
    };
    let (url, mut reply) = wire::exchange_with_budget(&mut call, guard, Redirects::Urllib, proxy, budget, false).await?;
    let is_agent = matches!(req.mode, StrangerMode::AgentReach);
    if is_agent && reply.status >= 400 {
        return Err(OutError::Refused(format!("그 페이지가 {}로 답했다", reply.status)));
    }
    if !is_agent && !(200..=299).contains(&reply.status) {
        return Err(wire::status_error(&reply, String::new()));
    }
    let kind = reply.joined("content-type").split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    let url = if original == url { req.url } else { SecretString::new(url.to_string()) };
    if is_agent
        && let Some(path) = req.into
        && !kind.starts_with("text/")
        && !matches!(kind.as_str(), "application/json" | "application/xml" | "application/xhtml+xml")
    {
        let mut file = File::create(path).await.map_err(io_error)?;
        let mut count = 0usize;
        while let Some(part) = reply.read(64 * 1024, true).await? {
            count = count.saturating_add(part.len());
            if count > FILE_LIMIT {
                return Err(OutError::Refused("파일이 너무 크다".into()));
            }
            file.write_all(&part).await.map_err(io_error)?;
        }
        file.flush().await.map_err(io_error)?;
        return Ok(StrangerResp { url, kind, body: None, file_bytes: Some(count) });
    }
    let lookup = matches!(req.mode, StrangerMode::Lookup { .. });
    let mut data = if lookup {
        let mut data = Vec::new();
        while data.len() < req.limit
            && let Some(part) = reply.read(req.limit.saturating_sub(data.len()).min(64 * 1024), true).await?
        {
            data.extend_from_slice(&part);
            if Instant::now() > ends {
                return Err(OutError::Timeout("too slow".into()));
            }
        }
        data
    } else {
        reply.collect(Some(req.limit), is_agent, is_agent).await?
    };
    if lookup && reply.first("content-encoding") == Some("gzip") {
        data = gzip_prefix(&data, req.limit)?;
    }
    Ok(StrangerResp { url, kind, body: Some(data), file_bytes: None })
}

pub struct PiecesReq {
    pub url: SecretString,
    pub method: Method,
    pub headers: Headers,
    pub body: Option<Vec<u8>>,
    pub timeout_s: f64,
    pub wall_s: Option<f64>,
    pub chunk_bytes: usize,
    pub max_bytes: Option<usize>,
    pub check_length: bool,
    pub pass_status: bool,
}

#[derive(Debug, Serialize)]
pub struct PiecesMeta {
    pub status: u16,
    pub content_type: String,
    pub bytes: usize,
    pub sha256: String,
    pub chunks: usize,
}
/// A reply whose head is told before its body is read: `getresponse` and `read1` of `http.client`.
pub struct Streamed {
    reply: Reply,
    chunk: usize,
    budget: Budget,
}

impl Streamed {
    pub fn status(&self) -> u16 {
        self.reply.status
    }

    /// The `Content-Type`, the fields of it joined; empty when there is none.
    pub fn content_type(&self) -> String {
        self.reply.joined("content-type")
    }

    /// The next piece, as soon as it has come; none at the end.
    pub async fn next(&mut self) -> Result<Option<Bytes>, OutError> {
        self.budget.wall(self.reply.read(self.chunk, true)).await
    }
}

/// Sends the request and reads the head of the answer; a status of any kind is told.
pub async fn open_streamed(req: PiecesReq) -> Result<Streamed, OutError> {
    let (req, reply, budget) = pieces_reply(PiecesReq { pass_status: true, ..req }).await?;
    Ok(Streamed { reply, chunk: req.chunk_bytes, budget })
}

pub async fn fetch_pieces(req: PiecesReq, mut sink: impl AsyncWrite + Unpin) -> Result<PiecesMeta, OutError> {
    let (req, mut reply, budget) = pieces_reply(req).await?;
    budget.wall(pump(&req, &mut reply, &mut sink)).await
}

pub async fn fetch_pieces_file(req: PiecesReq, into: PathBuf) -> Result<PiecesMeta, OutError> {
    let (req, mut reply, budget) = pieces_reply(req).await?;
    budget
        .wall(async {
            let mut sink = File::create(into).await.map_err(io_error)?;
            pump(&req, &mut reply, &mut sink).await
        })
        .await
}

async fn pieces_reply(mut req: PiecesReq) -> Result<(PiecesReq, Reply, Budget), OutError> {
    if req.chunk_bytes == 0 {
        return Err(OutError::Decode("chunk size must be positive".into()));
    }
    let budget = Budget::new(req.timeout_s, req.wall_s)?;
    let mut call = RequestData {
        url: wire::address(&req.url, Guard::Off)?,
        method: req.method,
        headers: std::mem::take(&mut req.headers),
        body: req.body.take().map(Bytes::from),
    };
    let (_, reply) = wire::exchange_with_budget(&mut call, Guard::Off, Redirects::None, false, budget, false).await?;
    if !req.pass_status && !(200..=299).contains(&reply.status) {
        return Err(wire::status_error(&reply, String::new()));
    }
    Ok((req, reply, budget))
}

async fn pump(req: &PiecesReq, reply: &mut Reply, sink: &mut (impl AsyncWrite + Unpin)) -> Result<PiecesMeta, OutError> {
    let mut hash = Sha256::new();
    let mut bytes = 0usize;
    let mut chunks = 0usize;
    while let Some(part) = reply.read(req.chunk_bytes, !req.check_length).await? {
        bytes = bytes.saturating_add(part.len());
        if req.max_bytes.is_some_and(|max| bytes > max) {
            return Err(OutError::TooLarge("response too large".into()));
        }
        hash.update(&part);
        sink.write_all(&part).await.map_err(io_error)?;
        chunks = chunks.saturating_add(1);
    }
    sink.flush().await.map_err(io_error)?;
    let sha256 = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(PiecesMeta { status: reply.status, content_type: reply.joined("content-type"), bytes, sha256, chunks })
}
