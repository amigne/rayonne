use axum::extract::State;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::AppState;
use crate::auth::{self, AuthUser};
use crate::error::AppError;
use crate::settings;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/users", post(create_user).get(list_users))
        .route("/admin/settings", get(get_settings))
        .route("/admin/settings/registration", put(set_registration))
        .route(
            "/admin/settings/ai",
            get(get_ai_settings).put(set_ai_settings),
        )
}

/// Normalise une entrée : vide/espaces → `None` (efface le réglage).
fn opt(v: &str) -> Option<&str> {
    let t = v.trim();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

/// État des crédentials IA : indique seulement si chaque clé est définie
/// (jamais la valeur), et renvoie les noms de modèles (non secrets).
async fn get_ai_settings(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let s = &state.settings;
    Ok(Json(json!({
        "voyage_key_set": s.is_secret_set(settings::VOYAGE_API_KEY).await?,
        "voyage_model": s.get_text(settings::VOYAGE_MODEL).await?,
        "anthropic_key_set": s.is_secret_set(settings::ANTHROPIC_API_KEY).await?,
        "anthropic_model": s.get_text(settings::ANTHROPIC_MODEL).await?,
    })))
}

#[derive(Deserialize)]
struct AiSettings {
    #[serde(default)]
    voyage_api_key: Option<String>,
    #[serde(default)]
    voyage_model: Option<String>,
    #[serde(default)]
    anthropic_api_key: Option<String>,
    #[serde(default)]
    anthropic_model: Option<String>,
}

/// Définit ou fait tourner les crédentials IA (admin global). Un champ absent
/// est laissé inchangé ; un champ fourni vide efface le réglage. Les clés sont
/// chiffrées au repos et ne sont jamais renvoyées en clair.
async fn set_ai_settings(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<AiSettings>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let s = &state.settings;
    if let Some(v) = req.voyage_api_key.as_deref() {
        s.set_secret(settings::VOYAGE_API_KEY, opt(v)).await?;
    }
    if let Some(v) = req.voyage_model.as_deref() {
        s.set_text(settings::VOYAGE_MODEL, opt(v)).await?;
    }
    if let Some(v) = req.anthropic_api_key.as_deref() {
        s.set_secret(settings::ANTHROPIC_API_KEY, opt(v)).await?;
    }
    if let Some(v) = req.anthropic_model.as_deref() {
        s.set_text(settings::ANTHROPIC_MODEL, opt(v)).await?;
    }
    Ok(Json(json!({
        "voyage_key_set": s.is_secret_set(settings::VOYAGE_API_KEY).await?,
        "voyage_model": s.get_text(settings::VOYAGE_MODEL).await?,
        "anthropic_key_set": s.is_secret_set(settings::ANTHROPIC_API_KEY).await?,
        "anthropic_model": s.get_text(settings::ANTHROPIC_MODEL).await?,
    })))
}

/// Renvoie les réglages applicatifs (administrateur global requis).
async fn get_settings(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let allow = state
        .settings
        .get_bool(settings::ALLOW_SELF_REGISTRATION, false)
        .await?;
    Ok(Json(json!({ "allow_self_registration": allow })))
}

#[derive(Deserialize)]
struct RegistrationToggle {
    allow_self_registration: bool,
}

/// Active ou désactive l'inscription libre (administrateur global requis).
async fn set_registration(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<RegistrationToggle>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    state
        .settings
        .set_bool(
            settings::ALLOW_SELF_REGISTRATION,
            req.allow_self_registration,
        )
        .await?;
    Ok(Json(
        json!({ "allow_self_registration": req.allow_self_registration }),
    ))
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
