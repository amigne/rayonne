//! The record of a document as programs get it, always in the same form: alone, in a list or
//! among changes.

use serde::Serialize;
use serde_json::Value;
use sqlx::types::Json as Jsonb;
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use crate::auth::{rights::Right, AuthUser};
use crate::error::AppError;
use crate::issues::{PERIODICAL, PRECISION};
use crate::kind::Kind;
use crate::reading_copies;
use crate::roles::{self, Roles};

/// Names are those of the fields to change, when there are any.
#[derive(Serialize, sqlx::FromRow)]
pub struct Record {
    pub id: Uuid,
    pub library_id: Uuid,
    /// Changes with the record and the files.
    pub version: String,
    #[serde(rename = "type")]
    kind: Kind,
    pub title: String,
    title_sort: Option<String>,
    authors: Vec<String>,
    roles: Jsonb<Roles>,
    series: Option<String>,
    series_index: f64,
    issue: Option<Jsonb<Value>>,
    publisher: Option<String>,
    /// YYYY-MM-DD
    pubdate: Option<String>,
    /// How much of it is known.
    date_precision: Option<String>,
    languages: Vec<String>,
    tags: Vec<String>,
    identifiers: Jsonb<Value>,
    comments: Option<String>,
    custom: Jsonb<Value>,
    has_cover: bool,
    files: Jsonb<Value>,
    added_at: String,
    changed_at: String,
    /// Null for a program without the right to personal data.
    status: Option<String>,
    /// What the server has still to do with it.
    pending: Vec<String>,
    can_write: bool,
}

/// The version of a record, for `book_changes c`.
const VERSION: &str = "to_hex((extract(epoch FROM c.changed_at) * 1000000)::int8)";

/// Of the texts of several records together.
pub const MAX_BYTES: i64 = 32 << 20;
/// Of those of one record. One that is larger already can only become smaller.
const MAX_OWN_BYTES: i64 = 4 << 20;

/// Refuses a change that makes a record too large, from what it weighed before.
pub async fn check_growth(db: &mut PgConnection, book: Uuid, before: i64) -> Result<(), AppError> {
    let after: i64 = weights(db, &[book]).await?.iter().sum();
    match after > MAX_OWN_BYTES && after > before {
        true => Err(AppError::TooLarge("this record is too large")),
        false => Ok(()),
    }
}

/// About how many bytes the record of each of these books has, once in JSON.
pub async fn weights(db: impl PgExecutor<'_>, books: &[Uuid]) -> sqlx::Result<Vec<i64>> {
    sqlx::query_scalar(
        "SELECT (1000 + COALESCE(octet_length(to_json(b.comments)::text), 0) \
         + COALESCE(octet_length(b.isbn), 0) + COALESCE(octet_length(b.title), 0) + COALESCE(octet_length(b.title_sort), 0) \
         + COALESCE((SELECT sum(octet_length(to_json(v.value)::text)) FROM custom_column_values v \
           WHERE v.book_id = b.id), 0) \
         + COALESCE((SELECT sum(octet_length(a.name)) FROM book_authors l \
           JOIN authors a ON a.id = l.author_id WHERE l.book_id = b.id), 0) \
         + COALESCE((SELECT sum(octet_length(t.name)) FROM book_tags l \
           JOIN tags t ON t.id = l.tag_id WHERE l.book_id = b.id), 0) \
         + COALESCE((SELECT sum(octet_length(f.original_name)) FROM book_formats f \
           WHERE f.book_id = b.id), 0) \
         + COALESCE((SELECT sum(octet_length(i.type) + octet_length(i.val)) FROM book_identifiers i \
           WHERE i.book_id = b.id), 0))::int8 \
         FROM unnest($1::uuid[]) WITH ORDINALITY AS p (id, place) \
         LEFT JOIN books b ON b.id = p.id ORDER BY p.place",
    )
    .bind(books)
    .fetch_all(db)
    .await
}

/// Bytes of these records, which are refused when they are too large together.
pub async fn weigh(pool: &PgPool, books: &[Uuid]) -> Result<i64, AppError> {
    let bytes = weights(pool, books).await?.iter().sum();
    if bytes > MAX_BYTES && books.len() > 1 {
        let message = "these records are too large together: ask for fewer with `limit`";
        return Err(AppError::TooLarge(message));
    }
    Ok(bytes)
}

/// Reads the records of books, in the order asked. Those that this person cannot see, and
/// those in the trash, are left out.
pub async fn read(pool: &PgPool, user: &AuthUser, books: &[Uuid]) -> Result<Vec<Record>, AppError> {
    let query = format!(
        "SELECT b.id, b.library_id, {VERSION} AS version, b.kind, b.title, b.title_sort, \
         COALESCE((SELECT array_agg(a.name ORDER BY ba.position) FROM book_authors ba \
           JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id AND ba.main), '{{}}') AS authors, \
         {roles} AS roles, s.name AS series, b.series_index, \
         CASE WHEN {PERIODICAL} THEN jsonb_build_object('number', b.issue_number, \
           'date', issue_date(b.pubdate, b.date_precision), 'edition', b.issue_edition, \
           'frequency', s.frequency, 'issn', s.issn) END AS issue, \
         (SELECT name FROM publishers p WHERE p.id = b.publisher_id) AS publisher, \
         to_char(b.pubdate AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS pubdate, \
         {PRECISION} AS date_precision, \
         COALESCE((SELECT array_agg(l.code ORDER BY bl.position) FROM book_languages bl \
           JOIN languages l ON l.id = bl.language_id WHERE bl.book_id = b.id), '{{}}') AS languages, \
         COALESCE((SELECT array_agg(t.name ORDER BY t.name) FROM book_tags bt \
           JOIN tags t ON t.id = bt.tag_id WHERE bt.book_id = b.id), '{{}}') AS tags, \
         COALESCE((SELECT jsonb_agg(jsonb_build_object('type', i.type, 'val', i.val) ORDER BY i.type) \
           FROM book_identifiers i WHERE i.book_id = b.id), '[]') AS identifiers, \
         b.comments, \
         COALESCE((SELECT jsonb_object_agg(v.label, v.list) FROM ( \
           SELECT cc.label, jsonb_agg(cv.value ORDER BY cv.position) AS list \
           FROM custom_column_values cv JOIN custom_columns cc ON cc.id = cv.column_id \
           WHERE cv.book_id = b.id GROUP BY cc.label) v), '{{}}') AS custom, \
         b.has_cover, \
         COALESCE((SELECT jsonb_agg(jsonb_build_object('format', f.format, 'name', f.original_name, \
           'size', f.file_size, 'sha256', f.sha256, 'original_sha256', f.original_sha256, \
           'can_download', m.can_download AND $3 AND f.object_key IS NOT NULL) ORDER BY f.format) \
           FROM book_formats f WHERE f.book_id = b.id), '[]') AS files, \
         {added} AS added_at, {changed} AS changed_at, \
         CASE WHEN $4 THEN COALESCE((SELECT r.status FROM reading_status r \
           WHERE r.book_id = b.id AND r.user_id = $2), 'unread') END AS status, \
         array_remove(ARRAY[ \
           CASE WHEN EXISTS (SELECT FROM book_formats f WHERE f.book_id = b.id \
             AND f.object_key IS NOT NULL AND f.format IN ('EPUB', 'CBZ') \
             AND f.clean_key IS DISTINCT FROM f.object_key) THEN 'cleaning' END, \
           CASE WHEN EXISTS (SELECT FROM completions w WHERE w.book_id = b.id \
             AND w.state = 'waiting') THEN 'record' END, \
           CASE WHEN EXISTS (SELECT FROM scans w WHERE w.book_id = b.id AND w.state = 'waiting' \
             AND b.kind NOT IN ('comic', 'manga') AND EXISTS (SELECT FROM ocr_engines)) THEN 'scan' END, \
           CASE WHEN EXISTS (SELECT FROM book_formats f WHERE f.book_id = b.id \
             AND f.object_key IS NOT NULL AND f.format IN {with_text} \
             AND f.text_key IS DISTINCT FROM f.object_key) THEN 'text' END], NULL) AS pending, \
         m.role <> 'read' AS can_write \
         FROM unnest($1::uuid[]) WITH ORDINALITY AS p (id, place) JOIN books b ON b.id = p.id \
         JOIN library_members m ON m.library_id = b.library_id AND m.user_id = $2 \
         JOIN book_changes c ON c.book_id = b.id AND c.library_id = b.library_id \
         LEFT JOIN series s ON s.id = b.series_id \
         WHERE b.deleted_at IS NULL AND ($5::uuid[] IS NULL OR b.library_id = ANY($5)) \
         ORDER BY p.place",
        roles = roles::OF_BOOK,
        with_text = reading_copies::with_text(),
        added = moment("b.added_at"),
        changed = moment("c.changed_at"),
    );
    let records = sqlx::query_as(sqlx::AssertSqlSafe(query))
        .bind(books)
        .bind(user.id)
        .bind(user.has(Right::Download))
        .bind(user.has(Right::Personal))
        .bind(user.only_libraries())
        .fetch_all(pool)
        .await?;
    Ok(records)
}

impl Record {
    /// Of its files.
    pub fn formats(&self) -> Vec<String> {
        let files = self.files.0.as_array().into_iter().flatten();
        let formats = files.filter_map(|file| file["format"].as_str());
        formats.map(str::to_string).collect()
    }
}

/// The record of a book that this person can see.
pub async fn one(pool: &PgPool, user: &AuthUser, book: Uuid) -> Result<Record, AppError> {
    let mut records = read(pool, user, &[book]).await?;
    records
        .pop()
        .ok_or_else(|| AppError::rejected("book_not_found", "no such book"))
}

/// SQL that writes a time in ISO 8601.
pub fn moment(column: &str) -> String {
    format!("to_char({column} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')")
}

/// Refuses to change a book that someone else has changed since it had one of these
/// versions. Until the end of the transaction, nobody else changes it.
pub async fn expect(
    db: &mut PgConnection,
    book: Uuid,
    versions: &[String],
) -> Result<(), AppError> {
    let version: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT {VERSION} FROM book_changes c JOIN books b ON b.id = c.book_id \
         AND b.library_id = c.library_id WHERE b.id = $1 FOR UPDATE OF c"
    )))
    .bind(book)
    .fetch_optional(db)
    .await?;
    match version {
        Some(version) if versions.contains(&version) => Ok(()),
        _ => Err(AppError::rejected(
            "record_changed",
            "the book has changed since this version: read it again",
        )),
    }
}
