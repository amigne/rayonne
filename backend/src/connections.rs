//! Accepting the connections of clients, with limits that `axum::serve` does not have.

use std::future::Future;
use std::io::{self, ErrorKind, IoSlice};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{ready, Context, Poll};
use std::time::Duration;

use axum::Router;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpSocket};
use tokio::sync::Semaphore;
use tokio::time::Sleep;

/// Without a byte that the client takes, or without the start of a request. Longer than what the
/// usual proxies keep an unused connection for: they must be those that close it.
const SILENCE: Duration = Duration::from_secs(300);
/// What waits for a client in each connection, besides one part of the answer. The address and the
/// headers of a request have to fit too.
const MAX_HELD: usize = 80 << 10;
/// The same, for the system, which takes up to twice that: it would give megabytes to each.
const MAX_HELD_BY_SYSTEM: u32 = 128 << 10;
/// The others wait.
const MAX_OPEN: usize = 2000;
/// Files and connections open at the same time, in all.
const MAX_FILES: u64 = 16 << 10;
/// Connections that the system keeps before they are accepted.
const BACKLOG: u32 = 1024;

pub fn listen(address: SocketAddr) -> io::Result<TcpListener> {
    let socket = match address {
        SocketAddr::V4(_) => TcpSocket::new_v4()?,
        SocketAddr::V6(_) => TcpSocket::new_v6()?,
    };
    // As usual for a server, so that it can start again at once.
    socket.set_reuseaddr(true)?;
    // The connections have the same.
    socket.set_send_buffer_size(MAX_HELD_BY_SYSTEM)?;
    socket.bind(address)?;
    socket.listen(BACKLOG)
}

/// Answers the requests that come.
pub async fn serve(listener: TcpListener, app: Router) {
    let most = MAX_OPEN.min(places(open_files()));
    if most < MAX_OPEN {
        tracing::warn!(
            most,
            "the system allows few open files: fewer connections are accepted"
        );
    }
    serve_with(listener, app, SILENCE, most).await;
}

/// How many files and connections this process can have open. Docker often gives 1,024 to those
/// that do not ask for more.
fn open_files() -> u64 {
    use nix::sys::resource::{getrlimit, setrlimit, Resource::RLIMIT_NOFILE};
    let Ok((now, most)) = getrlimit(RLIMIT_NOFILE) else {
        return 1024;
    };
    let wanted = most.min(MAX_FILES);
    match now < wanted && setrlimit(RLIMIT_NOFILE, wanted, most).is_ok() {
        true => wanted,
        false => now,
    }
}

/// Connections for this number of open files: each one can need a file too, and the rest of the
/// server has its own.
fn places(files: u64) -> usize {
    (files.saturating_sub(files.min(2048) / 4) / 2).max(16) as usize
}

async fn serve_with(listener: TcpListener, app: Router, silence: Duration, most: usize) {
    let places = Arc::new(Semaphore::new(most));
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(silence)
        .max_buf_size(MAX_HELD);
    loop {
        let place = places.clone().acquire_owned().await;
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(e) => {
                use ErrorKind::{ConnectionAborted, ConnectionRefused, ConnectionReset};
                // The others concern the server, which may have too many open files: they can end.
                let of_client = [ConnectionAborted, ConnectionRefused, ConnectionReset];
                if !of_client.contains(&e.kind()) {
                    tracing::error!(error = %e, "a connection cannot be accepted");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                continue;
            }
        };
        let stream = TokioIo::new(Watched {
            stream,
            silence,
            end: None,
        });
        let connection = http.serve_connection(stream, TowerToHyperService::new(app.clone()));
        tokio::spawn(async move {
            let _place = place;
            // The client left, or did not speak HTTP.
            let _ = connection.await;
        });
    }
}

/// A connection whose writing fails once its client has taken nothing for a while.
struct Watched<S> {
    stream: S,
    silence: Duration,
    /// While something waits for the client.
    end: Option<Pin<Box<Sleep>>>,
}

impl<S> Watched<S> {
    fn in_time<T>(
        &mut self,
        cx: &mut Context<'_>,
        written: Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        if written.is_ready() {
            self.end = None;
            return written;
        }
        let silence = self.silence;
        let end = self
            .end
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(silence)));
        ready!(end.as_mut().poll(cx));
        Poll::Ready(Err(ErrorKind::TimedOut.into()))
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Watched<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buffer)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Watched<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write(cx, data);
        self.in_time(cx, written)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write_vectored(cx, data);
        self.in_time(cx, written)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use axum::body::{Body, Bytes};
    use axum::routing::get;
    use futures_util::{stream, StreamExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use super::*;

    #[test]
    fn connections_leave_files_to_the_others() {
        assert_eq!(places(256), 96);
        assert_eq!(places(1024), 384);
        assert!(places(MAX_FILES) > MAX_OPEN);
        assert!(open_files() >= 1024);
        let now = nix::sys::resource::getrlimit(nix::sys::resource::Resource::RLIMIT_NOFILE);
        assert!(now.unwrap().0 >= open_files());
    }

    const SHORT: Duration = Duration::from_millis(300);
    const PARTS: usize = 400;
    const PART: usize = 64 << 10;

    /// A server whose answers have 25 MB, and what tells how many of them are being sent.
    async fn server(most: usize) -> (SocketAddr, Arc<()>) {
        let sent = Arc::new(());
        let kept = sent.clone();
        let answer = move || {
            let kept = kept.clone();
            async move {
                let parts = stream::iter(0..PARTS).map(move |_| {
                    let _ = &kept;
                    Ok::<_, io::Error>(Bytes::from(vec![7; PART]))
                });
                Body::from_stream(parts)
            }
        };
        let app = Router::new()
            .route("/large", get(answer))
            .route("/small", get(|| async { "small" }));
        let listener = listen("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(serve_with(listener, app, SHORT, most));
        (address, sent)
    }

    async fn ask(address: SocketAddr, path: &str) -> TcpStream {
        let mut client = TcpStream::connect(address).await.unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
        client.write_all(request.as_bytes()).await.unwrap();
        client
    }

    async fn read(mut client: TcpStream) -> Vec<u8> {
        let mut all = Vec::new();
        let read = tokio::time::timeout(Duration::from_secs(20), client.read_to_end(&mut all));
        let _ = read.await.expect("the connection ends");
        all
    }

    /// Waits until this many answers are being sent, besides the two of the server.
    async fn until(sent: &Arc<()>, count: usize) {
        let there = async {
            while Arc::strong_count(sent) != count + 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let there = tokio::time::timeout(Duration::from_secs(10), there).await;
        there.unwrap_or_else(|_| panic!("{} answers", Arc::strong_count(sent) - 2));
    }

    #[tokio::test]
    async fn an_answer_that_nobody_reads_ends_with_its_connection() {
        let (address, sent) = server(100).await;
        let client = ask(address, "/large").await;
        until(&sent, 1).await;
        until(&sent, 0).await;
        assert!(read(client).await.len() < PARTS * PART);
    }

    #[tokio::test]
    async fn a_slow_client_receives_everything() {
        let (address, _sent) = server(100).await;
        let mut client = ask(address, "/large").await;
        let (mut all, mut block) = (0, vec![0; 2 << 20]);
        // Longer than the silence in all.
        loop {
            let read = client.read(&mut block).await.unwrap();
            if read == 0 {
                break;
            }
            all += read;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(all > PARTS * PART);
    }

    #[tokio::test]
    async fn who_asks_nothing_makes_room_for_the_others() {
        let (address, _sent) = server(1).await;
        let mut silent = TcpStream::connect(address).await.unwrap();
        silent.write_all(b"GET /small HTTP/1.1\r\n").await.unwrap();
        // It waits for the only place.
        let answer = read(ask(address, "/small").await).await;
        assert!(answer.starts_with(b"HTTP/1.1 200") && answer.ends_with(b"small"));
    }
}
