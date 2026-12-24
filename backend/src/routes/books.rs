//! Consultation : liste et détail des livres, couverture, téléchargement de fichier.

use std::io::Read;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{stream, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::AppState;
use crate::auth::{self, AuthUser};
use crate::comic::blocking;
use crate::error::AppError;
use crate::sealed::Plain;
use crate::storage::EncryptedStore;
use crate::{import, metadata};

pub fn routes(max_upload_bytes: usize) -> Router<AppState> {
    // La route d'upload relève la limite de corps (défaut Axum : 2 Mo), trop basse
    // pour un ebook. Les autres routes conservent la limite par défaut.
    let upload = Router::new()
        .route("/libraries/:id/books", get(list_books).post(upload_book))
        .layer(DefaultBodyLimit::max(max_upload_bytes));

    upload
        .route("/books/:id", get(book_detail))
        .route("/books/:id/cover", get(book_cover))
        .route("/books/:id/formats/:format", get(download_format))
        .route("/books/:id/formats/:format/read", get(read_format))
        .route("/books/:id/position", get(get_position).put(put_position))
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

    let mut data: Option<Vec<u8>> = None;
    let mut filename = String::new();
    let mut fmt_hint: Option<String> = None;

    while let Some(field) = multipart.next_field().await.map_err(&map_mp)? {
        match field.name() {
            Some("file") => {
                if let Some(fname) = field.file_name() {
                    filename = fname.to_string();
                }
                data = Some(field.bytes().await.map_err(&map_mp)?.to_vec());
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
    let format = fmt_hint
        .map(|s| s.to_uppercase())
        .or_else(|| ext_format(&filename))
        .ok_or_else(|| AppError::BadRequest("format indéterminé".to_string()))?;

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
    let meta = metadata::extract(&format, &filename, &data);
    let title = meta.title.clone();
    let book_id = import::create_book_from_upload(
        &state.pool,
        &state.store,
        library_id,
        &meta,
        &format,
        &stem,
        &data,
        &sha,
    )
    .await?;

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
    total: i64,
}

/// Books matching `$4` (and `$5`, the same as a LIKE pattern), best first: part
/// of the title, authors or series, even misspelt; then words of the whole
/// description; then words of the content, within one passage. Small words may
/// be missing, but books that have them all come first. `$6` lists
/// the languages in use.
///
/// Only the first 20,000 passages are ranked in each language. This keeps the
/// search fast for words found nearly everywhere, where ranks mean little.
const MATCHES: &str = "\
    WITH languages AS MATERIALIZED ( \
      SELECT language, search_query(language, $4) AS whole, \
             search_query_main(language, $4) AS query \
      FROM unnest($6::text[]) AS language \
    ), hits AS ( \
      SELECT s.book_id, 20 + word_similarity(search_fold(lower($4)), s.names) AS score \
      FROM book_search s \
      WHERE s.names LIKE search_fold(lower($5)) OR search_fold(lower($4)) <% s.names \
      UNION ALL \
      SELECT s.book_id, 10 + ts_rank(s.tsv, l.query) + (s.tsv @@ l.whole)::int \
      FROM languages l JOIN book_search s ON s.tsv @@ l.query AND s.language = l.language \
      UNION ALL \
      SELECT p.book_id, max(ts_rank(p.tsv, l.query) + (p.tsv @@ l.whole)::int) \
      FROM languages l CROSS JOIN LATERAL ( \
        SELECT p.book_id, p.tsv FROM passages p \
        JOIN book_formats f ON f.book_id = p.book_id AND f.format = p.format \
        JOIN books b ON b.id = p.book_id \
        WHERE p.tsv @@ l.query AND f.text_language = l.language \
          AND b.library_id = $1 AND b.deleted_at IS NULL \
        LIMIT 20000 \
      ) p GROUP BY p.book_id \
    ), matches AS (SELECT book_id, max(score) AS score FROM hits GROUP BY book_id) ";

/// Share of the letters of a query that must be found in a name, by groups of
/// three. Lower finds more typing errors, and more unrelated names.
const NAME_SIMILARITY: &str = "0.5";

/// Stops searches that would keep the database busy, such as a phrase made only
/// of words found on every page.
const SEARCH_TIMEOUT: &str = "15s";

async fn list_books(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, AppError> {
    auth::library_access(&state.pool, &user, library_id).await?;

    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let offset = q.offset.unwrap_or(0).max(0);
    let search = q.q.as_deref().map(str::trim).filter(|q| !q.is_empty());
    let order = match q.sort.as_deref() {
        Some("recent") => "b.added_at DESC",
        Some("series") => "series NULLS LAST, b.series_index",
        None if search.is_some() => "m.score DESC, b.title",
        _ => "b.title",
    };
    let (with, join) = match search {
        Some(_) => (MATCHES, "JOIN matches m ON m.book_id = b.id"),
        None => ("", ""),
    };

    let sql = format!(
        "{with} SELECT b.id, b.title, b.series_index, b.has_cover, \
         (SELECT name FROM series s WHERE s.id = b.series_id) AS series, \
         COALESCE((SELECT array_agg(a.name ORDER BY ba.position) FROM book_authors ba \
           JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id), '{{}}') AS authors, \
         COALESCE((SELECT array_agg(bf.format ORDER BY bf.format) FROM book_formats bf \
           WHERE bf.book_id = b.id), '{{}}') AS formats, \
         count(*) OVER () AS total \
         FROM books b {join} \
         WHERE b.library_id = $1 AND b.deleted_at IS NULL \
         ORDER BY {order} LIMIT $2 OFFSET $3"
    );

    let languages: Vec<String> = match search {
        Some(_) => {
            sqlx::query_scalar("SELECT search_languages()")
                .fetch_all(&state.pool)
                .await?
        }
        None => Vec::new(),
    };
    let mut query = sqlx::query_as(&sql)
        .bind(library_id)
        .bind(limit)
        .bind(offset);
    if let Some(text) = search {
        let pattern = text
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        query = query
            .bind(text)
            .bind(format!("%{pattern}%"))
            .bind(languages);
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "SELECT set_config('pg_trgm.word_similarity_threshold', $1, true), \
         set_config('statement_timeout', $2, true)",
    )
    .bind(NAME_SIMILARITY)
    .bind(SEARCH_TIMEOUT)
    .execute(&mut *tx)
    .await?;
    let rows: Vec<BookListRow> = query.fetch_all(&mut *tx).await.map_err(|e| {
        let code = e.as_database_error().and_then(|e| e.code());
        if code.as_deref() == Some("57014") {
            AppError::BadRequest("recherche trop vaste, ajoutez un mot plus rare".to_string())
        } else {
            e.into()
        }
    })?;
    tx.commit().await?;
    let total = rows.first().map_or(0, |r| r.total);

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
         FROM books b WHERE b.id = $1 AND b.deleted_at IS NULL",
    )
    .bind(book_id)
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
         JOIN custom_columns cc ON cc.id = ccv.column_id WHERE ccv.book_id = $1 ORDER BY cc.label",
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

    Ok(Json(json!({
        "id": row.id,
        "can_write": role != "read",
        "custom_columns": columns,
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
        "can_download": can_download,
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
    user: AuthUser,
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
) -> Result<Response, AppError> {
    open_format(&state, &user, book_id, &format)
        .await?
        .into_response(&state, "inline")
        .await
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
        let (len, body) = send(state.store.clone(), self.stored_key()?).await?;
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
async fn send(store: Arc<EncryptedStore>, key: String) -> Result<(Option<u64>, Body), AppError> {
    /// Read at a time, on a thread that is not held while the client is slow.
    const BLOCK: u64 = 256 * 1024;

    fn next(mut plain: Plain) -> std::io::Result<Option<(Vec<u8>, Plain)>> {
        let mut block = Vec::new();
        plain.by_ref().take(BLOCK).read_to_end(&mut block)?;
        Ok((!block.is_empty()).then_some((block, plain)))
    }

    // The first block is read before answering, to report most errors properly.
    let (len, first) = blocking(move || {
        let plain = store.open(&key)?;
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
    use axum::http::StatusCode;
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
                .upload(&member, library, "new.pdf", role.as_bytes())
                .await;
            assert_eq!(upload, if writes { StatusCode::OK } else { refused });
            // Without an AI key, an authorised request stops at the configuration.
            let enrich = app
                .post(&member, &format!("/books/{book}/enrich"), json!({}))
                .await;
            let unconfigured = StatusCode::BAD_REQUEST;
            assert_eq!(enrich, if writes { unconfigured } else { refused });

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
