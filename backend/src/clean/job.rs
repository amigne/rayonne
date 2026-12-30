//! Cleans the files of all books in the background, one at a time.
//!
//! A file waits as long as `book_formats.clean_key` is not its `object_key`: new and
//! replaced files are found that way, and nothing is lost when the server stops. Those that
//! people ask for are in `cleaning_files`, whether they were looked at before or not.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::log::Log;
use super::{Outcome, Reason};
use crate::apart;
use crate::storage::EncryptedStore;

const POLL: Duration = Duration::from_secs(10);
/// How long to leave files alone after a problem that is not theirs.
const RETRY: Duration = Duration::from_secs(600);
/// A file that stops the program is left alone after that.
const MAX_TRIES: i16 = 3;
/// Result of a file that storage could not give.
const UNAVAILABLE: &str = "unavailable";
/// Originals that wait to be removed. More could fill the disk.
const MAX_WAITING: i64 = 5 << 30;

pub struct Cleaner {
    pool: PgPool,
    store: Arc<EncryptedStore>,
    /// Objects that storage could not give, or replace, or that could not be cleaned for now.
    unavailable: Vec<String>,
    /// The last ones of these, which wait even if someone asked for them.
    postponed: Vec<String>,
    /// Whether what people asked for comes next, or the files that wait by themselves.
    asked_next: bool,
}

#[derive(sqlx::FromRow)]
struct Job {
    book_id: Uuid,
    format: String,
    object_key: String,
    clean_tries: i16,
    /// Someone asked for it, and can stop it.
    asked: bool,
}

impl Cleaner {
    pub fn new(pool: PgPool, store: Arc<EncryptedStore>) -> Self {
        Self {
            pool,
            store,
            unavailable: Vec::new(),
            postponed: Vec::new(),
            asked_next: false,
        }
    }

    /// Runs for as long as the server.
    pub async fn run(mut self) {
        let mut retry = tokio::time::Instant::now() + RETRY;
        loop {
            match self.next().await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => tracing::error!(error = %format!("{e:#}"), "cleaning files"),
            }
            tokio::time::sleep(POLL).await;
            if tokio::time::Instant::now() > retry {
                self.unavailable.clear();
                self.postponed.clear();
                retry = tokio::time::Instant::now() + RETRY;
            }
        }
    }

    /// Cleans one file. Returns false if there is none.
    pub async fn next(&mut self) -> Result<bool> {
        let waiting: i64 =
            sqlx::query_scalar("SELECT COALESCE(sum(size), 0)::bigint FROM discarded_files")
                .fetch_one(&self.pool)
                .await?;
        if waiting > MAX_WAITING {
            return Ok(false);
        }
        let Some(job) = self.job().await? else {
            return Ok(false);
        };
        let format = match job.format.as_str() {
            "EPUB" => "EPUB",
            "CBZ" => "CBZ",
            _ => {
                let reason = Reason::Format.code();
                self.record(&job, reason, None, &Log::default()).await?;
                return Ok(true);
            }
        };
        if job.clean_tries >= MAX_TRIES {
            tracing::warn!(book = %job.book_id, format = job.format, "file left as it is");
            self.record(&job, "interrupted", None, &Log::default())
                .await?;
            return Ok(true);
        }
        self.tries(&job, job.clean_tries + 1).await?;

        let (store, key) = (self.store.clone(), job.object_key.clone());
        let data = match tokio::task::spawn_blocking(move || store.whole(&key)).await? {
            Ok(data) => data,
            Err(e) => return self.later(&job, e).await,
        };
        let (outcome, log) = match apart::clean(format, &data).await {
            Ok(done) => done,
            Err(error) => {
                // Not the fault of the file, or not only: it waits, and this counts as a try.
                tracing::warn!(book = %job.book_id, ?error, "the file cannot be cleaned for now");
                self.postponed.push(job.object_key.clone());
                self.unavailable.push(job.object_key);
                return Ok(true);
            }
        };
        match outcome {
            Outcome::Cleaned(new) => self.replace(&job, &data, new, &log).await?,
            Outcome::Unchanged => self.record(&job, "unchanged", None, &log).await?,
            Outcome::Left(reason) => {
                let detail = match &reason {
                    Reason::Refused(difference, file) => {
                        let file = file.replace('\0', "");
                        Some(json!({ "difference": difference, "file": file }))
                    }
                    _ => None,
                };
                self.record(&job, reason.code(), detail, &log).await?;
            }
        }
        Ok(true)
    }

    async fn tries(&self, job: &Job, tries: i16) -> Result<()> {
        sqlx::query(
            "UPDATE book_formats SET clean_tries = $4 \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .bind(tries)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Storage has a problem, not the file.
    async fn later(&mut self, job: &Job, error: anyhow::Error) -> Result<bool> {
        tracing::warn!(book = %job.book_id, error = %format!("{error:#}"), "file unavailable");
        self.unavailable.push(job.object_key.clone());
        self.record(job, UNAVAILABLE, None, &Log::default()).await?;
        Ok(true)
    }

    async fn record(
        &self,
        job: &Job,
        result: &str,
        detail: Option<Value>,
        log: &Log,
    ) -> Result<()> {
        if self.was_stopped(job).await? {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let before: Option<String> = sqlx::query_scalar(
            "SELECT clean_result FROM book_formats WHERE book_id = $1 AND format = $2",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
        // A file that storage could not give is tried again: this is not said each time.
        let news = job.asked || result != UNAVAILABLE || before.as_deref() != Some(UNAVAILABLE);
        sqlx::query(
            "UPDATE book_formats SET \
             clean_key = CASE WHEN $4 = 'unavailable' THEN clean_key ELSE object_key END, \
             clean_tries = 0, clean_result = $4, clean_detail = $5, clean_log = $6, \
             cleaned_at = CASE WHEN $7 THEN now() ELSE cleaned_at END, \
             clean_number = CASE WHEN $7 THEN nextval('clean_numbers') ELSE clean_number END \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .bind(result)
        .bind(detail)
        .bind(Json(log))
        .bind(news)
        .execute(&mut *tx)
        .await?;
        done(&mut tx, job, result, 0).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Whether the person who asked for it gave up in the meantime.
    async fn was_stopped(&self, job: &Job) -> Result<bool> {
        if !job.asked {
            return Ok(false);
        }
        let waits: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM cleaning_files \
             WHERE book_id = $1 AND format = $2 AND result IS NULL)",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .fetch_one(&self.pool)
        .await?;
        if !waits {
            self.tries(job, 0).await?;
        }
        Ok(!waits)
    }

    /// The next file. New books go first. Then what people asked for and the files that
    /// wait by themselves take turns, and so do libraries.
    async fn job(&mut self) -> Result<Option<Job>> {
        sqlx::query(
            "UPDATE cleanings c SET ended_at = now() WHERE ended_at IS NULL AND NOT EXISTS \
             (SELECT FROM cleaning_files q WHERE q.library_id = c.library_id AND q.result IS NULL)",
        )
        .execute(&self.pool)
        .await?;
        if let Some(job) = self.waiting(true).await? {
            return Ok(Some(job));
        }
        self.asked_next = !self.asked_next;
        if self.asked_next {
            match self.asked().await? {
                Some(job) => Ok(Some(job)),
                None => self.waiting(false).await,
            }
        } else {
            match self.waiting(false).await? {
                Some(job) => Ok(Some(job)),
                None => self.asked().await,
            }
        }
    }

    /// A file that was never looked at. Those in the trash too: they can come back.
    async fn waiting(&self, new: bool) -> Result<Option<Job>> {
        let job = sqlx::query_as(
            "SELECT f.book_id, f.format, f.object_key, f.clean_tries, false AS asked \
             FROM book_formats f JOIN books b ON b.id = f.book_id \
             WHERE f.object_key IS NOT NULL AND f.clean_key IS DISTINCT FROM f.object_key \
             AND f.format IN ('EPUB', 'CBZ') AND f.object_key <> ALL($1) \
             AND (NOT $2 OR b.added_at > now() - interval '1 day') \
             ORDER BY b.added_at DESC, f.book_id LIMIT 1",
        )
        .bind(&self.unavailable)
        .bind(new)
        .fetch_optional(&self.pool)
        .await?;
        Ok(job)
    }

    async fn asked(&self) -> Result<Option<Job>> {
        let job = sqlx::query_as(
            "WITH turn AS ( \
               UPDATE cleanings SET worked_at = clock_timestamp() WHERE library_id = ( \
                 SELECT library_id FROM cleanings c WHERE ended_at IS NULL AND EXISTS ( \
                   SELECT FROM cleaning_files q JOIN book_formats f \
                   ON f.book_id = q.book_id AND f.format = q.format \
                   WHERE q.library_id = c.library_id AND q.result IS NULL \
                   AND f.object_key <> ALL($1)) \
                 ORDER BY worked_at NULLS FIRST, started_at LIMIT 1) \
               RETURNING library_id) \
             SELECT f.book_id, f.format, f.object_key, f.clean_tries, true AS asked \
             FROM turn JOIN cleaning_files q ON q.library_id = turn.library_id \
             JOIN book_formats f ON f.book_id = q.book_id AND f.format = q.format \
             JOIN books b ON b.id = f.book_id \
             WHERE q.result IS NULL AND f.object_key IS NOT NULL AND f.object_key <> ALL($1) \
             ORDER BY b.added_at DESC, f.book_id, f.format LIMIT 1",
        )
        .bind(&self.postponed)
        .fetch_optional(&self.pool)
        .await?;
        Ok(job)
    }

    /// Puts the new file in the place of the original.
    async fn replace(&mut self, job: &Job, old: &[u8], new: Vec<u8>, log: &Log) -> Result<()> {
        let store = self.store.clone();
        let stored = tokio::task::spawn_blocking(move || {
            let key = EncryptedStore::new_name();
            let stored = store.store_from(&key, &new[..])?;
            // The original goes: the new one must be readable.
            if !store.digest(&key).is_ok_and(|read| read == stored) {
                store.delete(&key).ok();
                anyhow::bail!("the new file cannot be read again");
            }
            Ok((key, stored.1, stored.0))
        });
        let (key, sha, size) = match stored.await? {
            Ok(stored) => stored,
            Err(e) => {
                self.later(job, e).await?;
                return Ok(());
            }
        };
        let saved = self.save(job, old, (&key, &sha, size), log).await;
        if !matches!(saved, Ok(true)) {
            // When the database stops answering, the file may be saved all the same.
            let used = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM book_formats WHERE object_key = $1)",
            );
            if let Ok(false) = used.bind(&key).fetch_one(&self.pool).await {
                let store = self.store.clone();
                tokio::task::spawn_blocking(move || store.delete(&key).ok()).await?;
            }
        }
        saved?;
        Ok(())
    }

    /// Returns false if the original was replaced or deleted in the meantime.
    async fn save(
        &self,
        job: &Job,
        old: &[u8],
        (key, sha, size): (&str, &str, i64),
        log: &Log,
    ) -> Result<bool> {
        if self.was_stopped(job).await? {
            return Ok(false);
        }
        let original = hex::encode(Sha256::digest(old));
        let mut tx = self.pool.begin().await?;
        // The text, the chapters, the cover and the number of pages are the same: this was checked.
        let changed = sqlx::query(
            "UPDATE book_formats SET object_key = $4, sha256 = $5, file_size = $6, \
             original_sha256 = COALESCE(original_sha256, $7), \
             original_size = COALESCE(original_size, $8), \
             clean_key = $4, clean_tries = 0, clean_result = 'cleaned', clean_detail = NULL, \
             clean_log = $9, cleaned_at = now(), clean_number = nextval('clean_numbers'), \
             text_key = CASE WHEN text_key = $3 THEN $4 ELSE text_key END, \
             scan_key = CASE WHEN scan_key = $3 THEN $4 ELSE scan_key END, \
             isbn_key = CASE WHEN isbn_key = $3 THEN $4 ELSE isbn_key END, \
             contents_key = CASE WHEN contents_key = $3 THEN $4 ELSE contents_key END, \
             cover_key = CASE WHEN cover_key = $3 THEN $4 ELSE cover_key END, \
             vectors_key = CASE WHEN vectors_key = $3 THEN $4 ELSE vectors_key END, \
             pages_key = CASE WHEN pages_key = $3 AND $10 THEN $4 ELSE pages_key END \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .bind(key)
        .bind(sha)
        .bind(size)
        .bind(original)
        .bind(old.len() as i64)
        .bind(Json(log))
        // A comic can have more pages, once its bitmaps are shown.
        .bind(job.format == "EPUB")
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() == 0 {
            return Ok(false);
        }
        sqlx::query(
            "INSERT INTO discarded_files (object_key, removable_at, size) \
             VALUES ($1, now() + interval '1 hour', $2) ON CONFLICT DO NOTHING",
        )
        .bind(&job.object_key)
        .bind(old.len() as i64)
        .execute(&mut *tx)
        .await?;
        done(&mut tx, job, "cleaned", old.len() as i64 - size).await?;
        tx.commit().await?;
        Ok(true)
    }
}

/// Tells the cleaning that waits for this file, whoever it was looked at for.
async fn done(tx: &mut PgConnection, job: &Job, result: &str, saved: i64) -> Result<()> {
    sqlx::query(
        "UPDATE cleaning_files SET result = $3, saved = $4 \
         WHERE book_id = $1 AND format = $2 AND result IS NULL",
    )
    .bind(job.book_id)
    .bind(&job.format)
    .bind(result)
    .bind(saved)
    .execute(tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use image::ImageFormat;

    use super::*;
    use crate::discarded::{self, Keep};
    use crate::test_support::{image, zip, TestApp};

    async fn work(app: &TestApp) {
        let mut cleaner = Cleaner::new(app.pool.clone(), app.store.clone());
        while cleaner.next().await.unwrap() {}
    }

    fn comic(seed: u32) -> Vec<u8> {
        let page = image(ImageFormat::Png, 100 + seed, 80);
        zip(&[
            ("1.png", &page),
            ("Thumbs.db", &[7; 5000]),
            ("2.png", &page),
        ])
    }

    async fn column(app: &TestApp, book: Uuid, column: &str) -> Value {
        let query = format!("SELECT to_jsonb({column}) FROM book_formats WHERE book_id = $1");
        let value: Option<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
            .bind(book)
            .fetch_one(&app.pool)
            .await
            .unwrap();
        value.unwrap_or_default()
    }

    async fn the_grace_ends(app: &TestApp) {
        sqlx::query("UPDATE discarded_files SET removable_at = now()")
            .execute(&app.pool)
            .await
            .unwrap();
        discarded::remove(&app.pool, &app.store).await.unwrap();
    }

    #[sqlx::test]
    async fn files_take_less_space_and_stay_the_same_books(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let original = comic(0);
        assert_eq!(
            app.upload(&writer, library, "a.cbz", &original).await,
            StatusCode::OK
        );
        let list = app.get_json(&writer, "/books").await;
        let book: Uuid = list["books"][0]["id"].as_str().unwrap().parse().unwrap();
        let path = format!("/books/{book}");
        let page = format!("{path}/formats/CBZ/pages/1");
        let shown = app.get(&writer, &page).await.1;
        assert!(app.get_json(&writer, &path).await["formats"][0]["original_size"].is_null());
        sqlx::query(
            "UPDATE book_formats SET contents_key = object_key, cover_key = object_key, \
             text_key = 'older'",
        )
        .execute(&app.pool)
        .await
        .unwrap();
        let first = column(&app, book, "object_key").await;
        let first = first.as_str().unwrap().to_string();

        work(&app).await;
        let file = app.get_json(&writer, &path).await["formats"][0].clone();
        assert_eq!(file["original_size"], original.len());
        let (_, data) = app.get(&writer, &format!("{path}/formats/CBZ")).await;
        assert!(data.len() < original.len() && file["size"] == data.len());
        assert_eq!(
            column(&app, book, "sha256").await,
            hex::encode(Sha256::digest(&data))
        );
        assert_eq!(column(&app, book, "clean_result").await, "cleaned");
        let log = column(&app, book, "clean_log").await.to_string();
        assert!(
            log.contains("removed_junk") && log.contains("Thumbs.db"),
            "{log}"
        );
        assert!(super::super::images::same(
            &app.get(&writer, &page).await.1,
            &shown
        ));
        // What was read from the original is not read again.
        let key = column(&app, book, "object_key").await;
        assert_eq!(column(&app, book, "contents_key").await, key);
        assert_eq!(column(&app, book, "cover_key").await, key);
        assert_eq!(column(&app, book, "text_key").await, "older");

        // The original goes, but not from under those who are receiving it.
        discarded::remove(&app.pool, &app.store).await.unwrap();
        let export = Keep::new();
        the_grace_ends(&app).await;
        let before = app.stored_objects();
        assert!(app.store.load(&first).is_ok());
        drop(export);
        // Other tests can have an export running.
        for _ in 0..100 {
            the_grace_ends(&app).await;
            if app.stored_objects() < before {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(app.stored_objects(), before - 1);
        assert!(app.store.load(&first).is_err());

        // The original and the new file are both known.
        for data in [&original, &data] {
            let path = format!("/libraries/{library}/books");
            let (_, answer) = app.send_file(&writer, &path, "b.cbz", data).await;
            assert_eq!(answer["status"], "duplicate");
            let path = format!("/books/{book}/formats");
            let (_, answer) = app.send_file(&writer, &path, "b.cbz", data).await;
            assert_eq!(answer["status"], "unchanged");
        }

        // Another file is another story.
        let path = format!("/books/{book}/formats?replace=true");
        let other = zip(&[("1.png", &image(ImageFormat::Png, 9, 9))]);
        app.send_file(&writer, &path, "c.cbz", &other).await;
        for name in [
            "original_size",
            "original_sha256",
            "clean_result",
            "clean_log",
        ] {
            assert!(column(&app, book, name).await.is_null(), "{name}");
        }
        work(&app).await;
        assert!(!column(&app, book, "clean_result").await.is_null());
    }

    #[sqlx::test]
    async fn new_books_come_first_and_the_trash_is_cleaned_too(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let mut books = Vec::new();
        for (age, deleted) in [(3, false), (1, true), (2, false)] {
            let book = app.book(library, "CBZ", &comic(age)).await;
            sqlx::query(
                "UPDATE books SET added_at = now() - $2 * interval '1 day', \
                 deleted_at = CASE WHEN $3 THEN now() END WHERE id = $1",
            )
            .bind(book)
            .bind(age as i32)
            .bind(deleted)
            .execute(&app.pool)
            .await
            .unwrap();
            books.push(book);
        }
        let mut cleaner = Cleaner::new(app.pool.clone(), app.store.clone());
        for book in [books[1], books[2], books[0]] {
            assert!(column(&app, book, "clean_result").await.is_null());
            assert!(cleaner.next().await.unwrap());
            assert_eq!(column(&app, book, "clean_result").await, "cleaned");
        }
        assert!(!cleaner.next().await.unwrap());
    }

    #[sqlx::test]
    async fn files_that_cannot_be_cleaned_stay_and_say_why(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let damaged = app.book(library, "EPUB", b"PK nothing").await;
        let fatal = app.book(library, "CBZ", &comic(1)).await;
        let lost = app.book(library, "CBZ", &comic(2)).await;
        let paper = app.book(library, "PDF", b"%PDF-1.4").await;
        sqlx::query("UPDATE book_formats SET clean_tries = 3 WHERE book_id = $1")
            .bind(fatal)
            .execute(&app.pool)
            .await
            .unwrap();
        let key = column(&app, lost, "object_key").await;
        let content = app.store.load(key.as_str().unwrap()).unwrap();
        app.store.delete(key.as_str().unwrap()).unwrap();
        let before = column(&app, damaged, "object_key").await;

        work(&app).await;
        assert_eq!(column(&app, damaged, "clean_result").await, "damaged");
        assert_eq!(column(&app, damaged, "object_key").await, before);
        assert_eq!(column(&app, fatal, "clean_result").await, "interrupted");
        for untouched in [lost, paper] {
            assert!(column(&app, untouched, "clean_key").await.is_null());
            assert_eq!(column(&app, untouched, "clean_tries").await, json!(0));
        }

        // It waited for the storage.
        let key = app.store.store(&content).unwrap();
        sqlx::query("UPDATE book_formats SET object_key = $2 WHERE book_id = $1")
            .bind(lost)
            .bind(key)
            .execute(&app.pool)
            .await
            .unwrap();
        work(&app).await;
        assert_eq!(column(&app, lost, "clean_result").await, "cleaned");
    }

    #[sqlx::test]
    async fn a_file_replaced_meanwhile_is_not_overwritten(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "CBZ", &comic(1)).await;
        let mut cleaner = Cleaner::new(app.pool.clone(), app.store.clone());
        let job = Job {
            book_id: book,
            format: "CBZ".to_string(),
            object_key: "the former one".to_string(),
            clean_tries: 0,
            asked: false,
        };
        let before = column(&app, book, "object_key").await;
        let new = b"new".to_vec();
        cleaner
            .replace(&job, b"old", new, &Log::default())
            .await
            .unwrap();
        assert_eq!(column(&app, book, "object_key").await, before);
        assert_eq!(app.stored_objects(), 1);

        // Too many originals wait: the disk could be full.
        sqlx::query("INSERT INTO discarded_files (object_key, size) VALUES ('x', $1)")
            .bind(MAX_WAITING + 1)
            .execute(&app.pool)
            .await
            .unwrap();
        assert!(!cleaner.next().await.unwrap());
    }
}
