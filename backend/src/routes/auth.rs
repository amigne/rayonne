use axum::extract::State;
use axum::http::{header, HeaderMap};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::AppState;
use crate::auth::{self, AuthUser};
use crate::error::AppError;
use crate::settings;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/login", post(login))
        .route("/auth/register", post(register))
        .route("/auth/logout", post(logout))
        .route("/auth/totp/setup", post(totp_setup))
        .route("/auth/totp/verify", post(totp_verify))
        .route("/me", get(me))
}

#[derive(Deserialize)]
struct RegisterRequest {
    email: String,
    password: String,
}

/// Inscription libre. Honorée uniquement si l'administrateur global a activé
/// le réglage `allow_self_registration` (désactivé par défaut) ; sinon rejetée.
/// Les comptes ainsi créés sont non-administrateurs et sans bibliothèque.
async fn register(
    State(state): State<AppState>,
    Json(req): Json<RegisterRequest>,
) -> Result<Json<Value>, AppError> {
    if !state
        .settings
        .get_bool(settings::ALLOW_SELF_REGISTRATION, false)
        .await?
    {
        return Err(AppError::Forbidden);
    }

    // Anti-abus : limite le nombre de tentatives par e-mail.
    let key = format!("register:{}", req.email.to_lowercase());
    if !state.limiter.check(&key) {
        return Err(AppError::TooManyRequests);
    }
    state.limiter.record_failure(&key);

    settings::validate_email(&req.email)?;
    settings::validate_password(&req.password)?;

    let hash = auth::hash_password(&req.password)?;
    let id: Option<uuid::Uuid> = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_global_admin) VALUES ($1, $2, false) \
         ON CONFLICT (email) DO NOTHING RETURNING id",
    )
    .bind(&req.email)
    .bind(&hash)
    .fetch_optional(&state.pool)
    .await?;

    let id = id.ok_or_else(|| AppError::BadRequest("e-mail déjà utilisé".to_string()))?;
    state.limiter.reset(&key);
    Ok(Json(json!({ "id": id, "email": req.email })))
}

#[derive(Deserialize)]
struct LoginRequest {
    email: String,
    password: String,
    #[serde(default)]
    totp_code: Option<String>,
}

#[derive(sqlx::FromRow)]
struct LoginUser {
    id: uuid::Uuid,
    email: String,
    password_hash: String,
    is_global_admin: bool,
    totp_secret: Option<String>,
}

/// Authentifie par e-mail + mot de passe (et TOTP si activé), émet un jeton.
async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<Value>, AppError> {
    let key = req.email.to_lowercase();
    if !state.limiter.check(&key) {
        return Err(AppError::TooManyRequests);
    }

    let user: Option<LoginUser> = sqlx::query_as(
        "SELECT id, email::text AS email, password_hash, is_global_admin, totp_secret \
         FROM users WHERE email = $1",
    )
    .bind(&req.email)
    .fetch_optional(&state.pool)
    .await?;

    let Some(user) = user.filter(|u| auth::verify_password(&req.password, &u.password_hash)) else {
        state.limiter.record_failure(&key);
        return Err(AppError::Unauthorized);
    };

    // Second facteur : si le TOTP est activé, un code valide est exigé.
    if let Some(secret) = &user.totp_secret {
        match req.totp_code.as_deref() {
            None => return Ok(Json(json!({ "totp_required": true }))),
            Some(code) => {
                if !auth::verify_totp(secret, &user.email, code) {
                    state.limiter.record_failure(&key);
                    return Err(AppError::Unauthorized);
                }
            }
        }
    }

    state.limiter.reset(&key);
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
async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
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

/// Démarre l'enrôlement TOTP : génère un secret en attente et renvoie l'URL otpauth.
async fn totp_setup(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    let secret = auth::new_totp_secret();
    sqlx::query("UPDATE users SET totp_pending_secret = $1 WHERE id = $2")
        .bind(&secret)
        .bind(user.id)
        .execute(&state.pool)
        .await?;

    let url = auth::totp_url(&secret, &user.email)?;
    Ok(Json(json!({ "secret": secret, "otpauth_url": url })))
}

#[derive(Deserialize)]
struct TotpVerifyRequest {
    code: String,
}

#[derive(sqlx::FromRow)]
struct PendingSecret {
    totp_pending_secret: Option<String>,
}

/// Confirme l'enrôlement : valide un premier code, puis active le second facteur.
async fn totp_verify(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<TotpVerifyRequest>,
) -> Result<Json<Value>, AppError> {
    let row: Option<PendingSecret> =
        sqlx::query_as("SELECT totp_pending_secret FROM users WHERE id = $1")
            .bind(user.id)
            .fetch_optional(&state.pool)
            .await?;

    let secret = row
        .and_then(|r| r.totp_pending_secret)
        .ok_or_else(|| AppError::BadRequest("aucun enrôlement TOTP en cours".to_string()))?;

    if !auth::verify_totp(&secret, &user.email, &req.code) {
        return Err(AppError::BadRequest("code TOTP invalide".to_string()));
    }

    sqlx::query("UPDATE users SET totp_secret = $1, totp_pending_secret = NULL WHERE id = $2")
        .bind(&secret)
        .bind(user.id)
        .execute(&state.pool)
        .await?;

    Ok(Json(json!({ "status": "TOTP activé" })))
}
