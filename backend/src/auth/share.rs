//! The share of each person in the work of the server.
//!
//! All requests share a few connections to the database. Some take long in large libraries,
//! and PostgreSQL goes on with a query when the person leaves: without a share, whoever sends
//! many of them stops the others.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{ready, Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::extract::{MatchedPath, Request};
use axum::http::request::Parts;
use axum::http::{header, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures_util::{stream, StreamExt};
use http_body::{Frame, SizeHint};
use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

use super::{rights, AuthUser};
use crate::content::{self, Content};
use crate::error::AppError;

/// Requests of one person at the same time. Others wait. A browser rarely has more.
const MAX_AT_ONCE: usize = 6;
/// Those of all their programs, apart: whoever has a token cannot stop its owner.
const MAX_OF_PROGRAMS: usize = 4;
/// To send what a request has, such as a form without a file.
const MAX_SENDING: Duration = Duration::from_secs(60);
/// A right can be taken back during a longer one.
const SHORT_WAIT: Duration = Duration::from_secs(1);
const PATIENCE: Duration = Duration::from_secs(30);

/// A person, or all their programs: whether it is these.
pub type Who = (Uuid, bool);
type Shares = HashMap<Who, Arc<Semaphore>>;
static SHARES: Mutex<Option<Shares>> = Mutex::new(None);
/// Files and covers of one person that are written in the database at the same time, once
/// they are received and read.
const MAX_WRITTEN: usize = 2;
static WRITERS: Mutex<Option<Shares>> = Mutex::new(None);
static READERS: Mutex<Option<Shares>> = Mutex::new(None);
/// Stored files that are being sent to one person. Each one is read in small parts.
const MAX_FILES: usize = 16;
static FILES: Mutex<Option<Shares>> = Mutex::new(None);
/// Requests that send a file or a cover, which the server keeps until their end, in memory or
/// in a temporary file. They can last, so each person has other places for them, as many.
static SENDERS: Mutex<Option<Shares>> = Mutex::new(None);
/// Without a byte of a file. A slow line takes the time that it needs.
const MAX_SILENCE: Duration = Duration::from_secs(60);
/// Answers of one person that are ready, and that their clients have not read yet, in KiB. They
/// stay in memory until then.
const MAX_UNREAD: usize = 64 << 10;
/// Those that do not count.
const SMALL: u64 = 64 << 10;
static UNREAD: Mutex<Option<Shares>> = Mutex::new(None);
/// Then what is left of an answer goes from the memory to the disk: a client that reads slowly, or
/// never, does not fill the memory.
const SOON: Duration = Duration::from_secs(2);
/// Without a small part of an answer being read. Long: only what this person can ask for waits for it.
const MAX_UNREAD_TIME: Duration = Duration::from_secs(300);
/// In bytes for each second. With that time, what a whole answer can take.
const SLOWEST: u64 = 2 << 10;
/// The same, for the largest ones, which a line of 0.5 Mbit/s receives in that time.
const MAX_ANSWER_TIME: Duration = Duration::from_secs(3600);
/// For what is left of an answer that the disk could not take, and that stays in memory.
const MAX_IN_MEMORY: Duration = Duration::from_secs(60);

/// Who sent a request, once it is known.
#[derive(Clone, Default)]
struct Sender(Arc<OnceLock<Who>>);

/// Where a request keeps its place until its end.
#[derive(Clone)]
pub struct Place {
    shares: &'static Mutex<Option<Shares>>,
    kept: Arc<Mutex<Option<OwnedSemaphorePermit>>>,
    sender: Sender,
    /// Closed when the client leaves.
    client: Arc<Semaphore>,
}

/// Is dropped when the client leaves.
struct Client(Arc<Semaphore>);

impl Drop for Client {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Requests that wait for a file or for another server, and only ask the database for a few
/// rows. Most have their own limits: `words::Turn` for the comparisons with a library,
/// `webdav::Turn` for the reports of imports, the rooms of `comic.rs` for pages and covers, and
/// one use for each ticket of an export. Files are sent in small blocks.
fn is_apart(method: &Method, path: &str) -> bool {
    matches!(
        (method.as_str(), path),
        ("POST", "/libraries/:id/import" | "/recommendations/absent")
            | ("GET", "/books/:id/cover")
            | ("GET", "/exports/:ticket" | "/links/:ticket")
            | (
                "GET",
                "/books/:id/formats/:format" | "/books/:id/formats/:format/read"
            )
            | (
                "GET",
                "/books/:id/formats/:format/pages" | "/books/:id/formats/:format/pages/:page"
            )
            | ("POST", "/books/:id/proposals")
            | (
                "GET",
                "/books/:id/proposals/covers/:source/:cover"
                    | "/recommendations/covers/:source/:cover"
            )
    )
}

/// Requests that send a file or a cover, and end with a call to [`to_write`].
fn sends_a_file(method: &Method, path: &str) -> bool {
    matches!(
        (method.as_str(), path),
        (
            "POST",
            "/libraries/:id/books" | "/books/:id/formats" | "/links/:ticket"
        ) | ("PUT", "/books/:id/cover")
    )
}

/// Middleware of the API: a request goes on until its end, even if the client leaves, since
/// its queries do. Only then does it give its place back. It does not start if the client leaves
/// before.
pub async fn keep(path: MatchedPath, mut request: Request, next: Next) -> Response {
    let route = rights::below_api(path.as_str());
    let client = Client(Arc::new(Semaphore::new(0)));
    let sender = Sender::default();
    request.extensions_mut().insert(sender.clone());
    if is_apart(request.method(), route) {
        // What these have is short, and read at once.
        let request = request.map(|body| in_time(body, MAX_SENDING));
        let response = next.run(request).await;
        // Files have their own limits.
        let kind = response.headers().get(header::CONTENT_TYPE);
        return match kind.is_some_and(|kind| kind.as_bytes().starts_with(b"application/json")) {
            true => until_sent(response, &sender, &client.0).await,
            false => response,
        };
    }
    let sends = sends_a_file(request.method(), route);
    let kept = Arc::default();
    request.extensions_mut().insert(Place {
        shares: if sends { &SENDERS } else { &SHARES },
        kept: Arc::clone(&kept),
        sender: sender.clone(),
        client: client.0.clone(),
    });
    let present = client.0.clone();
    let request = request.map(|body| match sends {
        true => without_silence(body, MAX_SILENCE),
        false => in_time(body, MAX_SENDING),
    });
    let work = async move {
        let response = until_sent(next.run(request).await, &sender, &present).await;
        drop(kept.lock().unwrap().take());
        response
    };
    to_its_end(work).await
}

/// Waits until the former answers of this person are read, if they are large. A client that asks and
/// never reads would otherwise fill the memory. What is sent in pieces is not concerned.
async fn until_sent(response: Response, sender: &Sender, client: &Semaphore) -> Response {
    let size = response.body().size_hint().exact();
    let (Some(who), Some(size)) = (sender.0.get(), size.filter(|size| *size > SMALL)) else {
        return response;
    };
    let wanted = size.div_ceil(1024).min(MAX_UNREAD as u64) as u32;
    let share = share_of(&UNREAD, *who, MAX_UNREAD);
    let (parts, body) = response.into_parts();
    let mut content = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(content) => Content::from(content),
        Err(e) => return AppError::Internal(e.to_string()).into_response(),
    };
    let room = match share.clone().try_acquire_many_owned(wanted) {
        Ok(room) => room,
        Err(_) => {
            // Its work is done: it is not lost for lack of a disk.
            content = match on_disk(content.into(), content::aside).await {
                Ok(content) => content,
                Err(content) => content.into(),
            };
            let room = tokio::select! {
                biased;
                // Nobody reads this answer.
                _ = client.acquire() => return AppError::TooFast(5).into_response(),
                room = tokio::time::timeout(PATIENCE, share.acquire_many_owned(wanted)) => room,
            };
            let Ok(Ok(room)) = room else {
                return AppError::TooFast(5).into_response();
            };
            room
        }
    };
    Response::from_parts(parts, sent(content, room))
}

/// What an answer of this size can take in all.
fn most_time(size: u64) -> Duration {
    (MAX_UNREAD_TIME + Duration::from_secs(size / SLOWEST)).min(MAX_ANSWER_TIME)
}

type Aside = fn(Content) -> std::io::Result<Content>;

/// Gives the content back when the disk cannot take it.
async fn on_disk(content: Bytes, aside: Aside) -> Result<Content, Bytes> {
    let copy = Content::from(content.clone());
    let done = tokio::task::spawn_blocking(move || aside(copy)).await;
    match done.map_err(std::io::Error::other).and_then(|done| done) {
        Ok(copy) => Ok(copy),
        Err(error) => {
            tracing::warn!(%error, "an answer that waits stays in memory");
            Err(content)
        }
    }
}

/// What is left to send of an answer.
struct Sending {
    parts: mpsc::Receiver<Result<Bytes, axum::Error>>,
    left: u64,
}

impl HttpBody for Sending {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        if self.left == 0 {
            return Poll::Ready(None);
        }
        let part = ready!(self.parts.poll_recv(cx));
        // The client must not take a part for the whole.
        let part = part.unwrap_or_else(|| Err(axum::Error::new("nobody read this answer")));
        self.left = match &part {
            Ok(part) => self.left.saturating_sub(part.len() as u64),
            Err(_) => 0,
        };
        Poll::Ready(Some(part.map(Frame::data)))
    }

    fn is_end_stream(&self) -> bool {
        self.left == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.left)
    }
}

/// The body of an answer, which keeps its room until it is sent, or until nothing of it is read for a
/// while: the connection of a client that reads nothing can stay open for ever.
pub fn sent(content: Content, room: impl Send + 'static) -> Body {
    sent_or_aside(content, room, content::aside)
}

fn sent_or_aside(content: Content, room: impl Send + 'static, aside: Aside) -> Body {
    const PART: usize = 64 << 10;
    if content.len() <= SMALL as usize {
        // A copy, which leaves its room at once.
        return Bytes::copy_from_slice(&content).into();
    }
    let left = content.len() as u64;
    let (give, parts) = mpsc::channel(1);
    tokio::spawn(async move {
        let _room = room;
        let start = tokio::time::Instant::now();
        let mut last = start + most_time(left);
        let mut is_on_disk = content.file().is_some();
        // Until the disk is asked to take it.
        let mut is_new = !is_on_disk;
        let mut rest = Bytes::from(content);
        while !rest.is_empty() {
            // Drops `next` at once: a part that waits would keep the whole. The disk can make wait.
            let part = {
                let next = rest.split_to(rest.len().min(PART));
                let copy = |next: Bytes| Bytes::copy_from_slice(&next);
                match is_on_disk {
                    true => tokio::task::spawn_blocking(move || copy(next)).await,
                    false => Ok(copy(next)),
                }
            };
            let given = give.send(part.map_err(axum::Error::new));
            tokio::pin!(given);
            if is_new {
                match tokio::time::timeout_at(start + SOON, &mut given).await {
                    Ok(Ok(())) => continue,
                    Ok(Err(_)) => break,
                    Err(_) => {}
                }
                is_new = false;
                rest = match on_disk(rest, aside).await {
                    Ok(rest) => {
                        is_on_disk = true;
                        rest.into()
                    }
                    Err(rest) => {
                        last = last.min(tokio::time::Instant::now() + MAX_IN_MEMORY);
                        rest
                    }
                };
            }
            let end = last.min(tokio::time::Instant::now() + MAX_UNREAD_TIME);
            if !matches!(tokio::time::timeout_at(end, given).await, Ok(Ok(()))) {
                break;
            }
        }
    });
    Body::new(Sending { parts, left })
}

/// Goes on when the client leaves.
async fn to_its_end(work: impl Future<Output = Response> + Send + 'static) -> Response {
    match tokio::spawn(work).await {
        Ok(response) => response,
        Err(e) => AppError::Internal(e.to_string()).into_response(),
    }
}

/// Fails when the whole body has not come after this time, once it is asked for: waiting for a
/// place is not the fault of the client.
fn in_time(body: Body, time: Duration) -> Body {
    let parts = Box::pin(body.into_data_stream());
    let body = stream::unfold((parts, None), move |(mut parts, end)| async move {
        let end = end.unwrap_or_else(|| tokio::time::Instant::now() + time);
        let part = match tokio::time::timeout_at(end, parts.next()).await {
            Ok(part) => part?,
            Err(late) => Err(axum::Error::new(late)),
        };
        Some((part, (parts, Some(end))))
    });
    // It can be asked again after its end.
    Body::from_stream(body.fuse())
}

/// Fails when nothing of the body comes for this time.
fn without_silence(body: Body, time: Duration) -> Body {
    let parts = Box::pin(body.into_data_stream());
    let body = stream::unfold(parts, move |mut parts| async move {
        let part = match tokio::time::timeout(time, parts.next()).await {
            Ok(part) => part?,
            Err(late) => Err(axum::Error::new(late)),
        };
        Some((part, parts))
    });
    // It can be asked again after its end.
    Body::from_stream(body.fuse())
}

fn share_of(shares: &Mutex<Option<Shares>>, who: Who, most: usize) -> Arc<Semaphore> {
    let mut shares = shares.lock().unwrap();
    let shares = shares.get_or_insert_default();
    // Those that nobody uses.
    shares.retain(|id, share| *id == who || Arc::strong_count(share) > 1);
    let new = || Arc::new(Semaphore::new(most));
    shares.entry(who).or_insert_with(new).clone()
}

/// Waits for the right to write a file or a cover that this person sent, without a connection
/// to the database. It lasts until what is returned is dropped.
pub async fn to_write(person: &AuthUser) -> Result<OwnedSemaphorePermit, AppError> {
    let place = share_of(&WRITERS, person.who(), MAX_WRITTEN)
        .acquire_owned()
        .await;
    Ok(place.map_err(anyhow::Error::from)?)
}

/// Waits for the right to send a stored file to this person.
pub async fn to_send(person: Who) -> Result<OwnedSemaphorePermit, AppError> {
    let place = share_of(&FILES, person, MAX_FILES).acquire_owned();
    let place = tokio::time::timeout(PATIENCE, place).await;
    let place = place.map_err(|_| AppError::TooFast(5))?;
    Ok(place.map_err(anyhow::Error::from)?)
}

/// Waits for the right to have one file or image of this person read in a process of its own:
/// a small computer only has a few places for that. It lasts until what is returned is dropped.
pub async fn to_read(person: &AuthUser) -> Result<OwnedSemaphorePermit, AppError> {
    let place = share_of(&READERS, person.who(), 1).acquire_owned().await;
    Ok(place.map_err(anyhow::Error::from)?)
}

/// Waits for a place for this person, without a connection to the database. Returns whether it
/// took long enough for their rights to be looked at again.
pub async fn take(parts: &Parts, person: &AuthUser) -> Result<bool, AppError> {
    let start = tokio::time::Instant::now();
    if let Some(Sender(sender)) = parts.extensions.get() {
        let _ = sender.set(person.who());
    }
    if let Some(place) = parts.extensions.get::<Place>() {
        place.take(person).await?;
    }
    Ok(start.elapsed() > SHORT_WAIT)
}

impl Place {
    /// Same, for a route that finds by itself who the person is.
    pub async fn take(&self, person: &AuthUser) -> Result<(), AppError> {
        let who = person.who();
        let _ = self.sender.0.set(who);
        // Several parts of a request ask who sent it.
        if self.kept.lock().unwrap().is_some() {
            return Ok(());
        }
        let most = if who.1 { MAX_OF_PROGRAMS } else { MAX_AT_ONCE };
        let share = share_of(self.shares, who, most);
        let permit = tokio::select! {
            biased;
            // Nobody reads this answer.
            _ = self.client.acquire() => return Err(AppError::TooFast(5)),
            permit = tokio::time::timeout(PATIENCE, share.acquire_owned()) => permit,
        };
        let permit = permit.map_err(|_| AppError::TooFast(5))?;
        *self.kept.lock().unwrap() = Some(permit.map_err(anyhow::Error::from)?);
        Ok(())
    }
}

#[cfg(test)]
pub mod tests {
    use axum::routing::get;
    use axum::Router;
    use tokio::sync::Notify;
    use tower::ServiceExt;

    use super::*;
    use crate::auth::rights::Limits;

    /// Someone, or one of their programs.
    pub fn person(id: Uuid, is_program: bool) -> AuthUser {
        let limits = is_program.then(|| Limits {
            token: Uuid::new_v4(),
            name: String::new(),
            rights: None,
            libraries: None,
        });
        AuthUser {
            id,
            email: String::new(),
            is_global_admin: false,
            limits,
            session: None,
            hidden: Vec::new(),
            reached: None,
        }
    }

    #[tokio::test]
    async fn one_file_of_a_person_is_read_at_a_time() {
        let soon = |who| tokio::time::timeout(Duration::from_millis(100), to_read(who));
        let (one, other) = (Uuid::new_v4(), Uuid::new_v4());
        let (someone, program) = (person(one, false), person(one, true));
        let another = person(other, false);
        let reading = soon(&someone).await.unwrap().unwrap();
        assert!(soon(&someone).await.is_err());
        assert!(soon(&program).await.is_ok());
        assert!(soon(&another).await.is_ok());
        drop(reading);
        assert!(soon(&someone).await.is_ok());
    }

    #[tokio::test]
    async fn what_a_request_has_comes_in_time() {
        let read = |body, time| axum::body::to_bytes(in_time(body, time), 100);
        let minute = Duration::from_secs(60);
        assert_eq!(read(Body::from("form"), minute).await.unwrap(), "form");
        let start = stream::iter([Ok::<_, std::io::Error>("fo")]);
        let endless = Body::from_stream(start.chain(stream::pending()));
        assert!(read(endless, Duration::from_millis(50)).await.is_err());
    }

    #[tokio::test]
    async fn a_file_may_come_slowly_but_not_stop() {
        let time = Duration::from_millis(200);
        let read = |body| axum::body::to_bytes(without_silence(body, time), 100);
        // Longer than that in all.
        let slow = stream::iter(0..6).then(|_| async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok::<_, std::io::Error>("f")
        });
        assert_eq!(read(Body::from_stream(slow)).await.unwrap(), "ffffff");
        let start = stream::iter([Ok::<_, std::io::Error>("f")]);
        let endless = Body::from_stream(start.chain(stream::pending()));
        assert!(read(endless).await.is_err());

        for body in [
            without_silence(Body::from("f"), time),
            in_time(Body::from("f"), time),
        ] {
            let mut parts = body.into_data_stream();
            assert!(parts.next().await.is_some());
            assert!(parts.next().await.is_none() && parts.next().await.is_none());
        }
    }

    #[test]
    fn what_only_reads_the_database_takes_a_place() {
        let path = "/books/:id/proposals";
        assert!(is_apart(&Method::POST, path));
        assert!(!is_apart(&Method::GET, path));
    }

    #[tokio::test]
    async fn one_person_does_not_write_everything_at_once() {
        for route in [
            "/libraries/:id/books",
            "/books/:id/formats",
            "/links/:ticket",
        ] {
            assert!(sends_a_file(&Method::POST, route) && !is_apart(&Method::POST, route));
        }
        let (busy, program) = (person(Uuid::new_v4(), false), person(Uuid::new_v4(), true));
        let soon = |who| tokio::time::timeout(Duration::from_millis(100), to_write(who));
        let mut kept = Vec::new();
        for _ in 0..MAX_WRITTEN {
            kept.push(soon(&busy).await.unwrap().unwrap());
        }
        assert!(soon(&busy).await.is_err());
        assert!(soon(&program).await.is_ok());
        kept.pop();
        assert!(soon(&busy).await.is_ok());
    }

    #[tokio::test]
    async fn answers_that_nobody_reads_are_counted() {
        let size = MAX_UNREAD * 1024 / 2;
        let answer = move |request: Request| async move {
            let parts = request.into_parts().0;
            let id = parts.headers["person"].to_str().unwrap().parse().unwrap();
            take(&parts, &person(id, false)).await?;
            let size = if parts.uri.query().is_some() {
                10
            } else {
                size
            };
            let json = [(header::CONTENT_TYPE, "application/json")];
            Ok::<_, AppError>((json, "a".repeat(size)))
        };
        // The second one has no place of its own.
        for path in ["/api/large", "/api/books/:id/proposals"] {
            let router = Router::new()
                .route(path, get(answer).post(answer))
                .route_layer(axum::middleware::from_fn(keep));
            let ask = |who: Uuid, query: &str| {
                let request = Request::post(format!("{path}{query}"))
                    .header("person", who.to_string())
                    .body(Body::empty());
                let asked = router.clone().oneshot(request.unwrap());
                tokio::time::timeout(Duration::from_secs(2), asked)
            };
            let (busy, other) = (Uuid::new_v4(), Uuid::new_v4());
            let first = ask(busy, "").await.unwrap().unwrap();
            assert_eq!(first.body().size_hint().exact(), Some(size as u64));
            let _second = ask(busy, "").await.unwrap().unwrap();
            assert!(ask(busy, "").await.is_err());
            // What is small still comes, and others do not wait.
            assert!(ask(busy, "?small").await.is_ok());
            assert!(ask(other, "").await.is_ok());
            let read = axum::body::to_bytes(first.into_body(), size).await.unwrap();
            assert_eq!(read.len(), size);
            assert!(ask(busy, "").await.is_ok());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_nobody_reads_goes_to_the_disk_then_ends() {
        let (room, memory) = (Arc::new(Semaphore::new(1)), Arc::new(vec![7; 5 << 20]));
        struct Held(Arc<Vec<u8>>);
        impl AsRef<[u8]> for Held {
            fn as_ref(&self) -> &[u8] {
                &self.0
            }
        }
        let content = Content::from(Bytes::from_owner(Held(memory.clone())));
        let kept = room.clone().acquire_owned().await.unwrap();
        let mut body = sent(content, kept).into_data_stream();
        assert!(body.next().await.unwrap().is_ok());
        assert_eq!(Arc::strong_count(&memory), 2);
        // Slow, but it reads.
        for _ in 0..3 {
            tokio::time::sleep(MAX_UNREAD_TIME - Duration::from_secs(1)).await;
            assert_eq!(Arc::strong_count(&memory), 1);
            assert_eq!(room.available_permits(), 0);
            assert_eq!(body.next().await.unwrap().unwrap(), vec![7; 64 << 10]);
        }
        tokio::time::sleep(MAX_UNREAD_TIME * 2).await;
        assert_eq!(room.available_permits(), 1);
        // What was ready comes, then an error: it is not taken for the end.
        assert!(body.next().await.unwrap().is_ok());
        assert!(body.next().await.unwrap().is_err());
        assert!(body.next().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_does_not_last_for_ever() {
        // A longer pause would be the end in any case.
        let pause = MAX_UNREAD_TIME - Duration::from_secs(1);
        let size = 4 << 20;
        let full: Aside = |_| Err(std::io::ErrorKind::StorageFull.into());
        let most = most_time(size as u64);
        assert!(most < MAX_ANSWER_TIME && most_time(1 << 40) == MAX_ANSWER_TIME);
        for (aside, pause, most) in [
            (content::aside as Aside, pause, most),
            (full, Duration::from_secs(5), SOON + MAX_IN_MEMORY),
        ] {
            let room = Arc::new(Semaphore::new(1));
            let kept = room.clone().acquire_owned().await.unwrap();
            let content = Content::from(vec![7; size]);
            let mut body = sent_or_aside(content, kept, aside).into_data_stream();
            let start = tokio::time::Instant::now();
            while body.next().await.unwrap().is_ok() {
                tokio::time::sleep(pause).await;
            }
            // Two parts were ready, and the last one was being waited for.
            let lasted = start.elapsed();
            assert!(lasted >= most && lasted <= most + pause * 3, "{lasted:?}");
            assert_eq!(room.available_permits(), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_the_disk_does_not_take_is_still_sent() {
        let content: Vec<u8> = (0..1u32 << 20).map(|i| (i / 1000) as u8).collect();
        let full: Aside = |_| Err(std::io::ErrorKind::StorageFull.into());
        let body = sent_or_aside(Content::from(content.clone()), (), full);
        let mut body = body.into_data_stream();
        let mut received = Vec::new();
        while let Some(part) = body.next().await {
            received.extend_from_slice(&part.unwrap());
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        assert!(received == content);
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_client_receives_everything() {
        let content: Vec<u8> = (0..3u32 << 20).map(|i| (i / 1000) as u8).collect();
        let mut body = sent(Content::from(content.clone()), ()).into_data_stream();
        let mut received = Vec::new();
        while let Some(part) = body.next().await {
            received.extend_from_slice(&part.unwrap());
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert!(received == content);
    }

    #[tokio::test]
    async fn one_person_does_not_take_all_the_places() {
        let (busy, other) = (Uuid::new_v4(), Uuid::new_v4());
        let (started, end) = (Arc::new(Semaphore::new(0)), Arc::new(Semaphore::new(0)));
        let done = Arc::new(Notify::new());
        let work = {
            let (started, end, done) = (started.clone(), end.clone(), done.clone());
            move |request: Request| async move {
                let parts = request.into_parts().0;
                let id = parts.headers["person"].to_str().unwrap().parse().unwrap();
                let person = person(id, parts.headers.contains_key("program"));
                // Twice, as some routes do.
                take(&parts, &person).await?;
                take(&parts, &person).await?;
                started.add_permits(1);
                end.acquire().await.unwrap().forget();
                done.notify_one();
                Ok::<_, AppError>(())
            }
        };
        let router = Router::new()
            .route("/api/slow", get(work))
            .route_layer(axum::middleware::from_fn(keep));
        let ask = |who: Uuid, is_program: bool| {
            let mut request = Request::get("/api/slow").header("person", who.to_string());
            if is_program {
                request = request.header("program", "1");
            }
            let request = request.body(Body::empty()).unwrap();
            tokio::spawn(router.clone().oneshot(request))
        };
        let send = |who| ask(who, false);
        let begun = |n: usize| {
            let started = started.clone();
            async move {
                let wait = started.acquire_many(n as u32);
                let wait = tokio::time::timeout(Duration::from_millis(500), wait).await;
                wait.map(|places| places.unwrap().forget()).is_ok()
            }
        };
        let sent: Vec<_> = (0..MAX_AT_ONCE).map(|_| send(busy)).collect();
        assert!(begun(MAX_AT_ONCE).await);
        // Those who leave do not make room: their work goes on.
        sent.iter().for_each(|request| request.abort());
        let next = send(busy);
        assert!(!begun(1).await);
        send(other);
        assert!(begun(1).await);
        // Programs have their own places.
        for _ in 0..=MAX_OF_PROGRAMS {
            ask(busy, true);
        }
        assert!(begun(MAX_OF_PROGRAMS).await);
        assert!(!begun(1).await);
        // Nothing is done for those who leave before their turn.
        let gone = send(busy);
        assert!(!begun(1).await);
        gone.abort();
        // The end of a work makes room.
        end.add_permits(MAX_AT_ONCE + MAX_OF_PROGRAMS + 3);
        done.notified().await;
        assert!(begun(2).await);
        assert!(!begun(1).await);
        assert!(next.await.unwrap().unwrap().status().is_success());
    }
}
