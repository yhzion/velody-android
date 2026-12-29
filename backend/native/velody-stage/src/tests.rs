use crate::config::Config;
use crate::loop_thread::Loop;
use crate::{files_runtime, http};
use futures_util::{SinkExt as _, StreamExt as _};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::Role;
use velody_logic::sys;

/// The opening of a page of this machine, by hand.
async fn open_page(port: SocketAddr) -> io::Result<WebSocketStream<TcpStream>> {
    let mut line = TcpStream::connect(port).await?;
    let request = format!(
        "GET /ws?device=fold HTTP/1.1\r\nHost: {port}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    line.write_all(request.as_bytes()).await?;
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(line.read_u8().await?);
    }
    assert!(head.starts_with(b"HTTP/1.1 101"), "{}", String::from_utf8_lossy(&head));
    Ok(WebSocketStream::from_raw_socket(line, Role::Client, None).await)
}

async fn next(page: &mut WebSocketStream<TcpStream>) -> io::Result<Message> {
    let told = timeout(Duration::from_secs(5), page.next()).await.map_err(|why| io::Error::other(format!("no answer: {why}")))?;
    told.ok_or_else(|| io::Error::other("the line ended"))?.map_err(io::Error::other)
}

/// The claim of the design: a socket that was opened on the files' runtime is served by the loop thread, also when the
/// files' blocking pool is full.
#[test]
fn a_page_is_answered_while_every_blocking_thread_of_the_files_is_held() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let config = Arc::new(Config::at(home.path())?);
    let runtime = files_runtime()?;
    let stage = Loop::start(Arc::clone(&config))?;
    let (release, held) = mpsc::sync_channel::<()>(1);
    let held = Arc::new(std::sync::Mutex::new(held));
    let told = runtime.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?;
        let files = sys::task(http::serve(listener, config, stage.to_loop.clone()));
        let (started, mut starts) = tokio::sync::mpsc::channel(112);
        let holders: Vec<_> = (0..112)
            .map(|_| {
                let (held, started) = (Arc::clone(&held), started.clone());
                sys::blocking(move || {
                    let _listener_gone = started.blocking_send(());
                    // Ends when `release` is dropped.
                    drop(held.lock().map(|end| end.recv()));
                })
            })
            .collect();
        for _ in 0..112 {
            timeout(Duration::from_secs(10), starts.recv()).await.map_err(io::Error::other)?;
        }

        let mut page = timeout(Duration::from_secs(5), open_page(port)).await.map_err(io::Error::other)??;
        page.send(Message::Ping("still there".into())).await.map_err(io::Error::other)?;
        page.send(Message::Text(r#"{"type": "archive", "do": "count"}"#.into())).await.map_err(io::Error::other)?;
        let told = [next(&mut page).await?, next(&mut page).await?];
        drop(release);
        for holder in holders {
            holder.await.map_err(io::Error::other)?;
        }
        files.abort();
        Ok::<_, io::Error>(told)
    });
    stage.end();
    runtime.shutdown_background();
    assert_eq!(told?, [Message::Pong("still there".into()), Message::Text(r#"{"type": "archive", "locked": true}"#.into())]);
    Ok(())
}

/// What goes to a page or a phone goes at once: a short message that waits for the one before to be confirmed comes 40 ms late.
#[test]
fn a_line_sends_what_is_written_at_once() -> io::Result<()> {
    files_runtime()?.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let _caller = TcpStream::connect(listener.local_addr()?).await?;
        let (tell, mut told) = tokio::sync::mpsc::channel(1);
        let serving = velody_logic::line::accept_each(listener, |line, _| drop(tell.try_send(line.nodelay())), |_| ());
        let at_once = tokio::select! {
            () = serving => None,
            at_once = timeout(Duration::from_secs(10), told.recv()) => at_once.map_err(io::Error::other)?,
        };
        assert!(matches!(at_once, Some(Ok(true))), "a short message waits for the one before it");
        Ok(())
    })
}
