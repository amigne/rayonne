//! Keeps the text and the chapters of the books in the database, in the background.
//!
//! A file waits for its text as long as `book_formats.text_key` is not its
//! `object_key`, and for its chapters as long as `contents_key` is not. New and replaced files are therefore found without being
//! announced, and nothing is lost when the server stops.

use std::fmt::Debug;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use sqlx::PgPool;
use uuid::Uuid;

use crate::apart::{self, Task};
use crate::content::Content;
use crate::contents;
use crate::error::AppError;
use crate::isbn;
use crate::passages;
use crate::reading_copies::{JOIN, KEY};
use crate::scans;
use crate::storage::EncryptedStore;
use crate::text::{self, Passage, PdfError};

const POLL: Duration = Duration::from_secs(10);
/// After this many tries, what a file has is given up: it stops the server, or what it has
/// cannot be kept.
const MAX_TRIES: i16 = 3;
/// How long to leave files alone after a problem that is not theirs.
const RETRY: Duration = Duration::from_secs(600);

pub struct Indexer {
    pool: PgPool,
    store: Arc<EncryptedStore>,
    formats: Vec<String>,
    /// Objects that could not be read from storage.
    unavailable: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct Job {
    book_id: Uuid,
    format: String,
    object_key: String,
    /// The same, but for a file for Kindle: its version for reading.
    read_key: String,
}

impl Indexer {
    pub fn new(pool: PgPool, store: Arc<EncryptedStore>) -> Self {
        Self {
            pool,
            store,
            formats: all_formats(),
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
                Err(e) => tracing::error!(error = %format!("{e:#}"), "text extraction"),
            }
            tokio::time::sleep(POLL).await;
            if tokio::time::Instant::now() > retry {
                self.formats = all_formats();
                self.unavailable.clear();
                retry = tokio::time::Instant::now() + RETRY;
            }
        }
    }

    /// Reads one waiting file. Returns false if there is none.
    pub async fn next(&mut self) -> Result<bool> {
        // Much faster to read than the text, and shown at once.
        Ok(self.next_contents().await?
            || self.next_scan(true).await?
            || self.next_isbn().await?
            || self.next_text().await?
            || self.next_scan(false).await?)
    }

    /// What to read of a file, unless it cannot be read from storage for now.
    async fn load(
        &mut self,
        book: Uuid,
        object_key: &str,
        read: String,
    ) -> Result<Option<Content>> {
        let (store, key) = (self.store.clone(), read);
        match tokio::task::spawn_blocking(move || store.whole(&key)).await? {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) => {
                tracing::warn!(%book, error = %format!("{e:#}"), "file unavailable");
                self.unavailable.push(object_key.to_string());
                Ok(None)
            }
        }
    }

    /// Same, for a file that has a process of its own. It is not a try if it only waited for it.
    async fn after(&mut self, book: Uuid, object_key: String, error: AppError) -> Result<bool> {
        if matches!(error, AppError::TooFast(_)) {
            sqlx::query(
                "UPDATE book_formats SET index_tries = index_tries - 1 \
                 WHERE book_id = $1 AND object_key = $2 AND index_tries > 0",
            )
            .bind(book)
            .bind(&object_key)
            .execute(&self.pool)
            .await?;
        }
        Ok(self.later(book, object_key, error))
    }

    /// Leaves a file for a while, when this is not its fault. It counts as a try.
    fn later(&mut self, book: Uuid, object_key: String, error: impl Debug) -> bool {
        tracing::warn!(%book, ?error, "the file cannot be read for now");
        self.unavailable.push(object_key);
        true
    }

    /// Counts one more try of a file, before anything is read from it. Returns false if
    /// there were too many.
    async fn begin(&self, book: Uuid, format: &str, object_key: &str) -> Result<bool> {
        let tries: Option<i16> = sqlx::query_scalar(
            "UPDATE book_formats SET index_key = object_key, index_tries = \
             CASE WHEN index_key = object_key THEN index_tries + 1 ELSE 1 END \
             WHERE book_id = $1 AND format = $2 AND object_key = $3 RETURNING index_tries",
        )
        .bind(book)
        .bind(format)
        .bind(object_key)
        .fetch_optional(&self.pool)
        .await?;
        let may_try = tries.is_none_or(|tries| tries <= MAX_TRIES);
        if !may_try {
            tracing::error!(%book, format, "reading this file failed too many times");
        }
        Ok(may_try)
    }

    /// The next thing to read in a file has all its tries.
    async fn end(&self, book: Uuid, format: &str, object_key: &str) -> Result<()> {
        sqlx::query(
            "UPDATE book_formats SET index_tries = 0 \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(book)
        .bind(format)
        .bind(object_key)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    fn no_poppler(&mut self) {
        tracing::warn!("poppler-utils is not installed: PDFs cannot be read by the server");
        self.formats.retain(|f| f != "PDF");
    }

    async fn next_contents(&mut self) -> Result<bool> {
        let job: Option<(Uuid, String, String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT f.book_id, f.format, f.object_key, {KEY} AS read_key \
             FROM book_formats f JOIN books b ON b.id = f.book_id {JOIN} \
             WHERE f.object_key IS NOT NULL AND f.contents_key IS DISTINCT FROM f.object_key \
             AND (f.format = ANY($1) OR r.object_key IS NOT NULL) AND f.object_key <> ALL($2) AND b.deleted_at IS NULL \
             ORDER BY f.index_tries LIMIT 1",
        )))
        .bind(&self.formats)
        .bind(&self.unavailable)
        .fetch_optional(&self.pool)
        .await?;
        let Some((book, format, key, read)) = job else {
            return Ok(false);
        };
        let Some(bytes) = self.load(book, &key, read).await? else {
            return Ok(true);
        };
        let chapters = if !self.begin(book, &format, &key).await? {
            Ok(Vec::new())
        } else if format == "PDF" {
            match contents::pdf(&bytes).await {
                Ok(chapters) => Ok(chapters),
                Err(PdfError::File(e)) if e.is::<std::io::Error>() => {
                    return Ok(self.later(book, key, e));
                }
                Err(PdfError::File(e)) => Err(e),
                Err(PdfError::NoTool) => {
                    self.no_poppler();
                    self.end(book, &format, &key).await?;
                    return Ok(true);
                }
            }
        } else {
            match apart::read_or_tell(Task::Chapters, &bytes).await {
                Ok(chapters) => chapters,
                Err(e) => return self.after(book, key, e).await,
            }
        };
        let chapters = chapters.unwrap_or_else(|e| {
            tracing::warn!(%book, format, error = %format!("{e:#}"), "no chapters");
            Vec::new()
        });
        let chapters = Some(sqlx::types::Json(chapters)).filter(|c| !c.is_empty());
        // Unless the file was replaced or deleted in the meantime.
        sqlx::query(
            "UPDATE book_formats SET contents = $4, contents_key = object_key \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(book)
        .bind(&format)
        .bind(&key)
        .bind(chapters)
        .execute(&self.pool)
        .await?;
        self.end(book, &format, &key).await?;
        Ok(true)
    }

    /// Looks for the ISBN of a book whose text was read, or of a comic.
    async fn next_isbn(&mut self) -> Result<bool> {
        let job: Option<(Uuid, String, String, String)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT f.book_id, f.format, f.object_key, {KEY} AS read_key \
             FROM book_formats f JOIN books b ON b.id = f.book_id {JOIN} \
             WHERE f.object_key IS NOT NULL AND f.isbn_key IS DISTINCT FROM f.object_key \
             AND (f.format IN ('CBZ', 'CBR') \
               OR (f.format = ANY($1) OR r.object_key IS NOT NULL) AND f.text_key = f.object_key \
               AND (f.scan_key = f.object_key OR NOT f.scan_new) AND NOT {}) \
             AND f.object_key <> ALL($2) AND b.deleted_at IS NULL \
             ORDER BY f.index_tries LIMIT 1",
                scans::ENDS_AWAITED,
            )))
            .bind(&self.formats)
            .bind(&self.unavailable)
            .fetch_optional(&self.pool)
            .await?;
        let Some((book, format, key, read)) = job else {
            return Ok(false);
        };
        let Some(bytes) = self.load(book, &key, read).await? else {
            return Ok(true);
        };
        if !self.begin(book, &format, &key).await? {
            isbn::save(&self.pool, book, &format, &key, isbn::Found::default()).await?;
            self.end(book, &format, &key).await?;
            return Ok(true);
        }
        let declared = match isbn::declared(&format, bytes).await {
            Ok(declared) => declared,
            Err(e) => return self.after(book, key, e).await,
        };
        let passages: Vec<(i64, i64, String, bool)> = sqlx::query_as(
            "SELECT * FROM (SELECT row_number() OVER (ORDER BY position), count(*) OVER (), \
               content, recognised FROM passages WHERE book_id = $1 AND format = $2) \
               p (n, total, content, recognised) \
             WHERE n <= $3 OR n > total - $3 ORDER BY n",
        )
        .bind(book)
        .bind(&format)
        .bind(isbn::PASSAGES)
        .fetch_all(&self.pool)
        .await?;
        let mut texts = isbn::Texts::default();
        for (n, _, content, recognised) in passages {
            texts.add(n <= isbn::PASSAGES, recognised, &content);
        }
        let found = isbn::find(&format, &declared, &texts);
        isbn::save(&self.pool, book, &format, &key, found).await?;
        self.end(book, &format, &key).await?;
        Ok(true)
    }

    async fn next_text(&mut self) -> Result<bool> {
        let job: Option<Job> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT f.book_id, f.format, f.object_key, {KEY} AS read_key \
             FROM book_formats f JOIN books b ON b.id = f.book_id {JOIN} \
             WHERE f.object_key IS NOT NULL AND f.text_key IS DISTINCT FROM f.object_key \
             AND (f.format = ANY($1) OR r.object_key IS NOT NULL) AND f.object_key <> ALL($2) AND b.deleted_at IS NULL \
             ORDER BY f.index_tries LIMIT 1",
        )))
        .bind(&self.formats)
        .bind(&self.unavailable)
        .fetch_optional(&self.pool)
        .await?;
        let Some(job) = job else {
            return Ok(false);
        };

        let Some(bytes) = self
            .load(job.book_id, &job.object_key, job.read_key.clone())
            .await?
        else {
            return Ok(true);
        };
        let begun = self.begin(job.book_id, &job.format, &job.object_key);
        let passages = if !begun.await? {
            Err(anyhow!("reading the file failed too many times"))
        } else if job.format == "PDF" {
            match text::pdf(bytes).await {
                Ok(passages) => Ok(passages),
                Err(PdfError::File(e)) if e.is::<std::io::Error>() => {
                    return Ok(self.later(job.book_id, job.object_key, e));
                }
                Err(PdfError::File(e)) => Err(e),
                Err(PdfError::NoTool) => {
                    self.no_poppler();
                    self.end(job.book_id, &job.format, &job.object_key).await?;
                    return Ok(true);
                }
            }
        } else {
            match apart::read_or_tell(Task::Text, &bytes).await {
                Ok(passages) => passages,
                Err(e) => return self.after(job.book_id, job.object_key, e).await,
            }
        };
        self.save(&job, passages).await?;
        self.end(job.book_id, &job.format, &job.object_key).await?;
        Ok(true)
    }

    async fn save(&self, job: &Job, passages: Result<Vec<Passage>>) -> Result<()> {
        let (passages, error) = match passages {
            Ok(passages) => (passages, None),
            Err(e) => (Vec::new(), Some(format!("{e:#}"))),
        };
        if let Some(error) = &error {
            tracing::warn!(book = %job.book_id, format = job.format, error, "no text extracted");
        }
        let mut tx = self.pool.begin().await?;
        let current = sqlx::query(
            "UPDATE book_formats SET text_key = object_key, text_error = $4 \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .bind(error)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if current == 0 {
            // Replaced or deleted in the meantime.
            return Ok(());
        }
        passages::write(&mut tx, job.book_id, &job.format, passages).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Looks for the pages that are only images. Files that were there before this was
    /// possible come last.
    async fn next_scan(&mut self, new: bool) -> Result<bool> {
        let job: Option<(Uuid, String, String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT f.book_id, f.format, f.object_key, {KEY} AS read_key \
             FROM book_formats f JOIN books b ON b.id = f.book_id {JOIN} \
             WHERE f.scan_key IS DISTINCT FROM f.object_key AND f.text_key = f.object_key \
             AND (f.format = ANY($1) OR r.object_key IS NOT NULL) AND f.object_key <> ALL($2) AND b.deleted_at IS NULL \
             AND (NOT $3 OR f.scan_new) ORDER BY f.index_tries LIMIT 1",
        )))
        .bind(&self.formats)
        .bind(&self.unavailable)
        .bind(new)
        .fetch_optional(&self.pool)
        .await?;
        let Some((book, format, key, read)) = job else {
            return Ok(false);
        };
        let Some(bytes) = self.load(book, &key, read).await? else {
            return Ok(true);
        };
        let found = if !self.begin(book, &format, &key).await? {
            Ok(Vec::new())
        } else if format == "PDF" {
            match scans::pages::of_pdf(&bytes).await {
                Ok(found) => Ok(found),
                Err(PdfError::File(e)) if e.is::<std::io::Error>() => {
                    return Ok(self.later(book, key, e));
                }
                Err(PdfError::File(e)) => Err(e),
                Err(PdfError::NoTool) => {
                    self.no_poppler();
                    self.end(book, &format, &key).await?;
                    return Ok(true);
                }
            }
        } else {
            match apart::read_or_tell(Task::Pages, &bytes).await {
                Ok(found) => found,
                Err(e) => return self.after(book, key, e).await,
            }
        };
        // The search for its text already told what is wrong with it.
        let found = found.unwrap_or_default();
        scans::save(&self.pool, book, &format, &key, &found).await?;
        self.end(book, &format, &key).await?;
        Ok(true)
    }
}

fn all_formats() -> Vec<String> {
    vec!["EPUB".to_string(), "PDF".to_string()]
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    use super::*;
    use crate::test_support::{epub, pdf, TestApp, Token};

    async fn index(app: &TestApp) {
        let mut indexer = Indexer::new(app.pool.clone(), app.store.clone());
        while indexer.next().await.unwrap() {}
    }

    async fn search(app: &TestApp, who: &Token, library: Uuid, query: &str) -> Vec<Uuid> {
        let query: String = query.bytes().map(|b| format!("%{b:02x}")).collect();
        let list = app
            .get_json(who, &format!("/libraries/{library}/books?q={query}"))
            .await;
        let books = list["books"].as_array().unwrap();
        assert_eq!(list["total"], books.len());
        books
            .iter()
            .map(|b| b["id"].as_str().unwrap().parse().unwrap())
            .collect()
    }

    async fn describe(app: &TestApp, who: &Token, book: Uuid, metadata: serde_json::Value) {
        let status = app.patch(who, &format!("/books/{book}"), metadata).await;
        assert_eq!(status, StatusCode::OK);
    }

    const FRENCH: &str = "Les vieux chevaux fatigués s’arrêtèrent près du fleuve, et l’été \
        finissait. Personne ne se souvenait plus du nom de cette petite ville oubliée.";
    const ENGLISH: &str = "The weary horses were running along the river when the summer ended, \
        and nobody could remember the name of that forgotten little town.";

    #[sqlx::test]
    async fn words_of_the_text_find_the_book(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let french = app.book(library, "EPUB", &epub(&["Début", FRENCH])).await;
        let english = app.book(library, "EPUB", &epub(&[ENGLISH])).await;
        let reader = app.member(library, "read", false).await;
        assert!(search(&app, &reader, library, "fleuve").await.is_empty());
        index(&app).await;

        for (query, book) in [
            ("fleuve", french),
            ("arrêtaient", french),
            ("souvenir de la ville", french),
            ("de cette", french),
            ("cheval", french),
            ("arreter", french),
            ("ete", french),
            ("ÉTÉ", french),
            ("\"nom de cette petite ville\"", french),
            ("horse run", english),
            ("\"forgotten little town\"", english),
        ] {
            assert_eq!(
                search(&app, &reader, library, query).await,
                [book],
                "{query}"
            );
        }
        for query in [
            "\"ville petite\"",
            "fleuve -chevaux",
            "fleuve river",
            "%",
            "_",
        ] {
            let found = search(&app, &reader, library, query).await;
            assert!(found.is_empty(), "{query}");
        }

        let location: serde_json::Value = sqlx::query_scalar::<_, String>(
            "SELECT location::text FROM passages WHERE book_id = $1 AND position = 1",
        )
        .bind(french)
        .fetch_one(&app.pool)
        .await
        .unwrap()
        .parse()
        .unwrap();
        assert_eq!(
            location,
            json!({ "spine": 1, "href": "c1.xhtml", "offset": 0 })
        );
    }

    #[sqlx::test]
    async fn waiting_for_a_place_is_no_try(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", &epub(&[FRENCH])).await;
        let key: String = sqlx::query_scalar("SELECT object_key FROM book_formats")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        let mut indexer = Indexer::new(app.pool.clone(), app.store.clone());
        for (error, tries) in [
            (AppError::TooFast(5), 0),
            (AppError::Internal("killed".into()), 1),
            (AppError::TooFast(5), 1),
        ] {
            assert!(indexer.begin(book, "EPUB", &key).await.unwrap());
            assert!(indexer.after(book, key.clone(), error).await.unwrap());
            let counted: i16 = sqlx::query_scalar("SELECT index_tries FROM book_formats")
                .fetch_one(&app.pool)
                .await
                .unwrap();
            assert_eq!(counted, tries);
        }
    }

    #[sqlx::test]
    async fn only_the_library_searched_is_looked_at(pool: PgPool) {
        let app = TestApp::new(pool);
        let (library, other) = (app.library().await, app.library().await);
        app.book(other, "EPUB", &epub(&[FRENCH])).await;
        index(&app).await;
        let reader = app.member(library, "read", false).await;
        assert!(search(&app, &reader, library, "fleuve").await.is_empty());
        let path = format!("/libraries/{other}/books?q=fleuve");
        assert_eq!(app.get(&reader, &path).await.0, StatusCode::FORBIDDEN);
    }

    #[sqlx::test]
    async fn descriptions_are_searched_and_names_tolerate_errors(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        let dumas = app.book(library, "MOBI", b"1").await;
        let other = app.book(library, "MOBI", b"2").await;
        describe(
            &app,
            &admin,
            dumas,
            json!({ "title": "Le Comte de Monte-Cristo", "authors": ["Alexandre Dumas"],
                "series": "Grands classiques", "tags": ["Aventures"], "languages": ["fra"],
                "comments": "<p>Un marin injustement <b>emprisonné</b></p>" }),
        )
        .await;
        describe(
            &app,
            &admin,
            other,
            json!({ "title": "Vengeance", "authors": ["Someone"], "comments": "Dumas" }),
        )
        .await;
        for query in [
            "monte",
            "ont",
            "Christo",
            "monte cristo",
            "comte monte kristo",
            "Alexandre Duma",
            "alexndre dumas",
            "classique",
            "aventure",
            "emprisonner",
        ] {
            let found = search(&app, &admin, library, query).await;
            assert_eq!(found, [dumas], "{query}");
        }
        assert_eq!(search(&app, &admin, library, "dumas").await, [dumas, other]);
        for query in ["zola", "madame bovary", "emprisonnement b"] {
            assert!(
                search(&app, &admin, library, query).await.is_empty(),
                "{query}"
            );
        }

        describe(
            &app,
            &admin,
            dumas,
            json!({ "title": "Vingt ans après", "tags": [] }),
        )
        .await;
        assert!(search(&app, &admin, library, "monte").await.is_empty());
        assert!(search(&app, &admin, library, "aventure").await.is_empty());
        assert_eq!(search(&app, &admin, library, "vingt ans").await, [dumas]);
    }

    #[sqlx::test]
    async fn the_text_follows_the_file(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        let book = app.book(library, "EPUB", &epub(&[FRENCH])).await;
        let broken = app.book(library, "EPUB", b"not an EPUB").await;
        let comic = app.book(library, "CBZ", b"no text").await;
        index(&app).await;
        let error = |book: Uuid| {
            let pool = app.pool.clone();
            async move {
                sqlx::query_as::<_, (Option<String>, bool)>(
                    "SELECT text_error, text_key IS NOT NULL FROM book_formats WHERE book_id = $1",
                )
                .bind(book)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        assert_eq!(error(book).await, (None, true));
        assert_eq!(error(comic).await, (None, false));
        assert!(error(broken).await.0.unwrap().contains("not an EPUB"));

        // Another language: other forms of the words.
        describe(&app, &admin, book, json!({ "languages": ["eng"] })).await;
        assert_eq!(search(&app, &admin, library, "cheval").await, [book]);
        index(&app).await;
        assert!(search(&app, &admin, library, "cheval").await.is_empty());

        // Another file.
        let key = app.store.store(&epub(&[ENGLISH])).unwrap();
        sqlx::query("UPDATE book_formats SET object_key = $2 WHERE book_id = $1")
            .bind(book)
            .bind(key)
            .execute(&app.pool)
            .await
            .unwrap();
        index(&app).await;
        assert!(search(&app, &admin, library, "fleuve").await.is_empty());
        assert_eq!(search(&app, &admin, library, "river").await, [book]);

        // The trash, and the end.
        let path = format!("/books/{book}");
        app.post(&admin, &format!("{path}/trash"), json!({})).await;
        assert!(search(&app, &admin, library, "river").await.is_empty());
        assert_eq!(app.delete(&admin, &path).await, StatusCode::OK);
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM passages")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }

    #[sqlx::test]
    async fn an_unavailable_file_does_not_block_the_others(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let missing = app.book(library, "EPUB", b"x").await;
        let key: String = sqlx::query_scalar("SELECT object_key FROM book_formats")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        app.store.delete(&key).unwrap();
        let book = app.book(library, "EPUB", &epub(&[ENGLISH])).await;
        index(&app).await;
        let reader = app.member(library, "read", false).await;
        assert_eq!(search(&app, &reader, library, "river").await, [book]);
        let waiting: Vec<Uuid> =
            sqlx::query_scalar("SELECT book_id FROM book_formats WHERE text_key IS NULL")
                .fetch_all(&app.pool)
                .await
                .unwrap();
        assert_eq!(waiting, [missing]);
    }

    /// Needs `pdftotext`; without it, checks that the PDF keeps waiting.
    #[sqlx::test]
    async fn pdf_pages_are_searched(pool: PgPool) {
        let installed = std::process::Command::new("pdftotext").arg("-v").output();
        assert!(
            installed.is_ok() || std::env::var("CI").is_err(),
            "pdftotext"
        );
        let app = TestApp::new(pool);
        let library = app.library().await;
        let file = pdf(&["The first page", "", "Horses along the river"]);
        let book = app.book(library, "PDF", &file).await;
        app.book(library, "PDF", b"damaged").await;
        index(&app).await;
        let reader = app.member(library, "read", false).await;
        let found = search(&app, &reader, library, "horses").await;
        let pages: Vec<String> =
            sqlx::query_scalar("SELECT location::text FROM passages ORDER BY position")
                .fetch_all(&app.pool)
                .await
                .unwrap();
        let waiting: i64 =
            sqlx::query_scalar("SELECT count(*) FROM book_formats WHERE text_key IS NULL")
                .fetch_one(&app.pool)
                .await
                .unwrap();
        if installed.is_ok() {
            assert_eq!(found, [book]);
            assert_eq!(pages, ["{\"page\": 1}", "{\"page\": 3}"]);
            assert_eq!(waiting, 0);
        } else {
            assert_eq!((found.len(), waiting), (0, 2));
        }
    }

    async fn state(app: &TestApp, book: Uuid) -> (bool, i16, Option<String>) {
        sqlx::query_as(
            "SELECT COALESCE(text_key = object_key AND contents_key = object_key \
             AND isbn_key = object_key AND scan_key = object_key, false), index_tries, text_error \
             FROM book_formats WHERE book_id = $1",
        )
        .bind(book)
        .fetch_one(&app.pool)
        .await
        .unwrap()
    }

    fn with_package(package: &str, others: &[(&str, &[u8])]) -> Vec<u8> {
        let container = b"<container><rootfile full-path='p.opf'/></container>";
        let mut files: Vec<(&str, &[u8])> = vec![
            ("META-INF/container.xml", container),
            ("p.opf", package.as_bytes()),
        ];
        files.extend(others);
        crate::test_support::zip(&files)
    }

    #[sqlx::test]
    async fn an_anchor_that_the_database_refuses_blocks_nothing(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let package = "<package><manifest><item id='n' href='n.xhtml' properties='nav'/>\
            <item id='c' href='c.xhtml'/></manifest><spine><itemref idref='c'/></spine></package>";
        let nav = "<html xmlns:epub='http://www.idpf.org/2007/ops'><nav epub:type='toc'><ol>\
            <li><a href='c.xhtml#%00'>One</a></li></ol></nav></html>";
        let page = format!("<p>{FRENCH}</p>");
        let file = with_package(
            package,
            &[("n.xhtml", nav.as_bytes()), ("c.xhtml", page.as_bytes())],
        );
        let book = app.book(library, "EPUB", &file).await;
        index(&app).await;
        assert_eq!(state(&app, book).await, (true, 0, None));
        let contents: serde_json::Value =
            sqlx::query_scalar("SELECT contents FROM book_formats WHERE book_id = $1")
                .bind(book)
                .fetch_one(&app.pool)
                .await
                .unwrap();
        assert_eq!(contents[0]["title"], "One");
        assert_eq!(
            contents[0]["location"],
            json!({ "spine": 0, "href": "c.xhtml" })
        );
    }

    #[sqlx::test]
    async fn a_file_that_stops_the_program_each_time_is_given_up(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", &epub(&[FRENCH])).await;
        let other = app.book(library, "EPUB", &epub(&[ENGLISH])).await;
        // As if it had stopped it three times, while its text was read.
        sqlx::query(
            "UPDATE book_formats SET contents_key = object_key, scan_key = object_key, \
             isbn_key = object_key, index_key = object_key, index_tries = 3 WHERE book_id = $1",
        )
        .bind(book)
        .execute(&app.pool)
        .await
        .unwrap();
        let mut indexer = Indexer::new(app.pool.clone(), app.store.clone());
        // The others go first.
        assert!(indexer.next().await.unwrap());
        assert_eq!(state(&app, book).await.1, 3);
        while indexer.next().await.unwrap() {}
        let (done, tries, error) = state(&app, book).await;
        assert_eq!((done, tries), (true, 0));
        assert!(error.unwrap().contains("too many times"));
        assert_eq!(state(&app, other).await, (true, 0, None));

        // Another file has all its tries.
        let key = app.store.store(&epub(&[ENGLISH])).unwrap();
        sqlx::query("UPDATE book_formats SET object_key = $2, index_tries = 3 WHERE book_id = $1")
            .bind(book)
            .bind(key)
            .execute(&app.pool)
            .await
            .unwrap();
        index(&app).await;
        assert_eq!(state(&app, book).await, (true, 0, None));
    }

    #[sqlx::test]
    async fn trying_again_looks_for_all_that_the_file_has(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        let book = app.book(library, "EPUB", &epub(&[FRENCH])).await;
        let scan = app.book(library, "PDF", b"x").await;
        let good = app.book(library, "EPUB", &epub(&[ENGLISH])).await;
        sqlx::query(
            "UPDATE book_formats SET text_key = object_key, contents_key = object_key, \
             isbn_key = object_key, scan_key = object_key, pages_key = object_key, \
             text_error = CASE WHEN book_id <> $1 THEN 'failed' END",
        )
        .bind(good)
        .execute(&app.pool)
        .await
        .unwrap();
        // Its pages were read all the same.
        sqlx::query("INSERT INTO scans (book_id, format, state) VALUES ($1, 'PDF', 'done')")
            .bind(scan)
            .execute(&app.pool)
            .await
            .unwrap();
        let path = format!("/libraries/{library}/index");
        assert_eq!(app.post(&admin, &path, json!({})).await, StatusCode::OK);
        for (book, kept) in [(book, 0), (scan, 1), (good, 4)] {
            let keys: i32 = sqlx::query_scalar(
                "SELECT num_nonnulls(text_key, isbn_key, pages_key, scan_key) \
                 FROM book_formats WHERE book_id = $1",
            )
            .bind(book)
            .fetch_one(&app.pool)
            .await
            .unwrap();
            assert_eq!(keys, kept);
        }
        index(&app).await;
        assert_eq!(state(&app, book).await, (true, 0, None));
        let scans: i64 = sqlx::query_scalar("SELECT count(*) FROM scans WHERE state = 'done'")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(scans, 1);
    }

    #[sqlx::test]
    async fn books_that_the_former_version_could_not_read_are_read_again(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", &epub(&[FRENCH])).await;
        let damaged = app.book(library, "PDF", b"x").await;
        sqlx::query(
            "UPDATE book_formats SET text_key = object_key, contents_key = object_key, \
             isbn_key = object_key, scan_key = object_key, pages_key = object_key, \
             cover_key = object_key, text_error = 'former'",
        )
        .execute(&app.pool)
        .await
        .unwrap();
        index(&app).await;
        assert_eq!(state(&app, book).await.2.as_deref(), Some("former"));
        sqlx::raw_sql(include_str!("../migrations/0003_version_0_0_2.sql"))
            .execute(&app.pool)
            .await
            .unwrap();
        let again: Vec<bool> = sqlx::query_scalar(
            "SELECT num_nonnulls(isbn_key, scan_key, pages_key, cover_key) = 0 \
             FROM book_formats ORDER BY format",
        )
        .fetch_all(&app.pool)
        .await
        .unwrap();
        assert_eq!(again, [true, false]);
        index(&app).await;
        assert_eq!(state(&app, book).await, (true, 0, None));
        let looked: bool = sqlx::query_scalar(
            "SELECT isbn_key = object_key AND scan_key = object_key FROM book_formats \
             WHERE format = 'EPUB'",
        )
        .fetch_one(&app.pool)
        .await
        .unwrap();
        assert!(looked);
        assert_eq!(state(&app, damaged).await.2.as_deref(), Some("former"));
    }
}
