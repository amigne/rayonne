use axum::extract::State;
use axum::http::{header, HeaderMap};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::AppState;
use crate::audit;
use crate::auth::{self, AuthUser};
use crate::error::AppError;
use crate::settings;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/login", post(login))
        .route("/auth/register", post(register))
        .route("/auth/registration", get(registration_status))
        .route("/auth/invitations/:token", get(invitation_info))
        .route("/auth/accept-invitation", post(accept_invitation))
        .route("/auth/logout", post(logout))
        .route("/auth/totp/setup", post(totp_setup))
        .route("/auth/totp/verify", post(totp_verify))
        .route("/me", get(me).patch(update_me))
}

#[derive(Deserialize)]
struct RegisterRequest {
    email: String,
    #[serde(default)]
    name: String,
    password: String,
    #[serde(default)]
    captcha_token: Option<String>,
}

/// Indique si le mode d'inscription libre est ouvert (défaut : verrouillé).
async fn registration_open(state: &AppState) -> Result<bool, AppError> {
    Ok(state
        .settings
        .get_text(settings::REGISTRATION_MODE)
        .await?
        .as_deref()
        == Some("open"))
}

/// État public d'inscription (sans secret) : mode ouvert, captcha, clé publique.
async fn registration_status(State(state): State<AppState>) -> Result<Json<Value>, AppError> {
    let s = &state.settings;
    Ok(Json(json!({
        "open": registration_open(&state).await?,
        "captcha_enabled": s.get_bool(settings::CAPTCHA_ENABLED, false).await?,
        "captcha_site_key": s.get_text(settings::CAPTCHA_SITE_KEY).await?,
    })))
}

/// Vérifie un jeton captcha auprès du fournisseur configuré (API standard
/// `siteverify` : POST `secret`+`response` → `{ success }`). Neutre vis-à-vis
/// du fournisseur (hCaptcha, Turnstile, reCAPTCHA…).
async fn verify_captcha(state: &AppState, token: Option<&str>) -> Result<(), AppError> {
    let s = &state.settings;
    if !s.get_bool(settings::CAPTCHA_ENABLED, false).await? {
        return Ok(());
    }
    let secret = s
        .get_secret(settings::CAPTCHA_SECRET)
        .await?
        .unwrap_or_default();
    let url = s
        .get_text(settings::CAPTCHA_VERIFY_URL)
        .await?
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| "https://challenges.cloudflare.com/turnstile/v0/siteverify".to_string());
    let token = token.unwrap_or_default();
    if token.is_empty() {
        return Err(AppError::BadRequest("captcha requis".to_string()));
    }
    let resp = reqwest::Client::new()
        .post(url)
        .form(&[("secret", secret.as_str()), ("response", token)])
        .send()
        .await
        .map_err(|e| AppError::Internal(format!("vérification captcha : {e}")))?;
    let body: Value = resp
        .json()
        .await
        .map_err(|e| AppError::Internal(format!("réponse captcha : {e}")))?;
    if body.get("success").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(AppError::BadRequest("captcha invalide".to_string()))
    }
}

/// Inscription libre. Honorée uniquement si l'administrateur a ouvert le mode
/// d'inscription (verrouillé par défaut) ; sinon rejetée. Un captcha est exigé
/// s'il est activé. Les comptes créés sont non-administrateurs et sans bibliothèque.
async fn register(
    State(state): State<AppState>,
    Json(req): Json<RegisterRequest>,
) -> Result<Json<Value>, AppError> {
    if !registration_open(&state).await? {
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
    verify_captcha(&state, req.captcha_token.as_deref()).await?;

    let name = req.name.trim();
    let hash = auth::hash_password(&req.password)?;
    let id: Option<uuid::Uuid> = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_global_admin, name) \
         VALUES ($1, $2, false, $3) ON CONFLICT (email) DO NOTHING RETURNING id",
    )
    .bind(&req.email)
    .bind(&hash)
    .bind(if name.is_empty() { None } else { Some(name) })
    .fetch_optional(&state.pool)
    .await?;

    let id = id.ok_or_else(|| AppError::BadRequest("e-mail déjà utilisé".to_string()))?;
    state.limiter.reset(&key);
    audit::actor(id, &req.email);
    audit::target("user", Some(id), &req.email);
    Ok(Json(json!({ "id": id, "email": req.email })))
}

#[derive(sqlx::FromRow)]
struct InvitationData {
    email: String,
    is_global_admin: bool,
    library_id: Option<uuid::Uuid>,
    library_role: Option<String>,
    can_download: bool,
}

async fn load_invitation(
    pool: &sqlx::PgPool,
    token: &str,
) -> Result<Option<InvitationData>, AppError> {
    let row: Option<InvitationData> = sqlx::query_as(
        "SELECT email::text AS email, is_global_admin, library_id, \
         library_role::text AS library_role, can_download \
         FROM invitations \
         WHERE token_hash = $1 AND accepted_at IS NULL AND expires_at > now()",
    )
    .bind(auth::token_hash(token))
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

/// Valide un jeton d'invitation (public) : renvoie l'e-mail invité si le jeton
/// est valide, non expiré et non consommé ; sinon `valid: false`.
async fn invitation_info(
    State(state): State<AppState>,
    axum::extract::Path(token): axum::extract::Path<String>,
) -> Result<Json<Value>, AppError> {
    match load_invitation(&state.pool, &token).await? {
        Some(inv) => Ok(Json(json!({ "valid": true, "email": inv.email }))),
        None => Ok(Json(json!({ "valid": false }))),
    }
}

#[derive(Deserialize)]
struct AcceptInvitation {
    token: String,
    name: String,
    password: String,
}

/// Finalise un compte depuis une invitation (public) : fixe le nom et le mot de
/// passe, applique les droits prévus, puis consomme le jeton (usage unique).
async fn accept_invitation(
    State(state): State<AppState>,
    Json(req): Json<AcceptInvitation>,
) -> Result<Json<Value>, AppError> {
    let inv = load_invitation(&state.pool, &req.token)
        .await?
        .ok_or_else(|| AppError::BadRequest("invitation invalide ou expirée".to_string()))?;

    if req.name.trim().is_empty() {
        return Err(AppError::BadRequest("le nom est requis".to_string()));
    }
    settings::validate_password(&req.password)?;
    let hash = auth::hash_password(&req.password)?;

    let mut tx = state.pool.begin().await?;
    let id: Option<uuid::Uuid> = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_global_admin, name) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (email) DO NOTHING RETURNING id",
    )
    .bind(&inv.email)
    .bind(&hash)
    .bind(inv.is_global_admin)
    .bind(req.name.trim())
    .fetch_optional(&mut *tx)
    .await?;
    let id = id.ok_or_else(|| AppError::BadRequest("e-mail déjà utilisé".to_string()))?;

    if let (Some(library_id), Some(role)) = (inv.library_id, inv.library_role.as_deref()) {
        sqlx::query(
            "INSERT INTO library_members (user_id, library_id, role, can_download) \
             VALUES ($1, $2, $3::library_role, $4) ON CONFLICT (user_id, library_id) DO NOTHING",
        )
        .bind(id)
        .bind(library_id)
        .bind(role)
        .bind(inv.can_download)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query("UPDATE invitations SET accepted_at = now() WHERE token_hash = $1")
        .bind(auth::token_hash(&req.token))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    audit::actor(id, &inv.email);
    audit::target("user", Some(id), &inv.email);
    audit::detail("global_admin", inv.is_global_admin);
    if let (Some(library_id), Some(role)) = (inv.library_id, inv.library_role) {
        audit::library(library_id);
        audit::detail("role", role);
        audit::detail("can_download", inv.can_download);
    }
    Ok(Json(json!({ "id": id, "email": inv.email })))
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
        // The failures that led here have their entries. Attackers could
        // otherwise add as many as they like.
        audit::skip();
        return Err(AppError::TooManyRequests);
    }

    let user: Option<LoginUser> = sqlx::query_as(
        "SELECT id, email::text AS email, password_hash, is_global_admin, totp_secret \
         FROM users WHERE email = $1::citext",
    )
    .bind(&req.email)
    .fetch_optional(&state.pool)
    .await?;

    // An unknown address is not kept: people sometimes type their password there.
    match &user {
        Some(user) => {
            audit::target("user", Some(user.id), &user.email);
            audit::detail("reason", "password");
        }
        None => audit::detail("reason", "unknown_account"),
    }
    let Some(user) = user.filter(|u| auth::verify_password(&req.password, &u.password_hash)) else {
        state.limiter.record_failure(&key);
        return Err(AppError::Unauthorized);
    };

    // Second facteur : si le TOTP est activé, un code valide est exigé.
    if let Some(secret) = &user.totp_secret {
        match req.totp_code.as_deref() {
            None => {
                // The usual first step, but also a sign that someone else knows
                // the password if nothing follows.
                audit::action_is("session.password");
                audit::no_detail("reason");
                return Ok(Json(json!({ "totp_required": true })));
            }
            Some(code) => {
                audit::detail("reason", "second_factor");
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
    audit::actor(user.id, &user.email);
    audit::no_detail("reason");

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

    let user: Option<(uuid::Uuid, String)> = sqlx::query_as(
        "DELETE FROM sessions s USING users u WHERE s.token_hash = $1 AND u.id = s.user_id \
         RETURNING u.id, u.email::text",
    )
    .bind(auth::token_hash(token))
    .fetch_optional(&state.pool)
    .await?;
    if let Some((id, email)) = user {
        audit::actor(id, &email);
    }

    Ok(Json(json!({ "status": "déconnecté" })))
}

/// The signed-in user.
async fn me(State(state): State<AppState>, user: AuthUser) -> Result<Json<Value>, AppError> {
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
        .bind(user.id)
        .fetch_one(&state.pool)
        .await?;
    Ok(Json(json!({
        "id": user.id,
        "email": user.email,
        "name": name,
        "is_global_admin": user.is_global_admin,
    })))
}

const MAX_NAME_CHARS: usize = 100;

#[derive(Deserialize)]
struct UpdateMe {
    name: String,
}

/// Changes the name shown to other members; an empty one removes it.
async fn update_me(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<UpdateMe>,
) -> Result<Json<Value>, AppError> {
    let name = req.name.trim();
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(AppError::BadRequest("nom trop long".to_string()));
    }
    sqlx::query("UPDATE users SET name = NULLIF($1, '') WHERE id = $2")
        .bind(name)
        .bind(user.id)
        .execute(&state.pool)
        .await?;
    me(State(state), user).await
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

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;
    use sqlx::PgPool;

    use crate::test_support::TestApp;

    #[sqlx::test]
    async fn letter_case_does_not_matter_in_the_address(pool: PgPool) {
        let app = TestApp::new(pool);
        let anyone = app.user().await;
        sqlx::query("INSERT INTO users (email, password_hash) VALUES ('Jane@Example.org', $1)")
            .bind(crate::auth::hash_password("password").unwrap())
            .execute(&app.pool)
            .await
            .unwrap();
        for (email, password, expected) in [
            ("Jane@Example.org", "password", StatusCode::OK),
            ("jane@example.org", "password", StatusCode::OK),
            ("jane@example.org", "Password", StatusCode::UNAUTHORIZED),
        ] {
            let credentials = json!({ "email": email, "password": password });
            let status = app.post(&anyone, "/auth/login", credentials).await;
            assert_eq!(status, expected, "{email} {password}");
        }
    }
}
