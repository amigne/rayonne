//! Jetons d'API personnels, révocables.

use axum::extract::{Path, State};
use axum::routing::{delete, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::AppState;
use crate::auth::{self, AuthUser};
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/tokens", post(create_token).get(list_tokens))
        .route("/tokens/:id", delete(revoke_token))
}

#[derive(Deserialize)]
struct CreateToken {
    name: String,
}

/// Crée un jeton ; la valeur en clair n'est renvoyée qu'une seule fois.
async fn create_token(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<CreateToken>,
) -> Result<Json<Value>, AppError> {
    let token = format!("rayonne_{}", auth::generate_token());
    let hash = auth::token_hash(&token);
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO api_tokens (user_id, name, token_hash) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(user.id)
    .bind(&req.name)
    .bind(&hash)
    .fetch_one(&state.pool)
    .await?;
    Ok(Json(json!({ "id": id, "name": req.name, "token": token })))
}

#[derive(sqlx::FromRow)]
struct TokenRow {
    id: Uuid,
    name: String,
    created_at: String,
    last_used_at: Option<String>,
    revoked: bool,
}

async fn list_tokens(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    let rows: Vec<TokenRow> = sqlx::query_as(
        "SELECT id, name, created_at::text AS created_at, last_used_at::text AS last_used_at, \
         revoked FROM api_tokens WHERE user_id = $1 ORDER BY created_at DESC",
    )
    .bind(user.id)
    .fetch_all(&state.pool)
    .await?;
    let tokens: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id, "name": r.name, "created_at": r.created_at,
                "last_used_at": r.last_used_at, "revoked": r.revoked
            })
        })
        .collect();
    Ok(Json(json!({ "tokens": tokens })))
}

async fn revoke_token(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let res = sqlx::query("UPDATE api_tokens SET revoked = true WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .execute(&state.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::BadRequest("jeton introuvable".to_string()));
    }
    Ok(Json(json!({ "status": "révoqué" })))
}
