//! Consultation : liste et détail des livres, couverture, téléchargement de fichier.

use std::io::Read;
use std::ops::Range;

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use futures_util::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::QueryBuilder;
use uuid::Uuid;

use super::AppState;
use crate::audit;
use crate::auth::{self, AuthUser, ReaderUser};
use crate::comic::blocking;
use crate::error::AppError;
use crate::filters::{self, Order, Scope, Sort, Status};
use crate::sealed::Plain;
use crate::sources::Source;
use crate::words::{self, Words};
use crate::{import, metadata};

pub fn routes(max_upload_bytes: usize) -> Router<AppState> {
    // La route d'upload relève la limite de corps (défaut Axum : 2 Mo), trop basse
    // pour un ebook. Les autres routes conservent la limite par défaut.
    let upload = Router::new()
        .route("/libraries/:id/books", get(list_books).post(upload_book))
        .layer(DefaultBodyLimit::max(max_upload_bytes));

    upload
        .route("/books", get(list_books))
        .route("/books/:id", get(book_detail))
        .route("/books/:id/cover", get(book_cover))
        .route("/books/:id/formats/:format", get(download_format))
        .route("/books/:id/formats/:format/read", get(read_format))
        .route("/books/:id/position", get(get_position).put(put_position))
        .route("/books/:id/status", put(put_status))
}

fn ext_format(filename: &str) -> Option<String> {
    filename.rsplit_once('.').map(|(_, e)| e.to_uppercase())
}

/// Téléversement d'un fichier (EPUB, PDF, CBZ…) comme nouveau livre.
/// Requires write access to the library. Duplicates are detected by SHA-256.
async fn upload_book(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    mut multipart: Multipart,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, library_id).await?;

    // Un corps dépassant la limite fait échouer la lecture multipart avec un statut
    // 413 : on le traduit en erreur claire plutôt qu'en « Bad Request » opaque.
    let max_bytes = state.max_upload_bytes;
    let map_mp = |e: axum::extract::multipart::MultipartError| -> AppError {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            AppError::PayloadTooLarge(format!(
                "fichier trop volumineux (maximum {} Mo)",
                max_bytes / (1024 * 1024)
            ))
        } else {
            AppError::BadRequest(e.to_string())
        }
    };

    let mut data: Option<Bytes> = None;
    let mut filename = String::new();
    let mut fmt_hint: Option<String> = None;

    while let Some(field) = multipart.next_field().await.map_err(&map_mp)? {
        match field.name() {
            Some("file") => {
                if let Some(fname) = field.file_name() {
                    filename = fname.to_string();
                    audit::target("book", None, &filename);
                }
                data = Some(field.bytes().await.map_err(&map_mp)?);
            }
            Some("format") => {
                fmt_hint = Some(
                    field
                        .text()
                        .await
                        .map_err(|e| AppError::BadRequest(e.to_string()))?,
                );
            }
            _ => {
                let _ = field.bytes().await;
            }
        }
    }

    let data = data.ok_or_else(|| AppError::BadRequest("champ « file » manquant".to_string()))?;
    let claimed = fmt_hint
        .or_else(|| ext_format(&filename))
        .unwrap_or_default();
    let format = metadata::supported(&claimed)?;

    audit::detail("format", format);

    let sha = hex::encode(Sha256::digest(&data));

    // Déduplication : même empreinte de contenu déjà présente dans la bibliothèque.
    let existing: Option<(Uuid, String, bool)> = sqlx::query_as(
        "SELECT b.id, b.title, b.deleted_at IS NOT NULL AS trashed \
         FROM book_formats f JOIN books b ON b.id = f.book_id \
         WHERE b.library_id = $1 AND f.sha256 = $2 ORDER BY trashed LIMIT 1",
    )
    .bind(library_id)
    .bind(&sha)
    .fetch_optional(&state.pool)
    .await?;
    if let Some((book_id, title, trashed)) = existing {
        audit::target("book", Some(book_id), &title);
        audit::detail("result", if trashed { "restored" } else { "duplicate" });
        if trashed {
            // Adding the file again shows the book is wanted: bring it back with
            // its annotations rather than report a duplicate nobody can see.
            super::trash::restore(&state.pool, book_id).await?;
            return Ok(Json(
                json!({ "status": "restauré", "book_id": book_id, "format": format, "title": title }),
            ));
        }
        return Ok(Json(
            json!({ "status": "doublon", "book_id": book_id, "format": format }),
        ));
    }

    let stem = filename
        .rsplit_once('.')
        .map(|(s, _)| s.to_string())
        .unwrap_or_else(|| filename.clone());
    let (format, meta) = metadata::inspect(format, &filename, data.clone()).await?;
    let title = meta.title.clone();
    let book_id = import::create_book_from_upload(
        &state.pool,
        &state.store,
        library_id,
        &meta,
        format,
        &stem,
        &data,
        &sha,
    )
    .await?;
    audit::target("book", Some(book_id), &title);

    Ok(Json(
        json!({ "status": "importé", "book_id": book_id, "format": format, "title": title }),
    ))
}

/// Library of a book, unless the book is in the trash.
pub async fn book_library(pool: &sqlx::PgPool, book_id: Uuid) -> Result<Uuid, AppError> {
    sqlx::query_scalar("SELECT library_id FROM books WHERE id = $1 AND deleted_at IS NULL")
        .bind(book_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::BadRequest("livre introuvable".to_string()))
}

#[derive(Deserialize)]
struct PositionQuery {
    format: String,
}

/// Dernière position de lecture de l'utilisateur pour ce livre et ce format.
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
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO reading_positions (user_id, book_id, format, position) \
         VALUES ($1, $2, $3, $4::jsonb) \
         ON CONFLICT (user_id, book_id, format) \
         DO UPDATE SET position = EXCLUDED.position, updated_at = now()",
    )
    .bind(user.id)
    .bind(book_id)
    .bind(body.format.to_uppercase())
    .bind(body.position.to_string())
    .execute(&mut *tx)
    .await?;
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
    Ok(Json(json!({ "status": "enregistré" })))
}

#[derive(Deserialize)]
struct StatusBody {
    status: Status,
}

/// Changes the reading status of a book, for this user only.
async fn put_status(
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
struct ListQuery {
    q: Option<String>,
    sort: Option<Sort>,
    #[serde(default)]
    order: Order,
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(Serialize, sqlx::FromRow)]
struct BookSummary {
    id: Uuid,
    library_id: Uuid,
    title: String,
    series: Option<String>,
    series_index: f64,
    has_cover: bool,
    authors: Vec<String>,
    formats: Vec<String>,
    status: String,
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
}

async fn list_books(
    State(state): State<AppState>,
    scope: Scope,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, AppError> {
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let offset = q.offset.unwrap_or(0).max(0);
    let search = q.q.as_deref().map(str::trim).filter(|q| !q.is_empty());

    // Books are counted apart, so that the index of a sort can be read just as
    // far as needed. Searches find all their books anyway.
    let (mut query, count) = match search {
        Some(text) => {
            let words = Words::new(&state.pool, text).await?;
            let query = words.select(
                &scope.libraries,
                "SELECT b.id, count(*) OVER () FROM matches m \
                 JOIN books b ON b.id = m.book_id WHERE ",
            )?;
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

    let mut tx = state.pool.begin().await?;
    words::set_limits(&mut tx).await?;
    let page: Vec<(Uuid, i64)> = query
        .build_query_as()
        .fetch_all(&mut *tx)
        .await
        .map_err(words::error)?;
    let total: i64 = match count {
        Some(mut count) => count.build_query_scalar().fetch_one(&mut *tx).await?,
        None => page.first().map_or(0, |(_, total)| *total),
    };
    tx.commit().await?;

    let mut query = QueryBuilder::new(
        "SELECT b.id, b.library_id, b.title, b.series_index, b.has_cover, \
         (SELECT name FROM series s WHERE s.id = b.series_id) AS series, \
         COALESCE((SELECT array_agg(a.name ORDER BY ba.position) FROM book_authors ba \
           JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id), '{}') AS authors, \
         COALESCE((SELECT array_agg(bf.format ORDER BY bf.format) FROM book_formats bf \
           WHERE bf.book_id = b.id), '{}') AS formats, \
         COALESCE((SELECT array_agg(t.name ORDER BY t.name) FROM book_tags bt \
           JOIN tags t ON t.id = bt.tag_id WHERE bt.book_id = b.id), '{}') AS tags, \
         COALESCE((SELECT array_agg(lg.code ORDER BY bl.position) FROM book_languages bl \
           JOIN languages lg ON lg.id = bl.language_id WHERE bl.book_id = b.id), '{}') AS languages, \
         (SELECT name FROM publishers p WHERE p.id = b.publisher_id) AS publisher, \
         to_char(b.pubdate AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS published, \
         to_char(b.added_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS added, \
         b.cover_color, ",
    );
    query.push(filters::PAGES).push(" AS pages, ");
    filters::push_status(&mut query, scope.user);
    query.push(" AS status, ");
    filters::push_rating(&mut query, scope.user);
    query.push(" AS rating FROM unnest(");
    query.push_bind(page.iter().map(|(id, _)| *id).collect::<Vec<_>>());
    query.push(") WITH ORDINALITY AS p (id, place) JOIN books b ON b.id = p.id ORDER BY p.place");
    let books: Vec<BookSummary> = query.build_query_as().fetch_all(&state.pool).await?;

    Ok(Json(json!({
        "total": total, "limit": limit, "offset": offset, "books": books
    })))
}

#[derive(sqlx::FromRow)]
struct BookDetailRow {
    id: Uuid,
    library_id: Uuid,
    library: String,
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
    authors: Vec<String>,
    tags: Vec<String>,
    languages: Vec<String>,
    calibre_rating: Option<i16>,
    status: String,
}

async fn book_detail(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let row: Option<BookDetailRow> = sqlx::query_as(
        "SELECT b.id, b.library_id, \
         (SELECT name FROM libraries l WHERE l.id = b.library_id) AS library, \
         b.title, b.title_sort, b.author_sort, b.series_index, \
         b.pubdate::text AS pubdate, b.isbn, b.comments, b.has_cover, \
         NULLIF(b.calibre_rating, 0) AS calibre_rating, \
         COALESCE((SELECT r.status FROM reading_status r \
           WHERE r.book_id = b.id AND r.user_id = $2), 'unread') AS status, \
         (SELECT name FROM series s WHERE s.id = b.series_id) AS series, \
         (SELECT name FROM publishers p WHERE p.id = b.publisher_id) AS publisher, \
         COALESCE((SELECT array_agg(a.name ORDER BY ba.position) FROM book_authors ba \
           JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id), '{}') AS authors, \
         COALESCE((SELECT array_agg(t.name ORDER BY t.name) FROM book_tags bt \
           JOIN tags t ON t.id = bt.tag_id WHERE bt.book_id = b.id), '{}') AS tags, \
         COALESCE((SELECT array_agg(lg.code ORDER BY bl.position) FROM book_languages bl \
           JOIN languages lg ON lg.id = bl.language_id WHERE bl.book_id = b.id), '{}') AS languages \
         FROM books b WHERE b.id = $1 AND b.deleted_at IS NULL",
    )
    .bind(book_id)
    .bind(user.id)
    .fetch_optional(&state.pool)
    .await?;

    let row = row.ok_or_else(|| AppError::BadRequest("livre introuvable".to_string()))?;
    let (role, can_download) = auth::library_access(&state.pool, &user, row.library_id).await?;

    let formats: Vec<(String, i64, String)> = sqlx::query_as(
        "SELECT format, file_size, original_name FROM book_formats WHERE book_id = $1 ORDER BY format",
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

    let columns: Vec<(String, String, String, bool, String)> = sqlx::query_as(
        "SELECT label, name, datatype, is_multiple, display::text FROM custom_columns \
         WHERE library_id = $1 ORDER BY name",
    )
    .bind(row.library_id)
    .fetch_all(&state.pool)
    .await?;
    let columns: Vec<Value> = columns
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

    // Those who can ask for metadata are told where the record would go.
    let sources = match role.as_str() {
        "read" => Vec::new(),
        _ => Source::all(&state.settings).await?,
    };
    let sources: Vec<Value> = sources
        .iter()
        .map(|s| json!({ "id": s.id(), "name": s.name(), "server": s.server() }))
        .collect();

    Ok(Json(json!({
        "id": row.id,
        "sources": sources,
        "can_write": role != "read",
        "custom_columns": columns,
        "library_id": row.library_id,
        "library": row.library,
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
        "can_download": can_download,
        "authors": row.authors,
        "tags": row.tags,
        "languages": row.languages,
        // From 0 to 5, by halves.
        "calibre_rating": row.calibre_rating.map(|rating| f64::from(rating) / 2.0),
        "status": row.status,
        "formats": formats.iter().map(|(f, s, n)| json!({"format": f, "size": s, "name": n})).collect::<Vec<_>>(),
        "identifiers": identifiers.iter().map(|(t, v)| json!({"type": t, "val": v})).collect::<Vec<_>>(),
        "custom": customs.iter().map(|(l, v)| json!({"label": l, "value": v})).collect::<Vec<_>>(),
    })))
}

async fn book_cover(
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
        row.ok_or_else(|| AppError::BadRequest("livre introuvable".to_string()))?;
    auth::library_access(&state.pool, &user, library_id).await?;

    let key = cover.ok_or_else(|| AppError::BadRequest("pas de couverture".to_string()))?;
    let bytes = state.store.load(&key)?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response())
}

fn content_type(format: &str) -> &'static str {
    match format.to_uppercase().as_str() {
        "EPUB" => "application/epub+zip",
        "PDF" => "application/pdf",
        "CBZ" => "application/vnd.comicbook+zip",
        "CBR" => "application/vnd.comicbook-rar",
        "MOBI" => "application/x-mobipocket-ebook",
        "AZW3" => "application/vnd.amazon.ebook",
        "TXT" => "text/plain",
        _ => "application/octet-stream",
    }
}

/// Downloads a file. Requires the download right.
async fn download_format(
    State(state): State<AppState>,
    ReaderUser(user): ReaderUser,
    Path((book_id, format)): Path<(Uuid, String)>,
) -> Result<Response, AppError> {
    let file = open_format(&state, &user, book_id, &format).await?;
    if !file.can_download {
        return Err(AppError::Forbidden);
    }
    file.into_response(&state, "attachment").await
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
    let file = open_format(&state, &user, book_id, &format).await?;
    // Changes when the file is replaced, so that nobody mixes parts of two files.
    let digest = Sha256::digest(file.stored_key()?);
    let etag = format!("\"{}\"", hex::encode(&digest[..8]));
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    if header(header::IF_MATCH).is_some_and(|expected| expected != etag && expected != "*") {
        return Ok(StatusCode::PRECONDITION_FAILED.into_response());
    }
    let part = match header(header::RANGE).and_then(parse_range) {
        Some(range) => read_part(&state, &file, range).await?,
        None => None,
    };
    let mut response = match part {
        Some(part) => part,
        None => file.into_response(&state, "inline").await?,
    };
    let etag = etag.parse().expect("hexadecimal digits");
    response.headers_mut().insert(header::ETAG, etag);
    Ok(response)
}

/// Reads `bytes=first-last`. A server may ignore the header, which this does with
/// the other forms: the whole file is then sent.
fn parse_range(value: &str) -> Option<Range<u64>> {
    let (first, last) = value.strip_prefix("bytes=")?.split_once('-')?;
    let (first, last): (u64, u64) = (first.parse().ok()?, last.parse().ok()?);
    (first <= last).then_some(first..last.checked_add(1)?)
}

/// Sends some bytes of a file, unless it can only be read whole.
async fn read_part(
    state: &AppState,
    file: &FormatFile,
    range: Range<u64>,
) -> Result<Option<Response>, AppError> {
    let (store, key) = (state.store.clone(), file.stored_key()?);
    let start = range.start;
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
    let (_, body) = send(move || Ok(part.plain)).await?;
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
}

impl FormatFile {
    /// Name of the file in object storage.
    pub fn stored_key(&self) -> Result<String, AppError> {
        self.object_key
            .clone()
            .ok_or_else(|| AppError::BadRequest("fichier non stocké".to_string()))
    }

    async fn into_response(
        self,
        state: &AppState,
        disposition: &str,
    ) -> Result<Response, AppError> {
        let (store, key) = (state.store.clone(), self.stored_key()?);
        let (len, body) = send(move || store.open(&key)).await?;
        let filename = format!("{}.{}", self.original_name, self.format.to_lowercase());
        let disposition = format!("{disposition}; filename=\"{}\"", filename.replace('"', ""));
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
    open: impl FnOnce() -> anyhow::Result<Plain> + Send + 'static,
) -> Result<(Option<u64>, Body), AppError> {
    /// Read at a time, on a thread that is not held while the client is slow.
    const BLOCK: u64 = 256 * 1024;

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
    let rest = stream::try_unfold(plain, |plain| async {
        tokio::task::spawn_blocking(move || next(plain)).await?
    });
    let body = stream::iter([Ok(block)]).chain(rest);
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

    let (library_id, object_key, original_name) =
        row.ok_or_else(|| AppError::BadRequest("format introuvable".to_string()))?;

    let (_role, can_download) = auth::library_access(&state.pool, user, library_id).await?;
    Ok(FormatFile {
        format: fmt,
        object_key,
        original_name,
        can_download,
    })
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};
    use serde_json::json;
    use sqlx::PgPool;
    use uuid::Uuid;

    use crate::test_support::TestApp;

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
        // Without a recovery key, files are encrypted in one piece.
        for (recovery, in_parts) in [(Some(recovery), true), (None, false)] {
            let app = TestApp::with_recovery(pool.clone(), recovery);
            let library = app.library().await;
            let book = app.book(library, "PDF", &content).await;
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
}
