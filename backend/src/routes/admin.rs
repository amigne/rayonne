use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::AppState;
use crate::auth::{self, AuthUser};
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new().route("/admin/users", post(create_user).get(list_users))
}

#[derive(Deserialize)]
struct CreateUser {
    email: String,
    password: String,
    #[serde(default)]
    is_global_admin: bool,
}

/// Crée un compte (administrateur global requis ; pas d'inscription libre).
async fn create_user(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<CreateUser>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let hash = auth::hash_password(&req.password)?;
    let id: Option<uuid::Uuid> = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_global_admin) VALUES ($1, $2, $3) \
         ON CONFLICT (email) DO NOTHING RETURNING id",
    )
    .bind(&req.email)
    .bind(&hash)
    .bind(req.is_global_admin)
    .fetch_optional(&state.pool)
    .await?;

    let id = id.ok_or_else(|| AppError::BadRequest("e-mail déjà utilisé".to_string()))?;
    Ok(Json(json!({ "id": id, "email": req.email })))
}

#[derive(sqlx::FromRow)]
struct UserListRow {
    id: uuid::Uuid,
    email: String,
    is_global_admin: bool,
}

/// Liste tous les comptes (administrateur global requis).
async fn list_users(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let rows: Vec<UserListRow> = sqlx::query_as(
        "SELECT id, email::text AS email, is_global_admin FROM users ORDER BY created_at",
    )
    .fetch_all(&state.pool)
    .await?;
    let users: Vec<Value> = rows
        .into_iter()
        .map(|r| json!({ "id": r.id, "email": r.email, "is_global_admin": r.is_global_admin }))
        .collect();
    Ok(Json(json!({ "users": users })))
}
