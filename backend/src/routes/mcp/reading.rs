//! The text of documents, in parts that an assistant can hold.

use serde_json::{json, Value};
use sqlx::types::Json as Jsonb;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::AppError;
use crate::routes::{contents, AppState};

/// Characters of an answer, when nothing else is asked.
pub const USUAL_CHARS: usize = 12_000;
pub const MAX_CHARS: usize = 40_000;

/// Where to read. Everything can be combined with `from`, to go on.
#[derive(Default)]
pub struct Wanted {
    pub format: Option<String>,
    /// Its place in the list of chapters.
    pub chapter: Option<usize>,
    pub first_page: Option<i64>,
    pub last_page: Option<i64>,
    /// The position of the passage to start with.
    pub from: Option<i32>,
    pub max_chars: Option<usize>,
}

#[derive(sqlx::FromRow)]
struct Passage {
    position: i32,
    location: Jsonb<Value>,
    content: String,
    recognised: bool,
}

/// Files are read in this order: the text of an EPUB is the best.
pub fn order(format: &str) -> usize {
    let known = ["EPUB", "PDF"].iter().position(|known| *known == format);
    known.unwrap_or(2)
}

/// Where something is in a file, in its order.
fn place(location: &Value) -> (i64, i64) {
    let number = |name: &str| location[name].as_i64();
    match number("page") {
        Some(page) => (page, 0),
        None => (number("spine").unwrap_or(0), number("offset").unwrap_or(0)),
    }
}

/// The file whose text is read: the one asked, or else the best one that has a text.
async fn choose(state: &AppState, book: Uuid, format: Option<&str>) -> Result<String, AppError> {
    let mut files: Vec<(String, bool, bool)> = sqlx::query_as(
        // Never the text of a file that was replaced since.
        "SELECT f.format, f.text_key IS NOT DISTINCT FROM f.object_key AND f.object_key IS NOT NULL, \
         EXISTS (SELECT FROM passages p WHERE p.book_id = f.book_id AND p.format = f.format) \
         FROM book_formats f WHERE f.book_id = $1 AND ($2::text IS NULL OR f.format = $2) \
         ORDER BY f.format",
    )
    .bind(book)
    .bind(format.map(str::to_uppercase))
    .fetch_all(&state.pool)
    .await?;
    files.sort_by_key(|(format, ..)| order(format));
    if files.is_empty() {
        return Err(AppError::rejected(
            "format_not_found",
            "the book has no such file",
        ));
    }
    if let Some((format, ..)) = files
        .iter()
        .find(|(_, is_read, has_text)| *is_read && *has_text)
    {
        return Ok(format.clone());
    }
    let is_waiting = files
        .iter()
        .any(|(format, is_read, _)| !is_read && matches!(format.as_str(), "EPUB" | "PDF"));
    Err(match is_waiting {
        true => AppError::rejected("text_waiting", "the server has not read this file yet"),
        false => AppError::rejected("text_missing", "no text is known for this document"),
    })
}

/// Reads from a place, up to the end of what is asked or to the most characters.
pub async fn read(
    state: &AppState,
    user: &AuthUser,
    book: Uuid,
    wanted: &Wanted,
) -> Result<Value, AppError> {
    // Checks that this person sees the book.
    let inside = contents::of(state, user, book).await?;
    let format = choose(state, book, wanted.format.as_deref()).await?;
    let chapters = inside.chapters.into_iter().find(|(of, _)| *of == format);
    let chapters = chapters.map_or(Value::Null, |(_, Jsonb(chapters))| chapters);
    let chapters: Vec<&Value> = chapters.as_array().into_iter().flatten().collect();

    let mut start = None;
    let mut end = None;
    if let Some(number) = wanted.chapter {
        let missing = || AppError::rejected("chapter_not_found", "no such chapter in this file");
        let chapter = chapters.get(number).ok_or_else(missing)?;
        if chapter["location"].is_null() {
            return Err(missing());
        }
        start = Some(place(&chapter["location"]));
        // A part has its chapters too.
        let level = |chapter: &Value| chapter["level"].as_i64();
        let mut after = chapters[number + 1..]
            .iter()
            .filter(|next| level(next) <= level(chapter) && !next["location"].is_null());
        end = after.next().map(|next| place(&next["location"]));
    }
    if let Some(page) = wanted.first_page {
        start = Some((page, 0));
        end = Some((
            wanted.last_page.unwrap_or(page).max(page).saturating_add(1),
            0,
        ));
    }

    // A chapter can start or end within a page, or within a passage of a book: these are given
    // whole.
    let first = match (wanted.from, start) {
        (Some(position), _) => position,
        (None, Some((section, offset))) => {
            first_passage(state, book, &format, section, offset).await?
        }
        (None, None) => 0,
    };
    let most = wanted
        .max_chars
        .unwrap_or(USUAL_CHARS)
        .clamp(500, MAX_CHARS);
    const AT_ONCE: usize = 500;
    let passages: Vec<Passage> = sqlx::query_as(
        "SELECT position, location, content, recognised FROM passages \
         WHERE book_id = $1 AND format = $2 AND position >= $3 ORDER BY position LIMIT $4",
    )
    .bind(book)
    .bind(&format)
    .bind(first)
    .bind(AT_ONCE as i64)
    .fetch_all(&state.pool)
    .await?;

    let mut parts: Vec<Value> = Vec::new();
    // There can be more of them.
    let last = passages.last().filter(|_| passages.len() == AT_ONCE);
    let mut next = last.map(|passage| passage.position + 1);
    let mut length = 0;
    for passage in passages {
        let at = place(&passage.location);
        let is_page = passage.location["page"].is_number();
        let is_after = |end: (i64, i64)| match is_page {
            // The next chapter starts on this page, which has the end of this one.
            true => at.0 > end.0 || (at.0 == end.0 && wanted.first_page.is_some()),
            false => at >= end,
        };
        if end.is_some_and(is_after) {
            next = None;
            break;
        }
        let size = passage.content.chars().count();
        if !parts.is_empty() && length + size > most {
            next = Some(passage.position);
            break;
        }
        length += size;
        let mut part = json!({
            "position": passage.position,
            "page": passage.location["page"],
            "chapter": chapter_at(&chapters, at),
            "text": passage.content,
        });
        if passage.recognised {
            part["recognised"] = true.into();
        }
        parts.push(part);
    }
    Ok(json!({ "format": format, "parts": parts, "next": next, "length": length }))
}

/// The passage that has this place, or else the next one.
async fn first_passage(
    state: &AppState,
    book: Uuid,
    format: &str,
    section: i64,
    offset: i64,
) -> Result<i32, AppError> {
    let position: Option<i32> = sqlx::query_scalar(
        "SELECT COALESCE( \
           (SELECT max(position) FROM passages WHERE book_id = $1 AND format = $2 \
             AND location->>'page' IS NULL AND (location->>'spine')::int8 = $3 \
             AND (location->>'offset')::int8 <= $4), \
           (SELECT min(position) FROM passages WHERE book_id = $1 AND format = $2 \
             AND COALESCE((location->>'page')::int8, (location->>'spine')::int8) >= $3))",
    )
    .bind(book)
    .bind(format)
    .bind(section)
    .bind(offset)
    .fetch_one(&state.pool)
    .await?;
    Ok(position.unwrap_or(i32::MAX))
}

/// The title of the last chapter that starts before this place.
fn chapter_at<'a>(chapters: &[&'a Value], at: (i64, i64)) -> Option<&'a str> {
    let mut before = chapters
        .iter()
        .filter(|chapter| !chapter["location"].is_null() && place(&chapter["location"]) <= at);
    before.next_back()?["title"].as_str()
}
