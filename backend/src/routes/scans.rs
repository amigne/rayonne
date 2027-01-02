//! Reading the pages that are only images: turning it on and off, starting it for books
//! that are already there, and its progress.

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::completion::Chosen;
use super::AppState;
use crate::audit;
use crate::auth::{self, AuthUser};
use crate::error::AppError;
use crate::filters::Scope;
use crate::scans::{self, second::AWAITED};
use crate::words;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/libraries/:id/scans",
            get(progress).put(switch).post(start),
        )
        .route("/libraries/:id/scans/stop", post(stop))
}

const MAX_PROBLEMS: i64 = 100;

#[derive(sqlx::FromRow)]
struct Counts {
    files: i64,
    waiting: i64,
    left_out: i64,
    pages: i64,
    pages_done: i64,
    again: i64,
    copies: i64,
    copies_size: i64,
}

#[derive(sqlx::FromRow)]
struct Problem {
    id: Uuid,
    title: String,
    format: String,
    missing: Option<String>,
    failed: i64,
    poor: i64,
}

async fn progress(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library).await?;
    let enabled: bool = sqlx::query_scalar("SELECT reads_scans FROM libraries WHERE id = $1")
        .bind(library)
        .fetch_one(&state.pool)
        .await?;
    let second: Option<String> =
        sqlx::query_scalar("SELECT version FROM ocr_engines WHERE name = $1")
            .bind(scans::paddle::NAME)
            .fetch_optional(&state.pool)
            .await?;
    let engine: Option<(String, Vec<String>)> =
        sqlx::query_as("SELECT version, languages FROM ocr_engines WHERE name = $1")
            .bind(scans::tesseract::NAME)
            .fetch_optional(&state.pool)
            .await?;
    let counts: Counts = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) AS files, count(*) FILTER (WHERE s.state = 'waiting') AS waiting, \
         count(*) FILTER (WHERE s.state = 'left') AS left_out, \
         COALESCE(sum(p.pages) FILTER (WHERE s.state = 'waiting'), 0)::bigint AS pages, \
         COALESCE(sum(p.done) FILTER (WHERE s.state = 'waiting'), 0)::bigint AS pages_done, \
         COALESCE(sum(p.again) FILTER (WHERE s.state = 'done'), 0)::bigint AS again, \
         count(c.object_key) AS copies, COALESCE(sum(c.size), 0)::bigint AS copies_size \
         FROM scans s JOIN books b ON b.id = s.book_id \
         LEFT JOIN scan_copies c ON c.book_id = s.book_id AND c.format = s.format \
         CROSS JOIN LATERAL (SELECT count(*) AS pages, count(*) FILTER (WHERE state <> 'waiting') AS done, \
           count(*) FILTER (WHERE {AWAITED}) AS again \
           FROM scan_pages p WHERE book_id = s.book_id AND format = s.format) p \
         WHERE b.library_id = $1 AND b.deleted_at IS NULL AND b.kind NOT IN ('comic', 'manga')"
    )))
    .bind(library)
    .fetch_one(&state.pool)
    .await?;
    let problems: Vec<Problem> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT * FROM (SELECT b.id, b.title, s.format, s.missing, \
           (SELECT count(*) FROM scan_pages p WHERE p.book_id = s.book_id \
            AND p.format = s.format AND p.state = 'failed') AS failed, \
           (SELECT count(*) FROM scan_pages p WHERE p.book_id = s.book_id \
            AND p.format = s.format AND p.is_poor AND NOT {AWAITED}) AS poor \
           FROM scans s JOIN books b ON b.id = s.book_id \
           WHERE b.library_id = $1 AND b.deleted_at IS NULL AND b.kind NOT IN ('comic', 'manga')) p \
         WHERE failed > 0 OR poor > 0 OR missing IS NOT NULL ORDER BY title, format LIMIT $2"
    )))
    .bind(library)
    .bind(MAX_PROBLEMS)
    .fetch_all(&state.pool)
    .await?;
    let problems = problems.iter().map(|problem| {
        json!({
            "id": problem.id,
            "title": problem.title,
            "format": problem.format,
            // A language that is not installed, or null.
            "missing": problem.missing,
            // Pages that could not be read.
            "failed": problem.failed,
            // Pages that no engine reads well.
            "poor": problem.poor,
        })
    });
    Ok(Json(json!({
        "enabled": enabled,
        // Null if the server cannot read images.
        "engine": engine.map(|(version, languages)| json!({
            "version": version,
            "languages": languages,
        })),
        // The engine that reads difficult pages again and how many wait for it, or null.
        "second": second.map(|version| json!({ "version": version, "pages": counts.again })),
        // PDFs with text made from them, and their size in storage.
        "copies": { "files": counts.copies, "size": counts.copies_size },
        // Files with pages that are only images.
        "files": counts.files,
        "waiting": counts.waiting,
        "left": counts.left_out,
        // Of the files that wait.
        "pages": { "done": counts.pages_done, "total": counts.pages },
        "problems": problems.collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
struct Switch {
    enabled: bool,
}

async fn switch(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
    Json(change): Json<Switch>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library).await?;
    sqlx::query("UPDATE libraries SET reads_scans = $2 WHERE id = $1")
        .bind(library)
        .bind(change.enabled)
        .execute(&state.pool)
        .await?;
    if !change.enabled {
        scans::stop(&state.pool, library).await?;
    }
    audit::detail("state", if change.enabled { "on" } else { "off" });
    Ok(Json(json!({ "enabled": change.enabled })))
}

#[derive(Deserialize)]
struct Start {
    #[serde(flatten)]
    chosen: Chosen,
    /// Also the pages that were already read.
    #[serde(default)]
    again: bool,
    /// Again, with the slower engine: the better text of each page is kept.
    #[serde(default)]
    second: bool,
}

/// Reads the scans among books that are already there.
async fn start(
    State(state): State<AppState>,
    user: AuthUser,
    scope: Scope,
    Json(request): Json<Start>,
) -> Result<Json<Value>, AppError> {
    let library = scope.libraries[0];
    auth::ensure_library_admin(&state.pool, &user, library).await?;
    let engine = match request.second {
        true => scans::paddle::NAME,
        false => scans::tesseract::NAME,
    };
    let can_read = "SELECT EXISTS (SELECT FROM ocr_engines WHERE name = $1)";
    let can_read: bool = sqlx::query_scalar(can_read)
        .bind(engine)
        .fetch_one(&state.pool)
        .await?;
    if !can_read {
        return Err(AppError::rejected(
            "scans_unavailable",
            "what reads the images is not installed",
        ));
    }
    let mut query = request.chosen.select(&scope)?;
    let mut tx = state.pool.begin().await?;
    let books = query.build_query_scalar().fetch_all(&mut *tx).await;
    let books: Vec<Uuid> = books.map_err(words::error)?;
    let started = match request.second {
        true => scans::second::start(&mut tx, &books).await?,
        false => scans::start(&mut tx, &books, request.again).await?,
    };
    if started == 0 {
        return Err(AppError::rejected(
            "scans_empty",
            "no scan to read, or they already wait",
        ));
    }
    tx.commit().await?;
    audit::detail("books", started);
    Ok(Json(json!({ "books": started })))
}

async fn stop(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library).await?;
    let books = scans::stop(&state.pool, library).await?;
    if books == 0 {
        audit::skip();
    }
    audit::detail("books", books);
    Ok(Json(json!({ "books": books })))
}
