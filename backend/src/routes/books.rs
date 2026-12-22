//! Consultation : liste et détail des livres, couverture, téléchargement de fichier.

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::AppState;
use crate::auth::{self, AuthUser};
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries/:id/books", get(list_books))
        .route("/books/:id", get(book_detail))
        .route("/books/:id/cover", get(book_cover))
        .route("/books/:id/formats/:format", get(download_format))
        .route("/books/:id/position", get(get_position).put(put_position))
}

async fn book_library(pool: &sqlx::PgPool, book_id: Uuid) -> Result<Uuid, AppError> {
    sqlx::query_scalar("SELECT library_id FROM books WHERE id = $1")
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
}

/// Enregistre (ou met à jour) la position de lecture.
async fn put_position(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(body): Json<PositionBody>,
) -> Result<Json<Value>, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, &user, library_id).await?;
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
    .execute(&state.pool)
    .await?;
    Ok(Json(json!({ "status": "enregistré" })))
}

#[derive(Deserialize)]
struct ListQuery {
    q: Option<String>,
    sort: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct BookListRow {
    id: Uuid,
    title: String,
    series_index: f64,
    has_cover: bool,
    series: Option<String>,
    authors: Vec<String>,
    formats: Vec<String>,
}

async fn list_books(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, AppError> {
    auth::library_access(&state.pool, &user, library_id).await?;

    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let offset = q.offset.unwrap_or(0).max(0);
    let order = match q.sort.as_deref() {
        Some("recent") => "b.added_at DESC",
        Some("series") => "series NULLS LAST, b.series_index",
        _ => "b.title",
    };

    let sql = format!(
        "SELECT b.id, b.title, b.series_index, b.has_cover, \
         (SELECT name FROM series s WHERE s.id = b.series_id) AS series, \
         COALESCE((SELECT array_agg(a.name ORDER BY ba.position) FROM book_authors ba \
           JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id), '{{}}') AS authors, \
         COALESCE((SELECT array_agg(bf.format ORDER BY bf.format) FROM book_formats bf \
           WHERE bf.book_id = b.id), '{{}}') AS formats \
         FROM books b \
         WHERE b.library_id = $1 AND ($2::text IS NULL OR b.title ILIKE '%' || $2 || '%') \
         ORDER BY {order} LIMIT $3 OFFSET $4"
    );

    let rows: Vec<BookListRow> = sqlx::query_as(&sql)
        .bind(library_id)
        .bind(&q.q)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.pool)
        .await?;

    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM books b \
         WHERE b.library_id = $1 AND ($2::text IS NULL OR b.title ILIKE '%' || $2 || '%')",
    )
    .bind(library_id)
    .bind(&q.q)
    .fetch_one(&state.pool)
    .await?;

    let books: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "title": r.title,
                "series": r.series,
                "series_index": r.series_index,
                "has_cover": r.has_cover,
                "authors": r.authors,
                "formats": r.formats,
            })
        })
        .collect();

    Ok(Json(json!({
        "total": total, "limit": limit, "offset": offset, "books": books
    })))
}

#[derive(sqlx::FromRow)]
struct BookDetailRow {
    id: Uuid,
    library_id: Uuid,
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
}

async fn book_detail(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let row: Option<BookDetailRow> = sqlx::query_as(
        "SELECT b.id, b.library_id, b.title, b.title_sort, b.author_sort, b.series_index, \
         b.pubdate::text AS pubdate, b.isbn, b.comments, b.has_cover, \
         (SELECT name FROM series s WHERE s.id = b.series_id) AS series, \
         (SELECT name FROM publishers p WHERE p.id = b.publisher_id) AS publisher, \
         COALESCE((SELECT array_agg(a.name ORDER BY ba.position) FROM book_authors ba \
           JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id), '{}') AS authors, \
         COALESCE((SELECT array_agg(t.name ORDER BY t.name) FROM book_tags bt \
           JOIN tags t ON t.id = bt.tag_id WHERE bt.book_id = b.id), '{}') AS tags, \
         COALESCE((SELECT array_agg(lg.code ORDER BY bl.position) FROM book_languages bl \
           JOIN languages lg ON lg.id = bl.language_id WHERE bl.book_id = b.id), '{}') AS languages \
         FROM books b WHERE b.id = $1",
    )
    .bind(book_id)
    .fetch_optional(&state.pool)
    .await?;

    let row = row.ok_or_else(|| AppError::BadRequest("livre introuvable".to_string()))?;
    auth::library_access(&state.pool, &user, row.library_id).await?;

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
         JOIN custom_columns cc ON cc.id = ccv.column_id WHERE ccv.book_id = $1 ORDER BY cc.label",
    )
    .bind(book_id)
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(json!({
        "id": row.id,
        "library_id": row.library_id,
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
        "authors": row.authors,
        "tags": row.tags,
        "languages": row.languages,
        "formats": formats.iter().map(|(f, s, n)| json!({"format": f, "size": s, "name": n})).collect::<Vec<_>>(),
        "identifiers": identifiers.iter().map(|(t, v)| json!({"type": t, "val": v})).collect::<Vec<_>>(),
        "custom": customs.iter().map(|(l, v)| json!({"label": l, "value": v})).collect::<Vec<_>>(),
    })))
}

async fn book_cover(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Response, AppError> {
    let row: Option<(Uuid, Option<String>)> =
        sqlx::query_as("SELECT library_id, cover_object_key FROM books WHERE id = $1")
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

async fn download_format(
    State(state): State<AppState>,
    user: AuthUser,
    Path((book_id, format)): Path<(Uuid, String)>,
) -> Result<Response, AppError> {
    let fmt = format.to_uppercase();
    let row: Option<(Uuid, Option<String>, String)> = sqlx::query_as(
        "SELECT b.library_id, bf.object_key, bf.original_name FROM book_formats bf \
         JOIN books b ON b.id = bf.book_id WHERE bf.book_id = $1 AND bf.format = $2",
    )
    .bind(book_id)
    .bind(&fmt)
    .fetch_optional(&state.pool)
    .await?;

    let (library_id, object_key, original_name) =
        row.ok_or_else(|| AppError::BadRequest("format introuvable".to_string()))?;

    let (_role, can_download) = auth::library_access(&state.pool, &user, library_id).await?;
    if !can_download {
        return Err(AppError::Forbidden);
    }

    let key = object_key.ok_or_else(|| AppError::BadRequest("fichier non stocké".to_string()))?;
    let bytes = state.store.load(&key)?;

    let filename = format!("{}.{}", original_name, fmt.to_lowercase());
    let disposition = format!("attachment; filename=\"{}\"", filename.replace('"', ""));
    Ok((
        [
            (header::CONTENT_TYPE, content_type(&fmt).to_string()),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        bytes,
    )
        .into_response())
}
