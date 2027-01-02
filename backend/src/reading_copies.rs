//! Makes the versions for reading of the files for Kindle, in the background: an EPUB with
//! their text, for the reader, the search and what else reads books. Nobody else sees it, and
//! the original stays as it is.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use sqlx::PgPool;
use uuid::Uuid;

use crate::apart;
use crate::content::Content;
use crate::discarded;
use crate::error::AppError;
use crate::kindle;
use crate::storage::EncryptedStore;

const POLL: Duration = Duration::from_secs(2);
/// How long to leave files alone after a problem that is not theirs.
const RETRY: Duration = Duration::from_secs(600);
const MAX_TRIES: i16 = 3;

/// Gives the version for reading `r` of a file `f`, in SQL, if it has one.
pub const JOIN: &str = "LEFT JOIN reading_copies r ON r.book_id = f.book_id \
     AND r.format = f.format AND r.source_key = f.object_key AND r.object_key IS NOT NULL";
/// The object to read for a file `f`, in SQL, after [`JOIN`].
pub const KEY: &str = "COALESCE(r.object_key, f.object_key)";

/// The formats that have a text, as a list in SQL.
pub fn with_text() -> String {
    let formats = ["EPUB", "PDF"].iter().chain(&kindle::FORMATS);
    let formats: Vec<String> = formats.map(|format| format!("'{format}'")).collect();
    format!("({})", formats.join(", "))
}

#[derive(sqlx::FromRow)]
struct Job {
    book_id: Uuid,
    format: String,
    object_key: String,
}

pub struct Maker {
    pool: PgPool,
    store: Arc<EncryptedStore>,
    /// Originals that cannot be read for now, or whose version cannot be stored.
    unavailable: Vec<String>,
}

impl Maker {
    pub fn new(pool: PgPool, store: Arc<EncryptedStore>) -> Self {
        Self {
            pool,
            store,
            unavailable: Vec::new(),
        }
    }

    /// Runs for as long as the server.
    pub async fn run(mut self) {
        let mut retry = tokio::time::Instant::now() + RETRY;
        loop {
            match self.next().await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => tracing::error!(error = %format!("{e:#}"), "versions for reading"),
            }
            tokio::time::sleep(POLL).await;
            if tokio::time::Instant::now() > retry {
                self.unavailable.clear();
                retry = tokio::time::Instant::now() + RETRY;
            }
        }
    }

    /// Makes one of them. Returns false if none waits.
    pub async fn next(&mut self) -> Result<bool> {
        // The formats are those of `kindle::FORMATS`, written as in the index that this uses.
        // Those that nobody can open yet come first, then those made by a former version.
        let job: Option<Job> = sqlx::query_as(
            "SELECT f.book_id, f.format, f.object_key FROM book_formats f \
             JOIN books b ON b.id = f.book_id \
             LEFT JOIN reading_copies r ON r.book_id = f.book_id AND r.format = f.format \
             WHERE f.format IN ('AZW3', 'AZW', 'MOBI', 'PRC') AND f.object_key IS NOT NULL AND b.deleted_at IS NULL \
             AND f.object_key <> ALL($1) AND (r.source_key IS DISTINCT FROM f.object_key \
               OR r.version IS DISTINCT FROM $2) \
             ORDER BY r.source_key IS NOT DISTINCT FROM f.object_key, r.tries NULLS FIRST LIMIT 1",
        )
        .bind(&self.unavailable)
        .bind(kindle::VERSION)
        .fetch_optional(&self.pool)
        .await?;
        let Some(job) = job else {
            return Ok(false);
        };
        let (store, key) = (self.store.clone(), job.object_key.clone());
        let file = match tokio::task::spawn_blocking(move || store.whole(&key)).await? {
            Ok(file) => file,
            Err(e) => return Ok(self.later(&job, &format!("{e:#}"))),
        };
        // Before it is opened, in case the process does not survive it.
        let tries: Option<i16> = sqlx::query_scalar(
            "INSERT INTO reading_copies AS r (book_id, format, try_key, tries) \
             SELECT book_id, format, object_key, 1 FROM book_formats \
             WHERE book_id = $1 AND format = $2 AND object_key = $3 \
             ON CONFLICT (book_id, format) DO UPDATE SET try_key = $3, \
             tries = CASE WHEN r.try_key = $3 THEN r.tries + 1 ELSE 1 END RETURNING tries",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .fetch_optional(&self.pool)
        .await?;
        let Some(tries) = tries else {
            // Replaced or deleted in the meantime.
            return Ok(true);
        };
        if tries > MAX_TRIES {
            tracing::error!(book = %job.book_id, format = job.format, "reading this file failed too many times");
            self.refuse(&job, "failed").await?;
            return Ok(true);
        }
        match apart::kindle_to_epub((&file).into()).await {
            Ok(made) => self.keep(&job, made).await,
            Err(AppError::Rejected(code, message)) => {
                tracing::warn!(book = %job.book_id, format = job.format, message, "no version for reading");
                let reason = match code {
                    "encrypted" => "protected",
                    _ => "failed",
                };
                self.refuse(&job, reason).await?;
                Ok(true)
            }
            Err(e) => {
                if matches!(e, AppError::TooFast(_)) {
                    self.not_tried(&job).await?;
                }
                Ok(self.later(&job, &format!("{e:?}")))
            }
        }
    }

    fn later(&mut self, job: &Job, error: &str) -> bool {
        tracing::warn!(book = %job.book_id, error, "a file for Kindle cannot be read for now");
        self.unavailable.push(job.object_key.clone());
        true
    }

    /// It waits for a reason that has nothing to do with the file.
    async fn not_tried(&self, job: &Job) -> Result<()> {
        sqlx::query(
            "UPDATE reading_copies SET tries = tries - 1 \
             WHERE book_id = $1 AND format = $2 AND try_key = $3 AND tries > 0",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn keep(&mut self, job: &Job, made: Content) -> Result<bool> {
        let (key, size, _) = match discarded::store(&self.pool, &self.store, &made).await {
            Ok(stored) => stored,
            Err(e) => {
                self.not_tried(job).await?;
                return Ok(self.later(job, &format!("{e:#}")));
            }
        };
        let mut tx = self.pool.begin().await?;
        // Its text is read again: it may be better. Not if the original was replaced or deleted
        // in the meantime.
        let kept = sqlx::query(
            "UPDATE book_formats SET text_key = NULL, contents_key = NULL, isbn_key = NULL, \
             pages_key = NULL, text_error = NULL \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .execute(&mut *tx)
        .await?;
        if kept.rows_affected() == 0 {
            tx.rollback().await?;
            discarded::unused(&self.pool, &[&key]).await?;
            return Ok(true);
        }
        sqlx::query(
            "UPDATE reading_copies SET source_key = $3, version = $4, object_key = $5, size = $6, \
             reason = NULL, tries = 0 WHERE book_id = $1 AND format = $2",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .bind(kindle::VERSION)
        .bind(&key)
        .bind(size)
        .execute(&mut *tx)
        .await?;
        discarded::kept(&mut tx, &key).await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Nothing waits for the text of such a file: it has none.
    async fn refuse(&self, job: &Job, reason: &str) -> Result<()> {
        // A copy of this very file, made by a former version, is better than none.
        let has_copy = sqlx::query(
            "UPDATE reading_copies SET version = $4, tries = 0 WHERE book_id = $1 AND format = $2 \
             AND source_key = $3 AND object_key IS NOT NULL",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .bind(kindle::VERSION)
        .execute(&self.pool)
        .await?;
        if has_copy.rows_affected() > 0 {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        // Locks the file first, like the other jobs.
        let current = sqlx::query(
            "UPDATE book_formats SET text_key = object_key, contents_key = object_key, \
             isbn_key = object_key, scan_key = object_key, pages_key = object_key, \
             contents = NULL, text_error = CASE WHEN $4 = 'failed' THEN $4 END \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .bind(reason)
        .execute(&mut *tx)
        .await?;
        if current.rows_affected() > 0 {
            sqlx::query(
                "UPDATE reading_copies SET source_key = $3, version = $4, object_key = NULL, \
                 size = 0, reason = $5, tries = 0 WHERE book_id = $1 AND format = $2",
            )
            .bind(job.book_id)
            .bind(&job.format)
            .bind(&job.object_key)
            .bind(kindle::VERSION)
            .bind(reason)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// The object to read instead of a file for Kindle, or why there is none.
pub async fn stored(pool: &PgPool, book: Uuid, format: &str) -> Result<String, AppError> {
    let copy: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT r.object_key, r.reason FROM reading_copies r JOIN book_formats f \
         ON f.book_id = r.book_id AND f.format = r.format AND f.object_key = r.source_key \
         WHERE r.book_id = $1 AND r.format = $2",
    )
    .bind(book)
    .bind(format)
    .fetch_optional(pool)
    .await?;
    let (key, reason) = copy.unwrap_or_default();
    let refused = |code, message: &str| Err(AppError::rejected(code, message));
    match (key, reason.as_deref()) {
        (Some(key), _) => Ok(key),
        (None, None) => refused(
            "reading_waiting",
            "the server prepares this file, try again",
        ),
        (None, Some("protected")) => refused(
            "file_protected",
            "a protection prevents this file from being read here",
        ),
        (None, Some(_)) => refused("damaged", "this file cannot be read"),
    }
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};
    use serde_json::{json, Value};

    use super::*;
    use crate::test_support::{index, TestApp, Token};

    const BOOK: &[u8] = include_bytes!("../testdata/kindle/newer.azw3");

    /// The same book, as if its seller had protected it.
    fn protected() -> Vec<u8> {
        let mut book = BOOK.to_vec();
        let first = u32::from_be_bytes(book[78..82].try_into().unwrap()) as usize;
        book[first + 13] = 2;
        book
    }

    async fn make(app: &TestApp) {
        let mut maker = Maker::new(app.pool.clone(), app.store.clone());
        while maker.next().await.unwrap() {}
        assert!(maker.unavailable.is_empty());
    }

    async fn refusal(app: &TestApp, who: &Token, path: &str) -> String {
        let (status, body) = app.get(who, path).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let body: Value = serde_json::from_slice(&body).unwrap();
        body["code"].as_str().unwrap().to_string()
    }

    async fn only_book(app: &TestApp) -> Uuid {
        let book = sqlx::query_scalar("SELECT id FROM books");
        book.fetch_one(&app.pool).await.unwrap()
    }

    async fn copy(app: &TestApp) -> Option<String> {
        let key = sqlx::query_scalar("SELECT object_key FROM reading_copies");
        key.fetch_one(&app.pool).await.unwrap()
    }

    #[sqlx::test]
    async fn the_formats_are_those_of_the_index(pool: PgPool) {
        let index = "SELECT indexdef FROM pg_indexes WHERE indexname = 'idx_book_formats_kindle'";
        let index: String = sqlx::query_scalar(index).fetch_one(&pool).await.unwrap();
        assert_eq!(index.matches("'::text").count(), kindle::FORMATS.len());
        for format in kindle::FORMATS {
            assert!(index.contains(&format!("'{format}'")), "{index}");
        }
    }

    #[sqlx::test]
    async fn a_book_for_kindle_is_like_any_other(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let sent = app.upload(&writer, library, "book.azw3", BOOK).await;
        assert_eq!(sent, StatusCode::OK);
        let book = only_book(&app).await;
        let path = format!("/books/{book}");
        let record = app.get_json(&writer, &path).await;
        assert_eq!(record["title"], "Écueils & albatros");
        assert_eq!(record["authors"].as_array().unwrap().len(), 2, "{record}");
        assert_eq!(record["formats"][0]["format"], "AZW3");
        assert_eq!(app.get(&writer, &format!("{path}/cover")).await.0, 200);

        let read = format!("{path}/formats/AZW3/read");
        assert_eq!(refusal(&app, &writer, &read).await, "reading_waiting");
        make(&app).await;
        index(&app).await.unwrap();
        let (status, headers, epub) = app.get_with(&writer, &read, &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "application/epub+zip");
        assert!(epub.starts_with(b"PK"));
        let (_, original) = app.get(&writer, &format!("{path}/formats/AZW3")).await;
        assert_eq!(original, BOOK);
        // Nobody sees the version for reading.
        let record = app.get_json(&writer, &path).await;
        assert_eq!(record["formats"].as_array().unwrap().len(), 1);
        assert_eq!(record["formats"][0]["unreadable"], Value::Null);
        assert_eq!(record["formats"][0]["size"], BOOK.len());

        let list = format!("/libraries/{library}/books?q=skippers");
        assert_eq!(app.get_json(&writer, &list).await["total"], 1);
        let contents = app.get_json(&writer, &format!("{path}/contents")).await;
        let chapters = contents["chapters"][0]["entries"].as_array().unwrap();
        assert_eq!(
            chapters.last().unwrap()["title"],
            "L’albatros",
            "{contents}"
        );
        let state = format!("/libraries/{library}/index");
        let admin = app.member(library, "admin", false).await;
        let state = app.get_json(&admin, &state).await;
        assert_eq!(state["copies"], json!({ "files": 1, "size": epub.len() }));
        assert_eq!(state["texts"], json!({ "done": 1, "total": 1 }));

        // Someone from elsewhere gets nothing.
        let other = app.library().await;
        let stranger = app.member(other, "admin", true).await;
        assert!(!app.get(&stranger, &read).await.0.is_success());
    }

    #[sqlx::test]
    async fn a_protected_book_is_only_kept(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let file = protected();
        let sent = app.upload(&writer, library, "book.azw", &file).await;
        assert_eq!(sent, StatusCode::OK);
        make(&app).await;
        index(&app).await.unwrap();
        let path = format!("/books/{}", only_book(&app).await);
        let record = app.get_json(&writer, &path).await;
        assert_eq!(record["formats"][0]["unreadable"], "protected");
        assert_eq!(record["title"], "Écueils & albatros");
        let read = format!("{path}/formats/AZW/read");
        assert_eq!(refusal(&app, &writer, &read).await, "file_protected");
        assert_eq!(
            app.get(&writer, &format!("{path}/formats/AZW")).await.1,
            file
        );
        // Nothing waits for its text, which is no failure.
        let waiting: bool = sqlx::query_scalar(
            "SELECT text_key IS DISTINCT FROM object_key OR isbn_key IS DISTINCT FROM object_key \
             OR scan_key IS DISTINCT FROM object_key OR text_error IS NOT NULL FROM book_formats",
        )
        .fetch_one(&app.pool)
        .await
        .unwrap();
        assert!(!waiting);
    }

    #[sqlx::test]
    async fn damaged_files_are_refused_and_older_ones_are_told(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        for (name, content) in [
            ("cut.azw3", &BOOK[..BOOK.len() / 3]),
            ("other.azw3", b"PK\x03\x04 is something else"),
            ("renamed.epub", BOOK),
        ] {
            let sent = app.upload(&writer, library, name, content).await;
            assert_eq!(sent, StatusCode::BAD_REQUEST, "{name}");
        }
        // Calibre can have brought one.
        let book = app.book(library, "AZW3", b"not a book").await;
        make(&app).await;
        let path = format!("/books/{book}");
        let record = app.get_json(&writer, &path).await;
        assert_eq!(record["formats"][0]["unreadable"], "failed");
        let read = format!("{path}/formats/AZW3/read");
        assert_eq!(refusal(&app, &writer, &read).await, "damaged");
        // It is opened again when someone asks for it.
        let admin = app.member(library, "admin", false).await;
        let again = format!("/libraries/{library}/index");
        app.post_json(&admin, &again, json!({ "all": false })).await;
        assert_eq!(refusal(&app, &writer, &read).await, "reading_waiting");
    }

    #[sqlx::test]
    async fn versions_are_made_again_and_go_with_their_file(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", true).await;
        // As those that Calibre brought before they could be read.
        let book = app.book(library, "AZW3", BOOK).await;
        make(&app).await;
        index(&app).await.unwrap();
        let place = json!({ "format": "AZW3", "position": { "cfi": "epubcfi(/6/2!/4/2)" } });
        let position = format!("/books/{book}/position");
        assert!(app.put_json(&reader, &position, place).await.is_success());

        let first = copy(&app).await.unwrap();
        sqlx::query("UPDATE reading_copies SET version = version - 1")
            .execute(&app.pool)
            .await
            .unwrap();
        // The former one is read until the new one is there.
        let read = format!("/books/{book}/formats/AZW3/read");
        assert_eq!(app.get(&reader, &read).await.0, StatusCode::OK);
        // It also stays when a new one cannot be made, which is not tried again.
        sqlx::query("UPDATE reading_copies SET try_key = source_key, tries = 100")
            .execute(&app.pool)
            .await
            .unwrap();
        make(&app).await;
        assert_eq!(copy(&app).await.as_ref(), Some(&first));
        assert_eq!(app.get(&reader, &read).await.0, StatusCode::OK);
        sqlx::query("UPDATE reading_copies SET version = version - 1")
            .execute(&app.pool)
            .await
            .unwrap();
        make(&app).await;
        let second = copy(&app).await.unwrap();
        assert_ne!(first, second);
        let kept = app
            .get_json(&reader, &format!("{position}?format=AZW3"))
            .await;
        assert_eq!(kept["position"]["cfi"], "epubcfi(/6/2!/4/2)");
        let indexed: bool = sqlx::query_scalar("SELECT text_key IS NULL FROM book_formats")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert!(indexed);

        sqlx::query("DELETE FROM book_formats")
            .execute(&app.pool)
            .await
            .unwrap();
        let mut discarded: Vec<String> =
            sqlx::query_scalar("SELECT object_key FROM discarded_files WHERE object_key = ANY($1)")
                .bind([&first, &second])
                .fetch_all(&app.pool)
                .await
                .unwrap();
        discarded.sort();
        let mut both = [first, second];
        both.sort();
        assert_eq!(discarded, both);
    }

    #[sqlx::test]
    async fn a_file_that_stops_the_program_is_given_up(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        app.book(library, "AZW3", BOOK).await;
        sqlx::query(
            "INSERT INTO reading_copies (book_id, format, try_key, tries) \
             SELECT book_id, format, object_key, $1 FROM book_formats",
        )
        .bind(MAX_TRIES)
        .execute(&app.pool)
        .await
        .unwrap();
        make(&app).await;
        assert_eq!(copy(&app).await, None);
    }

    #[sqlx::test]
    async fn older_books_for_kindle_are_read_too(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let older = include_bytes!("../testdata/kindle/older.mobi");
        let both = include_bytes!("../testdata/kindle/both.mobi");
        let plain = include_bytes!("../testdata/kindle/plain.mobi");
        for (name, content) in [
            ("older.mobi", &older[..]),
            ("both.azw", &both[..]),
            ("plain.prc", &plain[..]),
        ] {
            let sent = app.upload(&writer, library, name, content).await;
            assert_eq!(sent, StatusCode::OK, "{name}");
        }
        // As a program for Palm.
        let mut program = vec![0; 200];
        program[60..68].copy_from_slice(b"applTEST");
        let refused = app.upload(&writer, library, "game.prc", &program).await;
        assert_eq!(refused, StatusCode::BAD_REQUEST);
        make(&app).await;
        index(&app).await.unwrap();
        let books: Vec<(Uuid, String)> = sqlx::query_as("SELECT book_id, format FROM book_formats")
            .fetch_all(&app.pool)
            .await
            .unwrap();
        assert_eq!(books.len(), 3);
        for (book, format) in books {
            let read = format!("/books/{book}/formats/{format}/read");
            let (status, epub) = app.get(&writer, &read).await;
            assert_eq!(status, StatusCode::OK, "{format}");
            assert!(epub.starts_with(b"PK"));
            let contents = app
                .get_json(&writer, &format!("/books/{book}/contents"))
                .await;
            let chapters = contents["chapters"][0]["entries"].as_array().unwrap();
            assert_eq!(chapters.last().unwrap()["title"], "L’albatros", "{format}");
        }
        let list = format!("/libraries/{library}/books?q=skippers");
        assert_eq!(app.get_json(&writer, &list).await["total"], 3);
    }
}
