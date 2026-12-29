use crate::http::{self, Answer, Call, Head};
use crate::loop_thread::ToLoop;
use hyper::body::Bytes;
use hyper::header::{CONNECTION, HeaderValue, SEC_WEBSOCKET_ACCEPT, UPGRADE};
use hyper::http::{Extensions, StatusCode};
use hyper::upgrade::{OnUpgrade, Upgraded};
use std::sync::Arc;
use tokio::sync::mpsc;
use velody_logic::sys;
use velody_serve::handshake;

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Cast,
    Eyes,
    Control,
    Watch,
    Page,
}

impl Kind {
    pub(crate) fn page(query: &[u8]) -> Self {
        if form_urlencoded::parse(query).any(|(key, _)| key == "watch") { Self::Watch } else { Self::Page }
    }
}

/// An upgraded socket on its way to the loop thread, with the request that opened it.
pub(crate) struct Admitted {
    pub kind: Kind,
    pub call: Arc<Call>,
    pub socket: Upgraded,
}

pub(crate) fn admit(call: &Arc<Call>, mut extensions: Extensions, kind: Kind, to_loop: mpsc::Sender<ToLoop>) -> Answer {
    let accept = match handshake::accept_key(|name| call.headers.get_all(name).iter().map(HeaderValue::as_bytes)) {
        Ok(accept) => accept,
        Err(refused) => {
            let upgrade = refused.status == StatusCode::UPGRADE_REQUIRED.as_u16();
            let code = if upgrade { StatusCode::UPGRADE_REQUIRED } else { StatusCode::BAD_REQUEST };
            let mut head = http::text_head(code, refused.body.len())?;
            if upgrade {
                head.static_field(UPGRADE, "websocket");
            }
            return head.finish(http::full(refused.body));
        }
    };
    let Some(handoff) = extensions.remove::<OnUpgrade>() else {
        return http::internal();
    };
    let mut head = Head::new(StatusCode::SWITCHING_PROTOCOLS);
    head.static_field(CONNECTION, "Upgrade");
    head.static_field(UPGRADE, "websocket");
    head.field(SEC_WEBSOCKET_ACCEPT, &accept)?;
    let call = Arc::clone(call);
    sys::task(async move {
        let Ok(socket) = handoff.await else {
            return;
        };
        // A loop that is gone takes no more sockets: the process ends.
        drop(to_loop.send(ToLoop::Socket(Admitted { kind, call, socket })).await);
    });
    head.finish(http::full(Bytes::new()))
}
