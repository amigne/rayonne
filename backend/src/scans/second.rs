//! Reads again with PP-OCR the pages that Tesseract could not read well, once no page
//! waits for a first reading, and keeps the better text of each page.

use std::collections::HashSet;
use std::sync::Arc;

use anyhow::Result;
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::job::{Reader, BATCH, GROUP};
use super::judge::Words;
use super::paddle::{self, Paddle};
use super::pages;
use super::straight::{self, Grey};
use super::tesseract::Reading;
use crate::apart;
use crate::content::Content;
use crate::db::Tries;
use crate::passages;
use crate::poppler::PdfError;
use crate::reading_copies::{JOIN, KEY};

/// Whether the page `p` waits for a second reading, in SQL. Not without the engine.
pub const AWAITED: &str = "(p.state = 'read' AND (p.is_doubtful OR p.second_asked) \
     AND p.second_tries < 3 AND EXISTS (SELECT FROM ocr_engines e WHERE e.name = 'pp-ocr' \
       AND p.second_version IS DISTINCT FROM e.version \
       AND string_to_array(p.language, '+') <@ e.languages))";

#[derive(sqlx::FromRow)]
struct Job {
    book_id: Uuid,
    format: String,
    object_key: String,
    read_key: String,
}

#[derive(sqlx::FromRow)]
struct Page {
    page: i32,
    side: i32,
    is_end: bool,
    language: String,
    words: Json<Reading>,
}

/// The words of the last languages that were needed.
pub struct Known {
    languages: String,
    /// None if they cannot be known.
    words: Option<Arc<Words>>,
}

/// Tells the server whether pages can be read again.
pub async fn tell(pool: &PgPool, paddle: Option<&Paddle>) -> sqlx::Result<()> {
    if paddle.is_none() {
        sqlx::query("DELETE FROM ocr_engines WHERE name = $1")
            .bind(paddle::NAME)
            .execute(pool)
            .await?;
        return Ok(());
    }
    // What the last version could not read, this one may.
    sqlx::query(
        "UPDATE scan_pages SET second_tries = 0 WHERE second_tries > 0 \
         AND NOT EXISTS (SELECT FROM ocr_engines WHERE name = $1 AND version = $2)",
    )
    .bind(paddle::NAME)
    .bind(paddle::VERSION)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO ocr_engines (name, version, languages) VALUES ($1, $2, $3) \
         ON CONFLICT (name) DO UPDATE SET version = $2, languages = $3",
    )
    .bind(paddle::NAME)
    .bind(paddle::VERSION)
    .bind(&paddle::LANGUAGES[..])
    .execute(pool)
    .await?;
    Ok(())
}

/// Has these books read again, whatever their first reading gave. Returns their number.
pub async fn start(db: &mut PgConnection, books: &[Uuid]) -> sqlx::Result<u64> {
    let count: i64 = sqlx::query_scalar(
        "WITH asked AS (UPDATE scan_pages p SET second_asked = true, second_tries = 0, \
           second_version = NULL FROM scans s JOIN books b ON b.id = s.book_id, ocr_engines e \
           WHERE s.book_id = p.book_id AND s.format = p.format AND s.state = 'done' \
           AND s.book_id = ANY($1) AND b.kind NOT IN ('comic', 'manga') AND p.state = 'read' \
           AND e.name = $2 AND string_to_array(p.language, '+') <@ e.languages \
           RETURNING p.book_id) SELECT count(DISTINCT book_id) FROM asked",
    )
    .bind(books)
    .bind(paddle::NAME)
    .fetch_one(db)
    .await?;
    Ok(count as u64)
}

/// Leaves the pages that wait, until someone asks for them. Returns the number of books.
pub async fn stop(pool: &PgPool, library: Uuid) -> sqlx::Result<u64> {
    let query = format!(
        "WITH left_out AS (UPDATE scan_pages p SET second_asked = false, second_version = e.version \
           FROM books b, ocr_engines e WHERE b.id = p.book_id AND b.library_id = $1 \
           AND e.name = $2 AND {AWAITED} RETURNING p.book_id, p.format) \
         SELECT DISTINCT book_id, format FROM left_out ORDER BY 1, 2"
    );
    // Many pages at once, some of which are being read.
    let mut tries = Tries::default();
    let files: Vec<(Uuid, String)> = loop {
        let files = sqlx::query_as(sqlx::AssertSqlSafe(query.as_str()));
        match files.bind(library).bind(paddle::NAME).fetch_all(pool).await {
            Err(e) if tries.again(&e) => {}
            files => break files?,
        }
    };
    // The search gets the pages by groups: those of the last one too.
    for (book, format) in &files {
        let mut tx = pool.begin().await?;
        if has_text(&mut tx, *book, format).await? {
            give_text(&mut tx, *book, format).await?;
        }
        tx.commit().await?;
    }
    let books: HashSet<&Uuid> = files.iter().map(|(book, _)| book).collect();
    Ok(books.len() as u64)
}

/// Whether the search has the text of this file, which is then locked.
async fn has_text(db: &mut PgConnection, book: Uuid, format: &str) -> sqlx::Result<bool> {
    let has_text: Option<bool> = sqlx::query_scalar(
        "SELECT text_key IS NOT DISTINCT FROM object_key FROM book_formats \
         WHERE book_id = $1 AND format = $2 AND scan_key = object_key FOR UPDATE",
    )
    .bind(book)
    .bind(format)
    .fetch_optional(db)
    .await?;
    Ok(has_text == Some(true))
}

/// Gives the search what was read since the last time.
async fn give_text(db: &mut PgConnection, book: Uuid, format: &str) -> sqlx::Result<()> {
    let is_behind: Option<bool> = sqlx::query_scalar(
        "UPDATE scans s SET is_behind = false FROM scans old \
         WHERE old.book_id = s.book_id AND old.format = s.format \
         AND s.book_id = $1 AND s.format = $2 RETURNING old.is_behind",
    )
    .bind(book)
    .bind(format)
    .fetch_optional(&mut *db)
    .await?;
    if is_behind == Some(true) {
        passages::refresh(db, book, format).await?;
    }
    Ok(())
}

impl Reader {
    /// The words that exist in these languages, such as `fra+eng`.
    pub(super) async fn words(&mut self, languages: &str) -> Option<Arc<Words>> {
        let known = self.known.as_ref().filter(|k| k.languages == languages);
        if let Some(known) = known {
            return known.words.clone();
        }
        let data = self.engine.as_ref().map(|engine| engine.data.clone())?;
        let words = Words::load(&data, languages).await.map(Arc::new);
        self.known = Some(Known {
            languages: languages.to_string(),
            words: words.clone(),
        });
        words
    }

    /// Reads a few pages of one file again. Returns false if there is none.
    pub async fn next_second(&mut self) -> Result<bool> {
        let Some(paddle) = self.paddle.clone() else {
            return Ok(false);
        };
        // First what someone waits for.
        let job: Option<Job> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT s.book_id, s.format, f.object_key, {KEY} AS read_key \
             FROM scans s JOIN book_formats f ON f.book_id = s.book_id AND f.format = s.format {JOIN} \
             JOIN books b ON b.id = s.book_id, \
             LATERAL (SELECT bool_or(p.second_asked) AS asked FROM scan_pages p \
               WHERE p.book_id = s.book_id AND p.format = s.format AND {AWAITED}) p \
             WHERE s.state = 'done' AND p.asked IS NOT NULL AND b.deleted_at IS NULL \
             AND b.kind NOT IN ('comic', 'manga') AND f.scan_key = f.object_key AND f.object_key <> ALL($1) \
             ORDER BY p.asked DESC, s.queued_at, s.book_id LIMIT 1"
        )))
        .bind(&self.unavailable)
        .fetch_optional(&self.pool)
        .await?;
        let Some(job) = job else {
            return Ok(false);
        };
        let pages: Vec<Page> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT page, side, is_end, language, words FROM scan_pages p \
             WHERE book_id = $1 AND format = $2 AND {AWAITED} \
             ORDER BY is_end DESC, page LIMIT $3"
        )))
        .bind(job.book_id)
        .bind(&job.format)
        .bind(BATCH as i64)
        .fetch_all(&self.pool)
        .await?;
        let numbers: Vec<i32> = pages.iter().map(|p| p.page).collect();
        // Before they are read, in case the process does not survive them.
        self.count_second(&job, &numbers, 1).await?;
        let file = match self.file(&job.read_key).await? {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!(book = %job.book_id, error = %format!("{e:#}"), "file unavailable");
                self.unavailable.push(job.object_key.clone());
                self.count_second(&job, &numbers, -1).await?;
                return Ok(true);
            }
        };
        for page in pages {
            match read(&paddle, &job, &file, &page).await {
                Ok(second) => {
                    let words = self.words(&page.language).await;
                    self.keep(&job, &page, second, words.as_deref()).await?;
                }
                Err(e) => {
                    if e.is_passing() {
                        self.unavailable.push(job.object_key.clone());
                    }
                    tracing::warn!(book = %job.book_id, page = page.page, error = ?e, "page not read again");
                }
            }
        }
        self.finish(&job).await?;
        Ok(true)
    }

    async fn count_second(&self, job: &Job, pages: &[i32], change: i16) -> Result<()> {
        sqlx::query(
            "UPDATE scan_pages SET second_tries = second_tries + $4 \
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

    /// Keeps the better of the two readings of a page.
    async fn keep(
        &self,
        job: &Job,
        page: &Page,
        second: Reading,
        words: Option<&Words>,
    ) -> Result<()> {
        let first = &page.words.0;
        let is_better = match words {
            Some(words) => words.prefers(first, &second),
            // Only when the first one is worth nothing.
            None => first.confidence() < super::MIN_CONFIDENCE && second.confidence() >= 80.0,
        };
        let kept = if is_better { &second } else { first };
        let is_poor = words.is_some_and(|words| words.share(kept).is_poor());
        let mut tx = self.pool.begin().await?;
        super::lock(&mut tx, job.book_id, &job.format).await?;
        // Not if the file was replaced, or the page read by the other engine, meanwhile.
        let is_same = sqlx::query(
            "UPDATE scan_pages p SET second_version = $4, second_asked = false, is_poor = $5 \
             FROM book_formats f WHERE f.book_id = p.book_id AND f.format = p.format \
             AND f.scan_key = f.object_key AND f.object_key = $6 AND p.state = 'read' \
             AND p.words = $7 AND p.book_id = $1 AND p.format = $2 AND p.page = $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(page.page)
        .bind(paddle::VERSION)
        .bind(is_poor)
        .bind(&job.object_key)
        .bind(&page.words)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        if is_same && is_better {
            sqlx::query(
                "UPDATE scan_pages SET engine = $4, engine_version = $5, confidence = $6, \
                 words = $7 WHERE book_id = $1 AND format = $2 AND page = $3",
            )
            .bind(job.book_id)
            .bind(&job.format)
            .bind(page.page)
            .bind(paddle::NAME)
            .bind(paddle::VERSION)
            .bind(second.confidence())
            .bind(Json(&second))
            .execute(&mut *tx)
            .await?;
            sqlx::query("UPDATE scans SET is_behind = true, changes = changes + 1 WHERE book_id = $1 AND format = $2")
                .bind(job.book_id)
                .bind(&job.format)
                .execute(&mut *tx)
                .await?;
            if page.is_end {
                // The number may be there, if none was found. The sources are not asked again.
                sqlx::query(
                    "UPDATE book_formats f SET isbn_key = NULL FROM books b \
                     WHERE b.id = f.book_id AND f.book_id = $1 AND f.format = $2 \
                     AND COALESCE(b.isbn, '') = ''",
                )
                .bind(job.book_id)
                .bind(&job.format)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// Gives the new text to the search at the end, and from time to time before.
    async fn finish(&self, job: &Job) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let has_text = has_text(&mut tx, job.book_id, &job.format).await?;
        let (waiting, ends): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT count(*), count(*) FILTER (WHERE is_end) FROM scan_pages p \
             WHERE book_id = $1 AND format = $2 AND {AWAITED}"
        )))
        .bind(job.book_id)
        .bind(&job.format)
        .fetch_one(&mut *tx)
        .await?;
        let is_time = ends == 0 && waiting % GROUP < BATCH as i64;
        if has_text && is_time {
            give_text(&mut tx, job.book_id, &job.format).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

async fn read(
    paddle: &Paddle,
    job: &Job,
    file: &Content,
    page: &Page,
) -> Result<Reading, PdfError> {
    let image = if job.format != "PDF" {
        let wanted = vec![(page.page, page.side)];
        let mut images = apart::pictures(file, wanted)
            .await
            .map_err(PdfError::File)?;
        images.remove(0).map_err(PdfError::File)?
    } else {
        pages::draw(file, page.page, page.side).await?
    };
    let (image, angle) = straightened(image).await.map_err(PdfError::File)?;
    let reading = paddle.read(&image.to_pnm()).await?;
    Ok(Reading { angle, ..reading })
}

/// The image that is read, and by how much it was turned.
pub(super) async fn straightened(image: Vec<u8>) -> Result<(Grey, f32)> {
    let work = move || Grey::parse(&image).map(|page| straight::correct(&page));
    tokio::task::spawn_blocking(work).await?
}
