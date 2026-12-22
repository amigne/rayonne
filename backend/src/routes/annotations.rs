//! Lot 3 — annotations (surlignages + notes) et appréciations (note + critique).

use axum::extract::{Path, Query, State};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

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
        .route(
            "/books/:id/appreciation",
            get(my_appreciation)
                .put(set_appreciation)
                .delete(delete_appreciation),
        )
        .route("/books/:id/appreciations", get(book_appreciations))
}

async fn book_library(pool: &sqlx::PgPool, book_id: Uuid) -> Result<Uuid, AppError> {
    sqlx::query_scalar("SELECT library_id FROM books WHERE id = $1")
        .bind(book_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::BadRequest("livre introuvable".to_string()))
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

// ----- Annotations ------------------------------------------------------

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

// ----- Appréciations ----------------------------------------------------

async fn my_appreciation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    ensure_access(&state, &user, book_id).await?;
    let row = sqlx::query_as::<_, (i16, Option<String>, String)>(
        "SELECT rating, review, updated_at::text FROM appreciations \
         WHERE user_id = $1 AND book_id = $2",
    )
    .bind(user.id)
    .bind(book_id)
    .fetch_optional(&state.pool)
    .await?;
    let appreciation = row.map(|(rating, review, updated)| {
        json!({ "rating": rating, "review": review, "updated_at": updated })
    });
    Ok(Json(json!({ "appreciation": appreciation })))
}

#[derive(Deserialize)]
struct SetAppreciation {
    rating: i16,
    review: Option<String>,
}

async fn set_appreciation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(body): Json<SetAppreciation>,
) -> Result<Json<Value>, AppError> {
    ensure_access(&state, &user, book_id).await?;
    if !(1..=5).contains(&body.rating) {
        return Err(AppError::BadRequest(
            "la note doit être comprise entre 1 et 5".to_string(),
        ));
    }
    sqlx::query(
        "INSERT INTO appreciations (user_id, book_id, rating, review) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (user_id, book_id) \
         DO UPDATE SET rating = EXCLUDED.rating, review = EXCLUDED.review, updated_at = now()",
    )
    .bind(user.id)
    .bind(book_id)
    .bind(body.rating)
    .bind(body.review)
    .execute(&state.pool)
    .await?;
    Ok(Json(json!({ "status": "enregistrée" })))
}

async fn delete_appreciation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    sqlx::query("DELETE FROM appreciations WHERE user_id = $1 AND book_id = $2")
        .bind(user.id)
        .bind(book_id)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "status": "supprimée" })))
}

/// Appréciations de tous les membres de la bibliothèque : moyenne, nombre, et
/// critiques (avec l'e-mail de l'auteur, visible entre membres d'une même bibliothèque).
async fn book_appreciations(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    ensure_access(&state, &user, book_id).await?;
    let (count, average) = sqlx::query_as::<_, (i64, Option<f64>)>(
        "SELECT count(*), avg(rating)::float8 FROM appreciations WHERE book_id = $1",
    )
    .bind(book_id)
    .fetch_one(&state.pool)
    .await?;

    let rows = sqlx::query_as::<_, (String, i16, Option<String>, String)>(
        "SELECT u.email, a.rating, a.review, a.updated_at::text FROM appreciations a \
         JOIN users u ON u.id = a.user_id WHERE a.book_id = $1 \
         ORDER BY a.updated_at DESC",
    )
    .bind(book_id)
    .fetch_all(&state.pool)
    .await?;

    let reviews: Vec<Value> = rows
        .into_iter()
        .map(|(email, rating, review, updated)| {
            json!({ "user": email, "rating": rating, "review": review, "updated_at": updated })
        })
        .collect();

    Ok(Json(json!({
        "count": count,
        "average": average,
        "reviews": reviews,
    })))
}
