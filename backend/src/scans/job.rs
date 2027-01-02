//! Reads the pages that are images, a few at a time, after everything else about a book
//! that does not need them.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use futures_util::{stream, StreamExt};
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::paddle::Paddle;
use super::second::{self, straightened, Known};
use super::tesseract::{self, Engine, Reading};
use super::{pages, straight};
use crate::apart;
use crate::content::Content;
use crate::passages;
use crate::poppler::PdfError;
use crate::reading_copies::{JOIN, KEY};
use crate::storage::EncryptedStore;
use crate::text::visible_chars;

const POLL: Duration = Duration::from_secs(10);
/// How long to leave files alone after a problem that is not theirs.
const RETRY: Duration = Duration::from_secs(600);
/// Pages for one reading of the file, for each page read at once.
pub(super) const BATCH: usize = 4;
const MAX_TRIES: i16 = 3;
/// Languages used together: each one takes more time.
const MAX_LANGUAGES: usize = 3;
/// The search gets the new pages by groups, since it takes the whole text of the file.
pub(super) const GROUP: i64 = 40;

pub struct Reader {
    pub(super) pool: PgPool,
    pub(super) store: Arc<EncryptedStore>,
    pub(super) engine: Option<Engine>,
    pub(super) paddle: Option<Paddle>,
    pub(super) known: Option<Known>,
    at_once: usize,
    /// Objects that could not be read from storage.
    pub(super) unavailable: Vec<String>,
    /// The last one that was read, since a file is read a few pages at a time.
    last: Option<(String, Content)>,
}

#[derive(sqlx::FromRow)]
struct Job {
    book_id: Uuid,
    format: String,
    object_key: String,
    read_key: String,
    language: Option<String>,
    /// Codes of the languages of the record.
    codes: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct Page {
    page: i32,
    side: i32,
    may_be_picture: bool,
}

enum Outcome {
    /// With whether another engine may do better.
    Read(Reading, bool),
    /// An illustration.
    Picture,
    Failed,
    /// Because of the system: it may work later.
    NotNow,
}

/// Which language to read a book in.
enum Choice {
    Known(String),
    /// Nothing tells it yet.
    Unknown,
    Missing(String),
}

impl Reader {
    pub fn new(pool: PgPool, store: Arc<EncryptedStore>) -> Self {
        let at_once = std::env::var("RAYONNE_OCR_PAGES").ok();
        let at_once = at_once.and_then(|n| n.parse().ok()).unwrap_or(1);
        Self {
            pool,
            store,
            engine: None,
            paddle: None,
            known: None,
            at_once: usize::clamp(at_once, 1, 64),
            unavailable: Vec::new(),
            last: None,
        }
    }

    /// Runs for as long as the server.
    pub async fn run(mut self) {
        loop {
            let retry = tokio::time::Instant::now() + RETRY;
            self.unavailable.clear();
            if let Err(e) = self.look_for_engine().await {
                tracing::error!(error = %format!("{e:#}"), "looking for Tesseract");
            }
            while tokio::time::Instant::now() < retry {
                match self.next().await {
                    Ok(true) => continue,
                    Ok(false) => match self.next_second().await {
                        // New pages go first.
                        Ok(true) => continue,
                        // Nothing waits any more.
                        Ok(false) => self.last = None,
                        Err(e) => {
                            tracing::error!(error = %format!("{e:#}"), "reading scans again");
                        }
                    },
                    Err(e) => tracing::error!(error = %format!("{e:#}"), "reading scans"),
                }
                tokio::time::sleep(POLL).await;
            }
        }
    }

    /// Tells the server what is installed, and takes back the books whose language now is.
    pub async fn look_for_engine(&mut self) -> Result<()> {
        let engine = tesseract::installed().await;
        match (&self.engine, &engine) {
            (Some(_), None) => tracing::warn!("Tesseract is gone: scans are not read any more"),
            (None, Some(new)) => {
                tracing::info!(version = new.version, languages = ?new.languages, "scans are read");
            }
            _ => {}
        }
        self.engine = engine;
        self.known = None;
        let paddle = tokio::task::spawn_blocking(Paddle::installed).await?;
        // The first reading comes from the other one.
        self.paddle = paddle.filter(|_| self.engine.is_some());
        second::tell(&self.pool, self.paddle.as_ref()).await?;
        let Some(engine) = &self.engine else {
            sqlx::query("DELETE FROM ocr_engines WHERE name = $1")
                .bind(tesseract::NAME)
                .execute(&self.pool)
                .await?;
            return Ok(());
        };
        let languages: Vec<&str> = engine.reads().collect();
        sqlx::query(
            "INSERT INTO ocr_engines (name, version, languages) VALUES ($1, $2, $3) \
             ON CONFLICT (name) DO UPDATE SET version = $2, languages = $3",
        )
        .bind(tesseract::NAME)
        .bind(&engine.version)
        .bind(languages)
        .execute(&self.pool)
        .await?;
        // Reading them again only to leave them again would take the place of others.
        let left: Vec<(Uuid, String, String, Vec<String>)> = sqlx::query_as(
            "SELECT s.book_id, s.format, COALESCE(s.missing, ''), \
             ARRAY(SELECT l.code FROM book_languages bl JOIN languages l ON l.id = bl.language_id \
               WHERE bl.book_id = s.book_id ORDER BY bl.position) \
             FROM scans s WHERE s.state = 'language'",
        )
        .fetch_all(&self.pool)
        .await?;
        for (book, format, missing, codes) in left {
            let is_known = match choose(engine, &codes, None) {
                Choice::Known(_) => true,
                Choice::Unknown => engine.has(tesseract::names(&missing)),
                Choice::Missing(code) => code != missing,
            };
            if is_known {
                sqlx::query(
                    "UPDATE scans SET state = 'waiting' \
                     WHERE book_id = $1 AND format = $2 AND state = 'language'",
                )
                .bind(book)
                .bind(format)
                .execute(&self.pool)
                .await?;
            }
        }
        Ok(())
    }

    /// The file of this object.
    pub(super) async fn file(&mut self, key: &str) -> Result<Result<Content>> {
        if let Some((_, file)) = self.last.as_ref().filter(|(last, _)| last == key) {
            return Ok(Ok(file.clone()));
        }
        // Before the next one is there too.
        self.last = None;
        let (store, object) = (self.store.clone(), key.to_string());
        let file = tokio::task::spawn_blocking(move || store.whole(&object)).await?;
        if let Ok(file) = &file {
            self.last = Some((key.to_string(), file.clone()));
        }
        Ok(file)
    }

    /// Reads a few pages of one file. Returns false if there is none.
    pub async fn next(&mut self) -> Result<bool> {
        let Some(engine) = self.engine.clone() else {
            return Ok(false);
        };
        let job: Option<Job> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT s.book_id, s.format, f.object_key, {KEY} AS read_key, s.language, \
             ARRAY(SELECT l.code FROM book_languages bl JOIN languages l ON l.id = bl.language_id \
               WHERE bl.book_id = b.id ORDER BY bl.position) AS codes \
             FROM scans s JOIN book_formats f ON f.book_id = s.book_id AND f.format = s.format \
             {JOIN} JOIN books b ON b.id = s.book_id \
             WHERE s.state = 'waiting' AND b.deleted_at IS NULL AND b.kind NOT IN ('comic', 'manga') \
             AND f.scan_key = f.object_key AND f.object_key <> ALL($1) \
             AND (f.format <> 'EPUB' OR f.clean_key = f.object_key \
               OR s.queued_at < now() - interval '1 day') \
             ORDER BY s.by_hand, s.ends_read, s.queued_at, s.book_id LIMIT 1"
        )))
        .bind(&self.unavailable)
        .fetch_optional(&self.pool)
        .await?;
        let Some(job) = job else {
            return Ok(false);
        };
        let language = match choose(&engine, &job.codes, job.language.as_deref()) {
            Choice::Missing(code) => {
                self.miss(&job, &code).await?;
                return Ok(true);
            }
            Choice::Known(language) => Some(language),
            Choice::Unknown => None,
        };

        let pages: Vec<Page> = sqlx::query_as(
            "SELECT page, side, may_be_picture FROM scan_pages \
             WHERE book_id = $1 AND format = $2 AND state = 'waiting' AND tries < $4 \
             ORDER BY is_end DESC, page LIMIT $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind((BATCH * self.at_once) as i64)
        .bind(MAX_TRIES)
        .fetch_all(&self.pool)
        .await?;
        let numbers: Vec<i32> = pages.iter().map(|p| p.page).collect();
        // Before they are read, in case the process does not survive them.
        self.count_try(&job, &numbers, 1).await?;
        let file = match self.file(&job.read_key).await? {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!(book = %job.book_id, error = %format!("{e:#}"), "file unavailable");
                self.unavailable.push(job.object_key.clone());
                self.count_try(&job, &numbers, -1).await?;
                return Ok(true);
            }
        };
        let used = language
            .clone()
            .unwrap_or_else(|| usual(&engine).to_string());
        let outcomes = self.read(&engine, &job, file, &pages, &used).await?;
        if outcomes.iter().any(|o| matches!(o, Outcome::NotNow)) {
            // Its tries would be used up at once.
            self.unavailable.push(job.object_key.clone());
        }

        let mut known = language;
        if known.is_none() {
            match guess(&outcomes) {
                Some(code) if tesseract::names(code) == used => known = Some(used.clone()),
                Some(code) if engine.has(tesseract::names(code)) => {
                    // The same pages again, in their language.
                    let name = tesseract::names(code);
                    self.count_try(&job, &numbers, -1).await?;
                    sqlx::query(
                        "UPDATE scans SET language = $3 WHERE book_id = $1 AND format = $2",
                    )
                    .bind(job.book_id)
                    .bind(&job.format)
                    .bind(name)
                    .execute(&self.pool)
                    .await?;
                    return Ok(true);
                }
                Some(code) => {
                    self.count_try(&job, &numbers, -1).await?;
                    self.miss(&job, code).await?;
                    return Ok(true);
                }
                None => {}
            }
        }
        let read: Vec<(i32, Outcome)> = numbers.into_iter().zip(outcomes).collect();
        self.save(&engine, &job, known.as_deref(), &used, read)
            .await?;
        Ok(true)
    }

    async fn count_try(&self, job: &Job, pages: &[i32], change: i16) -> Result<()> {
        sqlx::query(
            "UPDATE scan_pages SET tries = tries + $4 \
             WHERE book_id = $1 AND format = $2 AND page = ANY($3)",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(pages)
        .bind(change)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Leaves a file until its language is installed.
    async fn miss(&self, job: &Job, code: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        super::lock(&mut tx, job.book_id, &job.format).await?;
        sqlx::query(
            "UPDATE scans SET state = 'language', missing = $3, language = NULL \
             WHERE book_id = $1 AND format = $2 AND state = 'waiting'",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(code)
        .execute(&mut *tx)
        .await?;
        if self.done(&mut tx, job).await?.count > 0 {
            // The search gets pages by groups: those of the last one too.
            passages::refresh(&mut tx, job.book_id, &job.format).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn read(
        &self,
        engine: &Engine,
        job: &Job,
        file: Content,
        pages: &[Page],
        language: &str,
    ) -> Result<Vec<Outcome>> {
        let mut drawn: Vec<Option<Result<Vec<u8>, PdfError>>> = Vec::new();
        if job.format != "PDF" {
            // An answer cannot hold many of them.
            for pages in pages.chunks(BATCH) {
                let wanted: Vec<(i32, i32)> = pages.iter().map(|p| (p.page, p.side)).collect();
                // The archive cannot always be read.
                match apart::pictures(&file, wanted).await {
                    Ok(images) => drawn.extend(
                        images
                            .into_iter()
                            .map(|image| Some(image.map_err(PdfError::File))),
                    ),
                    Err(e) => {
                        let is_passing = e.is::<std::io::Error>();
                        let failed = || match is_passing {
                            true => std::io::Error::other("no pictures").into(),
                            false => anyhow!("no pictures"),
                        };
                        tracing::warn!(book = %job.book_id, error = %format!("{e:#}"), "no pictures");
                        drawn.extend(pages.iter().map(|_| Some(Err(PdfError::File(failed())))));
                    }
                }
            }
        } else {
            drawn.resize_with(pages.len(), || None);
        }
        let work = pages.iter().zip(drawn).map(|(page, image)| {
            let file = &file;
            async move {
                let image = match image {
                    Some(image) => image?,
                    None => pages::draw(file, page.page, page.side).await?,
                };
                let is_page = pages::looks_like_page(&image);
                if page.may_be_picture && !is_page {
                    return Ok(Outcome::Picture);
                }
                let (image, angle) = straightened(image).await.map_err(PdfError::File)?;
                let reading = engine.read(&image.to_pnm(), language).await?;
                let reading = Reading { angle, ..reading };
                // An illustration may have a few words.
                let has_words = is_page || reading.lines.len() > 5;
                let outcome = tokio::task::spawn_blocking(move || {
                    let is_doubtful =
                        has_words && straight::is_doubtful(&reading, &straight::letters(&image));
                    Outcome::Read(reading, is_doubtful)
                });
                outcome.await.map_err(|e| PdfError::File(e.into()))
            }
        });
        let work: Vec<_> = work.collect();
        let outcomes: Vec<_> = stream::iter(work).buffered(self.at_once).collect().await;
        let outcomes = outcomes.into_iter().zip(pages).map(|(outcome, page)| {
            outcome.unwrap_or_else(|e| {
                tracing::warn!(book = %job.book_id, page = page.page, error = ?e, "page not read");
                match e.is_passing() {
                    true => Outcome::NotNow,
                    false => Outcome::Failed,
                }
            })
        });
        Ok(outcomes.collect())
    }

    async fn save(
        &mut self,
        engine: &Engine,
        job: &Job,
        known: Option<&str>,
        used: &str,
        read: Vec<(i32, Outcome)>,
    ) -> Result<()> {
        let is_text = |o: &(i32, Outcome)| matches!(o.1, Outcome::Read(..));
        let words = match read.iter().any(is_text) {
            true => self.words(used).await,
            false => None,
        };
        let mut tx = self.pool.begin().await?;
        // Not if the file was replaced or deleted in the meantime.
        let has_text: Option<bool> = sqlx::query_scalar(
            "SELECT text_key IS NOT DISTINCT FROM object_key FROM book_formats \
             WHERE book_id = $1 AND format = $2 AND scan_key = object_key \
             AND object_key = $3 \
             AND EXISTS (SELECT FROM scans s WHERE s.book_id = $1 AND s.format = $2 \
               AND s.state = 'waiting') FOR UPDATE",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(has_text) = has_text else {
            return Ok(());
        };
        let before = self.done(&mut tx, job).await?;
        for (page, outcome) in read {
            let (state, reading, is_doubtful) = match outcome {
                Outcome::Read(reading, is_doubtful) => ("read", Some(reading), is_doubtful),
                Outcome::Picture => ("picture", None, false),
                Outcome::Failed | Outcome::NotNow => continue,
            };
            let share = words.as_ref().zip(reading.as_ref());
            let share = share.map(|(words, reading)| words.share(reading));
            // The engine can be sure of words that do not exist. A few lines are no text.
            let has_lines = reading.as_ref().is_some_and(|r| r.lines.len() > 5);
            let is_poor = (is_doubtful || has_lines) && share.is_some_and(|share| share.is_poor());
            let is_doubtful = is_doubtful || is_poor;
            sqlx::query(
                "UPDATE scan_pages SET state = $4, engine = $5, engine_version = $6, \
                 language = $7, confidence = $8, words = $9, is_doubtful = $10, is_poor = $11, \
                 second_asked = false, second_tries = 0, second_version = NULL \
                 WHERE book_id = $1 AND format = $2 AND page = $3",
            )
            .bind(job.book_id)
            .bind(&job.format)
            .bind(page)
            .bind(state)
            .bind(tesseract::NAME)
            .bind(&engine.version)
            .bind(used)
            .bind(reading.as_ref().map(Reading::confidence))
            .bind(reading.map(Json))
            .bind(is_doubtful)
            .bind(is_poor)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            "UPDATE scan_pages SET state = 'failed' WHERE book_id = $1 AND format = $2 \
             AND state = 'waiting' AND tries >= $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(MAX_TRIES)
        .execute(&mut *tx)
        .await?;
        let after = self.done(&mut tx, job).await?;
        sqlx::query(
            "UPDATE scans SET ends_read = $3, state = CASE WHEN $4 THEN 'done' ELSE state END, \
             missing = NULL, language = COALESCE($5, CASE WHEN $3 THEN $6 END), \
             changes = changes + 1 \
             WHERE book_id = $1 AND format = $2",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(after.ends)
        .bind(after.all)
        .bind(known)
        .bind(used)
        .execute(&mut *tx)
        .await?;
        let is_told = after.ends && !before.ends;
        if has_text && (is_told || after.all || before.count / GROUP != after.count / GROUP) {
            passages::refresh(&mut tx, job.book_id, &job.format).await?;
        }
        sqlx::query(
            "UPDATE book_formats SET isbn_key = CASE WHEN $3 THEN NULL ELSE isbn_key END, \
             pages_key = CASE WHEN $4 AND format = 'EPUB' THEN NULL ELSE pages_key END \
             WHERE book_id = $1 AND format = $2",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(is_told)
        .bind(after.all)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn done(&self, db: &mut PgConnection, job: &Job) -> sqlx::Result<Done> {
        sqlx::query_as(
            "SELECT count(*) FILTER (WHERE state <> 'waiting') AS count, \
             count(*) FILTER (WHERE state = 'waiting' AND is_end) = 0 AS ends, \
             count(*) FILTER (WHERE state = 'waiting') = 0 AS all \
             FROM scan_pages WHERE book_id = $1 AND format = $2",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .fetch_one(db)
        .await
    }
}

/// Which pages do not wait any more.
#[derive(sqlx::FromRow)]
struct Done {
    count: i64,
    ends: bool,
    all: bool,
}

/// The languages of the record win over what the pages told.
fn choose(engine: &Engine, codes: &[String], told: Option<&str>) -> Choice {
    let Some(first) = codes.first() else {
        let Some(told) = told else {
            return Choice::Unknown;
        };
        // One of them may have been removed since.
        let gone = told.split('+').find(|name| !engine.has(name));
        return match gone {
            Some(gone) => Choice::Missing(gone.to_string()),
            None => Choice::Known(told.to_string()),
        };
    };
    let mut names: Vec<&str> = Vec::new();
    for name in codes.iter().map(|code| tesseract::names(code)) {
        if engine.has(name) && !names.contains(&name) {
            names.push(name);
        }
    }
    names.truncate(MAX_LANGUAGES);
    match names.is_empty() {
        true => Choice::Missing(first.clone()),
        false => Choice::Known(names.join("+")),
    }
}

/// The language to begin with: English has nearly all the letters of the others.
fn usual(engine: &Engine) -> &str {
    match engine.has("eng") {
        true => "eng",
        false => engine.reads().next().unwrap_or("eng"),
    }
}

/// The code of the language of what was read, if it is long and clear enough.
fn guess(outcomes: &[Outcome]) -> Option<&'static str> {
    let text: String = outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::Read(reading, _) if reading.confidence() >= 60.0 => Some(reading.text()),
            _ => None,
        })
        .collect();
    if visible_chars(&text) < 200 {
        return None;
    }
    let found = whatlang::detect(&text)?;
    found.is_reliable().then(|| found.lang().code())
}
