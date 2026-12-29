//! A line whose peer takes nothing for a while.

use std::time::Duration;

use futures_util::StreamExt as _;
use tokio::io::duplex;
use tokio::task::{LocalSet, yield_now};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role;
use velody_logic::sys;
use velody_serve::socket::{self, Data, Limits};
use velody_serve::{Cancel, Clock, Stop, TaskSet, until};

/// The board of a screen counts a message as told once it is under way. A new question ends who sent it while the page takes
/// nothing: the page gets it all the same, and in its place, or it would lack it for good.
#[tokio::test(flavor = "current_thread")]
async fn a_message_whose_sender_has_gone_still_arrives_in_its_place() {
    let got = LocalSet::new()
        .run_until(async {
            let (near, far) = duplex(64);
            let (sender, _incoming) = socket::open(near, Limits::new(1 << 16), Clock::system(), &Cancel::new()).await;
            let tasks = TaskSet::new(&Cancel::new(), sys::report);
            let sends = ["a".repeat(4096), "second".to_owned()].map(|said| {
                let sender = sender.clone();
                tasks.spawn("sends", move |cancel| async move {
                    until(&cancel, sender.send(Data::Text(said.into()))).await?.map_err(|gone| Stop::Failed(Box::new(gone)))
                })
            });
            for _ in 0..8 {
                yield_now().await;
            }
            for send in &sends {
                send.cancel();
            }
            let mut page = WebSocketStream::from_raw_socket(far, Role::Client, None).await;
            let mut got = Vec::new();
            while got.len() < 2 {
                let Ok(Some(Ok(message))) = tokio::time::timeout(Duration::from_secs(5), page.next()).await else { break };
                got.push(message.len());
            }
            got
        })
        .await;
    assert_eq!(got, [4096, 6]);
}
