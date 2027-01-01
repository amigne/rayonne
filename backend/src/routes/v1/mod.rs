//! The API for other programs, below `/api/v1`. Unlike that of the interface, it does not
//! change under them: `docs/api.md` says what they can count on, and [`spec`] describes it.
//!
//! These routes do the same as those of the interface, with the same code. Only what they
//! answer is their own.

pub mod spec;
#[cfg(test)]
pub mod tests;

use std::collections::HashSet;
use std::sync::LazyLock;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, MatchedPath, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as Jsonb;
use tower_http::cors::{AllowOrigin, CorsLayer};
use uuid::Uuid;

use super::edit::{self, BookEdit};
use super::moves::{self, Destination};
use super::{books, libraries, trash, AppState};
use crate::auth::{self, AuthUser};
use crate::error::{AppError, Code};
use crate::filters::Scope;
use crate::form::Form;
use crate::kind::Kind;
use crate::records::{self, Record};
use crate::{audit, changes, comic};

/// Books that one request changes.
const MAX_CHANGED: usize = 100;

/// The pages of these addresses may use it from a browser.
pub fn router(state: AppState, origins: Vec<HeaderValue>) -> Router {
    let uploads = Router::new()
        .route("/libraries/:id/books", post(add))
        .route("/books/:id/formats", post(put_format))
        .layer(DefaultBodyLimit::max(state.max_upload_bytes));
    let covers = Router::new()
        .route("/books/:id/cover", put(put_cover))
        .layer(DefaultBodyLimit::max(edit::MAX_COVER_BYTES));
    let from_browsers = CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::IF_MATCH,
            header::IF_RANGE,
            header::RANGE,
        ])
        .expose_headers([
            header::ACCEPT_RANGES,
            header::CONTENT_DISPOSITION,
            header::CONTENT_RANGE,
            header::ETAG,
            header::RETRY_AFTER,
        ] as [HeaderName; 5]);
    uploads
        .merge(covers)
        .route("/openapi.json", get(openapi_json))
        .route("/libraries", get(list_libraries))
        .route("/libraries/:id/trash", get(list_trash))
        .route("/changes", get(list_changes))
        .route("/books", get(list_books).patch(change_books))
        .route("/books/trash", post(trash_books))
        .route(
            "/books/:id",
            get(read_book).patch(change_book).delete(delete_book),
        )
        .route("/books/:id/cover", get(books::book_cover))
        .route(
            "/books/:id/formats/:format",
            get(books::download_format).delete(remove_format),
        )
        .route("/books/:id/move", post(move_book))
        .route("/books/:id/trash", post(trash_book))
        .route("/books/:id/restore", post(restore_book))
        .route("/books/:id/status", put(books::put_status))
        .fallback(crate::error::no_route)
        .route_layer(middleware::from_fn(known_parameters))
        .route_layer(middleware::from_fn_with_state(state.clone(), audit::record))
        .route_layer(middleware::from_fn(crate::auth::share::keep))
        .layer(middleware::map_response(crate::error::with_code))
        .layer(middleware::map_response(with_status))
        .layer(from_browsers)
        .with_state(state)
}

/// A parameter that is misspelt would otherwise be ignored, and all books found.
async fn known_parameters(path: MatchedPath, request: Request, next: Next) -> Response {
    let known = spec::parameters(request.method(), path.as_str());
    let given = Query::<Vec<(String, String)>>::try_from_uri(request.uri());
    let given = given.map_or_else(|_| Vec::new(), |Query(given)| given);
    let unknown = given.into_iter().find(|(name, _)| !known.contains(name));
    match unknown {
        Some((name, _)) => {
            AppError::malformed(format!("unknown parameter `{name}`")).into_response()
        }
        None => next.run(request).await,
    }
}

/// The interface only looks at codes. Programs also get a status that suits.
async fn with_status(mut response: Response) -> Response {
    if let Some(Code(code)) = response.extensions().get() {
        if response.status() == StatusCode::BAD_REQUEST {
            *response.status_mut() = status(code);
        }
    } else if response.status() == StatusCode::UNPROCESSABLE_ENTITY {
        // JSON that is well written, but not what is expected.
        *response.status_mut() = StatusCode::BAD_REQUEST;
    }
    response
}

/// The status of what is refused.
pub fn status(code: &str) -> StatusCode {
    match code {
        "no_cover" | "file_missing" => StatusCode::NOT_FOUND,
        code if code.ends_with("_not_found") => StatusCode::NOT_FOUND,
        "file_elsewhere" | "format_exists" | "last_file" | "not_in_trash" | "move_access_lost"
        | "move_duplicate" | "move_in_trash" => StatusCode::CONFLICT,
        "changes_expired" => StatusCode::GONE,
        "record_changed" => StatusCode::PRECONDITION_FAILED,
        "unsupported_format" => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "move_download" => StatusCode::FORBIDDEN,
        _ => StatusCode::BAD_REQUEST,
    }
}

/// A record, with its version for the next change.
pub struct Answer(Record);

impl IntoResponse for Answer {
    fn into_response(self) -> Response {
        let etag = format!("\"{}\"", self.0.version);
        ([(header::ETAG, etag)], Json(self.0)).into_response()
    }
}

async fn answer(state: &AppState, user: &AuthUser, book: Uuid) -> Result<Answer, AppError> {
    Ok(Answer(records::one(&state.pool, user, book).await?))
}

/// The versions that the program knows, one of which the record must have.
fn versions(headers: &HeaderMap) -> Option<Vec<String>> {
    let given = headers.get_all(header::IF_MATCH).into_iter();
    let given: Vec<&str> = given
        .flat_map(|value| value.to_str().unwrap_or_default().split(','))
        .map(str::trim)
        .collect();
    if given.is_empty() || given.contains(&"*") {
        return None;
    }
    let version = |text: &&str| text.trim_start_matches("W/").trim_matches('"').to_string();
    Some(given.iter().map(version).collect())
}

async fn openapi_json() -> impl IntoResponse {
    static SPEC: LazyLock<Bytes> = LazyLock::new(|| spec::spec().to_string().into());
    super::openapi::json_once(&SPEC)
}

async fn list_libraries(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    let libraries = libraries::mine(&state, &user).await?;
    Ok(Json(json!({ "libraries": libraries })))
}

async fn list_books(
    State(state): State<AppState>,
    scope: Scope,
    user: AuthUser,
    Query(query): Query<books::ListQuery>,
) -> Result<Response, AppError> {
    #[derive(Serialize)]
    struct Found {
        total: i64,
        limit: i64,
        offset: i64,
        books: Vec<Record>,
    }

    let page = books::find(&state, &scope, &query).await?;
    let bytes = records::weigh(&state.pool, &page.books).await?;
    let room = state.comics.list_room(user.who(), bytes).await?;
    let found = Found {
        total: page.total,
        limit: page.limit,
        offset: page.offset,
        books: records::read(&state.pool, &user, &page.books).await?,
    };
    comic::list(found, room)
}

async fn read_book(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book): Path<Uuid>,
) -> Result<Answer, AppError> {
    let library = books::book_library(&state.pool, book).await?;
    auth::library_access(&state.pool, &user, library).await?;
    answer(&state, &user, book).await
}

#[derive(Deserialize)]
struct Since {
    since: Option<String>,
    limit: Option<i64>,
}

async fn list_changes(
    State(state): State<AppState>,
    scope: Scope,
    user: AuthUser,
    Query(Since { since, limit }): Query<Since>,
) -> Result<Response, AppError> {
    let limit = limit.unwrap_or(100).clamp(1, 200);
    let since = since.as_deref();
    let (pool, comics) = (&state.pool, &state.comics);
    let mut found = changes::read(pool, comics, &user, &scope.libraries, since, limit).await?;
    let room = found.room.split(found.room.num_permits());
    comic::list(
        found,
        room.ok_or_else(|| AppError::Internal("no room".into()))?,
    )
}

async fn add(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
    Form(form): Form,
) -> Result<Json<Value>, AppError> {
    let added = books::add(&state, &user, library, form).await?;
    let book = records::one(&state.pool, &user, added.book).await?;
    Ok(Json(json!({ "status": added.status, "book": book })))
}

async fn put_format(
    state: State<AppState>,
    user: AuthUser,
    path: Path<Uuid>,
    query: Query<books::FormatQuery>,
    form: Form,
) -> Result<Json<Value>, AppError> {
    let book = path.0;
    let Json(put) = books::put_format(state.clone(), user.clone(), path, query, form).await?;
    let book = records::one(&state.pool, &user, book).await?;
    Ok(Json(json!({ "status": put["status"], "book": book })))
}

async fn remove_format(
    state: State<AppState>,
    user: AuthUser,
    path: Path<(Uuid, String)>,
) -> Result<Answer, AppError> {
    let book = path.0 .0;
    let Json(_) = books::remove_format(state.clone(), user.clone(), path).await?;
    answer(&state, &user, book).await
}

async fn put_cover(
    state: State<AppState>,
    user: AuthUser,
    path: Path<Uuid>,
    image: Bytes,
) -> Result<Answer, AppError> {
    let book = path.0;
    let Json(_) = edit::replace_cover(state.clone(), user.clone(), path, image).await?;
    answer(&state, &user, book).await
}

async fn change_book(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book): Path<Uuid>,
    headers: HeaderMap,
    Json(record): Json<BookEdit>,
) -> Result<Answer, AppError> {
    edit::check_plain(&record)?;
    let versions = versions(&headers);
    edit::change(&state, &user, book, &record, versions.as_deref()).await?;
    answer(&state, &user, book).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edits {
    changes: Vec<Edit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    id: Uuid,
    /// The one that the program read.
    version: Option<String>,
    record: BookEdit,
}

/// Each book is changed, or not, whatever becomes of the others.
async fn change_books(
    State(state): State<AppState>,
    user: AuthUser,
    Json(Edits { changes }): Json<Edits>,
) -> Result<Response, AppError> {
    check_number(changes.len())?;
    let mut seen = HashSet::new();
    for change in &changes {
        edit::check_plain(&change.record)?;
        if !seen.insert(change.id) {
            return Err(AppError::rejected("bad_request", "a book is there twice"));
        }
    }
    let mut errors = Vec::with_capacity(changes.len());
    for change in &changes {
        let versions = change.version.clone().map(|version| vec![version]);
        let (id, record) = (change.id, &change.record);
        let done = edit::change(&state, &user, id, record, versions.as_deref());
        let done = audit::each(&state.pool, id, done).await;
        errors.push(done.err().map(AppError::describe));
    }
    let changed = changes.iter().zip(&errors);
    let mut changed: Vec<Uuid> = changed
        .filter(|(_, error)| error.is_none())
        .map(|(change, _)| change.id)
        .collect();
    // The first records, as long as they are not too large together.
    let mut bytes = 0;
    let weights = records::weights(&state.pool, &changed).await?;
    let is_too_large = |weight: &i64| {
        bytes += weight;
        bytes > records::MAX_BYTES
    };
    if let Some(end) = weights.iter().position(is_too_large) {
        changed.truncate(end.max(1));
    }
    let bytes = weights[..changed.len()].iter().sum();
    let room = state.comics.list_room(user.who(), bytes).await?;
    let records = records::read(&state.pool, &user, &changed).await?;
    let mut records = records.into_iter().peekable();
    let results: Vec<Value> = changes
        .iter()
        .zip(errors)
        .map(|(change, error)| {
            let is_it = |record: &Record| error.is_none() && record.id == change.id;
            json!({ "id": change.id, "book": records.next_if(is_it), "error": error })
        })
        .collect();
    comic::list(json!({ "results": results }), room)
}

fn check_number(asked: usize) -> Result<(), AppError> {
    match asked {
        0..=MAX_CHANGED => Ok(()),
        _ => Err(AppError::rejected(
            "too_many_chosen",
            "too many books: 100 at most in a request",
        )),
    }
}

/// Moving a book that is in the trash changes nothing.
pub async fn put_in_trash(state: &AppState, user: &AuthUser, book: Uuid) -> Result<(), AppError> {
    match trash::trashed_book_library(&state.pool, book).await {
        Ok(library) => {
            auth::ensure_library_write(&state.pool, user, library).await?;
            audit::skip();
            Ok(())
        }
        Err(AppError::Rejected("not_in_trash", _)) => trash::trash(state, user, book).await,
        Err(e) => Err(e),
    }
}

async fn trash_book(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    put_in_trash(&state, &user, book).await?;
    Ok(Json(json!({ "id": book })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chosen {
    books: Vec<Uuid>,
}

async fn trash_books(
    State(state): State<AppState>,
    user: AuthUser,
    Json(Chosen { books }): Json<Chosen>,
) -> Result<Json<Value>, AppError> {
    check_number(books.len())?;
    let mut results = Vec::with_capacity(books.len());
    for id in books {
        let done = audit::each(&state.pool, id, put_in_trash(&state, &user, id)).await;
        results.push(json!({ "id": id, "error": done.err().map(AppError::describe) }));
    }
    Ok(Json(json!({ "results": results })))
}

/// Restoring a book that is not in the trash changes nothing.
pub async fn restore_book(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book): Path<Uuid>,
) -> Result<Answer, AppError> {
    match books::book_library(&state.pool, book).await {
        Ok(library) => {
            auth::ensure_library_write(&state.pool, &user, library).await?;
            audit::skip();
        }
        Err(AppError::Rejected("book_not_found", _)) => {
            let library = trash::trashed_book_library(&state.pool, book).await;
            let library = library.map_err(|e| match e {
                AppError::Rejected("not_in_trash", _) => {
                    AppError::rejected("book_not_found", "no such book")
                }
                e => e,
            })?;
            auth::ensure_library_write(&state.pool, &user, library).await?;
            match trash::restore(&state.pool, library, book).await {
                // Someone else has just done it.
                Err(AppError::Rejected("not_in_trash", _)) => audit::skip(),
                done => done?,
            }
        }
        Err(e) => return Err(e),
    }
    answer(&state, &user, book).await
}

async fn delete_book(
    state: State<AppState>,
    user: AuthUser,
    path: Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let known: bool = sqlx::query_scalar("SELECT EXISTS (SELECT FROM books WHERE id = $1)")
        .bind(path.0)
        .fetch_one(&state.pool)
        .await?;
    if !known {
        return Err(AppError::rejected("book_not_found", "no such book"));
    }
    trash::purge_book(state, user, path).await
}

pub async fn move_book(
    state: State<AppState>,
    user: AuthUser,
    path: Path<Uuid>,
    destination: Json<Destination>,
) -> Result<Answer, AppError> {
    let (book, library) = (path.0, destination.library);
    if books::book_library(&state.pool, book).await? == library {
        auth::ensure_library_write(&state.pool, &user, library).await?;
        audit::skip();
    } else {
        let Json(_) = moves::move_book(state.clone(), user.clone(), path, destination).await?;
    }
    answer(&state, &user, book).await
}

#[derive(Deserialize)]
struct Paging {
    limit: Option<i64>,
    offset: Option<i64>,
}

async fn list_trash(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
    Query(Paging { limit, offset }): Query<Paging>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, library).await?;
    let (limit, offset) = (
        limit.unwrap_or(50).clamp(1, 200),
        offset.unwrap_or(0).max(0),
    );
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM books WHERE library_id = $1 AND deleted_at IS NOT NULL",
    )
    .bind(library)
    .fetch_one(&state.pool)
    .await?;
    let books: Vec<(Uuid, Kind, String, Jsonb<Value>, String)> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT b.id, b.kind, b.title, \
             to_jsonb(ARRAY(SELECT a.name FROM book_authors ba \
               JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id AND ba.main \
               ORDER BY ba.position LIMIT 50)), \
             {} FROM books b WHERE b.library_id = $1 AND b.deleted_at IS NOT NULL \
             ORDER BY b.deleted_at DESC, b.id LIMIT $2 OFFSET $3",
            records::moment("b.deleted_at")
        )))
        .bind(library)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.pool)
        .await?;
    let books: Vec<Value> = books
        .into_iter()
        .map(|(id, kind, title, authors, deleted_at)| {
            json!({ "id": id, "type": kind, "title": title, "authors": authors,
                "deleted_at": deleted_at })
        })
        .collect();
    Ok(Json(json!({
        "total": total, "limit": limit, "offset": offset, "books": books,
    })))
}
