use std::time::Duration;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::request::Parts;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::second_factor::{use_code, Used};
use super::AppState;
use crate::audit;
use crate::auth::{self, AuthUser};
use crate::error::AppError;
use crate::outside;
use crate::settings;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/login", post(login))
        .route("/auth/register", post(register))
        .route("/auth/registration", get(registration_status))
        .route("/auth/invitations/:token", get(invitation_info))
        .route("/auth/accept-invitation", post(accept_invitation))
        .route("/auth/logout", post(logout))
        .route("/me", get(me).patch(update_me))
        .layer(DefaultBodyLimit::max(super::MAX_SMALL_BODY))
}

#[derive(Deserialize)]
struct RegisterRequest {
    #[serde(deserialize_with = "settings::trimmed")]
    email: String,
    #[serde(default)]
    name: String,
    password: String,
    #[serde(default)]
    captcha_token: Option<String>,
}

/// Whether anyone can register (no by default).
async fn registration_open(state: &AppState) -> Result<bool, AppError> {
    Ok(state
        .settings
        .get_text(settings::REGISTRATION_MODE)
        .await?
        .as_deref()
        == Some("open"))
}

/// What the sign-in page needs to know: mode, captcha and public key.
async fn registration_status(State(state): State<AppState>) -> Result<Json<Value>, AppError> {
    let s = &state.settings;
    Ok(Json(json!({
        "open": registration_open(&state).await?,
        "captcha_enabled": s.get_bool(settings::CAPTCHA_ENABLED, false).await?,
        "captcha_site_key": s.get_text(settings::CAPTCHA_SITE_KEY).await?,
    })))
}

/// Asks Cloudflare Turnstile about an answer: POST `secret` and `response` → `{ success }`.
/// The page of registration knows no other captcha.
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
        return Err(AppError::rejected("captcha_needed", "a captcha is needed"));
    }
    // The secret only goes to the server that the administrator gave.
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| AppError::Internal(format!("checking the captcha: {e}")))?;
    let resp = client
        .post(url)
        .timeout(Duration::from_secs(10))
        .form(&[("secret", secret.as_str()), ("response", token)])
        .send()
        .await
        .map_err(|e| AppError::Internal(format!("checking the captcha: {e}")))?;
    let body: Value = outside::json(resp, 64 << 10)
        .await
        .map_err(|e| AppError::Internal(format!("answer about the captcha: {e:?}")))?;
    if body.get("success").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(AppError::rejected(
            "captcha_refused",
            "the captcha is refused",
        ))
    }
}

/// Registration, only when the administrator has opened it, and with a captcha if it is
/// on. These accounts are not administrators and have no library.
async fn register(
    State(state): State<AppState>,
    Json(req): Json<RegisterRequest>,
) -> Result<Json<Value>, AppError> {
    if !registration_open(&state).await? {
        return Err(AppError::Forbidden);
    }

    settings::validate_email(&req.email)?;
    // Limits the attempts for each address.
    let key = req.email.to_lowercase();
    if !state.registrations.take(&key) {
        return Err(AppError::TooManyRequests);
    }

    settings::validate_password(&req.password)?;
    let name = checked_name(&req.name)?;
    verify_captcha(&state, req.captcha_token.as_deref()).await?;

    let hash = auth::new_hash_of_stranger(&req.password).await;
    if let Err(AppError::TooManyRequests) = hash {
        // Nothing was tried.
        state.registrations.give_back(&key);
    }
    let hash = hash?;
    let id: Option<uuid::Uuid> = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_global_admin, name) \
         VALUES ($1, $2, false, $3) ON CONFLICT (email) DO NOTHING RETURNING id",
    )
    .bind(&req.email)
    .bind(&hash)
    .bind(if name.is_empty() { None } else { Some(name) })
    .fetch_optional(&state.pool)
    .await?;

    let id = id.ok_or_else(|| {
        AppError::rejected("email_taken", "this email address already has an account")
    })?;
    state.registrations.reset(&key);
    audit::actor(id, &req.email);
    audit::target("user", Some(id), &req.email);
    Ok(Json(json!({ "id": id, "email": req.email })))
}

/// The name of a person, without spaces around it.
fn checked_name(name: &str) -> Result<&str, AppError> {
    let name = name.trim();
    // Which the database refuses.
    if name.contains('\0') {
        return Err(AppError::malformed("a name cannot contain this character"));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(AppError::rejected("name_too_long", "the name is too long"));
    }
    Ok(name)
}

#[derive(sqlx::FromRow)]
struct InvitationData {
    email: String,
    is_global_admin: bool,
    library_id: Option<uuid::Uuid>,
    library_role: Option<String>,
    can_download: bool,
}

/// An invitation, `i`, gives nothing that its author could no longer give.
pub(super) const INVITATION_COUNTS: &str = "(i.invited_by IS NULL OR EXISTS ( \
     SELECT FROM users u WHERE u.id = i.invited_by AND u.is_global_admin \
     AND u.deactivated_at IS NULL AND (i.library_id IS NULL OR EXISTS ( \
       SELECT FROM library_members m WHERE m.user_id = u.id \
       AND m.library_id = i.library_id AND m.role = 'admin'))))";

async fn load_invitation(
    db: &mut sqlx::PgConnection,
    token: &str,
) -> Result<Option<InvitationData>, AppError> {
    let row: Option<InvitationData> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT email::text AS email, is_global_admin, library_id, \
         library_role::text AS library_role, can_download \
         FROM invitations i \
         WHERE token_hash = $1 AND accepted_at IS NULL AND expires_at > now() \
         AND {INVITATION_COUNTS} FOR UPDATE OF i"
    )))
    .bind(auth::token_hash(token))
    .fetch_optional(db)
    .await?;
    Ok(row)
}

/// Gives the invited address if the token is valid: known, not expired, not used.
/// Otherwise, `valid: false`. Public.
async fn invitation_info(
    State(state): State<AppState>,
    axum::extract::Path(token): axum::extract::Path<String>,
) -> Result<Json<Value>, AppError> {
    let mut db = state.pool.acquire().await?;
    match load_invitation(&mut db, &token).await? {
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

/// Creates the account of an invitation: sets the name and the password, gives the
/// rights, then uses the token up. Public.
async fn accept_invitation(
    State(state): State<AppState>,
    Json(req): Json<AcceptInvitation>,
) -> Result<Json<Value>, AppError> {
    let invalid =
        || AppError::rejected("invitation_invalid", "unknown, used or expired invitation");
    // Before the work, which must not keep a connection.
    let mut db = state.pool.acquire().await?;
    let known = load_invitation(&mut db, &req.token).await?;
    let known = known.ok_or_else(invalid)?;
    let taken = || AppError::rejected("email_taken", "this email address already has an account");
    let is_taken: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM users WHERE email = $1::citext)")
            .bind(&known.email)
            .fetch_one(&mut *db)
            .await?;
    if is_taken {
        return Err(taken());
    }
    drop(db);

    let name = checked_name(&req.name)?;
    if name.is_empty() {
        return Err(AppError::rejected("name_needed", "a name is needed"));
    }
    settings::validate_password(&req.password)?;
    // Whatever goes wrong afterwards.
    let key = format!("invitation:{}", auth::token_hash(&req.token));
    if !state.limiter.take(&key) {
        return Err(AppError::TooManyRequests);
    }
    let hash = auth::new_hash(&req.password).await;
    if let Err(AppError::TooManyRequests) = hash {
        // Nothing was tried.
        state.limiter.give_back(&key);
    }
    let hash = hash?;

    let mut tx = state.pool.begin().await?;
    // Another one may have replaced it in the meantime, with other rights.
    let inv = load_invitation(&mut tx, &req.token).await?;
    let inv = inv.ok_or_else(invalid)?;
    let id: Option<uuid::Uuid> = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, is_global_admin, name) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (email) DO NOTHING RETURNING id",
    )
    .bind(&inv.email)
    .bind(&hash)
    .bind(inv.is_global_admin)
    .bind(name)
    .fetch_optional(&mut *tx)
    .await?;
    let id = id.ok_or_else(taken)?;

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
    deactivated: bool,
}

/// Checks the address and the password, and the second factor if it is on, then opens a
/// session.
async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<Value>, AppError> {
    if req.email.len() > settings::MAX_EMAIL_BYTES || req.email.contains('\0') {
        return Err(AppError::WrongCredentials);
    }

    let user: Option<LoginUser> = sqlx::query_as(
        "SELECT id, email::text AS email, password_hash, is_global_admin, totp_secret, \
             deactivated_at IS NOT NULL AS deactivated \
         FROM users WHERE email = $1::citext",
    )
    .bind(&req.email)
    .fetch_optional(&state.pool)
    .await?;

    // The database has its own idea of which addresses are the same.
    let key = match &user {
        Some(user) => format!("user:{}", user.id),
        None => format!("email:{}", req.email.to_lowercase()),
    };
    // Made-up addresses must not make the server forget the attempts on accounts.
    let limiter = match &user {
        Some(_) => &state.limiter,
        None => &state.unknown_limiter,
    };
    if !limiter.take(&key) {
        // The failures that led here have their entries.
        return Err(AppError::TooManyRequests);
    }

    if let Some(user) = &user {
        // A success ends the count above, not this one.
        if state.password_rate.spend(&user.id.to_string()).is_err() {
            limiter.give_back(&key);
            return Err(AppError::TooManyRequests);
        }
    }

    // An unknown address is not kept: people sometimes type their password there.
    match &user {
        Some(user) => {
            audit::target("user", Some(user.id), &user.email);
            audit::detail("reason", "password");
            audit::attempt();
        }
        None => {
            audit::detail("reason", "unknown_account");
            // There is no end to the addresses that can be made up.
            if state.unknown_rate.spend("").is_ok() {
                audit::attempt();
            }
        }
    }
    let hash = user.as_ref().map(|user| user.password_hash.as_str());
    let accepted = auth::is_password_of(&req.password, hash).await;
    if let Err(AppError::TooManyRequests) = accepted {
        // Nothing was checked.
        limiter.give_back(&key);
        audit::skip();
    }
    let accepted = accepted?;
    let Some(user) = user.filter(|_| accepted) else {
        return Err(AppError::WrongCredentials);
    };

    // Only told to those who know the password.
    if user.deactivated {
        audit::detail("reason", "deactivated");
        state.limiter.give_back(&key);
        return Err(AppError::rejected(
            "account_deactivated",
            "this account is deactivated",
        ));
    }

    // If the second factor is on, a valid code is needed.
    if let Some(secret) = &user.totp_secret {
        match req.totp_code.as_deref() {
            None => {
                // The usual first step, but also a sign that someone else knows
                // the password if nothing follows.
                audit::action_is("session.password");
                audit::no_detail("reason");
                state.limiter.give_back(&key);
                return Ok(Json(json!({ "totp_required": true })));
            }
            Some(code) => {
                audit::detail("reason", "second_factor");
                let master = state.settings.master_key();
                match use_code(&state.pool, master, user.id, secret, code).await? {
                    Some(Used::App) => {}
                    Some(Used::RecoveryCode) => audit::detail("recovery_code", true),
                    None => return Err(AppError::WrongCredentials),
                }
            }
        }
    }

    state.limiter.reset(&key);
    // Those that are over serve no more.
    for sql in [
        "DELETE FROM sessions WHERE expires_at < now()",
        "DELETE FROM password_links WHERE expires_at < now()",
    ] {
        sqlx::query(sql).execute(&state.pool).await?;
    }
    let token = auth::generate_token();
    // The password or the second factor can have been changed since.
    let opened = sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at) \
         SELECT $1, id, now() + interval '30 days' FROM users \
         WHERE id = $2 AND password_hash = $3 AND deactivated_at IS NULL \
         AND totp_secret IS NOT DISTINCT FROM $4 FOR SHARE",
    )
    .bind(auth::token_hash(&token))
    .bind(user.id)
    .bind(&user.password_hash)
    .bind(&user.totp_secret)
    .execute(&state.pool)
    .await?;
    if opened.rows_affected() == 0 {
        return Err(AppError::WrongCredentials);
    }
    audit::actor(user.id, &user.email);
    audit::no_detail("reason");

    Ok(Json(json!({
        "token": token,
        "is_global_admin": user.is_global_admin,
    })))
}

/// Closes the current session.
async fn logout(State(state): State<AppState>, parts: Parts) -> Result<Json<Value>, AppError> {
    let Some(token) = auth::authorization(&parts, "Bearer") else {
        audit::skip();
        return Err(AppError::Unauthorized);
    };

    let user: Option<(uuid::Uuid, String)> = sqlx::query_as(
        "DELETE FROM sessions s USING users u WHERE s.token_hash = $1 AND u.id = s.user_id \
         RETURNING u.id, u.email::text",
    )
    .bind(auth::token_hash(token))
    .fetch_optional(&state.pool)
    .await?;
    match user {
        Some((id, email)) => audit::actor(id, &email),
        // Nothing was closed: anyone could fill the log.
        None => audit::skip(),
    }

    Ok(Json(json!({ "status": "signed_out" })))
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
        // They stop working in a few days.
        "tokens_ending": super::tokens::ending(&state.pool, user.id).await?,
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
    let name = checked_name(&req.name)?;
    sqlx::query("UPDATE users SET name = NULLIF($1, '') WHERE id = $2")
        .bind(name)
        .bind(user.id)
        .execute(&state.pool)
        .await?;
    me(State(state), user).await
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use axum::response::Redirect;
    use serde_json::json;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{TestApp, Token, MASTER_KEY};

    #[sqlx::test]
    async fn only_small_requests_are_read_before_signing_in(pool: PgPool) {
        let app = TestApp::new(pool);
        let anyone = app.user().await;
        let long = "x".repeat(20_000);
        for path in ["/auth/login", "/auth/accept-invitation", "/auth/password"] {
            let body = json!({ "email": "", "token": "", "name": "", "password": long });
            let status = app.post(&anyone, path, body).await;
            assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{path}");
        }
    }

    #[sqlx::test]
    async fn signing_out_ends_the_session_however_the_header_is_written(pool: PgPool) {
        let app = TestApp::new(pool);
        for scheme in ["Bearer", "bearer", "BEARER"] {
            let someone = app.user().await;
            assert_eq!(app.get(&someone, "/me").await.0, StatusCode::OK);
            let request = Request::post("/api/auth/logout")
                .header(header::AUTHORIZATION, format!("{scheme} {}", someone.0));
            let nobody = Token(String::new());
            let (status, ..) = app.exchange(&nobody, request, Body::empty()).await;
            assert_eq!(status, StatusCode::OK, "{scheme}");
            let (status, _) = app.get(&someone, "/me").await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{scheme}");
        }
    }

    #[sqlx::test]
    async fn the_secret_of_the_captcha_goes_to_one_server(pool: PgPool) {
        let seen = Arc::new(AtomicUsize::new(0));
        let count = seen.clone();
        let router = Router::new()
            .route("/check", post(|| async { Redirect::temporary("/other") }))
            .route(
                "/other",
                post(|| async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "success": true }))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/check", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let app = TestApp::new(pool);
        let s = settings::Settings::new(app.pool.clone(), MASTER_KEY);
        for (name, value) in [
            (settings::REGISTRATION_MODE, "open"),
            (settings::CAPTCHA_ENABLED, "true"),
            (settings::CAPTCHA_VERIFY_URL, &address),
        ] {
            s.set_text(name, Some(value)).await.unwrap();
        }
        let person = json!({ "email": "a@example.org", "password": "a long enough password",
            "captcha_token": "answer" });
        let nobody = Token(String::new());
        assert!(!app
            .post(&nobody, "/auth/register", person)
            .await
            .is_success());
        assert_eq!(seen.load(Ordering::SeqCst), 0);
    }

    #[sqlx::test]
    async fn right_passwords_are_limited_too(pool: PgPool) {
        let app = TestApp::new(pool);
        let anyone = app.user().await;
        sqlx::query("INSERT INTO users (email, password_hash) VALUES ('a@b.org', $1)")
            .bind(crate::auth::hash_password("password").unwrap())
            .execute(&app.pool)
            .await
            .unwrap();
        let credentials = json!({ "email": "a@b.org", "password": "password" });
        let mut accepted = 0;
        // Another one is allowed every few seconds: the first refusal counts.
        let status = loop {
            let status = app.post(&anyone, "/auth/login", credentials.clone()).await;
            if status != StatusCode::OK {
                break status;
            }
            accepted += 1;
            assert!(accepted < 100);
        };
        assert!(accepted >= 20);
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    }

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
            ("john@example.org", "password", StatusCode::UNAUTHORIZED),
        ] {
            let credentials = json!({ "email": email, "password": password });
            let status = app.post(&anyone, "/auth/login", credentials).await;
            assert_eq!(status, expected, "{email} {password}");
        }
    }
}
