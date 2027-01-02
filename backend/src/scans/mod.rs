//! Pages that are only images: finds them, and has their text recognised by the server
//! itself, so that these books can be searched and completed like the others.
//!
//! `book_formats.scan_key` works as `text_key` (see `indexer.rs`). A file with such pages
//! has a row in `scans`, and one in `scan_pages` for each of them.

pub mod copies;
pub mod job;
pub mod judge;
pub mod layer;
pub mod paddle;
pub mod pages;
pub mod second;
pub mod straight;
pub mod tesseract;

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::text::{self, visible_chars, Passage};
use pages::Found;
use tesseract::{Line, Reading};

/// Whether the pages of the file `f` of the book `b` are still to be read, in SQL. It is
/// not the case without the program that reads them.
pub const AWAITED: &str = "(b.kind NOT IN ('comic', 'manga') AND EXISTS (SELECT FROM scans s, ocr_engines e \
     WHERE e.name = 'tesseract' AND s.book_id = f.book_id AND s.format = f.format AND s.state = 'waiting'))";

/// The same for the pages that tell what the book is. They are not waited for longer than
/// a day.
pub const ENDS_AWAITED: &str = "(b.kind NOT IN ('comic', 'manga') AND EXISTS (SELECT FROM scans s, ocr_engines e \
     WHERE e.name = 'tesseract' AND s.book_id = f.book_id AND s.format = f.format AND s.state = 'waiting' \
     AND NOT s.ends_read AND s.queued_at > now() - interval '1 day'))";

/// Below this, letters are often taken for others: it is not a text.
const MIN_CONFIDENCE: f32 = 50.0;

/// Keeps which pages are to be read, unless the file changed in the meantime.
pub async fn save(
    pool: &PgPool,
    book: Uuid,
    format: &str,
    object_key: &str,
    found: &[Found],
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    // A file that replaces another one is new too.
    let is_new: Option<bool> = sqlx::query_scalar(
        "SELECT f.scan_new OR f.scan_key IS NOT NULL FROM book_formats f \
         WHERE f.book_id = $1 AND f.format = $2 AND f.object_key = $3 FOR UPDATE",
    )
    .bind(book)
    .bind(format)
    .bind(object_key)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(is_new) = is_new else {
        return Ok(());
    };
    sqlx::query(
        "UPDATE book_formats SET scan_key = object_key, scan_new = true \
         WHERE book_id = $1 AND format = $2",
    )
    .bind(book)
    .bind(format)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM scans WHERE book_id = $1 AND format = $2")
        .bind(book)
        .bind(format)
        .execute(&mut *tx)
        .await?;
    if !found.is_empty() {
        sqlx::query(
            "INSERT INTO scans (book_id, format, state) \
             SELECT b.id, $2, CASE WHEN l.reads_scans AND $3 THEN 'waiting' ELSE 'left' END \
             FROM books b JOIN libraries l ON l.id = b.library_id WHERE b.id = $1",
        )
        .bind(book)
        .bind(format)
        .bind(is_new)
        .execute(&mut *tx)
        .await?;
        let total = found.len();
        let numbers: Vec<i32> = found.iter().map(|p| p.page).collect();
        let locations: Vec<String> = found.iter().map(|p| p.location.to_string()).collect();
        let sides: Vec<i32> = found.iter().map(|p| p.side).collect();
        let ends: Vec<bool> = (0..total).map(|i| pages::is_end(i, total)).collect();
        let garbled: Vec<bool> = found.iter().map(|p| p.is_garbled).collect();
        let pictures: Vec<bool> = found.iter().map(|p| p.may_be_picture).collect();
        sqlx::query(
            "INSERT INTO scan_pages (book_id, format, page, location, side, is_end, is_garbled, \
             may_be_picture) SELECT $1, $2, p.page, p.location::jsonb, p.side, p.is_end, \
             p.is_garbled, p.may_be_picture \
             FROM unnest($3::int[], $4::text[], $5::int[], $6::bool[], $7::bool[], $8::bool[]) \
             AS p (page, location, side, is_end, is_garbled, may_be_picture)",
        )
        .bind(book)
        .bind(format)
        .bind(numbers)
        .bind(locations)
        .bind(sides)
        .bind(ends)
        .bind(garbled)
        .bind(pictures)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Adds to the text of a file that of its pages that were read.
pub async fn merge(
    db: &mut PgConnection,
    book: Uuid,
    format: &str,
    passages: Vec<Passage>,
) -> sqlx::Result<Vec<Passage>> {
    type Read = (Json<Value>, bool, Json<Vec<Line>>);
    let read: Vec<Read> = sqlx::query_as(
        "SELECT p.location, p.is_garbled, p.words->'lines' FROM scan_pages p \
         JOIN book_formats f ON f.book_id = p.book_id AND f.format = p.format \
         WHERE p.book_id = $1 AND p.format = $2 AND f.scan_key = f.object_key \
         AND p.words IS NOT NULL AND p.confidence >= $3 ORDER BY p.page",
    )
    .bind(book)
    .bind(format)
    .bind(MIN_CONFIDENCE)
    .fetch_all(db)
    .await?;
    let read = read.into_iter().map(|(location, is_garbled, lines)| {
        let reading = Reading {
            lines: lines.0,
            ..Reading::default()
        };
        (text::lines(&reading.text(), &location.0), is_garbled)
    });
    Ok(combine(passages, read.collect()))
}

/// The place of a passage in the order of reading.
fn place(passage: &Passage) -> i64 {
    let location = &passage.location;
    let place = location["page"].as_i64().or(location["spine"].as_i64());
    place.unwrap_or_default()
}

/// Puts the pages that were read among the others. In a PDF, what is recognised replaces
/// a text that is garbled or much shorter, such as the stamp of a library.
fn combine(passages: Vec<Passage>, read: Vec<(Vec<Passage>, bool)>) -> Vec<Passage> {
    let length =
        |passages: &[Passage]| -> usize { passages.iter().map(|p| visible_chars(&p.text)).sum() };
    let mut own: HashMap<i64, usize> = HashMap::new();
    for passage in passages.iter().filter(|p| !p.recognised) {
        *own.entry(place(passage)).or_default() += visible_chars(&passage.text);
    }
    let mut replaced = HashSet::new();
    let mut all = Vec::new();
    for (page, is_garbled) in read {
        let Some(first) = page.first() else { continue };
        let is_pdf = first.location["page"].is_number();
        let own = own.get(&place(first)).copied().unwrap_or_default();
        if is_pdf && own > 0 {
            if !is_garbled && length(&page) < own * 2 {
                continue;
            }
            replaced.insert(place(first));
        }
        all.extend(page.into_iter().map(|passage| Passage {
            recognised: true,
            ..passage
        }));
    }
    let kept = passages.into_iter();
    let kept = kept.filter(|p| !p.recognised && !replaced.contains(&place(p)));
    let mut whole: Vec<Passage> = kept.chain(all).collect();
    whole.sort_by_key(place);
    whole
}

/// Reads the pages of these files, that were not or could not be. Those that were read
/// are only read again if asked. Returns how many files will be.
pub async fn start(db: &mut PgConnection, books: &[Uuid], again: bool) -> sqlx::Result<u64> {
    let started: Vec<(Uuid, String)> = sqlx::query_as(
        "UPDATE scans s SET state = 'waiting', by_hand = true, queued_at = clock_timestamp(), \
         ends_read = false, missing = NULL, language = CASE WHEN $2 THEN NULL ELSE language END \
         FROM books b WHERE b.id = s.book_id AND s.book_id = ANY($1) AND b.kind NOT IN ('comic', 'manga') \
         AND s.state <> 'waiting' AND ($2 OR s.state <> 'done' OR EXISTS ( \
           SELECT FROM scan_pages p WHERE p.book_id = s.book_id AND p.format = s.format \
           AND p.state = 'failed')) \
         RETURNING s.book_id, s.format",
    )
    .bind(books)
    .bind(again)
    .fetch_all(&mut *db)
    .await?;
    let (books, formats): (Vec<Uuid>, Vec<String>) = started.into_iter().unzip();
    // Their text stays until there is another one.
    sqlx::query(
        "UPDATE scan_pages p SET state = 'waiting', tries = 0 \
         FROM unnest($1::uuid[], $2::text[]) AS s (book_id, format) \
         WHERE p.book_id = s.book_id AND p.format = s.format \
         AND ($3 OR p.state = 'failed')",
    )
    .bind(&books)
    .bind(&formats)
    .bind(again)
    .execute(&mut *db)
    .await?;
    Ok(books.len() as u64)
}

/// What is known of the pages of a book that are only images, or null.
pub async fn describe(pool: &PgPool, book: Uuid) -> sqlx::Result<Value> {
    #[derive(sqlx::FromRow)]
    struct Scan {
        format: String,
        state: String,
        missing: Option<String>,
        pages: i64,
        read: i64,
        failed: i64,
        poor: i64,
        again: i64,
        can_again: bool,
        has_text: bool,
        languages: Vec<String>,
    }
    let scan: Option<Scan> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT s.format, s.state, s.missing, count(*) AS pages, \
         count(*) FILTER (WHERE p.state = 'read') AS read, \
         count(*) FILTER (WHERE p.state = 'failed') AS failed, \
         count(*) FILTER (WHERE p.is_poor AND NOT {second}) AS poor, \
         count(*) FILTER (WHERE {second}) AS again, \
         EXISTS (SELECT FROM ocr_engines WHERE name = 'pp-ocr') AS can_again, \
         COALESCE(bool_or(p.confidence >= 50), false) AS has_text, \
         COALESCE(array_agg(DISTINCT p.language) FILTER (WHERE p.state = 'read'), '{{}}') \
           AS languages \
         FROM scans s JOIN scan_pages p ON p.book_id = s.book_id AND p.format = s.format \
         JOIN books b ON b.id = s.book_id \
         JOIN book_formats f ON f.book_id = s.book_id AND f.format = s.format \
         WHERE s.book_id = $1 AND b.kind NOT IN ('comic', 'manga') AND f.scan_key = f.object_key \
         AND p.state <> 'picture' \
         GROUP BY s.book_id, s.format ORDER BY s.format LIMIT 1",
        second = second::AWAITED,
    )))
    .bind(book)
    .fetch_optional(pool)
    .await?;
    let can_read: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM ocr_engines WHERE name = 'tesseract')")
            .fetch_one(pool)
            .await?;
    let copy = match &scan {
        Some(_) => copies::describe(pool, book).await?,
        None => Value::Null,
    };
    Ok(scan.map_or(Value::Null, |scan| {
        json!({
            "format": scan.format,
            // `waiting`, `done`, `left`, `language` if `missing` is not installed, or
            // `unavailable` if the server cannot read images.
            "state": match scan.state.as_str() {
                "waiting" if !can_read => "unavailable",
                state => state,
            },
            "missing": scan.missing,
            "pages": scan.pages,
            "read": scan.read,
            "failed": scan.failed,
            // Pages that no engine reads well, and those that wait for a second reading.
            "poor": scan.poor,
            "again": scan.again,
            "can_again": scan.can_again,
            // The same PDF with text that can be selected.
            "copy": copy,
            "has_text": scan.has_text,
            "languages": scan.languages,
        })
    }))
}

/// Leaves the files that wait. What was read stays. Returns their number.
pub async fn stop(pool: &PgPool, library: Uuid) -> sqlx::Result<u64> {
    let stopped: Vec<(Uuid, String, bool)> = sqlx::query_as(
        "UPDATE scans s SET state = 'left' FROM books b \
         WHERE b.id = s.book_id AND b.library_id = $1 AND s.state = 'waiting' \
         RETURNING s.book_id, s.format, EXISTS (SELECT FROM scan_pages p \
           WHERE p.book_id = s.book_id AND p.format = s.format AND p.words IS NOT NULL)",
    )
    .bind(library)
    .fetch_all(pool)
    .await?;
    // The search gets pages by groups: those of the last one too.
    for (book, format, _) in stopped.iter().filter(|(.., has_pages)| *has_pages) {
        let mut tx = pool.begin().await?;
        crate::passages::refresh(&mut tx, *book, format).await?;
        tx.commit().await?;
    }
    Ok(stopped.len() as u64 + second::stop(pool, library).await?)
}

#[cfg(test)]
mod copies_tests;
/// Locks a file before its pages, as everywhere.
async fn lock(db: &mut sqlx::PgConnection, book: uuid::Uuid, format: &str) -> sqlx::Result<()> {
    sqlx::query("SELECT FROM book_formats WHERE book_id = $1 AND format = $2 FOR UPDATE")
        .bind(book)
        .bind(format)
        .execute(db)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests;
