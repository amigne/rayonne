//! Keeps the text and the chapters of the books in the database, in the background.
//!
//! A file waits for its text as long as `book_formats.text_key` is not its
//! `object_key`, and for its chapters as long as `contents_key` is not. New and replaced files are therefore found without being
//! announced, and nothing is lost when the server stops.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use sqlx::PgPool;
use uuid::Uuid;

use crate::contents;
use crate::isbn;
use crate::storage::EncryptedStore;
use crate::text::{self, Passage, PdfError};

const POLL: Duration = Duration::from_secs(10);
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
    /// Search language of the book, if its metadata gives one.
    language: Option<String>,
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
        Ok(self.next_contents().await? || self.next_isbn().await? || self.next_text().await?)
    }

    /// The content of a file, unless it cannot be read from storage for now.
    async fn load(&mut self, book: Uuid, object_key: &str) -> Result<Option<Vec<u8>>> {
        let (store, key) = (self.store.clone(), object_key.to_string());
        match tokio::task::spawn_blocking(move || store.load(&key)).await? {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) => {
                tracing::warn!(%book, error = %format!("{e:#}"), "file unavailable");
                self.unavailable.push(object_key.to_string());
                Ok(None)
            }
        }
    }

    fn no_poppler(&mut self) {
        tracing::warn!("poppler-utils is not installed: PDFs cannot be read by the server");
        self.formats.retain(|f| f != "PDF");
    }

    async fn next_contents(&mut self) -> Result<bool> {
        let job: Option<(Uuid, String, String)> = sqlx::query_as(
            "SELECT f.book_id, f.format, f.object_key \
             FROM book_formats f JOIN books b ON b.id = f.book_id \
             WHERE f.object_key IS NOT NULL AND f.contents_key IS DISTINCT FROM f.object_key \
             AND f.format = ANY($1) AND f.object_key <> ALL($2) AND b.deleted_at IS NULL \
             LIMIT 1",
        )
        .bind(&self.formats)
        .bind(&self.unavailable)
        .fetch_optional(&self.pool)
        .await?;
        let Some((book, format, key)) = job else {
            return Ok(false);
        };
        let Some(bytes) = self.load(book, &key).await? else {
            return Ok(true);
        };
        let chapters = if format == "PDF" {
            match contents::pdf(&bytes).await {
                Ok(chapters) => Ok(chapters),
                Err(PdfError::File(e)) => Err(e),
                Err(PdfError::NoTool) => {
                    self.no_poppler();
                    return Ok(true);
                }
            }
        } else {
            tokio::task::spawn_blocking(move || contents::epub(&bytes))
                .await
                .unwrap_or_else(|e| Err(e.into()))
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
        .bind(format)
        .bind(key)
        .bind(chapters)
        .execute(&self.pool)
        .await?;
        Ok(true)
    }

    /// Looks for the ISBN of a book whose text was read, or of a comic.
    async fn next_isbn(&mut self) -> Result<bool> {
        let job: Option<(Uuid, String, String)> = sqlx::query_as(
            "SELECT f.book_id, f.format, f.object_key \
             FROM book_formats f JOIN books b ON b.id = f.book_id \
             WHERE f.object_key IS NOT NULL AND f.isbn_key IS DISTINCT FROM f.object_key \
             AND (f.format IN ('CBZ', 'CBR') \
               OR f.format = ANY($1) AND f.text_key = f.object_key) \
             AND f.object_key <> ALL($2) AND b.deleted_at IS NULL \
             LIMIT 1",
        )
        .bind(&self.formats)
        .bind(&self.unavailable)
        .fetch_optional(&self.pool)
        .await?;
        let Some((book, format, key)) = job else {
            return Ok(false);
        };
        let Some(bytes) = self.load(book, &key).await? else {
            return Ok(true);
        };
        let declared = isbn::declared(&format, bytes).await;
        let passages: Vec<(i64, i64, String)> = sqlx::query_as(
            "SELECT * FROM (SELECT row_number() OVER (ORDER BY position), count(*) OVER (), \
               content FROM passages WHERE book_id = $1 AND format = $2) p (n, total, content) \
             WHERE n <= $3 OR n > total - $3 ORDER BY n",
        )
        .bind(book)
        .bind(&format)
        .bind(isbn::PASSAGES)
        .fetch_all(&self.pool)
        .await?;
        let (mut start, mut end) = (String::new(), String::new());
        for (n, _, content) in passages {
            let text = if n <= isbn::PASSAGES {
                &mut start
            } else {
                &mut end
            };
            text.push_str(&content);
            text.push('\n');
        }
        let found = isbn::find(&format, &declared, &start, &end);
        isbn::save(&self.pool, book, &format, &key, found).await?;
        Ok(true)
    }

    async fn next_text(&mut self) -> Result<bool> {
        let job: Option<Job> = sqlx::query_as(
            "SELECT f.book_id, f.format, f.object_key, \
             (SELECT search_language(l.code) FROM book_languages bl \
              JOIN languages l ON l.id = bl.language_id WHERE bl.book_id = f.book_id \
              ORDER BY bl.position LIMIT 1) AS language \
             FROM book_formats f JOIN books b ON b.id = f.book_id \
             WHERE f.object_key IS NOT NULL AND f.text_key IS DISTINCT FROM f.object_key \
             AND f.format = ANY($1) AND f.object_key <> ALL($2) AND b.deleted_at IS NULL \
             LIMIT 1",
        )
        .bind(&self.formats)
        .bind(&self.unavailable)
        .fetch_optional(&self.pool)
        .await?;
        let Some(job) = job else {
            return Ok(false);
        };

        let Some(bytes) = self.load(job.book_id, &job.object_key).await? else {
            return Ok(true);
        };
        let passages = if job.format == "PDF" {
            match text::pdf(bytes).await {
                Ok(passages) => Ok(passages),
                Err(PdfError::File(e)) => Err(e),
                Err(PdfError::NoTool) => {
                    self.no_poppler();
                    return Ok(true);
                }
            }
        } else {
            tokio::task::spawn_blocking(move || text::epub(&bytes))
                .await
                .unwrap_or_else(|e| Err(e.into()))
        };
        self.save(&job, passages).await?;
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
        let language = match &job.language {
            Some(language) => language.clone(),
            None => {
                let code = detect_language(&passages);
                sqlx::query_scalar("SELECT search_language($1)")
                    .bind(code)
                    .fetch_one(&self.pool)
                    .await?
            }
        };

        let mut tx = self.pool.begin().await?;
        let old: Vec<String> = sqlx::query_scalar(
            "SELECT content FROM passages WHERE book_id = $1 AND format = $2 ORDER BY position",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .fetch_all(&mut *tx)
        .await?;
        // Vectors take long to compute: keep them if only the language changed.
        let same = old.iter().eq(passages.iter().map(|p| &p.text));
        let current = sqlx::query(
            "UPDATE book_formats SET text_key = object_key, text_language = $4, text_error = $5, \
             vectors_key = CASE WHEN $6 THEN vectors_key END, \
             vectors_error = CASE WHEN $6 THEN vectors_error END \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .bind(&language)
        .bind(error)
        .bind(same)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if current == 0 {
            // Replaced or deleted in the meantime.
            return Ok(());
        }
        if same {
            sqlx::query(
                "UPDATE passages SET tsv = search_vector($3, content) \
                 WHERE book_id = $1 AND format = $2",
            )
            .bind(job.book_id)
            .bind(&job.format)
            .bind(&language)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(());
        }
        sqlx::query("DELETE FROM passages WHERE book_id = $1 AND format = $2")
            .bind(job.book_id)
            .bind(&job.format)
            .execute(&mut *tx)
            .await?;
        let locations: Vec<String> = passages.iter().map(|p| p.location.to_string()).collect();
        let texts: Vec<String> = passages.into_iter().map(|p| p.text).collect();
        sqlx::query(
            "INSERT INTO passages (book_id, format, position, location, content, tsv) \
             SELECT $1, $2, p.position - 1, p.location::jsonb, p.content, \
             search_vector($3, p.content) \
             FROM unnest($4::text[], $5::text[]) WITH ORDINALITY AS p (location, content, position)",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&language)
        .bind(locations)
        .bind(texts)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

fn all_formats() -> Vec<String> {
    vec!["EPUB".to_string(), "PDF".to_string()]
}

/// Language code of a book whose metadata has none, from the middle of its text.
fn detect_language(passages: &[Passage]) -> Option<&'static str> {
    let middle = passages.len() / 2;
    let sample: String = passages[middle..]
        .iter()
        .take(3)
        .map(|p| p.text.as_str())
        .collect();
    let info = whatlang::detect(&sample)?;
    info.is_reliable().then(|| info.lang().code())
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
}
