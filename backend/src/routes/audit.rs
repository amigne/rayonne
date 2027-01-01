//! Reading the audit log: all of it for global admins, and the entries of a
//! library for its admins.

use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::AppState;
use crate::audit;
use crate::auth::{self, AuthUser};
use crate::error::AppError;

const PAGE: i64 = 50;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/audit", get(everything))
        .route("/libraries/:id/audit", get(of_library))
}

#[derive(Deserialize)]
struct Filter {
    /// Only entries older than this one.
    before: Option<i64>,
    /// An action such as `book.edit`, or a family such as `book`.
    action: Option<String>,
    outcome: Option<String>,
    /// Part of the name of who acted, or of what was acted upon.
    q: Option<String>,
}

async fn everything(
    State(state): State<AppState>,
    user: AuthUser,
    Query(filter): Query<Filter>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    list(&state, &user, None, filter).await
}

async fn of_library(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Query(filter): Query<Filter>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    list(&state, &user, Some(library_id), filter).await
}

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    at: String,
    actor: Option<String>,
    action: String,
    outcome: String,
    library: Option<String>,
    target_kind: Option<String>,
    target: Option<String>,
    details: sqlx::types::Json<Value>,
}

async fn list(
    state: &AppState,
    user: &AuthUser,
    library_id: Option<Uuid>,
    filter: Filter,
) -> Result<Json<Value>, AppError> {
    let text = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
    let mut rows: Vec<Row> = sqlx::query_as(
        "SELECT a.id, to_char(a.at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS at, \
         a.actor, a.action, a.outcome, l.name AS library, a.target_kind, a.target, a.details \
         FROM audit_log a LEFT JOIN libraries l ON l.id = a.library_id \
         WHERE ($1::uuid IS NULL OR a.library_id = $1) \
         AND (a.library_id IS NULL OR a.library_id <> ALL($7)) \
         AND ($2::bigint IS NULL OR a.id < $2) \
         AND ($3::text IS NULL OR a.action = $3 OR starts_with(a.action, $3 || '.')) \
         AND ($4::text IS NULL OR a.outcome = $4) \
         AND ($5::text IS NULL OR strpos(lower(a.actor), lower($5)) > 0 \
              OR strpos(lower(a.target), lower($5)) > 0) \
         ORDER BY a.id DESC LIMIT $6",
    )
    .bind(library_id)
    .bind(filter.before)
    .bind(text(filter.action))
    .bind(text(filter.outcome))
    .bind(text(filter.q).map(|q| q.trim().to_string()))
    .bind(PAGE + 1)
    .bind(&user.hidden)
    .fetch_all(&state.pool)
    .await?;
    let more = rows.len() as i64 > PAGE;
    rows.truncate(PAGE as usize);
    let entries: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "at": r.at,
                "actor": r.actor,
                "action": r.action,
                "outcome": r.outcome,
                "library": r.library,
                "target_kind": r.target_kind,
                "target": r.target,
                "details": r.details.0,
            })
        })
        .collect();
    Ok(Json(json!({
        "entries": entries,
        "more": more,
        "retention_days": audit::retention_days()?,
    })))
}
