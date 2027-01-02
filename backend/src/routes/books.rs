//! Lists books, gives their details, cover and files.

use std::io::{Read, Write};
use std::ops::Range;
use std::time::Duration;

use axum::body::Body;
use axum::extract::multipart::{Field, MultipartError};
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures_util::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as Jsonb;
use sqlx::{PgPool, Postgres, QueryBuilder};
use tokio::sync::OwnedSemaphorePermit;
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use super::edit::{self, BookEdit};
use super::AppState;
use crate::audit;
use crate::auth::share;
use crate::auth::{self, rights::Right, AuthUser, ReaderUser};
use crate::comic::blocking;
use crate::complete::{self, TO_CHECK};
use crate::content::{Builder, Content};
use crate::db::Tries;
use crate::disposition::Disposition;
use crate::error::AppError;
use crate::filters::{self, Order, Scope, Sort, Status};
use crate::form::Form;
use crate::issues::{ISSUE, PERIODICAL};
use crate::kind::Kind;
use crate::kindle;
use crate::reading_copies;
use crate::roles::{self, Roles};
use crate::scans;
use crate::sealed::Plain;
use crate::shops;
use crate::sources::Source;
use crate::words::{self, Turn, Words};
use crate::{import, metadata};

pub fn routes(max_upload_bytes: usize) -> Router<AppState> {
    // Uploads have their own limit: the one of Axum, 2 MB, is too low for books. The
    // other routes keep it.
    let upload = Router::new()
        .route("/libraries/:id/books", get(list_books).post(upload_book))
        .route("/books/:id/formats", post(put_format))
        .layer(DefaultBodyLimit::max(max_upload_bytes));

    upload
        .route("/books", get(list_books))
        .route("/books/:id", get(book_detail))
        .route("/books/:id/cover", get(book_cover))
        .route("/books/:id/formats/:format", get(download_format))
        .route("/books/:id/formats/:format/read", get(read_format))
        .route(
            "/books/:id/formats/:format/text",
            get(download_text).post(ask_text),
        )
        .route("/books/:id/position", get(get_position).put(put_position))
        .route("/books/:id/status", put(put_status))
}

fn ext_format(filename: &str) -> Option<String> {
    filename.rsplit_once('.').map(|(_, e)| e.to_uppercase())
}

/// Far more than the longest summary.
const MAX_RECORD_BYTES: usize = 1024 * 1024;

struct Received {
    data: Content,
    filename: String,
    /// The format that it claims to have.
    claimed: String,
    /// What the sender knows of the book.
    given: Given,
}

/// Goes before what a new file says of itself.
#[derive(Default)]
pub struct Given {
    pub record: Option<BookEdit>,
    /// A JPEG image.
    pub cover: Option<Vec<u8>>,
}

/// Reads the file of a form. `name_known` is called before its content is read.
async fn receive(
    mut multipart: Multipart,
    max_bytes: usize,
    name_known: impl Fn(&str),
) -> Result<Received, AppError> {
    // Beyond the limit, reading fails with status 413: say so clearly.
    let map_mp = |e: axum::extract::multipart::MultipartError| -> AppError {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            AppError::FileTooLarge(max_bytes)
        } else {
            AppError::malformed(e)
        }
    };

    let mut data: Option<Content> = None;
    let mut filename = String::new();
    let mut fmt_hint: Option<String> = None;
    let mut given = Given::default();

    while let Some(mut field) = multipart.next_field().await.map_err(map_mp)? {
        match field.name() {
            Some("file") => {
                if let Some(fname) = field.file_name() {
                    // Its end has the format.
                    let start = fname.char_indices().nth_back(MAX_FILE_NAME_CHARS - 1);
                    // Some systems write accents apart from their letters.
                    filename = fname[start.map_or(0, |(at, _)| at)..].nfc().collect();
                    name_known(&filename);
                }
                data = Some(content_of(field, map_mp).await?);
            }
            Some("format") => {
                let text = small(field, MAX_FORMAT_BYTES, "`format` is too long", map_mp).await?;
                fmt_hint = Some(String::from_utf8(text).map_err(AppError::malformed)?);
            }
            Some("record") => {
                let text = small(
                    field,
                    MAX_RECORD_BYTES,
                    "`record` has 1 MiB at most",
                    map_mp,
                )
                .await?;
                let record: BookEdit = serde_json::from_slice(&text)
                    .map_err(|e| AppError::malformed(format!("record: {e}")))?;
                edit::check_plain(&record)?;
                given.record = Some(record);
            }
            Some("cover") => {
                let image = small(
                    field,
                    edit::MAX_COVER_BYTES,
                    "`cover` has 10 MiB at most",
                    map_mp,
                )
                .await?;
                edit::check_cover(&image)?;
                given.cover = Some(image);
            }
            _ => while field.chunk().await.map_err(map_mp)?.is_some() {},
        }
    }

    let data =
        data.ok_or_else(|| AppError::rejected("file_needed", "the field `file` is missing"))?;
    let claimed = fmt_hint
        .or_else(|| ext_format(&filename))
        .unwrap_or_default();
    Ok(Received {
        data,
        filename,
        claimed,
        given,
    })
}

/// Longest name of a format.
const MAX_FILE_NAME_CHARS: usize = 255;
const MAX_FORMAT_BYTES: usize = 100;

/// Receives a part of a form that stays in memory.
async fn small(
    mut field: Field<'_>,
    max: usize,
    too_large: &'static str,
    refused: impl Fn(MultipartError) -> AppError,
) -> Result<Vec<u8>, AppError> {
    let mut content = Vec::new();
    while let Some(chunk) = field.chunk().await.map_err(&refused)? {
        if content.len() + chunk.len() > max {
            return Err(AppError::TooLarge(too_large));
        }
        content.extend_from_slice(&chunk);
    }
    Ok(content)
}

/// Receives a file. A large one is not held in memory.
async fn content_of(
    mut field: Field<'_>,
    refused: impl Fn(MultipartError) -> AppError,
) -> Result<Content, AppError> {
    /// Written at a time, on a thread that can wait for the disk.
    const BLOCK: usize = 1 << 20;

    let mut content = Builder::new(0);
    let mut is_end = false;
    while !is_end {
        let mut block = Vec::new();
        while block.len() < BLOCK && !is_end {
            match field.chunk().await.map_err(&refused)? {
                Some(chunk) => block.extend_from_slice(&chunk),
                None => is_end = true,
            }
        }
        let write = move || -> std::io::Result<Builder> {
            content.write_all(&block)?;
            Ok(content)
        };
        content = blocking(move || Ok(write().map_err(anyhow::Error::from)?)).await?;
    }
    Ok(content.finish().map_err(anyhow::Error::from)?)
}

/// Name of a file without its extension.
fn stem(filename: &str) -> &str {
    filename.rsplit_once('.').map_or(filename, |(stem, _)| stem)
}

async fn sha256(content: &Content) -> Result<String, AppError> {
    let content = content.clone();
    blocking(move || Ok(hex::encode(Sha256::digest(&content[..])))).await
}

/// Uploads a file (EPUB, PDF, CBZ…) as a new book.
/// Requires write access to the library. Duplicates are detected by SHA-256.
async fn upload_book(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Form(multipart): Form,
) -> Result<Json<Value>, AppError> {
    let added = add(&state, &user, library_id, multipart).await?;
    let mut answer = json!({
        "status": added.status, "book_id": added.book, "format": added.format,
    });
    if let Some(title) = added.title {
        answer["title"] = title.into();
    }
    Ok(Json(answer))
}

pub struct Added {
    /// `added`, `restored` from the trash, or `duplicate`: the library had this file.
    pub status: &'static str,
    pub book: Uuid,
    format: &'static str,
    title: Option<String>,
}

/// Adds the file of a form as a new book, unless the library has it.
pub async fn add(
    state: &AppState,
    user: &AuthUser,
    library_id: Uuid,
    multipart: Multipart,
) -> Result<Added, AppError> {
    add_with(state, user, library_id, multipart, None).await
}

/// The same, with a record that was given before the file.
pub async fn add_with(
    state: &AppState,
    user: &AuthUser,
    library_id: Uuid,
    multipart: Multipart,
    record: Option<BookEdit>,
) -> Result<Added, AppError> {
    auth::ensure_library_write(&state.pool, user, library_id).await?;

    let name_known = |name: &str| audit::target("book", None, name);
    let Received {
        data,
        filename,
        claimed,
        mut given,
    } = receive(multipart, state.max_upload_bytes, name_known).await?;
    // It can have taken long to come.
    auth::still(&state.pool, user).await?;
    auth::ensure_library_write(&state.pool, user, library_id).await?;
    if record.is_some() {
        given.record = record;
    }
    let format = metadata::supported(&claimed)?;

    audit::detail("format", format);

    let sha = sha256(&data).await?;

    // The same content is already in the library.
    let existing: Option<(Uuid, String, bool)> = sqlx::query_as(
        "SELECT b.id, b.title, b.deleted_at IS NOT NULL AS trashed \
         FROM book_formats f JOIN books b ON b.id = f.book_id \
         WHERE b.library_id = $1 AND $2 IN (f.sha256, f.original_sha256) \
         ORDER BY trashed LIMIT 1",
    )
    .bind(library_id)
    .bind(&sha)
    .fetch_optional(&state.pool)
    .await?;
    if let Some((book_id, title, trashed)) = existing {
        audit::target("book", Some(book_id), &title);
        if trashed {
            user.ensure(Right::Trash)?;
            // Adding the file again shows the book is wanted: bring it back with
            // its annotations rather than report a duplicate nobody can see.
            super::trash::restore(&state.pool, library_id, book_id).await?;
        }
        audit::detail("result", if trashed { "restored" } else { "duplicate" });
        return Ok(Added {
            status: if trashed { "restored" } else { "duplicate" },
            book: book_id,
            format,
            title: trashed.then_some(title),
        });
    }

    let reading = share::to_read(user).await?;
    let (format, meta) = metadata::inspect(format, &filename, data.clone()).await?;
    drop(reading);
    let title = meta.title.clone();
    let book_id = import::create_book_from_upload(
        &state.pool,
        &state.store,
        Ok(user),
        library_id,
        &meta,
        format,
        stem(&filename),
        &data,
        &given,
    )
    .await?;
    let given = given.record.and_then(|record| record.title);
    let given = given.filter(|title| !title.trim().is_empty());
    let title = given.unwrap_or(title);
    audit::target("book", Some(book_id), &title);

    Ok(Added {
        status: "added",
        book: book_id,
        format,
        title: Some(title),
    })
}

#[derive(Deserialize)]
pub struct FormatQuery {
    /// Replaces the file that the book has in this format.
    #[serde(default)]
    replace: bool,
    /// Also adds a file that another book of the library has.
    #[serde(default)]
    elsewhere: bool,
}

impl FormatQuery {
    pub fn replacing(replace: bool) -> Self {
        Self {
            replace,
            elsewhere: false,
        }
    }
}

/// Adds a file to a book, or replaces the one that it has in the same format. The
/// record of the book does not change, nor what its readers keep.
pub async fn put_format(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Query(query): Query<FormatQuery>,
    Form(multipart): Form,
) -> Result<Json<Value>, AppError> {
    if query.replace {
        // The former file is lost.
        user.ensure(Right::Edit)?;
    }
    let library_id = book_library(&state.pool, book_id).await?;
    auth::ensure_library_write(&state.pool, &user, library_id).await?;
    let title: String = sqlx::query_scalar("SELECT title FROM books WHERE id = $1")
        .bind(book_id)
        .fetch_one(&state.pool)
        .await?;
    audit::target("book", Some(book_id), &title);

    let received = receive(multipart, state.max_upload_bytes, |_| ()).await?;
    // It can have taken long to come.
    auth::still(&state.pool, &user).await?;
    auth::ensure_library_write(&state.pool, &user, library_id).await?;
    let claimed = metadata::supported(&received.claimed)?;
    let (data, filename) = (received.data, received.filename);
    let reading = share::to_read(&user).await?;
    let (format, _) = metadata::inspect(claimed, &filename, data.clone()).await?;
    drop(reading);
    audit::detail("format", format);

    let sha = sha256(&data).await?;
    let same: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT b.id, b.title FROM book_formats f JOIN books b ON b.id = f.book_id \
         WHERE b.library_id = $1 AND $2 IN (f.sha256, f.original_sha256) \
         ORDER BY b.deleted_at NULLS FIRST",
    )
    .bind(library_id)
    .bind(&sha)
    .fetch_all(&state.pool)
    .await?;
    if same.iter().any(|(id, _)| *id == book_id) {
        audit::skip();
        return Ok(Json(json!({ "status": "unchanged", "format": format })));
    }
    if let (Some((_, title)), false) = (same.first(), query.elsewhere) {
        audit::skip();
        return Err(AppError::RejectedWith(
            "file_elsewhere",
            "another book of the library has this file: ask again with `elsewhere`".to_string(),
            json!({ "title": title }),
        ));
    }

    let (key, size, _) = crate::discarded::store(&state.pool, &state.store, &data).await?;
    let file = import::NewFile {
        format,
        original_name: stem(&filename),
        size,
        object_key: &key,
        sha256: &sha,
    };
    let place = share::to_write(&user).await?;
    let put = import::put_file(&state.pool, (library_id, book_id), &file, query.replace).await;
    drop(place);
    if put.is_err() {
        // It will be removed later in any case.
        crate::discarded::unused(&state.pool, &[&*key]).await.ok();
        crate::discarded::remove_some(&state.pool, &state.store)
            .await
            .ok();
    }
    if !put? {
        return Ok(Json(json!({ "status": "added", "format": format })));
    }
    audit::action_is("book.format_replace");
    // Those that cannot be removed now will be later.
    if let Err(e) = crate::discarded::remove_some(&state.pool, &state.store).await {
        tracing::warn!(error = %format!("{e:#}"), "removing a replaced file");
    }
    Ok(Json(json!({ "status": "replaced", "format": format })))
}

/// Custom columns of a library that are shown.
pub const MAX_COLUMNS: i64 = 1000;

/// Library of a book, unless the book is in the trash.
pub async fn book_library(pool: &sqlx::PgPool, book_id: Uuid) -> Result<Uuid, AppError> {
    sqlx::query_scalar("SELECT library_id FROM books WHERE id = $1 AND deleted_at IS NULL")
        .bind(book_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::rejected("book_not_found", "no such book"))
}

#[derive(Deserialize)]
struct PositionQuery {
    format: String,
}

/// Removes a file from a book that has others. It is lost.
pub async fn remove_format(
    State(state): State<AppState>,
    user: AuthUser,
    Path((book_id, format)): Path<(Uuid, String)>,
) -> Result<Json<Value>, AppError> {
    let library = edit::writable_book(&state, &user, book_id).await?;
    let format = format.to_uppercase();
    audit::detail("format", format.as_str());
    let mut tries = Tries::default();
    loop {
        match take_format_away(&state.pool, (library, book_id), &format).await {
            Err(AppError::Database(e)) if tries.again(&e) => {}
            done => break done?,
        }
    }
    // What cannot be removed from storage now will be later.
    if let Err(e) = crate::discarded::remove_some(&state.pool, &state.store).await {
        tracing::warn!(error = %format!("{e:#}"), "removing the file of a book");
    }
    Ok(Json(json!({ "id": book_id })))
}

async fn take_format_away(
    pool: &sqlx::PgPool,
    (library, book_id): (Uuid, Uuid),
    format: &str,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    // One change at a time for a book, which may also have been deleted.
    let book: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM books WHERE id = $1 AND library_id = $2 AND deleted_at IS NULL \
         FOR NO KEY UPDATE",
    )
    .bind(book_id)
    .bind(library)
    .fetch_optional(&mut *tx)
    .await?;
    // Apart, to see what the change before this one left.
    let formats: Vec<String> =
        sqlx::query_scalar("SELECT format FROM book_formats WHERE book_id = $1")
            .bind(book)
            .fetch_all(&mut *tx)
            .await?;
    if !formats.iter().any(|f| f == format) {
        return Err(no_format());
    }
    if formats.len() == 1 {
        return Err(AppError::rejected(
            "last_file",
            "the book has no other file: delete the book instead",
        ));
    }
    sqlx::query(
        "WITH removed AS (DELETE FROM book_formats WHERE book_id = $1 AND format = $2 \
           RETURNING object_key) \
         INSERT INTO discarded_files (object_key) SELECT object_key FROM removed \
         WHERE object_key IS NOT NULL ON CONFLICT DO NOTHING",
    )
    .bind(book_id)
    .bind(format)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

fn no_format() -> AppError {
    AppError::rejected("format_not_found", "the book does not have this format")
}

/// Where the user stopped reading this format of the book.
async fn get_position(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Query(q): Query<PositionQuery>,
) -> Result<Json<Value>, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, &user, library_id).await?;
    let pos: Option<String> = sqlx::query_scalar(
        "SELECT position::text FROM reading_positions \
         WHERE user_id = $1 AND book_id = $2 AND format = $3",
    )
    .bind(user.id)
    .bind(book_id)
    .bind(q.format.to_uppercase())
    .fetch_optional(&state.pool)
    .await?;
    let position = pos.and_then(|s| serde_json::from_str::<Value>(&s).ok());
    Ok(Json(json!({ "position": position })))
}

pub const MAX_FORMAT_NAME_BYTES: usize = 20;
/// Of a place in a book.
pub const MAX_POSITION_BYTES: usize = 8192;

#[derive(Deserialize)]
struct PositionBody {
    format: String,
    position: Value,
    /// The user has reached the end.
    #[serde(default)]
    finished: bool,
}

/// Saves where the user is, and with it the reading status: a book is being read
/// once opened, then stays read once finished, until the user says otherwise.
async fn put_position(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(body): Json<PositionBody>,
) -> Result<Json<Value>, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, &user, library_id).await?;
    let position = body.position.to_string();
    if body.format.len() > MAX_FORMAT_NAME_BYTES || position.len() > MAX_POSITION_BYTES {
        return Err(AppError::rejected(
            "too_large",
            "this position is too large",
        ));
    }
    let mut tx = state.pool.begin().await?;
    // A book has a few formats, but any name can be given.
    let saved = sqlx::query(
        "INSERT INTO reading_positions (user_id, book_id, format, position) \
         SELECT $1, $2, $3, $4::jsonb WHERE (SELECT count(*) FROM reading_positions \
           WHERE user_id = $1 AND book_id = $2 AND format <> $3) < 50 \
         ON CONFLICT (user_id, book_id, format) \
         DO UPDATE SET position = EXCLUDED.position, updated_at = now()",
    )
    .bind(user.id)
    .bind(book_id)
    .bind(body.format.to_uppercase())
    .bind(position)
    .execute(&mut *tx)
    .await?;
    if saved.rows_affected() == 0 {
        return Err(AppError::rejected("too_large", "too many positions"));
    }
    sqlx::query(
        "INSERT INTO reading_status (user_id, book_id, status) \
         VALUES ($1, $2, CASE WHEN $3 THEN 'read' ELSE 'reading' END) \
         ON CONFLICT (user_id, book_id) DO UPDATE SET status = 'read', updated_at = now() \
         WHERE $3 AND reading_status.status <> 'read'",
    )
    .bind(user.id)
    .bind(book_id)
    .bind(body.finished)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "status": "saved" })))
}

#[derive(Deserialize)]
pub struct StatusBody {
    status: Status,
}

/// Changes the reading status of a book, for this user only.
pub async fn put_status(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(body): Json<StatusBody>,
) -> Result<Json<Value>, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, &user, library_id).await?;
    let query = if body.status == Status::Unread {
        sqlx::query("DELETE FROM reading_status WHERE user_id = $1 AND book_id = $2")
            .bind(user.id)
            .bind(book_id)
    } else {
        sqlx::query(
            "INSERT INTO reading_status (user_id, book_id, status) VALUES ($1, $2, $3) \
             ON CONFLICT (user_id, book_id) \
             DO UPDATE SET status = EXCLUDED.status, updated_at = now()",
        )
        .bind(user.id)
        .bind(book_id)
        .bind(body.status.name())
    };
    query.execute(&state.pool).await?;
    Ok(Json(json!({ "status": body.status.name() })))
}

#[derive(Deserialize)]
pub struct ListQuery {
    q: Option<String>,
    sort: Option<Sort>,
    #[serde(default)]
    order: Order,
    limit: Option<i64>,
    offset: Option<i64>,
}

impl ListQuery {
    /// Adds the order asked for `books b`, by title if none is.
    pub fn push_order(
        &self,
        query: &mut QueryBuilder<Postgres>,
        scope: &Scope,
    ) -> Result<(), AppError> {
        let sort = self.sort.unwrap_or(Sort::Title);
        if matches!(sort, Sort::Status) && !scope.is_personal {
            return Err(AppError::MissingRight(Right::Personal.name()));
        }
        query.push(" ORDER BY ");
        sort.push(query, self.order, scope.user);
        Ok(())
    }

    /// Without words to find, by title.
    pub fn part(limit: i64, offset: i64) -> Self {
        Self {
            q: None,
            sort: None,
            order: Order::default(),
            limit: Some(limit),
            offset: Some(offset),
        }
    }
}

#[derive(Serialize, sqlx::FromRow)]
struct BookSummary {
    id: Uuid,
    library_id: Uuid,
    #[serde(rename = "type")]
    kind: Kind,
    title: String,
    /// Only for newspapers and magazines.
    issue: Option<Jsonb<Value>>,
    series: Option<String>,
    series_index: f64,
    has_cover: bool,
    authors: Vec<String>,
    formats: Vec<String>,
    /// Null for a token without the right to personal data.
    status: Option<String>,
    rating: Option<f64>,
    tags: Vec<String>,
    languages: Vec<String>,
    publisher: Option<String>,
    /// Day, as YYYY-MM-DD.
    published: Option<String>,
    /// Moment, in ISO 8601.
    added: String,
    /// Estimated if no file has pages.
    pages: Option<i32>,
    /// As #rrggbb.
    cover_color: Option<String>,
    /// It has doubtful values.
    to_check: bool,
}

/// The columns of a library that come from Calibre, as the forms need them.
pub async fn columns_of(pool: &PgPool, library: Uuid) -> sqlx::Result<Vec<Value>> {
    let columns: Vec<(String, String, String, bool, String)> = sqlx::query_as(
        // Several imports can have brought many.
        "SELECT label, name, datatype, is_multiple, CASE WHEN datatype = 'enumeration' \
           AND sum(octet_length(display::text)) OVER (ORDER BY name, id) < 2000000 \
           THEN display::text ELSE '{}' END \
         FROM custom_columns WHERE library_id = $1 ORDER BY name, id LIMIT $2",
    )
    .bind(library)
    .bind(MAX_COLUMNS)
    .fetch_all(pool)
    .await?;
    let columns = columns
        .iter()
        .map(|(label, name, datatype, is_multiple, display)| {
            let display: Value = serde_json::from_str(display).unwrap_or_default();
            json!({
                "label": label,
                "name": name,
                "datatype": datatype,
                "is_multiple": is_multiple,
                "choices": display["enum_values"],
            })
        })
        .collect();
    Ok(columns)
}

/// Some of the books found, by their identifiers.
pub struct Page {
    pub books: Vec<Uuid>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

/// Finds the books of a scope, in the order asked.
pub async fn find(state: &AppState, scope: &Scope, q: &ListQuery) -> Result<Page, AppError> {
    find_up_to(200, state, scope, q).await
}

/// The same, up to a number of books.
pub async fn find_up_to(
    most: i64,
    state: &AppState,
    scope: &Scope,
    q: &ListQuery,
) -> Result<Page, AppError> {
    if matches!(q.sort, Some(Sort::Status)) && !scope.is_personal {
        return Err(AppError::MissingRight(Right::Personal.name()));
    }
    let limit = q.limit.unwrap_or(50).clamp(1, most);
    let offset = q.offset.unwrap_or(0).max(0);
    let search = q.q.as_deref().map(str::trim).filter(|q| !q.is_empty());

    // Books are counted apart, so that the index of a sort can be read just as
    // far as needed. Searches find all their books anyway.
    let mut found = None;
    let (mut query, count) = match search {
        Some(text) => {
            words::check(text)?;
            let words = Words::new(&state.pool, text).await?;
            let query = words.select(
                &scope.libraries,
                "SELECT b.id, count(*) OVER () FROM matches m \
                 JOIN books b ON b.id = m.book_id WHERE ",
            )?;
            // A page after the last one has no book to tell how many there are.
            if offset > 0 {
                let mut count = words.select(
                    &scope.libraries,
                    "SELECT count(*) FROM matches m JOIN books b ON b.id = m.book_id WHERE ",
                )?;
                scope.push(&mut count);
                found = Some(count);
            }
            (query, None)
        }
        None => {
            let mut count = QueryBuilder::new("SELECT count(*) FROM books b WHERE ");
            scope.push(&mut count);
            let query = QueryBuilder::new("SELECT b.id, 0::int8 FROM books b WHERE ");
            (query, Some(count))
        }
    };
    scope.push(&mut query);
    query.push(" ORDER BY ");
    match q.sort {
        None if search.is_some() => {
            query.push("m.score DESC, b.title, b.id");
        }
        sort => sort
            .unwrap_or(Sort::Title)
            .push(&mut query, q.order, scope.user),
    }
    query.push(" LIMIT ").push_bind(limit);
    query.push(" OFFSET ").push_bind(offset);

    let pool = state.pool.clone();
    let find = async move {
        let mut tx = pool.begin().await?;
        words::set_limits(&mut tx).await?;
        let page = query.build_query_as().fetch_all(&mut *tx).await;
        let page: Vec<(Uuid, i64)> = page.map_err(words::error)?;
        let total: i64 = match count {
            Some(mut count) => {
                let count = count.build_query_scalar().fetch_one(&mut *tx).await;
                count.map_err(words::error)?
            }
            None => match (page.first(), found) {
                (Some((_, total)), _) => *total,
                (None, Some(mut count)) => {
                    let count = count.build_query_scalar().fetch_one(&mut *tx).await;
                    count.map_err(words::error)?
                }
                (None, None) => 0,
            },
        };
        tx.commit().await?;
        Ok((page, total))
    };
    let (page, total) = match search {
        Some(_) => Turn::take(scope.person).await?.run(find).await?,
        None => find.await?,
    };
    Ok(Page {
        books: page.into_iter().map(|(id, _)| id).collect(),
        total,
        limit,
        offset,
    })
}

async fn list_books(
    State(state): State<AppState>,
    mut scope: Scope,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, AppError> {
    let Page {
        books: page,
        total,
        limit,
        offset,
    } = find(&state, &scope, &q).await?;

    let mut query = QueryBuilder::new(
        "SELECT b.id, b.library_id, b.kind, b.title, b.series_index, b.has_cover, \
         (SELECT name FROM series s WHERE s.id = b.series_id) AS series, \
         COALESCE((SELECT array_agg(a.name ORDER BY a.position) FROM ( \
           SELECT a.name, ba.position FROM book_authors ba \
           JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id AND ba.main \
         AND b.kind NOT IN ('newspaper', 'magazine') ORDER BY 2 LIMIT 50) a), '{}') AS authors, \
         COALESCE((SELECT array_agg(bf.format ORDER BY bf.format) FROM book_formats bf \
           WHERE bf.book_id = b.id), '{}') AS formats, \
         COALESCE((SELECT array_agg(t.name ORDER BY t.name) FROM ( \
           SELECT t.name FROM book_tags bt JOIN tags t ON t.id = bt.tag_id \
           WHERE bt.book_id = b.id ORDER BY 1 LIMIT 50) t), '{}') AS tags, \
         COALESCE((SELECT array_agg(lg.code ORDER BY bl.position) FROM book_languages bl \
           JOIN languages lg ON lg.id = bl.language_id WHERE bl.book_id = b.id), '{}') AS languages, \
         (SELECT name FROM publishers p WHERE p.id = b.publisher_id) AS publisher, \
         issue_date(b.pubdate, b.date_precision) AS published, \
         to_char(b.added_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS added, \
         b.cover_color, ",
    );
    query
        .push("CASE WHEN ")
        .push(PERIODICAL)
        .push(" THEN ")
        .push(ISSUE);
    query.push(" END AS issue, ");
    query.push(TO_CHECK).push(" AS to_check, ");
    query.push(filters::PAGES).push(" AS pages, ");
    filters::push_status(&mut query, scope.user);
    query.push(" AS status, ");
    filters::push_rating(&mut query, scope.user);
    query.push(" AS rating FROM unnest(");
    query.push_bind(page);
    query.push(") WITH ORDINALITY AS p (id, place) JOIN books b ON b.id = p.id ORDER BY p.place");
    let mut books: Vec<BookSummary> = query.build_query_as().fetch_all(&state.pool).await?;
    if !scope.is_personal {
        books.iter_mut().for_each(|book| book.status = None);
    }

    scope.only_to_check();
    let mut count = QueryBuilder::new("SELECT count(*) FROM books b WHERE ");
    scope.push(&mut count);
    let mut tx = state.pool.begin().await?;
    words::set_limits(&mut tx).await?;
    let to_check = count.build_query_scalar().fetch_one(&mut *tx).await;
    let to_check: i64 = to_check.map_err(words::error)?;
    tx.commit().await?;

    Ok(Json(json!({
        "total": total, "limit": limit, "offset": offset, "books": books,
        // With the same filters, whatever is searched.
        "to_check": to_check,
    })))
}

#[derive(sqlx::FromRow)]
struct BookDetailRow {
    id: Uuid,
    library_id: Uuid,
    library: String,
    kind: Kind,
    title: String,
    title_sort: Option<String>,
    author_sort: Option<String>,
    series: Option<String>,
    series_index: f64,
    publisher: Option<String>,
    pubdate: Option<String>,
    isbn: Option<String>,
    comments: Option<String>,
    has_cover: bool,
    previous_cover: bool,
    authors: Vec<String>,
    roles: Jsonb<Roles>,
    issue: Jsonb<Value>,
    tags: Vec<String>,
    languages: Vec<String>,
    calibre_rating: Option<i16>,
    status: String,
    last_format: Option<String>,
}

async fn book_detail(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let row: Option<BookDetailRow> = sqlx::query_as(
        sqlx::AssertSqlSafe(format!(
        "SELECT b.id, b.library_id, \
         (SELECT name FROM libraries l WHERE l.id = b.library_id) AS library, \
         b.kind, b.title, b.title_sort, b.author_sort, b.series_index, \
         issue_date(b.pubdate, b.date_precision) AS pubdate, b.isbn, b.comments, b.has_cover, \
         b.previous_cover_key IS NOT NULL AS previous_cover, \
         NULLIF(b.calibre_rating, 0) AS calibre_rating, \
         COALESCE((SELECT r.status FROM reading_status r \
           WHERE r.book_id = b.id AND r.user_id = $2), 'unread') AS status, \
         (SELECT format FROM reading_positions p WHERE p.book_id = b.id AND p.user_id = $2 \
           ORDER BY updated_at DESC LIMIT 1) AS last_format, \
         (SELECT name FROM series s WHERE s.id = b.series_id) AS series, \
         (SELECT name FROM publishers p WHERE p.id = b.publisher_id) AS publisher, \
         COALESCE((SELECT array_agg(a.name ORDER BY ba.position) FROM book_authors ba \
           JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id AND ba.main), '{{}}') AS authors, \
         {} AS roles, {ISSUE} AS issue, \
         COALESCE((SELECT array_agg(t.name ORDER BY t.name) FROM book_tags bt \
           JOIN tags t ON t.id = bt.tag_id WHERE bt.book_id = b.id), '{{}}') AS tags, \
         COALESCE((SELECT array_agg(lg.code ORDER BY bl.position) FROM book_languages bl \
           JOIN languages lg ON lg.id = bl.language_id WHERE bl.book_id = b.id), '{{}}') AS languages \
         FROM books b WHERE b.id = $1 AND b.deleted_at IS NULL",
        roles::OF_BOOK
    )))
    .bind(book_id)
    .bind(user.id)
    .fetch_optional(&state.pool)
    .await?;

    let row = row.ok_or_else(|| AppError::rejected("book_not_found", "no such book"))?;
    let (role, can_download) = auth::library_access(&state.pool, &user, row.library_id).await?;

    type Format = (String, i64, String, Option<i64>, Option<String>);
    let formats: Vec<Format> = sqlx::query_as(
        "SELECT f.format, f.file_size, f.original_name, f.original_size, r.reason \
         FROM book_formats f LEFT JOIN reading_copies r ON r.book_id = f.book_id \
           AND r.format = f.format AND r.source_key = f.object_key \
         WHERE f.book_id = $1 ORDER BY f.format",
    )
    .bind(book_id)
    .fetch_all(&state.pool)
    .await?;
    let identifiers: Vec<(String, String)> =
        sqlx::query_as("SELECT type, val FROM book_identifiers WHERE book_id = $1 ORDER BY type")
            .bind(book_id)
            .fetch_all(&state.pool)
            .await?;
    let customs: Vec<(String, String)> = sqlx::query_as(
        "SELECT cc.label, ccv.value FROM custom_column_values ccv \
         JOIN custom_columns cc ON cc.id = ccv.column_id WHERE ccv.book_id = $1 \
         ORDER BY cc.label, ccv.position",
    )
    .bind(book_id)
    .fetch_all(&state.pool)
    .await?;

    let columns = columns_of(&state.pool, row.library_id).await?;

    // Those who can ask for metadata are told where the record would go.
    let sources = match role.as_str() {
        "read" => Vec::new(),
        _ => Source::all(&state.settings).await?,
    };
    let sources = sources.iter().filter(|source| source.knows(row.kind));
    let sources: Vec<Value> = sources.map(Source::describe).collect();

    let wanted = shops::Wanted {
        title: &row.title,
        author: row.authors.first().map(String::as_str),
        isbn: row.isbn.as_deref(),
        identifiers: &identifiers,
        languages: &row.languages,
    };
    let offers = shops::offers(&shops::all(&state.settings).await?, &wanted);

    let scan = scans::describe(&state.pool, book_id).await?;
    let completion = complete::describe(&mut *state.pool.acquire().await?, book_id).await?;

    Ok(Json(json!({
        "id": row.id,
        // Where its values come from, and those to check.
        "completion": completion,
        // Its pages that are only images, or null.
        "scan": scan,
        "sources": sources,
        // Links to sites where it can be looked for.
        "offers": offers,
        "can_write": role != "read",
        "can_manage": role == "admin",
        "custom_columns": columns,
        "library_id": row.library_id,
        "library": row.library,
        "type": row.kind,
        "title": row.title,
        "title_sort": row.title_sort,
        "author_sort": row.author_sort,
        "series": row.series,
        "series_index": row.series_index,
        "publisher": row.publisher,
        "pubdate": row.pubdate,
        "isbn": row.isbn,
        "comments": row.comments,
        "has_cover": row.has_cover,
        // Whether another one can be brought back.
        "previous_cover": row.previous_cover,
        "can_download": can_download,
        "authors": row.authors,
        "roles": row.roles,
        // Kept, but of no use, for books and comics.
        "issue": row.issue,
        "tags": row.tags,
        "languages": row.languages,
        // From 0 to 5, by halves.
        "calibre_rating": row.calibre_rating.map(|rating| f64::from(rating) / 2.0),
        "status": user.has(Right::Personal).then_some(row.status),
        // The one read last, which the book may no longer have.
        "last_format": row.last_format.filter(|_| user.has(Right::Personal)),
        "formats": formats.iter().map(|(format, size, name, original, unreadable)| json!({
            "format": format,
            "size": size,
            "name": name,
            // Before the file was made smaller, if it was.
            "original_size": original,
            // Why it cannot be read online: `protected`, `failed`, or null.
            "unreadable": unreadable,
        })).collect::<Vec<_>>(),
        "identifiers": identifiers.iter().map(|(t, v)| json!({"type": t, "val": v})).collect::<Vec<_>>(),
        "custom": customs.iter().map(|(l, v)| json!({"label": l, "value": v})).collect::<Vec<_>>(),
    })))
}

pub async fn book_cover(
    State(state): State<AppState>,
    ReaderUser(user): ReaderUser,
    Path(book_id): Path<Uuid>,
) -> Result<Response, AppError> {
    let row: Option<(Uuid, Option<String>)> = sqlx::query_as(
        "SELECT library_id, cover_object_key FROM books WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(book_id)
    .fetch_optional(&state.pool)
    .await?;
    let (library_id, cover) =
        row.ok_or_else(|| AppError::rejected("book_not_found", "no such book"))?;
    auth::library_access(&state.pool, &user, library_id).await?;

    let key = cover.ok_or_else(|| AppError::rejected("no_cover", "the book has no cover"))?;
    let store = state.store.clone();
    let load = move || Ok(store.load(&key)?);
    let cover = state.comics.cover(user.who(), load).await?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], cover.body()).into_response())
}

fn content_type(format: &str) -> &'static str {
    match format.to_uppercase().as_str() {
        "EPUB" => "application/epub+zip",
        "PDF" => "application/pdf",
        "CBZ" => "application/vnd.comicbook+zip",
        "CBR" => "application/vnd.comicbook-rar",
        "MOBI" | "PRC" => "application/x-mobipocket-ebook",
        "AZW3" | "AZW" => "application/vnd.amazon.ebook",
        "TXT" => "text/plain",
        _ => "application/octet-stream",
    }
}

/// Downloads a file. Requires the download right.
pub async fn download_format(
    State(state): State<AppState>,
    ReaderUser(user): ReaderUser,
    Path((book_id, format)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    send_format(&state, &user, book_id, &format, &headers).await
}

/// A file that this person can download.
pub async fn downloadable(
    state: &AppState,
    user: &AuthUser,
    book_id: Uuid,
    format: &str,
) -> Result<FormatFile, AppError> {
    let file = open_format(state, user, book_id, format).await?;
    match file.can_download {
        true => Ok(file),
        false => Err(AppError::NoDownload),
    }
}

pub async fn send_format(
    state: &AppState,
    user: &AuthUser,
    book_id: Uuid,
    format: &str,
    headers: &HeaderMap,
) -> Result<Response, AppError> {
    let file = downloadable(state, user, book_id, format).await?;
    file.serve(state, Disposition::Attachment, headers).await
}

/// The file whose version with text is wanted, for those who can download it.
async fn scanned(
    state: &AppState,
    user: &AuthUser,
    book_id: Uuid,
    format: &str,
) -> Result<FormatFile, AppError> {
    let file = open_format(state, user, book_id, format).await?;
    match file.can_download {
        true if file.format == "PDF" => Ok(file),
        true => Err(no_text()),
        false => Err(AppError::NoDownload),
    }
}

fn no_text() -> AppError {
    AppError::rejected("scan_copy_missing", "there is no version with text")
}

/// Has the version of a scanned PDF whose text can be selected made.
async fn ask_text(
    State(state): State<AppState>,
    user: AuthUser,
    Path((book_id, format)): Path<(Uuid, String)>,
) -> Result<Json<Value>, AppError> {
    scanned(&state, &user, book_id, &format).await?;
    match scans::copies::ask(&state.pool, book_id).await? {
        true => Ok(Json(scans::copies::describe(&state.pool, book_id).await?)),
        false => Err(no_text()),
    }
}

/// Downloads this version. Requires the download right, as the original.
async fn download_text(
    State(state): State<AppState>,
    ReaderUser(user): ReaderUser,
    Path((book_id, format)): Path<(Uuid, String)>,
) -> Result<Response, AppError> {
    let mut file = scanned(&state, &user, book_id, &format).await?;
    let copy = scans::copies::stored(&state.pool, book_id).await?;
    file.object_key = Some(copy.ok_or_else(no_text)?);
    file.original_name.push_str(" (text)");
    file.into_response(&state, Disposition::Attachment).await
}

/// Serves a file to the online reader. Library access is enough.
///
/// The browser has to receive the content to display it, so the download right
/// controls the download feature; it is not copy protection.
async fn read_format(
    State(state): State<AppState>,
    user: AuthUser,
    Path((book_id, format)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let mut file = open_format(&state, &user, book_id, &format).await?;
    if kindle::is_format(&file.format) {
        // Tells first that the original is missing.
        file.stored_key()?;
        file.object_key = Some(reading_copies::stored(&state.pool, book_id, &file.format).await?);
        file.format = "EPUB".to_string();
    }
    file.serve(&state, Disposition::Inline, &headers).await
}

/// Reads `bytes=first-last` and `bytes=first-`. A server may ignore the header, which this
/// does with the other forms: the whole file is then sent.
fn parse_range(value: &str) -> Option<Range<u64>> {
    let (first, last) = value.strip_prefix("bytes=")?.split_once('-')?;
    let first: u64 = first.parse().ok()?;
    let end = match last {
        "" => u64::MAX,
        last => last.parse::<u64>().ok()?.checked_add(1)?,
    };
    (first < end).then_some(first..end)
}

/// Sends some bytes of a file, unless it can only be read whole.
async fn read_part(
    state: &AppState,
    file: &FormatFile,
    range: Range<u64>,
) -> Result<Option<Response>, AppError> {
    let (store, key) = (state.store.clone(), file.stored_key()?);
    let start = range.start;
    let place = share::to_send(file.reader.user.who()).await?;
    let Some(part) = blocking(move || Ok(store.open_range(&key, range)?)).await? else {
        return Ok(None);
    };
    let total = part.total;
    let len = part.plain.len.unwrap_or(0);
    if len == 0 {
        let size = [(header::CONTENT_RANGE, format!("bytes */{total}"))];
        return Ok(Some(
            (StatusCode::RANGE_NOT_SATISFIABLE, size).into_response(),
        ));
    }
    let (_, body) = send(place, file.reader.clone(), move || Ok(part.plain)).await?;
    let headers = [
        (header::CONTENT_TYPE, content_type(&file.format).to_string()),
        (header::CONTENT_LENGTH, len.to_string()),
        (
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{total}", start + len - 1),
        ),
    ];
    Ok(Some(
        (StatusCode::PARTIAL_CONTENT, headers, body).into_response(),
    ))
}

/// A stored file the user may at least read.
pub struct FormatFile {
    pub format: String,
    object_key: Option<String>,
    original_name: String,
    can_download: bool,
    reader: Reader,
}

/// Who receives a file.
#[derive(Clone)]
struct Reader {
    pool: PgPool,
    user: AuthUser,
    library: Uuid,
    /// Takes the file away, instead of reading it in the interface.
    downloads: bool,
}

impl Reader {
    /// Refuses who lost their access since the file was asked for: a large one can take hours.
    async fn still(&self) -> Result<(), AppError> {
        let can_download = auth::still_reads(&self.pool, &self.user, self.library).await?;
        match can_download || !self.downloads {
            true => Ok(()),
            false => Err(AppError::NoDownload),
        }
    }
}

impl FormatFile {
    /// Name of the file in object storage.
    pub fn stored_key(&self) -> Result<String, AppError> {
        self.object_key
            .clone()
            .ok_or_else(|| AppError::rejected("file_missing", "the file is not in storage"))
    }

    /// Sends the file, or the part of it that is asked.
    async fn serve(
        mut self,
        state: &AppState,
        disposition: Disposition,
        headers: &HeaderMap,
    ) -> Result<Response, AppError> {
        self.take(disposition);
        // Changes when the file is replaced, so that nobody mixes parts of two files.
        let digest = Sha256::digest(self.stored_key()?);
        let etag = format!("\"{}\"", hex::encode(&digest[..8]));
        let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
        if header(header::IF_MATCH).is_some_and(|expected| expected != etag && expected != "*") {
            return Ok(StatusCode::PRECONDITION_FAILED.into_response());
        }
        let is_same = header(header::IF_RANGE).is_none_or(|expected| expected == etag);
        let range = header(header::RANGE).filter(|_| is_same);
        let part = match range.and_then(parse_range) {
            Some(range) => read_part(state, &self, range).await?,
            None => None,
        };
        let mut response = match part {
            Some(part) => part,
            None => self.into_response(state, disposition).await?,
        };
        let etag = etag.parse().expect("hexadecimal digits");
        let headers = response.headers_mut();
        headers.insert(header::ETAG, etag);
        headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        Ok(response)
    }

    /// What is checked again while the file is sent depends on what it is for.
    fn take(&mut self, disposition: Disposition) {
        self.reader.downloads = matches!(disposition, Disposition::Attachment);
    }

    async fn into_response(
        mut self,
        state: &AppState,
        disposition: Disposition,
    ) -> Result<Response, AppError> {
        self.take(disposition);
        let (store, key) = (state.store.clone(), self.stored_key()?);
        let place = share::to_send(self.reader.user.who()).await?;
        let (len, body) = send(place, self.reader, move || store.open(&key)).await?;
        let disposition = disposition.named(&self.original_name, &self.format.to_lowercase());
        let mut response = (
            [
                (header::CONTENT_TYPE, content_type(&self.format).to_string()),
                (header::CONTENT_DISPOSITION, disposition),
            ],
            body,
        )
            .into_response();
        if let Some(len) = len {
            response
                .headers_mut()
                .insert(header::CONTENT_LENGTH, len.into());
        }
        Ok(response)
    }
}

/// Sends a stored file as it is decrypted. If the file turns out to be damaged,
/// the response breaks off, so the client does not take it for a whole file.
async fn send(
    place: OwnedSemaphorePermit,
    reader: Reader,
    open: impl FnOnce() -> anyhow::Result<Plain> + Send + 'static,
) -> Result<(Option<u64>, Body), AppError> {
    /// Read at a time, on a thread that is not held while the client is slow.
    const BLOCK: u64 = 64 * 1024;
    /// Between two checks of the rights of the reader.
    const OFTEN: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 120 });

    fn next(mut plain: Plain) -> std::io::Result<Option<(Vec<u8>, Plain)>> {
        let mut block = Vec::new();
        plain.by_ref().take(BLOCK).read_to_end(&mut block)?;
        Ok((!block.is_empty()).then_some((block, plain)))
    }

    // The first block is read before answering, to report most errors properly.
    let (len, first) = blocking(move || {
        let plain = open()?;
        let len = plain.len;
        Ok((len, next(plain).map_err(anyhow::Error::from)?))
    })
    .await?;
    let Some((block, plain)) = first else {
        return Ok((len, Body::empty()));
    };
    let start = (plain, reader, auth::Again::every(OFTEN));
    let rest = stream::try_unfold(start, |(plain, reader, mut again)| async move {
        let still = again.check(reader.still()).await;
        still.map_err(|e| std::io::Error::other(format!("{e:?}")))?;
        let next = tokio::task::spawn_blocking(move || next(plain)).await??;
        Ok::<_, std::io::Error>(next.map(|(block, plain)| (block, (plain, reader, again))))
    });
    // Kept until the client has everything, or leaves.
    let body = stream::iter([Ok::<_, std::io::Error>(block)])
        .chain(rest)
        .map(move |block| {
            let _ = &place;
            block
        });
    Ok((len, Body::from_stream(body)))
}

/// Finds a file and checks that the user has access to its library.
pub async fn open_format(
    state: &AppState,
    user: &AuthUser,
    book_id: Uuid,
    format: &str,
) -> Result<FormatFile, AppError> {
    let fmt = format.to_uppercase();
    let row: Option<(Uuid, Option<String>, String)> = sqlx::query_as(
        "SELECT b.library_id, bf.object_key, bf.original_name FROM book_formats bf \
         JOIN books b ON b.id = bf.book_id \
         WHERE bf.book_id = $1 AND bf.format = $2 AND b.deleted_at IS NULL",
    )
    .bind(book_id)
    .bind(&fmt)
    .fetch_optional(&state.pool)
    .await?;

    let (library_id, object_key, original_name) = row.ok_or_else(no_format)?;

    let (_role, can_download) = auth::library_access(&state.pool, user, library_id).await?;
    Ok(FormatFile {
        format: fmt,
        object_key,
        original_name,
        can_download,
        reader: Reader {
            pool: state.pool.clone(),
            user: user.clone(),
            library: library_id,
            downloads: false,
        },
    })
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use futures_util::StreamExt;
    use serde_json::{json, Value};
    use sqlx::PgPool;
    use uuid::Uuid;

    use crate::test_support::{epub, index, pdf, TestApp, Token};

    #[sqlx::test]
    async fn a_file_is_sent_whatever_its_name(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let who = app.member(library, "read_write", true).await;
        // As a browser sends it.
        let path = format!("/libraries/{library}/books");
        let file = crate::test_support::epub(&["Summer"]);
        let (status, added) = app.send_file(&who, &path, "Été.epub", &file).await;
        assert_eq!(status, StatusCode::OK);
        let book = added["book_id"].as_str().unwrap();
        let encoded = "filename*=UTF-8''%C3%89t%C3%A9";

        let long = "é".repeat(3000);
        for name in [
            "",
            "E\u{301}te\u{301}",
            "日本 «x»",
            "a\"\\b",
            "a\r\nX-Added: 1",
            &long,
        ] {
            if !name.is_empty() {
                sqlx::query("UPDATE book_formats SET original_name = $1")
                    .bind(name)
                    .execute(&app.pool)
                    .await
                    .unwrap();
            }
            for (end, kind) in [("", "attachment"), ("/read", "inline")] {
                let path = format!("/books/{book}/formats/EPUB{end}");
                let (status, headers, content) = app.get_with(&who, &path, &[]).await;
                assert_eq!(status, StatusCode::OK, "{path} {name}");
                assert_eq!(content, file);
                assert!(!headers.contains_key("x-added"));
                let named = headers[header::CONTENT_DISPOSITION].to_str().unwrap();
                assert!(named.starts_with(kind), "{named}");
                assert!(!name.is_empty() || named.contains(encoded), "{named}");
            }
        }
    }

    #[sqlx::test]
    async fn a_file_stops_once_its_reader_lost_access(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let who = app.member(library, "read", true).await;
        let book = app.book(library, "EPUB", &vec![7; 300 << 10]).await;
        for (range, is_member) in [("bytes=0-", true), ("bytes=0-", false), ("none", false)] {
            app.join(library, &who, "read", true).await;
            let request = Request::get(format!("/api/books/{book}/formats/EPUB/read"));
            let request = request.header(header::RANGE, range);
            let answer = app.start(&who, request, Body::empty()).await;
            assert!(answer.status().is_success());
            let mut content = answer.into_body().into_data_stream();
            assert!(content.next().await.unwrap().is_ok());
            if !is_member {
                sqlx::query("DELETE FROM library_members WHERE library_id = $1")
                    .bind(library)
                    .execute(&app.pool)
                    .await
                    .unwrap();
            }
            let rest: Vec<_> = content.collect().await;
            assert_eq!(rest.iter().all(Result::is_ok), is_member, "{range}");
        }
    }

    #[sqlx::test]
    async fn what_matters_to_a_reader_is_checked_again(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let who = app.member(library, "read", true).await;
        let program = app.program(&who, None, None).await;
        let book = app.book(library, "EPUB", &vec![7; 300 << 10]).await;
        let set = "UPDATE library_members SET can_download = ";
        for (who, path, change, goes_on) in [
            (&who, "/read", format!("{set}false"), true),
            (&who, "", format!("{set}false"), false),
            (&program, "", format!("{set}false"), false),
            (
                &program,
                "",
                "UPDATE users SET email = 'b@example.org'".into(),
                true,
            ),
            (
                &program,
                "",
                "UPDATE api_tokens SET rights = '{catalogue}'".into(),
                false,
            ),
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!("{set}true")))
                .execute(&app.pool)
                .await
                .unwrap();
            let request = Request::get(format!("/api/books/{book}/formats/EPUB{path}"));
            let answer = app.start(who, request, Body::empty()).await;
            assert!(answer.status().is_success());
            let mut content = answer.into_body().into_data_stream();
            assert!(content.next().await.unwrap().is_ok());
            sqlx::query(sqlx::AssertSqlSafe(change.clone()))
                .execute(&app.pool)
                .await
                .unwrap();
            let rest: Vec<_> = content.collect().await;
            assert_eq!(rest.iter().all(Result::is_ok), goes_on, "{path} {change}");
        }
    }

    #[tokio::test]
    async fn a_database_that_is_absent_for_a_moment_stops_nothing() {
        use crate::{auth::Again, error::AppError};
        let mut again = Again::every(std::time::Duration::ZERO);
        let absent = async { Err(AppError::Database(sqlx::Error::PoolTimedOut)) };
        assert!(again.check(absent).await.is_ok());
        let refused = async { Err(AppError::Forbidden) };
        assert!(again.check(refused).await.is_err());
    }

    #[sqlx::test]
    async fn two_files_removed_at_once_do_not_leave_a_book_without_any(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let who = app.member(library, "read_write", true).await;
        let book = app.book(library, "EPUB", b"content").await;
        let path = format!("/books/{book}/formats?replace=true");
        let sent = app.send_file(&who, &path, "a.pdf", &pdf(&["Sheet"])).await;
        assert_eq!(sent.0, StatusCode::OK);
        // Someone else removes the other one.
        let mut tx = app.pool.begin().await.unwrap();
        for query in [
            "SELECT FROM books WHERE id = $1 FOR NO KEY UPDATE",
            "DELETE FROM book_formats WHERE book_id = $1 AND format = 'EPUB'",
        ] {
            sqlx::query(query)
                .bind(book)
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        let request = Request::delete(format!("/api/books/{book}/formats/PDF"));
        let removed = app.start(&who, request, Body::empty());
        let (removed, ()) = tokio::join!(removed, async {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            tx.commit().await.unwrap();
        });
        assert!(removed.status().is_client_error());
    }

    #[sqlx::test]
    async fn only_writers_give_files_to_a_book(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", &epub(&["One"])).await;
        let path = format!("/books/{book}/formats");
        for (who, expected) in [
            (app.user().await, StatusCode::FORBIDDEN),
            (
                app.member(library, "read", true).await,
                StatusCode::FORBIDDEN,
            ),
            (
                app.member(library, "read_write", false).await,
                StatusCode::OK,
            ),
            (app.member(library, "admin", false).await, StatusCode::OK),
        ] {
            let path = format!("{path}?replace=true");
            let sent = app.send_file(&who, &path, "a.pdf", &pdf(&["Sheet"])).await;
            assert_eq!(sent.0, expected, "{}", sent.1);
        }
        let writer = app.member(library, "read_write", false).await;
        app.post(&writer, &format!("/books/{book}/trash"), json!({}))
            .await;
        let (_, body) = app.send_file(&writer, &path, "a.pdf", &pdf(&["2"])).await;
        assert_eq!(body["code"], "book_not_found");
    }

    #[sqlx::test]
    async fn an_export_keeps_a_file_that_someone_replaces(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let book = app.book(library, "PDF", &pdf(&["Old"])).await;
        let key: String = sqlx::query_scalar("SELECT object_key FROM book_formats")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        let export = crate::discarded::Keep::new();
        let path = format!("/books/{book}/formats?replace=true");
        let (_, body) = app.send_file(&writer, &path, "a.pdf", &pdf(&["New"])).await;
        assert_eq!(body["status"], "replaced");
        assert!(app.store.load(&key).is_ok());
        drop(export);
        app.remove_replaced().await;
        assert!(app.store.load(&key).is_err());
    }

    #[sqlx::test]
    async fn a_file_that_a_task_reads_is_replaced_and_removed(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let book = app.book(library, "EPUB", &epub(&["Whales"])).await;
        let path = format!("/books/{book}/formats");
        app.send_file(&writer, &path, "a.pdf", &pdf(&["Old"])).await;

        for replaced in [true, false] {
            // As the task that writes the text of a file: twice in its row.
            let mut task = app.pool.begin().await.unwrap();
            // It is not the one that gives up.
            sqlx::query("SET LOCAL deadlock_timeout = '30s'")
                .execute(&mut *task)
                .await
                .unwrap();
            let write =
                "UPDATE book_formats SET index_tries = index_tries + 1 WHERE format = 'PDF'";
            sqlx::query(write).execute(&mut *task).await.unwrap();
            let change = async {
                if replaced {
                    let path = format!("{path}?replace=true");
                    let new = pdf(&["New"]);
                    return app.send_file(&writer, &path, "b.pdf", &new).await.0;
                }
                app.delete(&writer, &format!("/v1{path}/PDF")).await
            };
            let meet = async {
                let waits = "SELECT count(*) FROM pg_stat_activity \
                     WHERE datname = current_database() AND wait_event_type = 'Lock'";
                while sqlx::query_scalar::<_, i64>(waits)
                    .fetch_one(&app.pool)
                    .await
                    .unwrap()
                    == 0
                {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                sqlx::query(write).execute(&mut *task).await.unwrap();
                task.commit().await.unwrap();
            };
            let both = async { tokio::join!(change, meet) };
            let both = tokio::time::timeout(std::time::Duration::from_secs(30), both).await;
            let (status, ()) = both.expect("the change waits for the task");
            assert!(status.is_success(), "replaced: {replaced}, {status}");
        }
    }

    #[sqlx::test]
    async fn a_file_is_added_then_replaced_only_when_asked(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let old = epub(&["Old whales"]);
        let book = app.book(library, "EPUB", &old).await;
        let path = format!("/books/{book}/formats");
        let record = app.get_json(&writer, &format!("/books/{book}")).await;
        let position = json!({ "format": "EPUB", "position": { "cfi": "x" } });
        let at = format!("/books/{book}/position");
        assert_eq!(app.put_json(&writer, &at, position).await, StatusCode::OK);
        index(&app).await.unwrap();

        // Another format.
        let sheet = pdf(&["Sheet"]);
        let (_, body) = app.send_file(&writer, &path, "New.pdf", &sheet).await;
        assert_eq!(body, json!({ "status": "added", "format": "PDF" }));
        assert_eq!(app.stored_objects(), 2);

        // The same file again, then one that is not what it claims to be.
        let (_, body) = app.send_file(&writer, &path, "New.pdf", &sheet).await;
        assert_eq!(body["status"], "unchanged");
        let forced = format!("{path}?replace=true");
        let (_, body) = app.send_file(&writer, &forced, "New.epub", &sheet).await;
        assert_eq!(body["code"], "wrong_content");

        // The same format.
        let new = epub(&["New sharks"]);
        let (status, body) = app.send_file(&writer, &path, "Other.epub", &new).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["code"], "format_exists");
        assert_eq!(body["params"], json!({ "format": "EPUB", "name": "test" }));
        assert_eq!(app.stored_objects(), 2);
        let file = format!("{path}/EPUB");
        assert!(app.get(&writer, &file).await.1 == old);

        let (_, body) = app.send_file(&writer, &forced, "Other.epub", &new).await;
        assert_eq!(body, json!({ "status": "replaced", "format": "EPUB" }));
        assert!(app.get(&writer, &file).await.1 == new);
        // The old one is gone.
        app.remove_replaced().await;
        assert_eq!(app.stored_objects(), 2);

        // What the text gives follows. The rest of the book stays.
        index(&app).await.unwrap();
        let text: Vec<String> = sqlx::query_scalar(
            "SELECT content FROM passages WHERE book_id = $1 AND format = 'EPUB'",
        )
        .bind(book)
        .fetch_all(&app.pool)
        .await
        .unwrap();
        assert!(text.concat().contains("New sharks") && !text.concat().contains("whales"));
        let position = format!("/books/{book}/position?format=EPUB");
        let kept = app.get_json(&writer, &position).await;
        assert_eq!(kept["position"], json!({ "cfi": "x" }));
        let mut now = app.get_json(&writer, &format!("/books/{book}")).await;
        assert_eq!(now["formats"][0]["name"], "Other");
        for field in ["formats", "status", "last_format"] {
            now[field] = record[field].clone();
        }
        assert_eq!(now, record);

        let actions: Vec<String> = sqlx::query_scalar(
            "SELECT action FROM audit_log WHERE action LIKE 'book.format%' \
             AND outcome = 'success' ORDER BY id",
        )
        .fetch_all(&app.pool)
        .await
        .unwrap();
        assert_eq!(actions, ["book.format", "book.format_replace"]);
    }

    #[sqlx::test]
    async fn a_book_can_be_looked_for_in_the_shops(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let reader = app.member(library, "read", false).await;
        let admin = app.member(library, "admin", false).await;
        sqlx::query(
            "UPDATE users SET is_global_admin = TRUE WHERE id = (SELECT user_id \
             FROM library_members WHERE library_id = $1 AND role = 'admin')",
        )
        .bind(library)
        .execute(&app.pool)
        .await
        .unwrap();
        let settings = "/admin/settings/absent";
        let book = app.book(library, "EPUB", &epub(&["One"])).await;
        let path = format!("/books/{book}");
        let offers = async || -> Vec<(String, String)> {
            let record = app.get_json(&reader, &path).await;
            let offers = record["offers"].as_array().unwrap().iter();
            let text = |value: &Value| value.as_str().unwrap().to_string();
            offers
                .map(|o| (text(&o["name"]), text(&o["url"])))
                .collect()
        };
        assert_eq!(offers().await.len(), 4);
        let edit = json!({ "title": "Été", "authors": ["Zoé", "Ann"], "languages": ["fr"],
            "identifiers": [{ "type": "isbn", "val": "9782070360024" },
                { "type": "amazon_de", "val": "B00DEUTSCH" }] });
        assert_eq!(app.patch(&writer, &path, edit).await, StatusCode::OK);
        let found = offers().await;
        let first = "https://www.amazon.fr/s?k=9782070360024";
        assert_eq!(found[0], ("Amazon.fr".into(), first.into()));
        let page = "https://www.amazon.de/dp/B00DEUTSCH";
        assert!(found.contains(&("Amazon.de".into(), page.into())));

        // Those chosen before sites had languages. What was removed does not come back.
        let before = r#"[{"name":"Mine","url":"https://x.org/?q={query}","enabled":true},
            {"name":"A","url":"https://www.amazon.fr/s?k={query}","enabled":true},
            {"name":"Off","url":"https://y.org/?q={query}","enabled":false}]"#;
        sqlx::query("INSERT INTO app_settings (key, value) VALUES ('shops', $1)")
            .bind(before)
            .execute(&app.pool)
            .await
            .unwrap();
        let names = |found: Vec<(String, String)>| -> Vec<String> {
            found.into_iter().map(|(name, _)| name).collect()
        };
        assert_eq!(names(offers().await), ["A", "Mine"]);
        let shops = app.get_json(&admin, settings).await;
        assert_eq!(shops["shops"][1]["languages"], json!(["fra"]));
        assert_eq!(shops["known"].as_array().unwrap().len(), 9);

        // The administrator chooses the languages, whatever the share of absent books.
        let change = json!({ "share": 0, "shops": [
            { "name": "A", "url": "https://www.amazon.fr/s?k={query}", "enabled": true, "languages": [] },
            { "name": "Mine", "url": "https://x.org/?q={query}", "enabled": true, "languages": ["French"] } ] });
        assert_eq!(
            app.put_json(&reader, settings, change.clone()).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(app.put_json(&admin, settings, change).await, StatusCode::OK);
        assert_eq!(names(offers().await), ["Mine", "A"]);
        let wrong = json!({ "shops": [{ "name": "A", "url": "https://x.org/?q={query}",
            "enabled": true, "languages": ["blabla"] }] });
        assert_eq!(
            app.put_json(&admin, settings, wrong).await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            app.put_json(&admin, settings, json!({ "shops": [] })).await,
            StatusCode::OK
        );
        assert_eq!(offers().await, []);
    }

    #[sqlx::test]
    async fn the_format_read_last_is_told_to_its_reader(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let ada = app.member(library, "read", true).await;
        let bob = app.member(library, "read", true).await;
        let book = app.book(library, "EPUB", &epub(&["One"])).await;
        let other = app.book(library, "EPUB", &epub(&["Two"])).await;
        let last = async |who: &Token, book: Uuid| {
            let record = app.get_json(who, &format!("/books/{book}")).await;
            record["last_format"].clone()
        };
        assert_eq!(last(&ada, book).await, Value::Null);
        let at = format!("/books/{book}/position");
        for format in ["epub", "PDF", "EPUB", "PDF"] {
            let place = json!({ "format": format, "position": { "page": 1 } });
            assert_eq!(app.put_json(&ada, &at, place).await, StatusCode::OK);
            assert_eq!(last(&ada, book).await, format.to_uppercase());
        }
        assert_eq!(last(&bob, book).await, Value::Null);
        assert_eq!(last(&ada, other).await, Value::Null);
    }

    #[sqlx::test]
    async fn a_file_of_another_book_is_told_first(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let sheet = pdf(&["Sheet"]);
        app.upload(&writer, library, "Atlas.pdf", &sheet).await;
        let book = app.book(library, "EPUB", &epub(&["One"])).await;
        let path = format!("/books/{book}/formats");
        let (_, body) = app.send_file(&writer, &path, "a.pdf", &sheet).await;
        assert_eq!(body["code"], "file_elsewhere");
        assert_eq!(body["params"], json!({ "title": "Atlas" }));
        let path = format!("{path}?elsewhere=true");
        let (_, body) = app.send_file(&writer, &path, "a.pdf", &sheet).await;
        assert_eq!(body["status"], "added");
    }

    #[sqlx::test]
    async fn files_of_any_size_are_sent_whole(pool: PgPool) {
        let key = crate::sealed::RecoveryPrivateKey::generate().public();
        let app = TestApp::with_recovery(pool, Some(key));
        let library = app.library().await;
        let member = app.member(library, "read", true).await;
        for len in [0, 10, 256 * 1024, 700_001] {
            let content: Vec<u8> = (0..len).map(|i| (i / 251) as u8).collect();
            let book = app.book(library, "PDF", &content).await;
            let (status, body) = app
                .get(&member, &format!("/books/{book}/formats/PDF"))
                .await;
            assert_eq!(status, StatusCode::OK);
            assert!(body == content, "{len} bytes");
        }
    }

    #[sqlx::test]
    async fn roles_limit_what_members_can_change(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "PDF", b"existing").await;

        for (role, writes, manages) in [
            ("read", false, false),
            ("read_write", true, false),
            ("admin", true, true),
        ] {
            let member = app.member(library, role, false).await;
            let refused = StatusCode::FORBIDDEN;

            // Changing books
            let upload = app
                .upload(
                    &member,
                    library,
                    "new.pdf",
                    format!("%PDF-{role}").as_bytes(),
                )
                .await;
            assert_eq!(upload, if writes { StatusCode::OK } else { refused });
            // Without an AI key, an authorised request stops at the configuration.
            let proposals = app
                .post(
                    &member,
                    &format!("/books/{book}/proposals"),
                    json!({ "source": "ai", "language": "fr" }),
                )
                .await;
            let unconfigured = StatusCode::BAD_REQUEST;
            assert_eq!(proposals, if writes { unconfigured } else { refused });

            // Managing the library
            let base = format!("/libraries/{library}");
            let (members, _) = app.get(&member, &format!("{base}/members")).await;
            assert_eq!(members, if manages { StatusCode::OK } else { refused });
            let import = app
                .post(
                    &member,
                    &format!("{base}/import"),
                    json!({ "path": "/missing" }),
                )
                .await;
            assert_eq!(import, if manages { unconfigured } else { refused });
            if !manages {
                for (path, body) in [
                    (
                        "members",
                        json!({ "user_id": Uuid::new_v4(), "role": "admin" }),
                    ),
                    ("export", json!({ "path": "/missing" })),
                    ("index", json!({})),
                ] {
                    let status = app.post(&member, &format!("{base}/{path}"), body).await;
                    assert_eq!(status, refused, "{role} on {path}");
                }
            }
        }
    }

    #[sqlx::test]
    async fn parts_of_a_file_can_be_read(pool: PgPool) {
        let content: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let recovery = crate::sealed::RecoveryPrivateKey::generate().public();
        // Files that were stored in one piece can only be read whole.
        for (recovery, in_parts) in [(Some(recovery), true), (None, true), (None, false)] {
            let app = TestApp::with_recovery(pool.clone(), recovery);
            let library = app.library().await;
            let book = app.book(library, "PDF", &content).await;
            if !in_parts {
                app.store_in_one_piece(book, &content).await;
            }
            let reader = app.member(library, "read", false).await;
            let stranger = app.user().await;
            let path = format!("/books/{book}/formats/PDF/read");

            let whole = app.get_with(&reader, &path, &[]).await;
            assert_eq!(whole.0, StatusCode::OK);
            let etag = whole.1[header::ETAG].to_str().unwrap().to_string();

            let range = ("range", "bytes=65530-131080");
            let (status, headers, body) = app.get_with(&reader, &path, &[range]).await;
            if in_parts {
                assert_eq!(status, StatusCode::PARTIAL_CONTENT);
                assert_eq!(headers[header::CONTENT_RANGE], "bytes 65530-131080/200000");
                assert_eq!(headers[header::ETAG], etag.as_str());
                assert!(body == content[65530..=131080]);

                let end = ("range", "bytes=199999-999999");
                let (_, headers, body) = app.get_with(&reader, &path, &[end]).await;
                assert_eq!(headers[header::CONTENT_RANGE], "bytes 199999-199999/200000");
                assert!(body == content[199_999..]);

                let after = ("range", "bytes=200000-200001");
                let (status, headers, _) = app.get_with(&reader, &path, &[after]).await;
                assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);
                assert_eq!(headers[header::CONTENT_RANGE], "bytes */200000");
            } else {
                assert_eq!(status, StatusCode::OK);
                assert!(body == content);
            }

            for other in ["bytes=5-1", "bytes=-5", "bytes=0-1,4-5", "lines=1-2"] {
                let (status, _, _) = app.get_with(&reader, &path, &[("range", other)]).await;
                assert_eq!(status, StatusCode::OK, "{other}");
            }
            for (known, expected) in [
                (etag.as_str(), status),
                ("\"another\"", StatusCode::PRECONDITION_FAILED),
            ] {
                let headers = [range, ("if-match", known)];
                let (status, _, _) = app.get_with(&reader, &path, &headers).await;
                assert_eq!(status, expected, "{known}");
            }
            let (status, _, _) = app.get_with(&stranger, &path, &[range]).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
    }

    #[sqlx::test]
    async fn reading_does_not_need_the_download_right(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "PDF", b"%PDF-content").await;
        let reader = app.member(library, "read", false).await;
        let downloader = app.member(library, "read", true).await;
        let stranger = app.user().await;

        let download = format!("/books/{book}/formats/PDF");
        let read = format!("{download}/read");
        for (who, path, expected) in [
            (&reader, &read, StatusCode::OK),
            (&reader, &download, StatusCode::FORBIDDEN),
            (&downloader, &read, StatusCode::OK),
            (&downloader, &download, StatusCode::OK),
            (&stranger, &read, StatusCode::FORBIDDEN),
            (&stranger, &download, StatusCode::FORBIDDEN),
        ] {
            let (status, body) = app.get(who, path).await;
            assert_eq!(status, expected, "{path}");
            if expected == StatusCode::OK {
                assert_eq!(body, b"%PDF-content");
            }
        }

        for (who, expected) in [(&reader, false), (&downloader, true)] {
            let detail = app.get_json(who, &format!("/books/{book}")).await;
            assert_eq!(detail["can_download"], expected);

            let (_, feed) = app.get(who, &format!("/opds/libraries/{library}")).await;
            let feed = String::from_utf8(feed).unwrap();
            assert!(feed.contains("<entry>"));
            assert_eq!(feed.contains("opds-spec.org/acquisition"), expected);
        }
    }

    #[sqlx::test]
    async fn deleting_is_tried_again_when_others_stop_it(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let admin = app.member(library, "admin", true).await;
        let book = app.book(library, "EPUB", &epub(&["Whales"])).await;
        let path = format!("/books/{book}");
        let formats = format!("{path}/formats");
        app.send_file(&admin, &formats, "a.pdf", &pdf(&["Text"]))
            .await;
        app.fail("DELETE ON book_formats FOR EACH ROW", "40P01", 2)
            .await;
        let status = app.delete(&admin, &format!("/v1{formats}/PDF")).await;
        assert!(status.is_success(), "{status}");

        app.post(&admin, &format!("{path}/trash"), Value::Null)
            .await;
        app.fail("DELETE ON books FOR EACH ROW", "40P01", 2).await;
        let status = app.delete(&admin, &path).await;
        assert_eq!(status, StatusCode::OK);
        let left = "SELECT count(*) FROM books";
        let left: i64 = sqlx::query_scalar(left).fetch_one(&app.pool).await.unwrap();
        assert_eq!(left, 0);
    }

    #[sqlx::test]
    async fn a_file_cleaned_while_it_is_replaced_is_removed(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let book = app.book(library, "EPUB", &epub(&["Whales"])).await;
        // What is listed stays so, for an export.
        let _export = crate::discarded::Keep::new();
        // As the end of a cleaning.
        let mut cleaning = app.pool.begin().await.unwrap();
        sqlx::query("UPDATE book_formats SET object_key = 'cleaned'")
            .execute(&mut *cleaning)
            .await
            .unwrap();
        let path = format!("/books/{book}/formats?replace=true");
        let new = epub(&["Sharks"]);
        let change = app.send_file(&writer, &path, "b.epub", &new);
        let meet = async {
            let waits = "SELECT count(*) FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock'";
            loop {
                let waits = sqlx::query_scalar::<_, i64>(waits).fetch_one(&app.pool);
                if waits.await.unwrap() > 0 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            cleaning.commit().await.unwrap();
        };
        let ((status, _), ()) = tokio::join!(change, meet);
        assert!(status.is_success());
        let listed = "SELECT EXISTS (SELECT FROM discarded_files WHERE object_key = 'cleaned')";
        let listed: bool = sqlx::query_scalar(listed)
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert!(listed);
    }
}
