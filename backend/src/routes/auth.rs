use axum::extract::State;
use axum::http::{header, HeaderMap};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::AppState;
use crate::auth::{self, AuthUser};
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/me", get(me))
}

#[derive(Deserialize)]
struct LoginRequest {
    email: String,
    password: String,
}

#[derive(sqlx::FromRow)]
struct LoginUser {
    id: uuid::Uuid,
    password_hash: String,
    is_global_admin: bool,
}

/// Authentifie par e-mail + mot de passe, émet un jeton de session.
async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<Value>, AppError> {
    let user: Option<LoginUser> =
        sqlx::query_as("SELECT id, password_hash, is_global_admin FROM users WHERE email = $1")
            .bind(&req.email)
            .fetch_optional(&state.pool)
            .await?;

    let user = user.filter(|u| auth::verify_password(&req.password, &u.password_hash));
    let Some(user) = user else {
        return Err(AppError::Unauthorized);
    };

    let token = auth::generate_token();
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at) \
         VALUES ($1, $2, now() + interval '30 days')",
    )
    .bind(auth::token_hash(&token))
    .bind(user.id)
    .execute(&state.pool)
    .await?;

    Ok(Json(json!({
        "token": token,
        "is_global_admin": user.is_global_admin,
    })))
}

/// Révoque la session courante.
async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, AppError> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .ok_or(AppError::Unauthorized)?;

    sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
        .bind(auth::token_hash(token))
        .execute(&state.pool)
        .await?;

    Ok(Json(json!({ "status": "déconnecté" })))
}

/// Renvoie l'utilisateur authentifié courant.
async fn me(user: AuthUser) -> Json<Value> {
    Json(json!({
        "id": user.id,
        "email": user.email,
        "is_global_admin": user.is_global_admin,
    }))
}
