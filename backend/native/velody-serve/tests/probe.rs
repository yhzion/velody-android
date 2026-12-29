//! What the stage's design takes from tokio and no code of ours shows (`design.md`, sections 3 and 11).

use std::sync::mpsc::{TryRecvError, sync_channel};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::LocalSet;
use velody_logic::sys;

const BLOCKING: usize = 112;
/// More than the buffers of a socket, so that the loop thread has to wait until it may write again.
const MUCH: usize = 16 << 20;

/// The stage keeps a multi-thread runtime for files and hands each socket to the loop thread. The socket stays with
/// the I/O driver of the first one: it must go on although every blocking thread there is held.
#[test]
fn a_socket_of_the_http_runtime_is_driven_by_the_loop_thread_while_its_blocking_threads_are_held() {
    let http = tokio::runtime::Builder::new_multi_thread().worker_threads(4).max_blocking_threads(BLOCKING).enable_all().build().unwrap();
    let (to_loop, mut sockets) = mpsc::channel::<TcpStream>(1);
    let looper = sys::thread_named("loop", move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        LocalSet::new().block_on(&runtime, async move {
            let mut socket = sockets.recv().await.unwrap();
            let mut asked = [0; 5];
            socket.read_exact(&mut asked).await.unwrap();
            socket.write_all(&vec![asked[0]; MUCH]).await.unwrap();
        });
    })
    .unwrap();

    let gate = Arc::new(RwLock::new(()));
    let closed = gate.write().unwrap();
    let (started, running) = sync_channel(BLOCKING + 1);
    let held: Vec<_> = {
        let _inside = http.enter();
        (0..=BLOCKING)
            .map(|_| {
                let (gate, started) = (Arc::clone(&gate), started.clone());
                sys::blocking(move || {
                    started.send(()).unwrap();
                    drop(gate.read().unwrap());
                })
            })
            .collect()
    };
    for _ in 0..BLOCKING {
        running.recv_timeout(Duration::from_secs(20)).unwrap();
    }
    http.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut page = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (socket, _) = listener.accept().await.unwrap();
        to_loop.send(socket).await.unwrap();
        page.write_all(b"hello").await.unwrap();
        let mut answer = Vec::new();
        // A limit against a hang; nothing here waits for time.
        tokio::time::timeout(Duration::from_secs(20), page.read_to_end(&mut answer)).await.unwrap().unwrap();
        assert_eq!(answer.len(), MUCH);
        assert!(answer.iter().all(|&byte| byte == b'h'));
    });
    assert_eq!(running.try_recv(), Err(TryRecvError::Empty), "a blocking thread was free");
    looper.join().unwrap();
    drop(closed);
    for one in held {
        http.block_on(one).unwrap();
    }
}
