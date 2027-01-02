//! Download of a whole library as a Calibre library.
//!
//! A browser saves a file of any size only if it opens a link by itself, without
//! the session token. So an admin first asks for a ticket: a link that works
//! once, for a few minutes. They then follow the progress with the same ticket.

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{header, Method};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, Semaphore};
use uuid::Uuid;

use super::AppState;
use crate::audit;
use crate::auth::{self, hidden, AuthUser};
use crate::disposition::Disposition;
use crate::error::AppError;
use crate::export::{Library, Progress};

/// Time left to follow the link.
const TICKET: Duration = Duration::from_secs(300);
/// How long the result can still be asked for.
const KEPT: Duration = Duration::from_secs(3600);
const MAX_RUNNING: usize = 6;
/// Of them, for the same person.
const MAX_EACH: usize = 2;
/// A download that takes nothing for this long is over.
const STALLED: Duration = Duration::from_secs(300);
/// What a client has to take while it keeps the export waiting for `SLOW`.
const LEAST: usize = 32 << 20;
const SLOW: Duration = Duration::from_secs(600);
/// Between two checks of the rights of who downloads.
const OFTEN: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 120 });
/// Of the records that all the exports have in memory.
const MAX_RECORDS_BYTES: i64 = 512 << 20;
static ROOM: Semaphore = Semaphore::const_new((MAX_RECORDS_BYTES / 1024) as usize);
/// For the exports before this one to leave some.
const WAIT: Duration = Duration::from_secs(60);
const BLOCK: usize = 256 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries/:id/export", post(prepare))
        .route("/libraries/:id/export/:ticket", get(progress))
        .route("/exports/:ticket", get(download))
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Ready,
    Running,
    Done,
    Failed,
}

pub struct Export {
    user: Uuid,
    /// The API token that asked for it, if any.
    token: Option<Uuid>,
    /// Otherwise the session.
    session: Option<String>,
    library: Uuid,
    with_text: bool,
    books: i64,
    step: Mutex<(Step, Instant)>,
    /// It was stopped because its client took too little.
    slow: AtomicBool,
    progress: Progress,
}

impl Export {
    fn step(&self) -> Step {
        self.step.lock().unwrap().0
    }

    fn set(&self, step: Step) {
        *self.step.lock().unwrap() = (step, Instant::now());
    }
}

/// Exports by ticket. They do not survive the server, and neither do downloads.
#[derive(Default)]
pub struct Exports(Mutex<HashMap<String, Arc<Export>>>);

impl Exports {
    fn add(
        &self,
        who: &AuthUser,
        library: Uuid,
        with_text: bool,
        books: i64,
    ) -> Result<String, AppError> {
        let mut exports = self.0.lock().unwrap();
        exports.retain(|_, export| {
            let (step, since) = *export.step.lock().unwrap();
            match step {
                Step::Ready => since.elapsed() < TICKET,
                Step::Running => true,
                Step::Done | Step::Failed => since.elapsed() < KEPT,
            }
        });
        let busy = |e: &&Arc<Export>| matches!(e.step(), Step::Ready | Step::Running);
        let own = exports.values().filter(busy);
        let own = own.filter(|export| export.user == who.id).count();
        // A link that nobody follows takes nothing from the others.
        if running(&exports) >= MAX_RUNNING || own >= MAX_EACH {
            return Err(too_many());
        }
        let ticket = auth::generate_token();
        let export = Export {
            user: who.id,
            token: who.limits.as_ref().map(|limits| limits.token),
            session: who.session.clone(),
            library,
            with_text,
            books,
            step: Mutex::new((Step::Ready, Instant::now())),
            slow: AtomicBool::new(false),
            progress: Progress::default(),
        };
        exports.insert(ticket.clone(), Arc::new(export));
        Ok(ticket)
    }

    fn find(&self, ticket: &str) -> Result<Arc<Export>, AppError> {
        let export = self.0.lock().unwrap().get(ticket).cloned();
        export.ok_or_else(expired)
    }

    /// Finds an export that did not start yet, and starts it.
    fn start(&self, ticket: &str) -> Result<Arc<Export>, AppError> {
        let exports = self.0.lock().unwrap();
        let export = exports.get(ticket).cloned().ok_or_else(expired)?;
        let is_full = running(&exports) >= MAX_RUNNING;
        let mut step = export.step.lock().unwrap();
        if step.0 != Step::Ready || is_late(*step) {
            return Err(expired());
        }
        if is_full {
            return Err(too_many());
        }
        *step = (Step::Running, Instant::now());
        drop(step);
        Ok(export)
    }
}

/// Nobody followed the link in time.
fn is_late((step, since): (Step, Instant)) -> bool {
    step == Step::Ready && since.elapsed() >= TICKET
}

fn running(exports: &HashMap<String, Arc<Export>>) -> usize {
    let is_running = |export: &&Arc<Export>| export.step() == Step::Running;
    exports.values().filter(is_running).count()
}

fn too_many() -> AppError {
    let message = "too many exports at the same time, try again later";
    AppError::rejected("too_many_exports", message)
}

fn too_large() -> AppError {
    let message = "the records of this library are too large together to be exported";
    AppError::rejected("export_too_large", message)
}

fn expired() -> AppError {
    AppError::rejected("export_expired", "the export link has expired or was used")
}

#[derive(Deserialize)]
struct Options {
    /// Of scanned PDFs, the versions whose text can be selected, if they were made.
    #[serde(default)]
    with_text: bool,
}

async fn prepare(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Query(options): Query<Options>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let (books, bytes): (i64, i64) = sqlx::query_as(
        "SELECT count(DISTINCT b.id), COALESCE(sum(f.file_size), 0)::bigint \
         FROM books b LEFT JOIN book_formats f ON f.book_id = b.id \
         WHERE b.library_id = $1 AND b.deleted_at IS NULL",
    )
    .bind(library_id)
    .fetch_one(&state.pool)
    .await?;
    if Library::weigh(&state.pool, library_id).await? > MAX_RECORDS_BYTES {
        return Err(too_large());
    }
    let ticket = state
        .exports
        .add(&user, library_id, options.with_text, books)?;
    audit::detail("books", books);
    Ok(Json(json!({
        "ticket": ticket,
        "url": format!("/api/exports/{ticket}"),
        "books": books,
        "bytes": bytes,
    })))
}

async fn progress(
    State(state): State<AppState>,
    user: AuthUser,
    Path((library_id, ticket)): Path<(Uuid, String)>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let export = state.exports.find(&ticket)?;
    let step = *export.step.lock().unwrap();
    if export.library != library_id || is_late(step) {
        return Err(expired());
    }
    let state = match step.0 {
        Step::Ready => "ready",
        Step::Running => "running",
        Step::Done => "done",
        Step::Failed => "failed",
    };
    let missing = export.progress.missing.lock().unwrap();
    let unknown_languages = export.progress.unknown_languages.lock().unwrap();
    Ok(Json(json!({
        "state": state,
        "slow": export.slow.load(Ordering::Relaxed),
        "books": export.progress.books.load(Ordering::Relaxed),
        "total": export.books,
        "bytes": export.progress.bytes.load(Ordering::Relaxed),
        "missing_count": missing.len(),
        "missing": missing.iter().take(100).collect::<Vec<_>>(),
        "unknown_languages": *unknown_languages,
    })))
}

/// The link is no longer good if whoever made it has lost their rights since then, or if the
/// library is hidden again.
async fn check(state: &AppState, export: &Export) -> Result<(), AppError> {
    check_rights(state, export).await?;
    let is_shown = match &export.session {
        Some(session) => hidden::is_reached(&state.pool, session, export.library).await?,
        None => true,
    };
    is_shown.then_some(()).ok_or_else(expired)
}

async fn check_rights(state: &AppState, export: &Export) -> Result<(), AppError> {
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM library_members m JOIN users u ON u.id = m.user_id \
           WHERE m.library_id = $1 AND u.id = $2 AND m.role = 'admin' \
           AND u.deactivated_at IS NULL) \
         AND ($3::uuid IS NULL OR EXISTS (SELECT FROM api_tokens t WHERE t.id = $3 \
           AND NOT t.revoked AND (t.expires_at IS NULL OR t.expires_at > now()) \
           AND t.rights IS NULL AND (t.all_libraries OR EXISTS ( \
             SELECT FROM api_token_libraries l WHERE l.token_id = t.id AND l.library_id = $1)))) \
         AND ($4::text IS NULL OR EXISTS (SELECT FROM sessions s WHERE s.token_hash = $4 \
           AND s.user_id = $2 AND s.expires_at > now()))",
    )
    .bind(export.library)
    .bind(export.user)
    .bind(export.token)
    .bind(&export.session)
    .fetch_one(&state.pool)
    .await?;
    allowed.then_some(()).ok_or_else(expired)
}

async fn download(
    State(state): State<AppState>,
    method: Method,
    Path(ticket): Path<String>,
) -> Result<Response, AppError> {
    check(&state, &*state.exports.find(&ticket)?).await?;
    if method == Method::HEAD {
        // Some programs look before they download, and the link works once.
        return Ok([(header::CONTENT_TYPE, "application/zip")].into_response());
    }
    // Whatever stops it, even someone who leaves at once, it is not left running.
    let end = Ending(state.exports.start(&ticket)?);
    let keep = crate::discarded::Keep::new();
    let read = async {
        let weight = Library::weigh(&state.pool, end.0.library).await?;
        let weight = u32::try_from(weight / 1024).unwrap_or(u32::MAX);
        if i64::from(weight) > MAX_RECORDS_BYTES / 1024 {
            return Err(too_large());
        }
        let room = tokio::time::timeout(WAIT, ROOM.acquire_many(weight)).await;
        let room = room.map_err(|_| too_many())?;
        let room = room.map_err(anyhow::Error::from)?;
        // It may have grown in the meantime.
        if Library::weigh(&state.pool, end.0.library).await? / 1024 > i64::from(weight) + 1024 {
            return Err(too_many());
        }
        let library = Library::read(&state.pool, end.0.library, end.0.with_text).await?;
        Ok::<_, AppError>((library, room))
    };
    let (library, room) = read.await?;
    let name = format!("{} - Calibre", library.name);

    let (blocks, received) = mpsc::channel::<io::Result<Bytes>>(4);
    let (store, handle) = (state.store.clone(), Handle::current());
    tokio::task::spawn_blocking(move || {
        let out = Blocks {
            blocks: blocks.clone(),
            handle: handle.clone(),
            pending: Vec::new(),
            export: end.0.clone(),
            again: auth::Again::every(OFTEN),
            state,
            pace: Pace::default(),
        };
        match library.write(&store, out, &end.0.progress) {
            Ok(()) => end.0.set(Step::Done),
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "export interrupted");
                // The connection breaks off, so that nobody takes the archive for
                // a whole one.
                let error = Err(io::Error::other("export interrupted"));
                handle.spawn(async move {
                    let send = blocks.send(error);
                    tokio::time::timeout(STALLED, send).await.ok();
                });
            }
        }
        // At once, even if nobody takes the rest of the download.
        drop((library, keep, room, end));
    });

    let body = stream::unfold(received, |mut received| async {
        Some((received.recv().await?, received))
    });
    let headers = [
        (header::CONTENT_TYPE, "application/zip".to_string()),
        (
            header::CONTENT_DISPOSITION,
            Disposition::Attachment.named(&name, "zip"),
        ),
        (header::CACHE_CONTROL, "no-store".to_string()),
    ];
    Ok((headers, Body::from_stream(body)).into_response())
}

struct Ending(Arc<Export>);

impl Drop for Ending {
    fn drop(&mut self) {
        if self.0.step() != Step::Done {
            self.0.set(Step::Failed);
        }
    }
}

/// Sends what is written to it, and waits for the client to follow.
struct Blocks {
    blocks: mpsc::Sender<io::Result<Bytes>>,
    handle: Handle,
    pending: Vec<u8>,
    export: Arc<Export>,
    /// A large library can take hours.
    again: auth::Again,
    state: AppState,
    pace: Pace,
}

/// Few exports run at the same time: a client cannot keep the place of others while it takes almost
/// nothing. A very large library can still take days.
#[derive(Default)]
struct Pace {
    waited: Duration,
    sent: usize,
}

impl Pace {
    /// Whether the client follows, after a block that it took this long to make room for.
    fn is_enough(&mut self, size: usize, waited: Duration) -> bool {
        self.sent += size;
        self.waited += waited;
        if self.sent >= LEAST {
            *self = Self::default();
        }
        self.waited < SLOW
    }
}

impl Blocks {
    fn send(&mut self) -> io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let check = self.again.check(check_rights(&self.state, &self.export));
        let allowed = self.handle.block_on(check);
        allowed.map_err(|e| io::Error::other(format!("{e:?}")))?;
        let block = Bytes::from(std::mem::take(&mut self.pending));
        let (size, start) = (block.len(), Instant::now());
        let send = async { tokio::time::timeout(STALLED, self.blocks.send(Ok(block))).await };
        let sent = match self.handle.block_on(send) {
            Ok(Ok(())) if self.pace.is_enough(size, start.elapsed()) => Ok(()),
            Ok(Ok(())) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the download is too slow",
            )),
            Ok(Err(_)) => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the download was stopped",
            )),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the download does not advance",
            )),
        };
        if sent
            .as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::TimedOut)
        {
            self.export.slow.store(true, Ordering::Relaxed);
        }
        sent
    }
}

impl Write for Blocks {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(data);
        if self.pending.len() >= BLOCK {
            self.send()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.send()
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{TestApp, Token};

    #[sqlx::test]
    async fn an_admin_downloads_the_library_once(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        app.book(library, "EPUB", b"content").await;
        let admin = app.member(library, "admin", false).await;
        let writer = app.member(library, "read_write", true).await;
        let nobody = Token(String::new());
        let path = format!("/libraries/{library}/export");
        let status = app.post(&writer, &path, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let ready = app.post_json(&admin, &path, json!({})).await;
        assert_eq!(ready["books"], 1);
        let ticket = ready["ticket"].as_str().unwrap();
        let follow = format!("{path}/{ticket}");
        assert_eq!(app.get_json(&admin, &follow).await["state"], "ready");
        assert_eq!(app.get(&writer, &follow).await.0, StatusCode::FORBIDDEN);
        let other = app.library().await;
        let stranger = app.member(other, "admin", false).await;
        let elsewhere = format!("/libraries/{other}/export/{ticket}");
        let status = app.get(&stranger, &elsewhere).await.0;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Nobody followed the link in time.
        let long_ago = Instant::now().checked_sub(TICKET).unwrap();
        assert!(is_late((Step::Ready, long_ago)));
        assert!(!is_late((Step::Ready, Instant::now())));
        assert!(!is_late((Step::Running, long_ago)));

        let link = format!("/exports/{ticket}");
        let (status, headers, data) = app.get_with(&nobody, &link, &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "application/zip");
        let zip = zip::ZipArchive::new(io::Cursor::new(data)).unwrap();
        let mut names: Vec<_> = zip.file_names().map(Result::unwrap).collect();
        names.sort();
        assert_eq!(
            names,
            ["Test/Unknown/Test book (1)/test.epub", "Test/metadata.db"]
        );
        let end = app.get_json(&admin, &follow).await;
        assert_eq!((&end["state"], &end["books"]), (&json!("done"), &json!(1)));
        assert_eq!(end["slow"], false);
        assert_eq!(app.get(&nobody, &link).await.0, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn a_client_has_to_follow() {
        let mut pace = Pace::default();
        // A slow one: 32 MiB in less than ten minutes.
        for _ in 0..1000 {
            assert!(pace.is_enough(BLOCK, Duration::from_millis(4500)));
        }
        let mut pace = Pace::default();
        let blocks = (0..1000).take_while(|_| pace.is_enough(BLOCK, Duration::from_secs(200)));
        assert_eq!(blocks.count(), 2);
    }

    #[sqlx::test]
    async fn an_export_stops_once_its_reader_lost_their_rights(pool: PgPool) {
        use futures_util::StreamExt;
        let app = TestApp::new(pool);
        let library = app.library().await;
        // More than what waits for a client. The archive sends up to 8 MiB as a single block, and this
        // does not get smaller in it.
        let mut large = vec![0; 10 << 20];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut large);
        app.book(library, "EPUB", &large).await;
        let admin = app.member(library, "admin", false).await;
        for (change, goes_on) in [
            ("UPDATE users SET name = 'A'", true),
            ("UPDATE library_members SET role = 'read_write'", false),
            ("DELETE FROM sessions", false),
        ] {
            sqlx::query("UPDATE library_members SET role = 'admin'")
                .execute(&app.pool)
                .await
                .unwrap();
            let ready = app
                .post_json(&admin, &format!("/libraries/{library}/export"), json!({}))
                .await;
            let path = format!("/api/exports/{}", ready["ticket"].as_str().unwrap());
            let request = axum::http::Request::get(path);
            let answer = app
                .start(&Token(String::new()), request, Body::empty())
                .await;
            assert_eq!(answer.status(), StatusCode::OK);
            let mut content = answer.into_body().into_data_stream();
            assert!(content.next().await.unwrap().is_ok());
            sqlx::query(change).execute(&app.pool).await.unwrap();
            let rest: Vec<_> = content.collect().await;
            assert_eq!(rest.iter().all(Result::is_ok), goes_on, "{change}");
        }
    }

    #[sqlx::test]
    async fn a_link_follows_the_rights_of_who_made_it(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        app.book(library, "EPUB", b"content").await;
        let admin = app.member(library, "admin", false).await;
        let program = app.program(&admin, None, None).await;
        let nobody = Token(String::new());
        let path = format!("/libraries/{library}/export");
        for (who, take, give) in [
            (
                &admin,
                "UPDATE library_members SET role = 'read_write'",
                "UPDATE library_members SET role = 'admin'",
            ),
            (
                &admin,
                "UPDATE users SET deactivated_at = now()",
                "UPDATE users SET deactivated_at = NULL",
            ),
            (
                &program,
                "UPDATE api_tokens SET revoked = true",
                "UPDATE api_tokens SET revoked = false",
            ),
            (
                &program,
                "UPDATE api_tokens SET rights = '{catalogue}'",
                "UPDATE api_tokens SET rights = NULL",
            ),
            (
                &program,
                "UPDATE api_tokens SET all_libraries = false",
                "UPDATE api_tokens SET all_libraries = true",
            ),
        ] {
            let ready = app.post_json(who, &path, json!({})).await;
            let link = format!("/exports/{}", ready["ticket"].as_str().unwrap());
            sqlx::query(take).execute(&app.pool).await.unwrap();
            let status = app.get(&nobody, &link).await.0;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{take}");
            sqlx::query(give).execute(&app.pool).await.unwrap();
            assert_eq!(app.get(&nobody, &link).await.0, StatusCode::OK);
        }
    }

    #[sqlx::test]
    async fn records_that_do_not_fit_in_memory_are_refused(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        app.book(library, "EPUB", b"content").await;
        let admin = app.member(library, "admin", false).await;
        // PostgreSQL compresses them.
        sqlx::query(
            "INSERT INTO books (library_id, title, comments) \
             SELECT $1, 'x', repeat('a', 30000000) FROM generate_series(1, 20)",
        )
        .bind(library)
        .execute(&app.pool)
        .await
        .unwrap();
        let path = format!("/libraries/{library}/export");
        let (status, answer) = app.post_any(&admin, &path, json!({})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(answer["code"], "export_too_large");
        // Those in the trash are not exported.
        sqlx::query("UPDATE books SET deleted_at = now() WHERE comments IS NOT NULL")
            .execute(&app.pool)
            .await
            .unwrap();
        let ready = app.post_json(&admin, &path, json!({})).await;
        assert_eq!(ready["books"], 1);
    }

    #[sqlx::test]
    async fn an_export_that_is_left_at_once_is_over(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        let path = format!("/libraries/{library}/export");
        // More than one person can have at the same time.
        for _ in 0..=MAX_EACH {
            let ready = app.post_json(&admin, &path, json!({})).await;
            let ticket = ready["ticket"].as_str().unwrap();
            let mut tx = app.pool.begin().await.unwrap();
            sqlx::query("LOCK TABLE libraries, books")
                .execute(&mut *tx)
                .await
                .unwrap();
            let link = format!("/exports/{ticket}");
            let nobody = Token(String::new());
            let download = app.get_with(&nobody, &link, &[]);
            let left = tokio::time::timeout(std::time::Duration::from_secs(1), download);
            assert!(left.await.is_err());
            tx.rollback().await.unwrap();
            let end = app.get_json(&admin, &format!("{path}/{ticket}")).await;
            assert_eq!(end["state"], "failed");
        }
    }

    #[sqlx::test]
    async fn files_that_cannot_be_read_are_reported(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        app.book(library, "EPUB", b"fine").await;
        let lost = app.book(library, "PDF", b"lost").await;
        let key: String =
            sqlx::query_scalar("SELECT object_key FROM book_formats WHERE book_id = $1")
                .bind(lost)
                .fetch_one(&app.pool)
                .await
                .unwrap();
        app.store.delete(&key).unwrap();
        let admin = app.member(library, "admin", false).await;
        let path = format!("/libraries/{library}/export");
        let ready = app.post_json(&admin, &path, json!({})).await;
        let ticket = ready["ticket"].as_str().unwrap();
        let (_, data) = app.get(&admin, &format!("/exports/{ticket}")).await;
        let mut zip = zip::ZipArchive::new(io::Cursor::new(data)).unwrap();
        let note = io::read_to_string(zip.by_name("Test/missing-files.txt").unwrap()).unwrap();
        assert!(note.contains("Test book - test.pdf"), "{note}");
        let end = app.get_json(&admin, &format!("{path}/{ticket}")).await;
        assert_eq!((&end["state"], &end["books"]), (&json!("done"), &json!(2)));
        assert_eq!(end["missing"], json!(["Test book - test.pdf"]));
        assert_eq!(end["unknown_languages"], json!([]));
    }

    #[test]
    fn tickets_are_few_and_expire() {
        let exports = Exports::default();
        let add = |user: u128| {
            let who = auth::share::tests::person(Uuid::from_u128(user), false);
            exports.add(&who, Uuid::nil(), false, 0)
        };
        let tickets: Vec<String> = (0..MAX_EACH).map(|_| add(0).unwrap()).collect();
        assert!(add(0).is_err());
        let started = exports.start(&tickets[0]).unwrap();
        assert!(exports.start(&tickets[0]).is_err());
        assert!(add(0).is_err());
        started.set(Step::Failed);
        assert!(add(0).is_ok());
        let Some(before) = Instant::now().checked_sub(TICKET) else {
            return;
        };
        exports.find(&tickets[1]).unwrap().step.lock().unwrap().1 = before;
        assert!(exports.start(&tickets[1]).is_err());
        assert!(add(0).is_ok());
        assert!(exports.find(&tickets[1]).is_err());

        // One person leaves room for the others, and all together have a limit: those that run.
        let links: Vec<_> = (1..=MAX_RUNNING as u128 + 1)
            .map(|number| add(number).unwrap())
            .collect();
        for link in &links[..MAX_RUNNING - 1] {
            assert!(exports.start(link).is_ok());
        }
        assert!(exports.start(&links[MAX_RUNNING - 1]).is_ok());
        assert!(exports.start(&links[MAX_RUNNING]).is_err());
        assert!(add(100).is_err());
    }
}
