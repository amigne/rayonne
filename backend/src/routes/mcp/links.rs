//! Links to receive or to send one file, for assistants. Files do not go through the
//! protocol: the program that has the link gets or gives the file by itself.
//!
//! A link works for a few minutes, with the rights that its token has when it is used.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{DefaultBodyLimit, FromRequest, Path, Query, Request, State};
use axum::http::{header, HeaderMap, Method};
use axum::response::Response;
use axum::routing::get;
use axum::{Extension, Json, Router};
use serde_json::{json, Value};
use sqlx::types::Json as Jsonb;
use uuid::Uuid;

use super::is_on;
use crate::auth::{self, rights::Right, share::Place, AuthUser};
use crate::error::AppError;
use crate::form::Form;
use crate::routes::edit::BookEdit;
use crate::routes::{books, oauth, AppState};
use crate::{audit, records};

/// Enough for a program to start. A transfer that has started goes on.
pub const MINUTES: i32 = 10;

pub fn routes(max_upload_bytes: usize) -> Router<AppState> {
    Router::new()
        .route("/links/:ticket", get(receive).post(send))
        .layer(DefaultBodyLimit::max(max_upload_bytes))
}

/// What a link is for.
pub enum Purpose {
    Download {
        book: Uuid,
        format: String,
    },
    AddBook {
        library: Uuid,
        record: Option<Value>,
    },
    AddFile {
        book: Uuid,
        replace: bool,
    },
}

/// Links that one token can have: the oldest ones end first.
const MAX_LINKS: i64 = 200;

/// Makes a link, and gives its path below the address of the server.
pub async fn make(state: &AppState, user: &AuthUser, purpose: Purpose) -> Result<String, AppError> {
    let token = user.limits.as_ref().ok_or(AppError::Forbidden)?.token;
    let ticket = auth::generate_token();
    let (library, book, format, record, replaces) = match purpose {
        Purpose::Download { book, format } => (None, Some(book), Some(format), None, false),
        Purpose::AddBook { library, record } => (Some(library), None, None, record, false),
        Purpose::AddFile { book, replace } => (None, Some(book), None, None, replace),
    };
    sqlx::query("DELETE FROM file_links WHERE expires_at < now()")
        .execute(&state.pool)
        .await?;
    sqlx::query(
        "INSERT INTO file_links \
         (ticket_hash, token_id, library_id, book_id, format, record, replaces, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, now() + make_interval(mins => $8))",
    )
    .bind(auth::token_hash(&ticket))
    .bind(token)
    .bind(library)
    .bind(book)
    .bind(format)
    .bind(record.map(Jsonb))
    .bind(replaces)
    .bind(MINUTES)
    .execute(&state.pool)
    .await?;
    sqlx::query(
        "DELETE FROM file_links WHERE ticket_hash IN (SELECT ticket_hash FROM file_links \
         WHERE token_id = $1 ORDER BY expires_at DESC OFFSET $2)",
    )
    .bind(token)
    .bind(MAX_LINKS)
    .execute(&state.pool)
    .await?;
    Ok(format!("/api/links/{ticket}"))
}

#[derive(sqlx::FromRow)]
struct Link {
    token_id: Uuid,
    library_id: Option<Uuid>,
    book_id: Option<Uuid>,
    format: Option<String>,
    record: Option<Jsonb<Value>>,
    replaces: bool,
}

fn over() -> AppError {
    AppError::rejected("link_over", "this link is over, or was already used")
}

/// The link, and whose token it goes with, unless either is over.
async fn open(state: &AppState, ticket: &str) -> Result<(Link, AuthUser), AppError> {
    let link: Option<Link> = sqlx::query_as(
        "SELECT token_id, library_id, book_id, format, record, replaces FROM file_links \
         WHERE ticket_hash = $1 AND expires_at > now()",
    )
    .bind(auth::token_hash(ticket))
    .fetch_optional(&state.pool)
    .await?;
    let link = link.ok_or_else(over)?;
    let user = auth::token_owner(&state.pool, link.token_id).await?;
    let user = user.ok_or_else(over)?;
    let by_sign_in: bool =
        sqlx::query_scalar("SELECT client_id IS NOT NULL FROM api_tokens WHERE id = $1")
            .bind(link.token_id)
            .fetch_one(&state.pool)
            .await?;
    if !is_on(state).await? || by_sign_in && !oauth::is_wanted(state).await? {
        return Err(over());
    }
    Ok((link, user))
}

async fn receive(
    State(state): State<AppState>,
    method: Method,
    Path(ticket): Path<String>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let (link, user) = open(&state, &ticket).await?;
    auth::count(&state, link.token_id).await?;
    let (Some(book), Some(format)) = (link.book_id, link.format) else {
        return Err(over());
    };
    audit::about_book(&state.pool, book).await?;
    audit::detail("format", format.as_str());
    let range = headers.get(header::RANGE).map(|range| range.as_bytes());
    let is_rest = range.is_some_and(|range| !range.starts_with(b"bytes=0-"));
    if is_rest && is_told(&ticket) {
        // The rest of a file that has its entry.
        audit::skip();
    }
    user.ensure(Right::Download)?;
    let sent = books::send_format(&state, &user, book, &format, &headers).await?;
    // Other answers have no entry, or one that says that nothing was sent.
    if method == Method::GET && sent.status().is_success() {
        tell(&ticket);
    }
    Ok(sent)
}

/// Links whose download has its entry in the audit log, and since when. After a restart, there
/// is another entry.
static TOLD: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

fn is_told(ticket: &str) -> bool {
    let told = TOLD.lock().unwrap();
    told.as_ref()
        .is_some_and(|told| told.contains_key(&auth::token_hash(ticket)))
}

fn tell(ticket: &str) {
    let mut told = TOLD.lock().unwrap();
    let told = told.get_or_insert_default();
    // Links do not last longer.
    told.retain(|_, since| since.elapsed() < Duration::from_secs(60 * MINUTES as u64));
    told.insert(auth::token_hash(ticket), Instant::now());
}

/// Links through which a file is being added. They stay when it is refused, for another try,
/// but only take one at a time.
static SENDING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

struct Turn(String);

impl Turn {
    fn take(ticket: &str) -> Result<Self, AppError> {
        let mut sending = SENDING.lock().unwrap();
        let hash = auth::token_hash(ticket);
        if sending.get_or_insert_default().insert(hash.clone()) {
            return Ok(Self(hash));
        }
        Err(over())
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(sending) = SENDING.lock().unwrap().as_mut() {
            sending.remove(&self.0);
        }
    }
}

async fn send(
    State(state): State<AppState>,
    Path(ticket): Path<String>,
    place: Option<Extension<Place>>,
    request: Request,
) -> Result<Json<Value>, AppError> {
    let _turn = Turn::take(&ticket)?;
    let (link, user) = open(&state, &ticket).await?;
    auth::count(&state, link.token_id).await?;
    if let Some(Extension(place)) = place {
        place.take(&user).await?;
    }
    user.ensure(Right::Add)?;
    // Nothing is read for those who have no link.
    let form = Form::from_request(request, &state).await;
    let form = form.map_err(AppError::malformed)?;
    let (status, book) = match (link.library_id, link.book_id) {
        (Some(library), _) => {
            audit::library(library);
            let record = link
                .record
                .map(|Jsonb(record)| serde_json::from_value(record));
            let record: Option<BookEdit> = record.transpose().map_err(AppError::malformed)?;
            let added = books::add_with(&state, &user, library, form.0, record).await?;
            (json!(added.status), added.book)
        }
        (None, Some(book)) if link.format.is_none() => {
            audit::action_is("book.format");
            audit::about_book(&state.pool, book).await?;
            let query = Query(books::FormatQuery::replacing(link.replaces));
            let (state, user) = (State(state.clone()), user.clone());
            let Json(put) = books::put_format(state, user, Path(book), query, form).await?;
            (put["status"].clone(), book)
        }
        _ => return Err(over()),
    };
    // For one file only.
    sqlx::query("DELETE FROM file_links WHERE ticket_hash = $1")
        .bind(auth::token_hash(&ticket))
        .execute(&state.pool)
        .await?;
    let record = records::one(&state.pool, &user, book).await?;
    Ok(Json(json!({ "status": status, "document": record })))
}
