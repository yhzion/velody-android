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
pub use http::{
    Decode, Headers, HttpReq, HttpResp, HttpValue, Method, Multipart, MultipartFile, ReadMode, Redirects, RetryPolicy, http, http_bytes,
};
pub use model::{ModelLines, ModelStreamReq, StreamDialect, StreamEvent, model_stream};
pub use smtp::{Attachment, SmtpError, SmtpReq, smtp_send};
pub(crate) use stranger::BROWSER;
pub use stranger::{
    PiecesMeta, PiecesReq, StrangerMode, StrangerReq, StrangerResp, Streamed, fetch_pieces, fetch_pieces_file, open_streamed, stranger,
};
pub use velody_logic::py::text::utf8_ignore;
pub use websocket::{HaruFrame, HaruReq, HaruSession, WsClient, WsMessage, WsReq, haru_open, ws_connect};
