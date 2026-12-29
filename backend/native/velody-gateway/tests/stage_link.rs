//! The line to the stage, against a stage made up here. That it says what the Python says is judged outside the tree;
//! here stands what he would notice: nobody waits for facts of a line that is gone, and what was asked for while the
//! stage was away reaches it once it is back.

use std::error::Error;
use std::rc::Rc;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::LocalSet;
use velody_gateway::passed::{ShowWhat, StageHands};
use velody_gateway::stage_link::StageLink;
use velody_out::net::{WsReq, ws_connect};
use velody_serve::handshake::accept_key;
use velody_serve::socket::{self, Data, Incoming, Limits, Sender};
use velody_serve::{Cancel, Clock, Stop};

type Fallible<T> = Result<T, Box<dyn Error>>;

/// The stage takes the next line that is opened to it.
async fn take(listener: &TcpListener) -> Fallible<(Sender, Incoming)> {
    let (mut stream, _) = listener.accept().await?;
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await?);
    }
    let head = String::from_utf8(head)?;
    let accept = accept_key(|name| {
        let asked = head.lines().filter_map(move |line| line.split_once(':').filter(|(key, _)| key.eq_ignore_ascii_case(name)));
        asked.map(|(_, value)| value.trim().as_bytes())
    })
    .map_err(|refused| refused.body)?;
    let answer =
        format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
    stream.write_all(answer.as_bytes()).await?;
    Ok(socket::open::<TcpStream>(stream, Limits::new(1 << 20), Clock::system(), &Cancel::new()).await)
}

async fn said(incoming: &mut Incoming) -> Fallible<Value> {
    match incoming.recv().await {
        Some(Data::Text(text)) => Ok(serde_json::from_str(text.as_str())?),
        other => Err(format!("no message: {other:?}").into()),
    }
}

fn found(looked: Result<Option<serde_json::Map<String, Value>>, Stop>) -> Fallible<Option<serde_json::Map<String, Value>>> {
    looked.map_err(|why| format!("{why:?}").into())
}

fn hands() -> StageHands {
    StageHands {
        on_song: Rc::new(|_, _| Box::pin(async { Ok(()) })),
        on_next: Rc::new(|_, _| {}),
        on_lesson: Rc::new(|_| {}),
        on_back: Rc::new(|| {}),
        on_sing: Rc::new(|_, _| {}),
        on_support: Rc::new(|_, _| {}),
    }
}

fn look_up() -> ShowWhat {
    ShowWhat { look_up: true, ..ShowWhat::default() }
}

#[tokio::test(flavor = "current_thread")]
async fn a_lost_line_ends_the_waits_and_what_is_asked_meanwhile_reaches_the_stage_that_is_back() -> Fallible<()> {
    LocalSet::new()
        .run_until(async {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let port = listener.local_addr()?.port();
            let link = StageLink::new(&format!("ws://127.0.0.1:{port}/control"), hands());
            link.start();
            let (stage, mut heard) = take(&listener).await?;

            let answered = link.show("fold", "날씨", look_up(), None);
            let lost = link.show("fold", "뉴스", look_up(), None);
            assert_eq!(said(&mut heard).await?["id"], answered.as_str());
            assert_eq!(said(&mut heard).await?["ask"], "뉴스");
            let facts = json!({"type": "facts", "id": answered, "data": {"temp": 3}});
            stage.send(facts.to_string().into()).await?;
            assert_eq!(found(link.looked_up(&answered, 5.0).await)?, json!({"temp": 3}).as_object().cloned());

            stage.close(1001, "").await;
            let waited = std::time::Instant::now();
            assert_eq!(found(link.looked_up(&lost, 30.0).await)?, None);
            assert!(waited.elapsed().as_secs() < 10 && !link.connected());

            let asked = link.show("fold", "while away", look_up(), None);
            let (stage, mut heard) = take(&listener).await?;
            assert_eq!(said(&mut heard).await?["id"], asked.as_str());
            stage.send(json!({"type": "facts", "id": asked, "empty": true}).to_string().into()).await?;
            assert_eq!(found(link.looked_up(&asked, 5.0).await)?, Some(serde_json::Map::new()));
            Ok(())
        })
        .await
}

/// A stage that ends with an error is told from one that goes away in peace: only the first is written to the log.
#[tokio::test(flavor = "current_thread")]
async fn a_line_that_closes_with_an_error_says_with_which() -> Fallible<()> {
    LocalSet::new()
        .run_until(async {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let port = listener.local_addr()?.port();
            for (code, failed) in [(1000, None), (1001, None), (1011, Some(1011)), (4000, Some(4000))] {
                let request = WsReq {
                    url: format!("ws://127.0.0.1:{port}/control").as_str().into(),
                    open_timeout_s: 5.0,
                    ping_interval_s: None,
                    close_timeout_s: 5.0,
                    max_size: None,
                    use_proxy: false,
                };
                let (client, stage) = tokio::join!(ws_connect(request), take(&listener));
                let (mut client, (stage, _heard)) = (client.map_err(|why| why.to_string())?, stage?);
                stage.close(code, "").await;
                assert!(client.recv().await.map_err(|why| why.to_string())?.is_none(), "{code}");
                assert_eq!(client.failed_with(), failed, "{code}");
            }
            Ok(())
        })
        .await
}
