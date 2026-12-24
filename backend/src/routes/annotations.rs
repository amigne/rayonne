//! Highlights, notes and bookmarks.

use axum::extract::{Path, Query, State};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::books::book_library;
use super::AppState;
use crate::auth::{self, AuthUser};
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/books/:id/annotations",
            get(list_annotations).post(create_annotation),
        )
        .route(
            "/annotations/:id",
            put(update_annotation).delete(delete_annotation),
        )
}

/// Accès en lecture au livre (appartenance à la bibliothèque).
async fn ensure_access(state: &AppState, user: &AuthUser, book_id: Uuid) -> Result<Uuid, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, user, library_id).await?;
    Ok(library_id)
}

fn parse_json(s: &str) -> Value {
    serde_json::from_str::<Value>(s).unwrap_or(Value::Null)
}

#[derive(Deserialize)]
struct FormatFilter {
    format: Option<String>,
}

#[allow(clippy::type_complexity)]
async fn list_annotations(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Query(q): Query<FormatFilter>,
) -> Result<Json<Value>, AppError> {
    ensure_access(&state, &user, book_id).await?;
    let rows = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            String,
            Option<String>,
            Option<String>,
            String,
            String,
            String,
        ),
    >(
        "SELECT id, format, location::text, excerpt, note, color, \
         created_at::text, updated_at::text FROM annotations \
         WHERE user_id = $1 AND book_id = $2 AND ($3::text IS NULL OR format = $3) \
         ORDER BY created_at",
    )
    .bind(user.id)
    .bind(book_id)
    .bind(q.format.map(|s| s.to_uppercase()))
    .fetch_all(&state.pool)
    .await?;

    let items: Vec<Value> = rows
        .into_iter()
        .map(
            |(id, format, location, excerpt, note, color, created, updated)| {
                json!({
                    "id": id,
                    "format": format,
                    "location": parse_json(&location),
                    "excerpt": excerpt,
                    "note": note,
                    "color": color,
                    "created_at": created,
                    "updated_at": updated,
                })
            },
        )
        .collect();
    Ok(Json(json!({ "annotations": items })))
}

#[derive(Deserialize)]
struct NewAnnotation {
    format: String,
    location: Value,
    excerpt: Option<String>,
    note: Option<String>,
    color: Option<String>,
}

async fn create_annotation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(body): Json<NewAnnotation>,
) -> Result<Json<Value>, AppError> {
    ensure_access(&state, &user, book_id).await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO annotations (user_id, book_id, format, location, excerpt, note, color) \
         VALUES ($1, $2, $3, $4::jsonb, $5, $6, COALESCE($7, 'yellow')) RETURNING id",
    )
    .bind(user.id)
    .bind(book_id)
    .bind(body.format.to_uppercase())
    .bind(body.location.to_string())
    .bind(body.excerpt)
    .bind(body.note)
    .bind(body.color)
    .fetch_one(&state.pool)
    .await?;
    Ok(Json(json!({ "id": id, "status": "créée" })))
}

#[derive(Deserialize)]
struct EditAnnotation {
    note: Option<String>,
    color: Option<String>,
}

async fn update_annotation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<EditAnnotation>,
) -> Result<Json<Value>, AppError> {
    let affected = sqlx::query(
        "UPDATE annotations SET note = $3, color = COALESCE($4, color), updated_at = now() \
         WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(user.id)
    .bind(body.note)
    .bind(body.color)
    .execute(&state.pool)
    .await?
    .rows_affected();
    if affected == 0 {
        return Err(AppError::BadRequest("annotation introuvable".to_string()));
    }
    Ok(Json(json!({ "status": "modifiée" })))
}

async fn delete_annotation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let affected = sqlx::query("DELETE FROM annotations WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .execute(&state.pool)
        .await?
        .rows_affected();
    if affected == 0 {
        return Err(AppError::BadRequest("annotation introuvable".to_string()));
    }
    Ok(Json(json!({ "status": "supprimée" })))
}
