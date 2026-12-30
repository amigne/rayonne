//! Imports from a WebDAV server that fails in many ways.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Router;
use reqwest::Url;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::job::{Importer, Setup};
use super::*;
use crate::test_support::{TestApp, Token};

const EPUB: &str = "Les Trois - Alexandre Dumas.epub";
const PASSWORD: &str = "s3cret-passw0rd";

/// What the simulated server does, and what it saw.
#[derive(Default)]
struct Fake {
    root: PathBuf,
    /// Status of all its answers, if it is not that of the files.
    down: Option<StatusCode>,
    retry_after: Option<&'static str>,
    /// Files whose name ends with this one: status.
    broken: Vec<(&'static str, StatusCode)>,
    /// The first byte of these can be had.
    begins: bool,
    /// Time to delete an app password.
    slow: Duration,
    /// App passwords cannot be deleted.
    broken_password: bool,
    /// Cuts each answer about this file after some bytes.
    cut: Option<(&'static str, usize)>,
    /// Has no range and no tag.
    is_simple: bool,
    /// Version of the files.
    version: u32,
    asked: Vec<String>,
    deleted: usize,
}

type Seen = Arc<Mutex<Fake>>;

async fn answer(State(seen): State<Seen>, uri: Uri, headers: HeaderMap) -> Response {
    let response = answer_now(&seen, &uri, &headers);
    if uri.path().ends_with("apppassword") {
        let slow = seen.lock().unwrap().slow;
        tokio::time::sleep(slow).await;
    }
    response
}

fn answer_now(seen: &Seen, uri: &Uri, headers: &HeaderMap) -> Response {
    let mut seen = seen.lock().unwrap();
    let path = crate::text::percent_decode(uri.path());
    let range = headers.get(header::RANGE).map(|r| r.to_str().unwrap());
    if range == Some("bytes=0-0") {
        seen.asked.push("check".to_string());
    } else {
        let name = path.rsplit('/').next().unwrap();
        seen.asked.push(format!("{name}{}", range.unwrap_or("")));
    }
    if let Some(status) = seen.down {
        let mut answer = status.into_response();
        if let Some(after) = seen.retry_after {
            let after = after.parse().unwrap();
            answer.headers_mut().insert(header::RETRY_AFTER, after);
        }
        return answer;
    }
    if path.ends_with("apppassword") && seen.broken_password {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    if path.ends_with("apppassword") {
        seen.deleted += 1;
        return StatusCode::OK.into_response();
    }
    let mut broken = seen.broken.iter();
    let broken = broken.find(|(name, _)| path.ends_with(name));
    if let Some((_, status)) = broken.filter(|_| !(seen.begins && range == Some("bytes=0-0"))) {
        return status.into_response();
    }
    let Ok(content) = std::fs::read(seen.root.join(path.trim_start_matches('/'))) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let tag = format!("\"{}-{}\"", content.len(), seen.version);
    let same = headers.get(header::IF_RANGE).is_none_or(|t| *t == *tag);
    let start = range.filter(|_| same && !seen.is_simple).and_then(|range| {
        let start = range.strip_prefix("bytes=")?.split_once('-')?.0;
        start.parse::<usize>().ok()
    });
    let part = content[start.unwrap_or(0)..].to_vec();
    let mut answer = Response::builder().header(header::CONTENT_LENGTH, part.len());
    if !seen.is_simple {
        answer = answer.header(header::ETAG, tag);
    }
    if let Some(start) = start {
        let range = format!("bytes {start}-{}/{}", content.len() - 1, content.len());
        answer = answer.status(206).header(header::CONTENT_RANGE, range);
    }
    let body = match seen.cut {
        Some((name, bytes)) if path.ends_with(name) && part.len() > bytes => {
            let part = Bytes::from(part).slice(..bytes);
            let pieces = [Ok(part), Err(std::io::Error::other("cut"))];
            // The first piece has to leave before the connection is closed.
            let pieces = futures_util::stream::iter(pieces);
            let pieces = futures_util::StreamExt::then(pieces, |piece| async {
                if piece.is_err() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                piece
            });
            Body::from_stream(pieces)
        }
        _ => Body::from(part),
    };
    answer.body(body).unwrap()
}

/// Does this as soon as such a file is asked for.
fn once_asked(
    seen: &Seen,
    what: &'static str,
    change: impl FnOnce(&mut Fake) + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    let seen = seen.clone();
    tokio::spawn(async move {
        for _ in 0..20_000 {
            tokio::time::sleep(Duration::from_millis(1)).await;
            let mut seen = seen.lock().unwrap();
            if seen.asked.iter().any(|name| name.contains(what)) {
                return change(&mut seen);
            }
        }
        panic!("{what} was not asked for");
    })
}

struct Setting {
    app: TestApp,
    library: Uuid,
    admin: Token,
    user: Uuid,
    seen: Seen,
    base: String,
    setup: Setup,
    /// Has the library, and the temporary folder of the server.
    folder: PathBuf,
}

impl Drop for Setting {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.folder).ok();
    }
}

impl Setting {
    async fn new(pool: PgPool) -> Self {
        let folder = std::env::temp_dir().join(format!("rayonne-imports-{}", Uuid::new_v4()));
        crate::export::tests::calibre_library(&folder.join("site/Calibre"));
        std::fs::create_dir_all(folder.join("temporary")).unwrap();
        let app = TestApp::with_calibre_dir(pool, &folder.join("site"));
        let library = app.library().await;
        let admin = app.member(library, "admin", true).await;
        let user = sqlx::query_scalar("SELECT user_id FROM library_members WHERE library_id = $1")
            .bind(library)
            .fetch_one(&app.pool)
            .await
            .unwrap();

        let seen = Seen::default();
        seen.lock().unwrap().root = folder.join("site");
        let site = Router::new().fallback(answer).with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, site).await.unwrap() });

        let calibre_dir = crate::calibre_dir::CalibreDir::new(&folder.join("site")).unwrap();
        let setup = Setup {
            local_hosts: vec!["localhost".to_string()],
            // The simulated server has no certificate.
            address: |text| Ok(Url::parse(text).unwrap()),
            temporary: folder.join("temporary"),
            reserve: 0,
            again: Duration::from_millis(5),
            waits: vec![0.0],
            ..Setup::new(Some(calibre_dir))
        };
        Self {
            app,
            library,
            admin,
            user,
            seen,
            base: format!("http://localhost:{port}"),
            setup,
            folder,
        }
    }

    fn change(&self, change: impl FnOnce(&mut Fake)) {
        change(&mut self.seen.lock().unwrap());
    }

    fn source(&self) -> WebDavSource {
        WebDavSource {
            url: self.base.clone(),
            username: "me".to_string(),
            password: PASSWORD.to_string(),
            remote_path: "/Calibre".to_string(),
        }
    }

    async fn start(&self) {
        self.start_from(Origin::web_dav(self.source(), None)).await;
    }

    async fn start_from(&self, origin: Origin) {
        let (pool, store) = (&self.app.pool, &self.app.store);
        super::start(pool, store, self.library, self.user, origin, None)
            .await
            .unwrap();
    }

    /// Works as a server that has just started, then stops.
    async fn work(&self) -> Value {
        self.importer().once().await;
        self.view().await
    }

    /// Stops can all come while the catalogue is read, which is only tried a few times.
    async fn forget_catalogue_tries(&self) {
        sqlx::query("UPDATE imports SET catalogue_tries = 0")
            .execute(&self.app.pool)
            .await
            .unwrap();
    }

    /// Unlike a real one, a server stopped by a test can still be writing an object: the next
    /// one then has to try again.
    async fn work_to_the_end(&self) -> Value {
        for _ in 0..20 {
            let view = self.work().await;
            if view["state"] != "running" {
                return view;
            }
            assert_eq!(view["problem"], "import_storage_down", "{view}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.view().await
    }

    fn importer(&self) -> Importer {
        let (pool, store) = (self.app.pool.clone(), self.app.store.clone());
        Importer::new(pool, store, self.setup.clone())
    }

    /// The next server gets another temporary folder, with what is in this one.
    fn move_temporary(&mut self, number: usize) {
        let next = self.folder.join(format!("temporary-{number}"));
        std::fs::create_dir(&next).unwrap();
        for import in std::fs::read_dir(&self.setup.temporary).unwrap() {
            let import = import.unwrap();
            let folder = next.join(import.file_name());
            std::fs::create_dir(&folder).unwrap();
            for file in std::fs::read_dir(import.path()).unwrap() {
                let file = file.unwrap();
                std::fs::copy(file.path(), folder.join(file.file_name())).unwrap();
            }
        }
        self.setup.temporary = next;
    }

    async fn view(&self) -> Value {
        let path = format!("/libraries/{}/import", self.library);
        self.app.get_json(&self.admin, &path).await["import"].clone()
    }

    async fn post(&self, action: &str, body: Value) -> Value {
        let path = format!("/libraries/{}/import/{action}", self.library);
        self.app.post_any(&self.admin, &path, body).await.1
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(&self.app.pool)
            .await
            .unwrap()
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.seen.lock().unwrap().asked)
    }

    /// All is there, once, and nothing else is in storage nor in the temporary folder.
    async fn is_whole(&self, view: &Value) {
        assert_eq!(view["state"], "done", "{view}");
        assert_eq!(view["problems"], 0, "{view}");
        assert_eq!(view["outcome"]["imported"], 2);
        assert_eq!(view["books"], json!({ "done": 2, "total": 2 }));
        assert_eq!(self.count("SELECT count(*) FROM books").await, 2);
        self.has_files(&["azw3 1", "epub 1", "pdf"]).await;
        self.leaves_nothing(4).await;
    }

    async fn has_files(&self, expected: &[&str]) {
        let keys: Vec<(String, i64, String)> =
            sqlx::query_as("SELECT object_key, file_size, sha256 FROM book_formats")
                .fetch_all(&self.app.pool)
                .await
                .unwrap();
        let mut found = Vec::new();
        for (key, size, sha256) in keys {
            use sha2::{Digest, Sha256};
            let content = self.app.store.load(&key).unwrap();
            assert_eq!(content.len() as i64, size);
            assert_eq!(hex::encode(Sha256::digest(&content)), sha256);
            found.push(String::from_utf8(content).unwrap());
        }
        found.sort();
        assert_eq!(found, expected);
    }

    async fn leaves_nothing(&self, objects: usize) {
        crate::discarded::remove(&self.app.pool, &self.app.store)
            .await
            .unwrap();
        assert_eq!(self.app.stored_objects(), objects);
        let left = std::fs::read_dir(&self.setup.temporary).unwrap();
        assert_eq!(left.count(), 0);
        let accesses = "SELECT count(*) FROM imports WHERE access IS NOT NULL";
        assert_eq!(self.count(accesses).await, 0);
    }
}

#[sqlx::test]
async fn a_library_is_imported_in_the_background(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.start().await;
    let view = s.view().await;
    assert_eq!(view["state"], "running");
    assert_eq!(view["books"], json!({ "done": 0, "total": null }));
    assert!(!view.to_string().contains(PASSWORD));
    let access: Vec<u8> = sqlx::query_scalar("SELECT access FROM imports")
        .fetch_one(&s.app.pool)
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&access).contains(PASSWORD));

    // Others take all the room.
    let id: Uuid = sqlx::query_scalar("SELECT id FROM imports")
        .fetch_one(&s.app.pool)
        .await
        .unwrap();
    s.importer().wait_turn(&[id]).await.unwrap();
    let view = s.view().await;
    assert_eq!(view["problem"], "import_turn");
    assert_eq!(view["resume_at"], Value::Null);

    let view = s.work().await;
    assert_eq!(view["problem"], Value::Null);
    s.is_whole(&view).await;
    assert_eq!(view["outcome"]["covers_stored"], 1);
    assert_eq!(view["outcome"]["formats_stored"], 3);
    assert_eq!(view["bytes"]["done"], view["bytes"]["total"]);
    // The catalogue, then each file once.
    assert_eq!(s.asked().len(), 5);
    // Their records are completed as those of one import.
    let runs = "SELECT count(DISTINCT run_id) FROM completions WHERE run_id IS NOT NULL";
    assert_eq!(s.count(runs).await, 1);
    let end = "SELECT count(*) FROM audit_log WHERE action = 'library.import_end' \
        AND outcome = 'success' AND details->>'books' = '2' AND actor IS NOT NULL";
    assert_eq!(s.count(end).await, 1);

    // Again: they are there already, or in the trash.
    sqlx::query("UPDATE books SET deleted_at = now() WHERE calibre_uuid = 'uuid-7'")
        .execute(&s.app.pool)
        .await
        .unwrap();
    s.start_from(Origin::folder("Calibre")).await;
    let view = s.work().await;
    assert_eq!(
        (&view["state"], &view["source"]),
        (&json!("done"), &json!("server"))
    );
    let outcome = &view["outcome"];
    assert_eq!(outcome["skipped_duplicates"], 1);
    assert_eq!(outcome["skipped_trashed"], 1);
    assert_eq!(outcome["imported"], 0);
    assert_eq!(s.count("SELECT count(*) FROM imports").await, 1);
    s.leaves_nothing(4).await;
}

#[sqlx::test]
async fn a_folder_of_the_server_is_imported_without_leaving_it(pool: PgPool) {
    let s = Setting::new(pool).await;
    std::fs::write(s.folder.join("secret"), "secret").unwrap();
    let pdf = s.folder.join("site/Calibre/X/Sans rien (7)/a' é.pdf");
    std::fs::remove_file(&pdf).unwrap();
    std::os::unix::fs::symlink(s.folder.join("secret"), &pdf).unwrap();
    s.start_from(Origin::folder("Calibre")).await;
    let view = s.work().await;
    assert_eq!(view["files"][0]["reason"], "missing");
    s.has_files(&["azw3 1", "epub 1"]).await;

    // Asking again is enough, once the file is there.
    std::fs::remove_file(&pdf).unwrap();
    std::fs::write(&pdf, "pdf").unwrap();
    assert_eq!(
        s.post("resume", json!({})).await["import"]["state"],
        "running"
    );
    let view = s.work().await;
    assert_eq!(
        (&view["state"], &view["problems"]),
        (&json!("done"), &json!(0))
    );
    assert_eq!(view["outcome"]["formats_stored"], 1);
    s.has_files(&["azw3 1", "epub 1", "pdf"]).await;
    s.leaves_nothing(4).await;
    assert_eq!(s.post("resume", json!({})).await["code"], "import_none");
}

#[sqlx::test]
async fn a_catalogue_that_stops_the_program_is_given_up(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.start().await;
    // As when the program was stopped twice while it read it.
    let tries = async |tries: i16| {
        sqlx::query("UPDATE imports SET catalogue_tries = $1")
            .bind(tries)
            .execute(&s.app.pool)
            .await
            .unwrap();
    };
    tries(2).await;
    s.change(|f| f.broken.push(("epub", StatusCode::BAD_GATEWAY)));
    let watch = once_asked(&s.seen, "epub", |f| f.down = Some(StatusCode::BAD_GATEWAY));
    assert_eq!(s.work().await["state"], "running");
    watch.await.unwrap();
    let left = "SELECT count(*) FROM imports WHERE catalogue_tries = 0";
    assert_eq!(s.count(left).await, 1);
    // Three times.
    tries(3).await;
    sqlx::query("UPDATE imports SET resume_at = now()")
        .execute(&s.app.pool)
        .await
        .unwrap();
    let view = s.work().await;
    assert_eq!(view["state"], "failed");
    assert_eq!(view["problem"], "import_failed");
}

#[sqlx::test]
async fn a_source_that_does_not_answer_is_waited_for(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.start().await;
    s.change(|f| f.broken.push(("epub", StatusCode::BAD_GATEWAY)));
    s.change(|f| f.down = Some(StatusCode::BAD_GATEWAY));
    for _ in 0..3 {
        let view = s.work().await;
        assert_eq!(view["state"], "running");
        assert_eq!(view["problem"], "webdav_unreachable");
        assert!(view["resume_at"].is_string());
    }
    // It asks to wait, and is not hurried.
    s.change(|f| (f.down, f.retry_after) = (Some(StatusCode::TOO_MANY_REQUESTS), Some("3600")));
    assert_eq!(s.work().await["problem"], "source_limit");
    s.asked();
    s.post("resume", json!({})).await;
    s.work().await;
    assert!(s.asked().is_empty());
    let late = "SELECT count(*) FROM imports WHERE resume_at > now() + interval '59 minutes'";
    assert_eq!(s.count(late).await, 1);

    s.change(|f| (f.down, f.broken) = (None, Vec::new()));
    sqlx::query("UPDATE imports SET resume_at = now()")
        .execute(&s.app.pool)
        .await
        .unwrap();
    let view = s.work().await;
    s.is_whole(&view).await;
    assert_eq!(view["problem"], Value::Null);
}

#[sqlx::test]
async fn an_import_goes_on_from_where_the_server_stopped(pool: PgPool) {
    let mut s = Setting::new(pool).await;
    s.start().await;
    // The second file of the first book does not come, nor anything else.
    let seen = s.seen.clone();
    let stop = async |after: usize| {
        for _ in 0..500 {
            if seen.lock().unwrap().asked.len() >= after {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    for after in 1..=5 {
        // What the former one asked of the disk can still happen: not in the same folder.
        s.move_temporary(after);
        let importer = s.importer();
        // Stopped in the middle of what it does.
        tokio::select! {
            () = importer.once() => break,
            () = stop(after) => {}
        }
        s.forget_catalogue_tries().await;
    }
    s.move_temporary(6);
    let view = s.work_to_the_end().await;
    s.is_whole(&view).await;
}

#[sqlx::test]
async fn stored_files_are_not_asked_for_again(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.start().await;
    // The source stops with the second file.
    s.change(|f| f.broken.push(("epub", StatusCode::BAD_GATEWAY)));
    let watch = once_asked(&s.seen, "epub", |f| f.down = Some(StatusCode::BAD_GATEWAY));
    let view = s.work().await;
    watch.await.unwrap();
    assert_eq!(view["problem"], "webdav_unreachable");
    assert_eq!(view["title"], "Les Trois Mousquetaires");
    assert_eq!(s.count("SELECT count(*) FROM books").await, 0);
    assert_eq!(s.asked().iter().filter(|n| n.ends_with("azw3")).count(), 1);

    s.change(|f| (f.down, f.broken) = (None, Vec::new()));
    let view = s.work().await;
    s.is_whole(&view).await;
    let asked = s.asked();
    assert!(!asked
        .iter()
        .any(|name| name.ends_with("azw3") || name == "metadata.db"));
}

#[sqlx::test]
async fn a_file_that_is_cut_goes_on(pool: PgPool) {
    let s = Setting::new(pool).await;
    let epub = s
        .folder
        .join("site/Calibre/Alexandre Dumas/Les Trois (3)")
        .join(EPUB);
    s.start().await;
    s.change(|f| f.cut = Some(("epub", 2)));
    let view = s.work().await;
    s.is_whole(&view).await;
    let asked = s.asked();
    for range in ["bytes=2-", "bytes=4-"] {
        assert!(asked.contains(&format!("{EPUB}{range}")), "{asked:?}");
    }

    // The file changes in between: never half of each.
    sqlx::query("DELETE FROM books")
        .execute(&s.app.pool)
        .await
        .unwrap();
    s.start().await;
    let watch = once_asked(&s.seen, "epubbytes=2", move |f| {
        std::fs::write(&epub, "EPUB 2").unwrap();
        f.version = 2;
    });
    let view = s.work().await;
    watch.await.unwrap();
    assert_eq!(view["problems"], 0, "{view}");
    s.has_files(&["EPUB 2", "azw3 1", "pdf"]).await;

    // Without ranges, it starts again, and is left out if it never comes whole.
    sqlx::query("DELETE FROM books")
        .execute(&s.app.pool)
        .await
        .unwrap();
    s.start().await;
    s.change(|f| f.is_simple = true);
    let view = s.work().await;
    assert_eq!(view["state"], "done");
    assert_eq!(view["files"][0]["reason"], "unreadable");
    assert_eq!(view["files"][0]["format"], "EPUB");
    s.has_files(&["azw3 1", "pdf"]).await;
}

/// Covers are loaded in memory, unlike the other files.
#[sqlx::test]
async fn a_cover_that_is_too_large_is_left(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.change(|f| {
        let mut folders = vec![f.root.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.ends_with("cover.jpg") {
                    std::fs::write(path, vec![0; (10 << 20) + 1]).unwrap();
                }
            }
        }
    });
    s.start().await;
    let view = s.work().await;
    assert_eq!(view["state"], "done");
    assert_eq!(view["files"].as_array().unwrap().len(), 1);
    assert_eq!(view["files"][0]["format"], Value::Null);
    assert_eq!(view["files"][0]["reason"], "too_large");
    assert_eq!(view["outcome"]["covers_stored"], 0);
    s.has_files(&["azw3 1", "epub 1", "pdf"]).await;
}

/// PostgreSQL takes them, but they cannot be shown.
#[sqlx::test]
async fn dates_without_end_are_left(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.change(|f| {
        let mut folders = vec![f.root.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.ends_with("metadata.db") {
                    let database = rusqlite::Connection::open(path).unwrap();
                    // Calibre has a function of its own for it.
                    let sql = "DROP TRIGGER IF EXISTS books_update_trg; UPDATE books SET timestamp = 'infinity', pubdate = '-infinity', \
                               last_modified = 'infinity'";
                    database.execute_batch(sql).unwrap();
                }
            }
        }
    });
    s.start().await;
    let view = s.work().await;
    assert_eq!(view["state"], "done");
    let shown = "SELECT count(*) FROM books WHERE isfinite(added_at) AND pubdate IS NULL \
                 AND isfinite(last_modified)";
    assert_eq!(s.count(shown).await, 2);
}

#[sqlx::test]
async fn files_that_cannot_be_had_do_not_stop_the_others(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.change(|f| {
        f.broken = vec![
            ("epub", StatusCode::NOT_FOUND),
            ("azw3", StatusCode::FORBIDDEN),
            ("cover.jpg", StatusCode::BAD_GATEWAY),
        ]
    });
    s.start().await;
    let view = s.work().await;
    assert_eq!(view["state"], "done");
    let reasons: Vec<_> = view["files"].as_array().unwrap().iter().collect();
    let reasons: Vec<_> = reasons
        .iter()
        .map(|f| (f["format"].as_str(), f["reason"].as_str().unwrap()))
        .collect();
    let expected = [
        (Some("AZW3"), "refused"),
        (Some("EPUB"), "missing"),
        (None, "unreadable"),
    ];
    assert_eq!(reasons, expected);
    assert_eq!(view["outcome"]["imported"], 2);
    s.has_files(&["pdf"]).await;

    // They are asked for again with a new access, once they are there.
    let code = s.post("resume", json!({})).await["code"].clone();
    assert_eq!(code, "import_access_needed");
    s.change(|f| f.broken.clear());
    let access = json!({ "username": "me", "password": PASSWORD });
    let view = s.post("resume", access).await["import"].clone();
    assert_eq!(
        (&view["state"], &view["only_problems"]),
        (&json!("running"), &json!(true))
    );
    let view = s.work().await;
    assert_eq!(view["problems"], 0);
    s.has_files(&["azw3 1", "epub 1", "pdf"]).await;
    s.leaves_nothing(4).await;
}

#[sqlx::test]
async fn a_file_that_always_asks_to_wait_does_not_stop_the_others(pool: PgPool) {
    let s = Setting::new(pool).await;
    let broken = StatusCode::SERVICE_UNAVAILABLE;
    s.change(|f| f.broken.push(("epub", broken)));
    s.start().await;
    for _ in 0..2 {
        let view = s.work().await;
        assert_eq!(
            (&view["state"], &view["problem"]),
            (&json!("running"), &json!("source_limit"))
        );
    }
    // The whole source now: it is still waited for.
    s.change(|f| f.down = Some(broken));
    assert_eq!(s.work().await["problem"], "source_limit");
    s.change(|f| f.down = None);
    // It goes on with the others, then asks for this one again at the end, as many times.
    s.work().await;
    s.has_files(&["azw3 1", "pdf"]).await;
    assert_eq!(s.work().await["problem"], "source_limit");
    let view = s.work().await;
    assert_eq!(view["state"], "done");
    let file = &view["files"][0];
    assert_eq!(
        (&file["format"], &file["reason"]),
        (&json!("EPUB"), &json!("unreadable"))
    );
    s.has_files(&["azw3 1", "pdf"]).await;
}

#[sqlx::test]
async fn a_catalogue_that_never_comes_is_asked_for_less_and_less(pool: PgPool) {
    let s = Setting::new(pool).await;
    let broken = ("metadata.db", StatusCode::BAD_GATEWAY);
    s.change(|f| (f.begins, f.broken) = (true, vec![broken]));
    s.start().await;
    for failures in 1..=3 {
        assert_eq!(s.work().await["problem"], "webdav_unreachable");
        let count = "SELECT failures::bigint FROM imports";
        assert_eq!(s.count(count).await, failures);
    }
}

#[sqlx::test]
async fn an_import_stopped_while_its_access_is_refused_ends(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.start_from(Origin::web_dav(s.source(), Some(s.base.clone())))
        .await;
    let broken = ("metadata.db", StatusCode::FORBIDDEN);
    s.change(|f| (f.slow, f.broken) = (Duration::from_millis(500), vec![broken]));
    s.work().await;
    let stop = async {
        while s.seen.lock().unwrap().deleted == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        s.post("stop", json!({})).await;
    };
    tokio::join!(s.work(), stop);
    assert_eq!(s.work().await["state"], "cancelled");
}

#[sqlx::test]
async fn a_catalogue_with_names_that_cannot_be_saved_fails(pool: PgPool) {
    let s = Setting::new(pool).await;
    sqlx::query("ALTER TABLE authors ADD CONSTRAINT no CHECK (name NOT LIKE '%Dumas%')")
        .execute(&s.app.pool)
        .await
        .unwrap();
    s.start().await;
    let view = s.work().await;
    assert_eq!(
        (&view["state"], &view["problem"]),
        (&json!("failed"), &json!("import_failed"))
    );
    s.leaves_nothing(0).await;
}

#[sqlx::test]
async fn an_app_password_is_deleted_when_the_folder_is_refused(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.change(|f| f.broken.push(("metadata.db", StatusCode::FORBIDDEN)));
    for (down, deleted, access) in [(false, 1, Value::Null), (true, 1, json!("left"))] {
        s.start_from(Origin::web_dav(s.source(), Some(s.base.clone())))
            .await;
        s.work().await;
        // Nothing is known of the password when the server does not answer.
        s.change(|f| f.broken_password = down);
        let view = s.work().await;
        assert_eq!(
            (&view["state"], &view["access"]),
            (&json!("needs_access"), &access)
        );
        assert_eq!(s.seen.lock().unwrap().deleted, deleted);
        s.post("stop", json!({})).await;
        s.work().await;
    }
}

#[sqlx::test]
async fn a_refused_access_is_asked_for_again(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.start().await;
    s.change(|f| f.down = Some(StatusCode::UNAUTHORIZED));
    // It could be a passing error.
    let view = s.work().await;
    assert_eq!((&view["state"], s.asked().len()), (&json!("running"), 2));
    let view = s.work().await;
    assert_eq!(view["state"], "needs_access");
    s.asked();
    s.work().await;
    assert!(s.asked().is_empty());
    let accesses = "SELECT count(*) FROM imports WHERE access IS NOT NULL";
    assert_eq!(s.count(accesses).await, 0);

    s.change(|f| f.down = None);
    let access = json!({ "username": "me", "password": "another" });
    // Not by someone else.
    let other = s.app.member(s.library, "admin", true).await;
    let path = format!("/libraries/{}/import/resume", s.library);
    let status = s.app.post(&other, &path, access.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    s.post("resume", access).await;
    let view = s.work().await;
    s.is_whole(&view).await;
}

#[sqlx::test]
async fn an_import_can_be_stopped(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.start().await;
    s.change(|f| f.broken.push(("metadata.db", StatusCode::BAD_GATEWAY)));
    s.work().await;
    let running = |origin| super::start(&s.app.pool, &s.app.store, s.library, s.user, origin, None);
    let second = running(Origin::folder("Calibre")).await;
    assert!(matches!(
        second,
        Err(AppError::Rejected("import_running", _))
    ));
    let imports = s.app.get_json(&s.admin, "/imports").await;
    assert_eq!(imports["imports"][0]["library"], "Test");

    // Others can neither see it nor stop it.
    for who in [
        s.app.member(s.library, "read_write", true).await,
        s.app.user().await,
    ] {
        let path = format!("/libraries/{}/import", s.library);
        assert_eq!(s.app.get(&who, &path).await.0, StatusCode::FORBIDDEN);
        for action in ["stop", "resume"] {
            let path = format!("{path}/{action}");
            let status = s.app.post(&who, &path, json!({})).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        let imports = s.app.get_json(&who, "/imports").await;
        assert_eq!(imports["imports"], json!([]));
    }

    assert_eq!(s.post("stop", json!({})).await["import"]["stopping"], true);
    let view = s.work().await;
    assert_eq!(
        (&view["state"], &view["problem"]),
        (&json!("cancelled"), &Value::Null)
    );
    s.leaves_nothing(0).await;
    assert_eq!(s.post("stop", json!({})).await["code"], "import_none");

    // Someone who loses the right to import loses the import too.
    s.start().await;
    sqlx::query("UPDATE library_members SET role = 'read_write' WHERE user_id = $1")
        .bind(s.user)
        .execute(&s.app.pool)
        .await
        .unwrap();
    s.importer().once().await;
    let (state, problem): (String, String) = sqlx::query_as("SELECT state, problem FROM imports")
        .fetch_one(&s.app.pool)
        .await
        .unwrap();
    assert_eq!((&*state, &*problem), ("cancelled", "import_no_right"));
    s.leaves_nothing(0).await;
}

#[sqlx::test]
async fn an_app_password_is_deleted_at_the_end(pool: PgPool) {
    let s = Setting::new(pool).await;
    let nextcloud = || Origin::web_dav(s.source(), Some(s.base.clone()));
    s.start_from(nextcloud()).await;
    let view = s.work().await;
    s.is_whole(&view).await;
    assert_eq!(view["access"], Value::Null);
    assert_eq!(s.seen.lock().unwrap().deleted, 1);

    // Nextcloud does not answer: it is asked again, even if the library is deleted.
    s.start_from(nextcloud()).await;
    s.change(|f| f.broken.push(("Dumas.epub", StatusCode::NOT_FOUND)));
    s.change(|f| f.down = Some(StatusCode::BAD_GATEWAY));
    s.work().await;
    s.post("stop", json!({})).await;
    let view = s.work().await;
    assert_eq!(
        (&view["state"], &view["access"]),
        (&json!("cancelled"), &json!("leaving"))
    );
    sqlx::query("UPDATE imports SET finished_at = now() - interval '3 days'")
        .execute(&s.app.pool)
        .await
        .unwrap();
    // The person is told, in the end.
    assert_eq!(s.work().await["access"], "left");
    s.leaves_nothing(4).await;

    s.change(|f| f.down = None);
    s.start_from(nextcloud()).await;
    sqlx::query("DELETE FROM libraries")
        .execute(&s.app.pool)
        .await
        .unwrap();
    s.importer().once().await;
    assert_eq!(s.seen.lock().unwrap().deleted, 2);
    let accesses = "SELECT count(*) FROM imports WHERE access IS NOT NULL";
    assert_eq!(s.count(accesses).await, 0);
}

#[sqlx::test]
async fn an_import_waits_for_room(pool: PgPool) {
    let mut s = Setting::new(pool).await;
    s.start().await;
    s.setup.reserve = u64::MAX / 2;
    let view = s.work().await;
    assert_eq!(
        (&view["state"], &view["problem"]),
        (&json!("running"), &json!("import_no_room"))
    );
    assert!(s.asked().is_empty());
    s.setup.reserve = 0;
    let view = s.work().await;
    s.is_whole(&view).await;
}

#[sqlx::test]
async fn a_book_that_cannot_be_saved_leaves_nothing(pool: PgPool) {
    let s = Setting::new(pool).await;
    sqlx::query("ALTER TABLE books ADD CONSTRAINT no CHECK (title NOT LIKE 'Les Trois%')")
        .execute(&s.app.pool)
        .await
        .unwrap();
    s.start().await;
    let view = s.work().await;
    assert_eq!(
        (&view["state"], &view["outcome"]["imported"]),
        (&json!("done"), &json!(1))
    );
    let file = &view["files"][0];
    assert_eq!(
        (&file["title"], &file["reason"]),
        (&json!("Les Trois Mousquetaires"), &json!("not_saved"))
    );
    s.has_files(&["pdf"]).await;
    s.leaves_nothing(1).await;
}

#[sqlx::test]
async fn the_access_follows_the_master_key(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.start().await;
    let (old, new) = (crate::test_support::MASTER_KEY, [9; 32]);
    assert_eq!(change_master(&s.app.pool, &old, &new).await.unwrap(), 1);
    assert_eq!(change_master(&s.app.pool, &old, &new).await.unwrap(), 0);
    // The key of this server does not open it: the person has to give it again.
    s.work().await;
    assert_eq!(s.work().await["state"], "needs_access");
}

#[sqlx::test]
async fn an_endless_file_does_not_fill_the_disk(pool: PgPool) {
    use super::place::{Place, Trouble};
    use std::sync::atomic::AtomicU64;

    let s = Setting::new(pool).await;
    let endless = || async {
        let piece = axum::body::Bytes::from(vec![0; 1 << 20]);
        let pieces = futures_util::stream::repeat_with(move || {
            Ok::<_, std::convert::Infallible>(piece.clone())
        });
        axum::body::Body::from_stream(pieces)
    };
    let site = Router::new().fallback(endless);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, site).await.unwrap() });

    let folder = s.folder.join("temporary");
    std::fs::create_dir_all(&folder).unwrap();
    let to = folder.join("file");
    let came = AtomicU64::new(0);
    // All but 40 MB of what is free is to be kept.
    let reserve = crate::storage::room(&folder).unwrap() - (40 << 20);
    let base = Url::parse(&format!("http://localhost:{port}")).unwrap();
    let hosts = ["localhost".to_string()];
    let place = Place::web_dav(base, s.source(), &hosts).await.unwrap();
    let got = place
        .get("a/cover.jpg", &to, u64::MAX, reserve, &came)
        .await;
    assert!(matches!(got, Err(Trouble::Local(_))), "{got:?}");
    assert!(!to.exists());

    // A file that announces more than there is room for is not even begun.
    let large = std::fs::File::create(s.folder.join("site/large")).unwrap();
    large.set_len(4 << 40).unwrap();
    let place = Place::Folder(s.folder.join("site"));
    let got = place.get("large", &to, u64::MAX, 0, &came).await;
    assert!(matches!(got, Err(Trouble::Local(_))), "{got:?}");
    assert!(!to.exists());
}

#[sqlx::test]
async fn an_import_that_waits_for_an_access_ends_with_the_right(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.start().await;
    sqlx::query("UPDATE imports SET state = 'needs_access', resume_at = now()")
        .execute(&s.app.pool)
        .await
        .unwrap();
    s.work().await;
    let waits = "SELECT count(*) FROM imports WHERE state = 'needs_access'";
    assert_eq!(s.count(waits).await, 1);
    sqlx::query("UPDATE library_members SET role = 'read_write'")
        .execute(&s.app.pool)
        .await
        .unwrap();
    s.importer().once().await;
    assert_eq!(s.count(waits).await, 0);
    let ends = "SELECT count(*) FROM audit_log WHERE action = 'library.import_end'";
    assert_eq!(s.count(ends).await, 1);
    s.leaves_nothing(0).await;
}

#[sqlx::test]
async fn a_book_that_came_another_way_leaves_nothing(pool: PgPool) {
    let s = Setting::new(pool).await;
    // The import stops in the middle of the first book.
    s.change(|f| f.broken.push(("epub", StatusCode::BAD_GATEWAY)));
    s.change(|f| f.down = None);
    s.start().await;
    let seen = s.seen.clone();
    let stopped = once_asked(&seen, "epub", |f| f.down = Some(StatusCode::BAD_GATEWAY));
    s.work().await;
    stopped.await.unwrap();
    s.change(|f| {
        f.down = None;
        f.broken.clear();
    });
    let theirs = crate::calibre::CalibreLibrary::open(s.folder.join("site/Calibre")).unwrap();
    crate::import::import(&s.app.pool, &s.app.store, s.library, &theirs)
        .await
        .unwrap();
    let view = s.work_to_the_end().await;
    assert_eq!(view["state"], "done", "{view}");
    assert_eq!(s.count("SELECT count(*) FROM books").await, 2);
    s.leaves_nothing(4).await;
}

#[sqlx::test]
async fn a_missing_file_does_not_follow_its_book_elsewhere(pool: PgPool) {
    let s = Setting::new(pool).await;
    s.change(|f| f.broken.push(("epub", StatusCode::NOT_FOUND)));
    s.start().await;
    assert_eq!(s.work().await["problems"], 1);
    let other = s.app.library().await;
    s.app.join(other, &s.admin, "admin", true).await;
    s.change(|f| f.broken.clear());
    let access = json!({ "username": "me", "password": PASSWORD });
    s.post("resume", access).await;
    let book: Uuid = sqlx::query_scalar("SELECT id FROM books WHERE calibre_uuid = 'uuid-3'")
        .fetch_one(&s.app.pool)
        .await
        .unwrap();
    // As if it moved once the import had read what it lacks.
    sqlx::query("UPDATE books SET library_id = $2 WHERE id = $1")
        .bind(book)
        .bind(other)
        .execute(&s.app.pool)
        .await
        .unwrap();
    s.work_to_the_end().await;
    s.has_files(&["azw3 1", "pdf"]).await;
    s.leaves_nothing(3).await;
}
