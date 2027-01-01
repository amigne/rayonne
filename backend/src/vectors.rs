//! Keeps the vectors of the books and of their passages, in the background.
//!
//! What has no vector is waiting for one. New and changed books are therefore
//! found without being announced, and nothing is lost when the server stops.
//! Books come first, because they take little time and already give results,
//! then the passages of the latest books.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::embed::{self, Embedder, Input, Provider, Stopped, Vector};
use crate::settings::Settings;

const POLL: Duration = Duration::from_secs(10);
const LONGEST_WAIT: Duration = Duration::from_secs(300);
/// Texts between two saves.
const BATCH: i64 = 16;
/// Parts of a book that count, in characters.
const MAX_TITLE: usize = 1000;
const MAX_NAMES: usize = 1000;
const MAX_DESCRIPTION: usize = 4000;
/// How long a book waits after a text for which the server took too long.
const ASIDE: Duration = Duration::from_secs(6 * 3600);

/// A book on which the server took too long.
struct Aside {
    book: Uuid,
    since: Instant,
    turn: Turn,
}

#[derive(PartialEq)]
enum Turn {
    /// The server may be off, behind a proxy that says that it is slow.
    Waits,
    /// It answered for another text since: this one is sent once more.
    Back,
    /// Too long twice, while others were not.
    Slow,
}

pub struct VectorIndexer {
    pool: PgPool,
    settings: Arc<Settings>,
    /// Where vectors came from the last time.
    provider: Option<Provider>,
    /// Texts to send one at a time, after a group that gave nothing.
    alone: i64,
    aside: Vec<Aside>,
}

#[derive(sqlx::FromRow)]
struct Book {
    id: Uuid,
    /// Changes with the text.
    version: String,
    title: String,
    authors: Vec<String>,
    tags: Vec<String>,
    comments: Option<String>,
}

#[derive(sqlx::FromRow)]
struct File {
    book_id: Uuid,
    format: String,
    text_key: String,
}

impl VectorIndexer {
    pub fn new(pool: PgPool, settings: Arc<Settings>) -> Self {
        Self {
            pool,
            settings,
            provider: None,
            alone: 0,
            aside: Vec::new(),
        }
    }

    /// Runs for as long as the process.
    pub async fn run(mut self) {
        let mut wait = POLL;
        loop {
            match self.next().await {
                Ok(true) => {
                    wait = POLL;
                    continue;
                }
                Ok(false) => wait = POLL,
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "computing vectors");
                    wait = (wait * 2).min(LONGEST_WAIT);
                }
            }
            tokio::time::sleep(wait).await;
        }
    }

    /// Computes the vectors of some texts. Returns false if none is waiting.
    pub async fn next(&mut self) -> Result<bool> {
        let embedder = Embedder::resolve(&self.settings)
            .await
            .map_err(|e| anyhow!("{e:?}"))?;
        let Some(embedder) = embedder else {
            return Ok(false);
        };
        self.prepare(&embedder).await?;
        self.forget_refusals(&embedder).await?;
        let result = self.work(&embedder).await;
        let error = result.as_ref().err().map(|e| format!("{e:#}"));
        sqlx::query("UPDATE embedding_space SET error = $1 WHERE error IS DISTINCT FROM $1")
            .bind(error)
            .execute(&self.pool)
            .await?;
        result
    }

    /// Other settings, or a new start, can make the model accept what it refused.
    async fn forget_refusals(&mut self, embedder: &Embedder) -> Result<()> {
        if self.provider.as_ref() != Some(embedder.provider()) {
            sqlx::query("DELETE FROM book_embeddings WHERE error IS NOT NULL")
                .execute(&self.pool)
                .await?;
            self.aside.clear();
            self.provider = Some(embedder.provider().clone());
        }
        Ok(())
    }

    /// Texts to send together.
    fn batch(&self) -> i64 {
        if self.alone > 0 {
            1
        } else {
            BATCH
        }
    }

    /// Books that wait because the server took too long.
    fn waiting(&mut self) -> Vec<Uuid> {
        self.aside.retain(|a| a.since.elapsed() < ASIDE);
        let waiting = self.aside.iter().filter(|a| a.turn != Turn::Back);
        waiting.map(|a| a.book).collect()
    }

    fn put_aside(&mut self, book: Uuid) {
        let was_back = self.aside.iter().any(|a| a.book == book);
        self.aside.retain(|a| a.book != book);
        self.aside.push(Aside {
            book,
            since: Instant::now(),
            turn: if was_back { Turn::Slow } else { Turn::Waits },
        });
    }

    /// Computes vectors. After a group that gives nothing, its texts are sent one at a time, so
    /// that the cause only stops its own book. None if they are to be sent again.
    async fn embed(
        &mut self,
        embedder: &Embedder,
        book: Uuid,
        texts: &[String],
    ) -> Result<Option<Vec<Vector>>> {
        let result = embedder.embed(texts, Input::Document).await;
        self.alone = (self.alone - 1).max(0);
        match result {
            Err(Stopped::Group(error)) => {
                tracing::warn!(error, "texts refused together: sending each one alone");
                self.alone = BATCH;
                Ok(None)
            }
            Err(Stopped::TooSlow(error)) => {
                match texts.len() {
                    1 => self.put_aside(book),
                    _ => self.alone = BATCH,
                }
                Err(Stopped::TooSlow(error).into())
            }
            result => {
                let vectors = result?;
                for aside in self.aside.iter_mut().filter(|a| a.turn == Turn::Waits) {
                    aside.turn = Turn::Back;
                }
                Ok(Some(vectors))
            }
        }
    }

    async fn work(&mut self, embedder: &Embedder) -> Result<bool> {
        Ok(self.books(embedder).await? || (embedder.is_local() && self.passages(embedder).await?))
    }

    /// Drops all vectors if they come from another model or have another size.
    async fn prepare(&self, embedder: &Embedder) -> Result<()> {
        if in_space(&self.pool, embedder).await? {
            return Ok(());
        }
        let (model, dimensions) = (&embedder.model, embedder.dimensions);
        tracing::info!(model, dimensions, "new vectors: indexing all books again");
        let mut tx = self.pool.begin().await?;
        // Waits for searches and saves in progress.
        sqlx::query("SELECT FROM embedding_space FOR UPDATE")
            .execute(&mut *tx)
            .await?;
        sqlx::query("TRUNCATE book_embeddings, passage_embeddings")
            .execute(&mut *tx)
            .await?;
        for table in ["book_embeddings", "passage_embeddings"] {
            // Also creates the index again. `dimensions` is a number.
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "ALTER TABLE {table} ALTER COLUMN embedding TYPE halfvec({dimensions})"
            )))
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            "UPDATE book_formats SET vectors_key = NULL, vectors_error = NULL \
             WHERE vectors_key IS NOT NULL",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE embedding_space SET model = $1, dimensions = $2, error = NULL")
            .bind(model)
            .bind(dimensions as i32)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn books(&mut self, embedder: &Embedder) -> Result<bool> {
        let books: Vec<Book> = sqlx::query_as(
            "SELECT b.id, s.xmin::text AS version, b.title, b.comments, \
             ARRAY(SELECT a.name FROM book_authors ba JOIN authors a ON a.id = ba.author_id \
                   WHERE ba.book_id = b.id AND ba.main \
         AND b.kind NOT IN ('newspaper', 'magazine') ORDER BY ba.position) AS authors, \
             ARRAY(SELECT t.name FROM book_tags bt JOIN tags t ON t.id = bt.tag_id \
                   WHERE bt.book_id = b.id ORDER BY t.name) AS tags \
             FROM books b JOIN book_search s ON s.book_id = b.id \
             WHERE b.deleted_at IS NULL AND b.id <> ALL($1) \
             AND NOT EXISTS (SELECT FROM book_embeddings e WHERE e.book_id = b.id) \
             ORDER BY b.added_at DESC LIMIT $2",
        )
        .bind(self.waiting())
        .bind(self.batch())
        .fetch_all(&self.pool)
        .await?;
        if books.is_empty() {
            return Ok(false);
        }

        let texts: Vec<String> = books.iter().map(Book::text).collect();
        let Some(vectors) = self.embed(embedder, books[0].id, &texts).await? else {
            return Ok(true);
        };
        let mut tx = self.pool.begin().await?;
        if !hold_space(&mut tx, embedder).await? {
            return Ok(true);
        }
        for (book, vector) in books.iter().zip(vectors) {
            let (vector, error) = match vector {
                Ok(vector) => (Some(embed::to_pg(&vector)), None),
                Err(error) => {
                    tracing::warn!(book = %book.id, error, "no vector for this book");
                    // PostgreSQL refuses this character.
                    (None, Some(error.replace('\0', "")))
                }
            };
            // Not if the book was changed in the meantime.
            sqlx::query(
                "INSERT INTO book_embeddings (book_id, embedding, error) \
                 SELECT book_id, $2::halfvec, $4 FROM book_search \
                 WHERE book_id = $1 AND xmin::text = $3 FOR SHARE \
                 ON CONFLICT DO NOTHING",
            )
            .bind(book.id)
            .bind(vector)
            .bind(&book.version)
            .bind(error)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    async fn passages(&mut self, embedder: &Embedder) -> Result<bool> {
        // The text of a scan changes until all its pages are read.
        let file: Option<File> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT f.book_id, f.format, f.text_key \
             FROM book_formats f JOIN books b ON b.id = f.book_id \
             WHERE f.text_key = f.object_key AND f.text_error IS NULL \
             AND f.vectors_key IS DISTINCT FROM f.text_key AND b.deleted_at IS NULL \
             AND b.id <> ALL($1) AND NOT {} \
             ORDER BY b.added_at DESC, b.id, f.format LIMIT 1",
            crate::scans::AWAITED,
        )))
        .bind(self.waiting())
        .fetch_optional(&self.pool)
        .await?;
        let Some(file) = file else {
            return Ok(false);
        };
        let passages: Vec<(i32, String)> = sqlx::query_as(
            "SELECT p.position, p.content FROM passages p \
             WHERE p.book_id = $1 AND p.format = $2 AND NOT EXISTS ( \
               SELECT FROM passage_embeddings e WHERE e.book_id = p.book_id \
               AND e.format = p.format AND e.position = p.position) \
             ORDER BY p.position LIMIT $3",
        )
        .bind(file.book_id)
        .bind(&file.format)
        .bind(self.batch())
        .fetch_all(&self.pool)
        .await?;

        let finished = passages.is_empty();
        let (positions, texts): (Vec<i32>, Vec<String>) = passages.into_iter().unzip();
        let vectors = match finished {
            true => Vec::new(),
            false => match self.embed(embedder, file.book_id, &texts).await? {
                Some(vectors) => vectors,
                None => return Ok(true),
            },
        };
        let refusal = vectors.iter().find_map(|v| v.as_ref().err()).cloned();
        if let Some(error) = &refusal {
            tracing::warn!(book = %file.book_id, format = file.format, error, "passage refused");
        }
        let vectors: Vec<Option<String>> = vectors
            .into_iter()
            .map(|v| v.ok().map(|v| embed::to_pg(&v)))
            .collect();

        let mut tx = self.pool.begin().await?;
        if !hold_space(&mut tx, embedder).await? {
            return Ok(true);
        }
        // Pages that are read again change the passages: only one at a time.
        sqlx::query("SELECT FROM book_formats WHERE book_id = $1 AND format = $2 FOR UPDATE")
            .bind(file.book_id)
            .bind(&file.format)
            .execute(&mut *tx)
            .await?;
        // Not if the file was replaced or deleted in the meantime.
        let current = sqlx::query(
            "UPDATE book_formats f SET vectors_error = COALESCE($4, vectors_error), \
             vectors_key = CASE WHEN $5 AND NOT EXISTS (SELECT FROM passages p \
               WHERE p.book_id = $1 AND p.format = $2 AND NOT EXISTS ( \
                 SELECT FROM passage_embeddings e WHERE e.book_id = p.book_id \
                 AND e.format = p.format AND e.position = p.position)) THEN text_key END \
             WHERE book_id = $1 AND format = $2 AND text_key = $3",
        )
        .bind(file.book_id)
        .bind(&file.format)
        .bind(&file.text_key)
        .bind(refusal)
        .bind(finished)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if current > 0 {
            sqlx::query(
                "INSERT INTO passage_embeddings (book_id, format, position, embedding) \
                 SELECT p.book_id, p.format, p.position, v.embedding::halfvec \
                 FROM unnest($3::int[], $4::text[], $5::text[]) AS v (position, embedding, content) \
                 JOIN passages p ON p.book_id = $1 AND p.format = $2 AND p.position = v.position \
                 AND p.content = v.content \
                 ON CONFLICT DO NOTHING",
            )
            .bind(file.book_id)
            .bind(&file.format)
            .bind(positions)
            .bind(vectors)
            // They can have been read again in the meantime.
            .bind(texts)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }
}

impl Book {
    /// What the vector of the book stands for.
    fn text(&self) -> String {
        let description = self.comments.as_deref().map(crate::text::plain);
        let description = description.unwrap_or_default();
        let start = |text: &str, most| -> String { text.chars().take(most).collect() };
        let parts = [
            start(&self.title, MAX_TITLE),
            start(&self.authors.join(", "), MAX_NAMES),
            start(&self.tags.join(", "), MAX_NAMES),
            start(&description, MAX_DESCRIPTION),
        ];
        let parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
        parts.join(". ")
    }
}

const IN_SPACE: &str = "SELECT model = $1 AND dimensions = $2 FROM embedding_space";

async fn in_space(pool: &PgPool, embedder: &Embedder) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(IN_SPACE)
        .bind(&embedder.model)
        .bind(embedder.dimensions as i32)
        .fetch_one(pool)
        .await
}

/// Whether the vectors in the database can be compared with those of `embedder`.
/// They then stay so until the end of the transaction.
pub async fn hold_space(db: &mut PgConnection, embedder: &Embedder) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("{IN_SPACE} FOR SHARE")))
        .bind(&embedder.model)
        .bind(embedder.dimensions as i32)
        .fetch_one(db)
        .await
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    use super::*;
    use crate::indexer::Indexer;
    use crate::test_support::{embeddings_server, epub, index, TestApp, Token, MASTER_KEY};

    async fn search(app: &TestApp, who: &Token, library: Uuid, query: &str) -> Vec<Value> {
        let path = format!("/libraries/{library}/search?q={query}&limit=5");
        let answer = app.get_json(who, &path).await;
        let results = answer["results"].as_array().unwrap();
        results.iter().map(|r| r["id"].clone()).collect()
    }

    async fn state(app: &TestApp, who: &Token, library: Uuid) -> Value {
        app.get_json(who, &format!("/libraries/{library}/index"))
            .await
    }

    async fn vectors(app: &TestApp) -> i64 {
        sqlx::query_scalar("SELECT count(embedding) FROM passage_embeddings")
            .fetch_one(&app.pool)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn passages_and_descriptions_are_found(pool: PgPool) {
        let app = TestApp::new(pool);
        let _server = embeddings_server(&app).await;
        let (library, other) = (app.library().await, app.library().await);
        let admin = app.member(library, "admin", false).await;
        let whale = app
            .book(
                library,
                "EPUB",
                &epub(&["Nothing here", "blue whale swimming"]),
            )
            .await;
        let city = app
            .book(library, "EPUB", &epub(&["crowded city streets"]))
            .await;
        app.book(other, "EPUB", &epub(&["blue whale swimming"]))
            .await;
        assert!(search(&app, &admin, library, "whale").await.is_empty());
        index(&app).await.unwrap();

        let found = search(&app, &admin, library, "whale%20swimming").await;
        assert_eq!(found, [json!(whale)]);
        let found = search(&app, &admin, library, "city%20streets").await;
        assert_eq!(found, [json!(city)]);

        // A change of description replaces the vector of the book.
        let edit = json!({ "comments": "<p>distant <b>galaxies</b></p>" });
        app.patch(&admin, &format!("/books/{city}"), edit).await;
        assert_eq!(state(&app, &admin, library).await["books"]["done"], 1);
        index(&app).await.unwrap();
        let found = search(&app, &admin, library, "distant%20galaxies").await;
        assert_eq!(found, [json!(city)]);

        app.post(&admin, &format!("/books/{city}/trash"), json!({}))
            .await;
        let found = search(&app, &admin, library, "city%20streets").await;
        assert!(found.is_empty());
    }

    #[sqlx::test]
    async fn a_new_model_replaces_all_vectors(pool: PgPool) {
        let app = TestApp::new(pool);
        let _server = embeddings_server(&app).await;
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        let book = app.book(library, "EPUB", &epub(&["blue whale"])).await;
        index(&app).await.unwrap();
        assert_eq!(vectors(&app).await, 1);

        // As if they came from another model, with other dimensions.
        for sql in [
            "TRUNCATE book_embeddings, passage_embeddings",
            "ALTER TABLE passage_embeddings ALTER COLUMN embedding TYPE halfvec(3)",
            "INSERT INTO passage_embeddings SELECT book_id, format, 0, '[1,2,3]' FROM book_formats",
            "UPDATE embedding_space SET model = 'other', dimensions = 3",
        ] {
            sqlx::query(sql).execute(&app.pool).await.unwrap();
        }
        // "ocean" is not in the book: only the vectors can find it.
        assert!(search(&app, &admin, library, "whale%20ocean")
            .await
            .is_empty());
        index(&app).await.unwrap();
        assert_eq!(
            search(&app, &admin, library, "whale%20ocean").await,
            [json!(book)]
        );
        let size: i32 = sqlx::query_scalar("SELECT vector_dims(embedding) FROM passage_embeddings")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(size, 1024);
    }

    #[sqlx::test]
    async fn work_resumes_when_the_server_is_back(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        let book = app.book(library, "EPUB", &epub(&["blue whale"])).await;
        // Nothing is configured.
        index(&app).await.unwrap();
        assert_eq!(state(&app, &admin, library).await["model"], Value::Null);

        let server = embeddings_server(&app).await;
        server.abort();
        let _ = server.await;
        assert!(index(&app).await.is_err());
        let now = state(&app, &admin, library).await;
        let error = now["error"].as_str().unwrap();
        assert!(error.contains("unreachable"), "{error}");
        assert_eq!(now["texts"], json!({ "done": 1, "total": 1 }));
        assert_eq!(now["vectors"], json!({ "done": 0, "total": 1 }));

        let _server = embeddings_server(&app).await;
        index(&app).await.unwrap();
        let now = state(&app, &admin, library).await;
        assert_eq!(now["error"], Value::Null);
        assert_eq!(now["vectors"], json!({ "done": 1, "total": 1 }));
        assert_eq!(search(&app, &admin, library, "whale").await, [json!(book)]);
    }

    #[sqlx::test]
    async fn refused_and_long_texts_do_not_stop_the_rest(pool: PgPool) {
        let app = TestApp::new(pool);
        let _server = embeddings_server(&app).await;
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        let writer = app.member(library, "read_write", false).await;
        let long = format!("whale {}", "word ".repeat(350));
        let book = app
            .book(library, "EPUB", &epub(&["this is refused", &long, "city"]))
            .await;
        app.book(library, "EPUB", b"broken").await;
        app.book(library, "CBZ", b"comic").await;
        index(&app).await.unwrap();
        assert_eq!(vectors(&app).await, 2);
        let now = state(&app, &admin, library).await;
        assert_eq!(now["books"], json!({ "done": 3, "total": 3 }));
        assert_eq!(now["vectors"], json!({ "done": 2, "total": 2 }));
        assert_eq!(now["failure_count"], 2);
        let failures = now["failures"].as_array().unwrap().iter();
        let mut reasons: Vec<_> = failures.map(|f| f["reason"].as_str().unwrap()).collect();
        reasons.sort_unstable();
        assert_eq!(reasons, ["meaning", "text"]);

        // Only library administrators see it and start it again.
        let path = format!("/libraries/{library}/index");
        assert_eq!(app.get(&writer, &path).await.0, StatusCode::FORBIDDEN);
        let status = app.post(&writer, &path, json!({ "all": true })).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        app.post(&admin, &path, json!({})).await;
        let now = state(&app, &admin, library).await;
        assert_eq!(now["failure_count"], 0);
        assert_eq!(now["texts"]["done"], 1);
        assert_eq!(vectors(&app).await, 2);

        app.post(&admin, &path, json!({ "all": true })).await;
        assert_eq!(vectors(&app).await, 0);
        assert_eq!(state(&app, &admin, library).await["books"]["done"], 0);
        index(&app).await.unwrap();
        assert_eq!(vectors(&app).await, 2);
        // Not again and again: each vector can be paid for.
        for expected in [200, 200, 429] {
            let status = app.post(&admin, &path, json!({ "all": true })).await;
            assert_eq!(status.as_u16(), expected);
        }
        index(&app).await.unwrap();
        assert_eq!(vectors(&app).await, 2);

        // Another language only changes the words, which the vectors ignore.
        let edit = json!({ "languages": ["fra"] });
        app.patch(&admin, &format!("/books/{book}"), edit).await;
        let mut texts = Indexer::new(app.pool.clone(), app.store.clone());
        while texts.next().await.unwrap() {}
        assert_eq!(vectors(&app).await, 2);

        // Another file has other passages.
        let key = app.store.store(&epub(&["galaxies"])).unwrap();
        sqlx::query("UPDATE book_formats SET object_key = $2 WHERE book_id = $1")
            .bind(book)
            .bind(key)
            .execute(&app.pool)
            .await
            .unwrap();
        index(&app).await.unwrap();
        assert_eq!(vectors(&app).await, 1);
        assert_eq!(
            search(&app, &admin, library, "galaxies").await[0],
            json!(book)
        );
    }

    fn indexer(app: &TestApp) -> VectorIndexer {
        let settings = Settings::new(app.pool.clone(), MASTER_KEY);
        VectorIndexer::new(app.pool.clone(), Arc::new(settings))
    }

    #[sqlx::test]
    async fn a_text_that_takes_too_long_does_not_hold_the_others(pool: PgPool) {
        let app = TestApp::new(pool);
        let _server = embeddings_server(&app).await;
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        for (content, title) in [
            ("a", "whale"),
            ("b", "endless"),
            ("c", "proxied"),
            ("d", "city"),
        ] {
            let book = app.book(library, "CBZ", content.as_bytes()).await;
            let title = json!({ "title": title });
            app.patch(&admin, &format!("/books/{book}"), title).await;
        }
        let mut vectors = indexer(&app);
        let mut errors = 0;
        // The group, then those that are too long, twice each.
        loop {
            match vectors.next().await {
                Ok(true) => {}
                Ok(false) => break,
                Err(_) => errors += 1,
            }
        }
        assert_eq!(errors, 5);
        let done: Vec<String> = sqlx::query_scalar(
            "SELECT b.title FROM books b JOIN book_embeddings e ON e.book_id = b.id ORDER BY 1",
        )
        .fetch_all(&app.pool)
        .await
        .unwrap();
        assert_eq!(done, ["city", "whale"]);
    }

    #[sqlx::test]
    async fn a_server_that_restarts_behind_a_proxy_puts_no_book_aside(pool: PgPool) {
        let app = TestApp::new(pool);
        let _server = embeddings_server(&app).await;
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        let book = app.book(library, "CBZ", b"a").await;
        let title = json!({ "title": "restart" });
        app.patch(&admin, &format!("/books/{book}"), title).await;
        let mut indexer = indexer(&app);
        assert!(indexer.next().await.is_err());
        assert!(indexer.next().await.unwrap());
        let done: i64 = sqlx::query_scalar("SELECT count(embedding) FROM book_embeddings")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(done, 1);
    }

    #[sqlx::test]
    async fn books_put_aside_while_the_server_was_off_come_back(pool: PgPool) {
        let app = TestApp::new(pool);
        let mut indexer = indexer(&app);
        let (one, other) = (Uuid::new_v4(), Uuid::new_v4());
        indexer.put_aside(one);
        indexer.put_aside(other);
        assert_eq!(indexer.waiting(), [one, other]);

        let _server = embeddings_server(&app).await;
        let embedder = Embedder::resolve(&indexer.settings).await.unwrap().unwrap();
        let texts = ["whale".to_string()];
        let embed = async |indexer: &mut VectorIndexer| {
            let done = indexer.embed(&embedder, Uuid::new_v4(), &texts).await;
            assert!(done.unwrap().is_some());
        };
        embed(&mut indexer).await;
        assert!(indexer.waiting().is_empty());
        // This one is the cause: others do not bring it back.
        indexer.put_aside(other);
        embed(&mut indexer).await;
        assert_eq!(indexer.waiting(), [other]);
    }

    #[sqlx::test]
    async fn a_refused_book_is_told_and_sent_again(pool: PgPool) {
        let app = TestApp::new(pool);
        let _server = embeddings_server(&app).await;
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        let book = app.book(library, "CBZ", b"comic").await;
        let other = app.book(library, "CBZ", b"another").await;
        let path = format!("/books/{book}");
        let rename = |title: &str| app.patch(&admin, &path, json!({ "title": title }));
        rename("this is refused").await;
        let refusals = || async {
            sqlx::query_scalar::<_, i64>("SELECT count(error) FROM book_embeddings")
                .fetch_one(&app.pool)
                .await
                .unwrap()
        };
        let mut vectors = indexer(&app);
        while vectors.next().await.unwrap() {}
        let now = state(&app, &admin, library).await;
        assert_eq!(now["books"], json!({ "done": 2, "total": 2 }));
        assert_eq!(now["failure_count"], 1);
        assert_eq!(now["failures"][0]["id"], json!(book));
        assert_eq!(now["failures"][0]["format"], Value::Null);
        // Neither the searches nor the similar books stumble on it.
        search(&app, &admin, library, "refused").await;
        for id in [book, other] {
            let similar = app.get_json(&admin, &format!("/books/{id}/similar")).await;
            assert_eq!(similar["results"], json!([]));
        }

        // Asked again.
        app.post(&admin, &format!("/libraries/{library}/index"), json!({}))
            .await;
        assert_eq!(refusals().await, 0);
        while vectors.next().await.unwrap() {}
        assert_eq!(refusals().await, 1);
        // Another server.
        let _server = embeddings_server(&app).await;
        let embedder = Embedder::resolve(&vectors.settings).await.unwrap().unwrap();
        vectors.forget_refusals(&embedder).await.unwrap();
        assert_eq!(refusals().await, 0);
        while vectors.next().await.unwrap() {}
        vectors.forget_refusals(&embedder).await.unwrap();
        assert_eq!(refusals().await, 1);
        // Another text.
        rename("whale").await;
        while vectors.next().await.unwrap() {}
        assert_eq!(refusals().await, 0);
        assert_eq!(state(&app, &admin, library).await["failure_count"], 0);
    }

    /// Answers like Voyage. It refuses a group for one of its texts.
    async fn voyage() -> Embedder {
        use axum::{routing::post, Json, Router};
        async fn embed(Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
            let texts = body["input"].as_array().unwrap();
            if texts
                .iter()
                .any(|t| t.as_str().unwrap().contains("refused"))
            {
                return (StatusCode::BAD_REQUEST, Json(json!({ "detail": "no" })));
            }
            let item = json!({ "embedding": vec![0.5; 1024] });
            (
                StatusCode::OK,
                Json(json!({ "data": vec![item; texts.len()] })),
            )
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new().route("/", post(embed));
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Embedder::voyage(url)
    }

    #[sqlx::test]
    async fn voyage_refuses_one_book_and_not_its_group(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        let mut books = Vec::new();
        for n in 0..5 {
            books.push(app.book(library, "CBZ", &[n]).await);
        }
        let path = format!("/books/{}", books[2]);
        app.patch(&admin, &path, json!({ "title": "refused" }))
            .await;
        let embedder = voyage().await;
        let mut vectors = indexer(&app);
        vectors.prepare(&embedder).await.unwrap();
        while vectors.work(&embedder).await.unwrap() {}
        let refused: Vec<Uuid> =
            sqlx::query_scalar("SELECT book_id FROM book_embeddings WHERE error IS NOT NULL")
                .fetch_all(&app.pool)
                .await
                .unwrap();
        assert_eq!(refused, [books[2]]);
        let done: i64 = sqlx::query_scalar("SELECT count(embedding) FROM book_embeddings")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(done, 4);
    }

    #[test]
    fn the_whole_text_of_a_book_is_limited() {
        let book = Book {
            id: Uuid::nil(),
            version: String::new(),
            title: "t".repeat(5000),
            authors: vec!["a".repeat(500); 100],
            tags: vec!["g".repeat(500); 100],
            comments: Some("d".repeat(9000)),
        };
        let text = book.text();
        assert!(text.chars().count() <= MAX_TITLE + 2 * MAX_NAMES + MAX_DESCRIPTION + 6);
        for part in ['t', 'a', 'g', 'd'] {
            assert!(text.contains(part));
        }
    }

    #[sqlx::test]
    async fn the_text_of_books_is_not_given_to_voyage(pool: PgPool) {
        let app = TestApp::new(pool);
        let settings = Settings::new(app.pool.clone(), MASTER_KEY);
        settings
            .set_secret(crate::settings::VOYAGE_API_KEY, Some("key"))
            .await
            .unwrap();
        let embedder = Embedder::resolve(&settings).await.unwrap().unwrap();
        assert!(!embedder.is_local());
        let library = app.library().await;
        let admin = app.member(library, "admin", false).await;
        assert_eq!(state(&app, &admin, library).await["passages"], false);
        // The only book already has a vector; its passages must not leave.
        app.book(library, "EPUB", &epub(&["blue whale"])).await;
        let mut texts = Indexer::new(app.pool.clone(), app.store.clone());
        while texts.next().await.unwrap() {}
        let mut vectors = VectorIndexer::new(app.pool.clone(), Arc::new(settings));
        vectors.prepare(&embedder).await.unwrap();
        let vector = embed::to_pg(&vec![0.5; embedder.dimensions]);
        sqlx::query("INSERT INTO book_embeddings SELECT id, $1::halfvec FROM books")
            .bind(vector)
            .execute(&app.pool)
            .await
            .unwrap();
        assert!(!vectors.next().await.unwrap());

        // A local server takes over, even if there is a key.
        let _server = embeddings_server(&app).await;
        assert_eq!(state(&app, &admin, library).await["passages"], true);
        index(&app).await.unwrap();
    }
}
