//! What is asked over the network. `_why` where an error is made: what the library says may hold an address with a key in it, a
//! header or a letter of somebody, and these words go into logs and to a model; ours name the step that failed.
mod connect;
mod error;
mod ftp;
mod http;
mod model;
mod reader;
mod smtp;
mod stranger;
mod websocket;
mod wire;

pub use connect::dns_public;
pub use error::{OutError, SecretString};
pub(crate) use http::utf8_ignore;
pub use http::{
    Decode, Headers, HttpReq, HttpResp, HttpValue, Method, Multipart, MultipartFile, ReadMode, Redirects, RetryPolicy, http, http_bytes,
};
pub use model::{ModelStreamReq, StreamDialect, StreamEvent, model_lines, model_stream};
pub use smtp::{Attachment, SmtpReq, smtp_send};
pub use stranger::{PiecesMeta, PiecesReq, StrangerMode, StrangerReq, StrangerResp, fetch_pieces, fetch_pieces_file, stranger};
pub use websocket::{HaruFrame, HaruReq, HaruSession, WsClient, WsMessage, WsReq, haru_open, ws_connect};
