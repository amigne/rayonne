//! Second factor: codes from an authenticator app, and recovery codes for those
//! who lose it. See `docs/account-security.md`.
//!
//! An API token cannot change any of this, and what weakens the account asks for
//! the password again.

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use qrcodegen::{QrCode, QrCodeEcc};
use rand::Rng;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::AppState;
use crate::auth::{self, totp_secret, AuthUser, SessionUser};
use crate::error::AppError;
use crate::sealed::Key;

const RECOVERY_CODES: usize = 10;
const RECOVERY_CODE_LEN: usize = 12;
/// Without characters that look alike.
const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/totp", get(status))
        .route("/auth/totp/setup", post(setup))
        .route("/auth/totp/verify", post(verify))
        .route("/auth/totp/disable", post(disable))
        .route("/auth/totp/recovery-codes", post(renew_codes))
}

#[derive(Deserialize)]
struct Confirmation {
    password: String,
}

/// Asks for the password again: whoever finds an open session must not be able
/// to take the account over.
/// Returns the hash that was checked: it can change before what follows is written.
pub(super) async fn confirm(
    state: &AppState,
    user: &AuthUser,
    password: &str,
) -> Result<String, AppError> {
    let key = format!("confirm:{}", user.id);
    if !state.limiter.take(&key) {
        return Err(AppError::TooManyRequests);
    }
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(user.id)
        .fetch_one(&state.pool)
        .await?;
    let checked = match state.password_rate.spend(&user.id.to_string()) {
        Ok(()) => auth::is_password(password, &hash).await,
        Err(_) => Err(AppError::TooManyRequests),
    };
    if let Err(AppError::TooManyRequests) = checked {
        // Nothing was checked.
        state.limiter.give_back(&key);
    }
    if !checked? {
        // Not a 401, which means that the session is over.
        return Err(wrong_password());
    }
    state.limiter.reset(&key);
    Ok(hash)
}

/// Refuses if the password that was confirmed was changed since, for instance because someone
/// else knew it. It stays the same until the end of the transaction.
pub(super) async fn keep_password(
    db: &mut PgConnection,
    user: Uuid,
    hash: &str,
) -> Result<(), AppError> {
    let same: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM users WHERE id = $1 AND password_hash = $2 AND deactivated_at IS NULL \
         FOR UPDATE",
    )
    .bind(user)
    .bind(hash)
    .fetch_optional(db)
    .await?;
    same.map(drop).ok_or_else(wrong_password)
}

fn wrong_password() -> AppError {
    AppError::rejected("wrong_password", "wrong password")
}

async fn is_on(pool: &PgPool, user: Uuid) -> Result<bool, AppError> {
    let on = sqlx::query_scalar("SELECT totp_secret IS NOT NULL FROM users WHERE id = $1");
    Ok(on.bind(user).fetch_one(pool).await?)
}

async fn status(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
) -> Result<Json<Value>, AppError> {
    let codes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM recovery_codes WHERE user_id = $1 AND used_at IS NULL",
    )
    .bind(user.id)
    .fetch_one(&state.pool)
    .await?;
    Ok(Json(json!({
        "enabled": is_on(&state.pool, user.id).await?,
        "recovery_codes": codes,
    })))
}

/// Gives a secret for the authenticator app. Nothing changes until `verify`.
async fn setup(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<Confirmation>,
) -> Result<Json<Value>, AppError> {
    confirm(&state, &user, &req.password).await?;
    let already_on = || AppError::rejected("already_on", "the second factor is already on");
    if is_on(&state.pool, user.id).await? {
        return Err(already_on());
    }
    let secret = auth::new_totp_secret();
    let sealed = totp_secret::seal(state.settings.master_key(), user.id, &secret)?;
    // It may have been turned on meanwhile.
    let kept = sqlx::query(
        "UPDATE users SET totp_pending_secret = $1 WHERE id = $2 AND totp_secret IS NULL",
    )
    .bind(&sealed)
    .bind(user.id)
    .execute(&state.pool)
    .await?;
    if kept.rows_affected() == 0 {
        return Err(already_on());
    }
    let url = auth::totp_url(&secret, &user.email)?;
    Ok(Json(json!({
        "secret": secret,
        "qr_svg": qr_svg(&url)?,
        "otpauth_url": url,
    })))
}

#[derive(Deserialize)]
struct FirstCode {
    code: String,
}

/// Turns the second factor on, once the app has given a right code.
async fn verify(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<FirstCode>,
) -> Result<Json<Value>, AppError> {
    let key = format!("totp:{}", user.id);
    if !state.limiter.take(&key) {
        return Err(AppError::TooManyRequests);
    }
    let mut tx = state.pool.begin().await?;
    let sealed: Option<String> =
        sqlx::query_scalar("SELECT totp_pending_secret FROM users WHERE id = $1 FOR UPDATE")
            .bind(user.id)
            .fetch_one(&mut *tx)
            .await?;
    let sealed = sealed.ok_or_else(|| {
        AppError::rejected(
            "second_factor_not_started",
            "the second factor is not being set up",
        )
    })?;
    let secret = totp_secret::open(state.settings.master_key(), user.id, &sealed)?;
    let Some(step) = auth::totp_step(&secret, &normalized(&req.code)) else {
        let message = "wrong code".to_string();
        return Err(AppError::Rejected("wrong_code", message));
    };
    sqlx::query(
        "UPDATE users SET totp_secret = $1, totp_pending_secret = NULL, totp_last_step = $2 \
         WHERE id = $3",
    )
    .bind(&sealed)
    .bind(step)
    .bind(user.id)
    .execute(&mut *tx)
    .await?;
    let codes = new_codes(&mut tx, user.id).await?;
    tx.commit().await?;
    state.limiter.reset(&key);
    Ok(Json(json!({ "recovery_codes": codes })))
}

async fn disable(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<Confirmation>,
) -> Result<Json<Value>, AppError> {
    let password = confirm(&state, &user, &req.password).await?;
    let mut tx = state.pool.begin().await?;
    keep_password(&mut tx, user.id, &password).await?;
    sqlx::query(
        "UPDATE users SET totp_secret = NULL, totp_pending_secret = NULL, totp_last_step = NULL \
         WHERE id = $1",
    )
    .bind(user.id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = $1")
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({ "enabled": false })))
}

/// Replaces the recovery codes. The former ones no longer work.
async fn renew_codes(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<Confirmation>,
) -> Result<Json<Value>, AppError> {
    let password = confirm(&state, &user, &req.password).await?;
    if !is_on(&state.pool, user.id).await? {
        let message = "the second factor is off".to_string();
        return Err(AppError::Rejected("second_factor_off", message));
    }
    let mut tx = state.pool.begin().await?;
    keep_password(&mut tx, user.id, &password).await?;
    let codes = new_codes(&mut tx, user.id).await?;
    tx.commit().await?;
    Ok(Json(json!({ "recovery_codes": codes })))
}

async fn new_codes(db: &mut PgConnection, user: Uuid) -> Result<Vec<String>, AppError> {
    let codes: Vec<String> = (0..RECOVERY_CODES).map(|_| new_code()).collect();
    let hashes: Vec<String> = codes.iter().map(|c| auth::token_hash(c)).collect();
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = $1")
        .bind(user)
        .execute(&mut *db)
        .await?;
    sqlx::query("INSERT INTO recovery_codes (user_id, code_hash) SELECT $1, unnest($2::text[])")
        .bind(user)
        .bind(hashes)
        .execute(&mut *db)
        .await?;
    // In groups of four, easier to copy by hand.
    let grouped = |code: &String| format!("{}-{}-{}", &code[..4], &code[4..8], &code[8..]);
    Ok(codes.iter().map(grouped).collect())
}

fn new_code() -> String {
    let mut random = rand::rngs::OsRng;
    let mut letter = || char::from(ALPHABET[random.gen_range(0..ALPHABET.len())]);
    (0..RECOVERY_CODE_LEN).map(|_| letter()).collect()
}

/// A code as it is stored, however it was typed.
fn normalized(code: &str) -> String {
    let code = code
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '–' | '—'));
    code.collect::<String>().to_lowercase()
}

#[derive(Debug, PartialEq)]
pub enum Used {
    App,
    RecoveryCode,
}

/// Uses a code to sign in: from the app, or a recovery code. Neither works twice.
pub async fn use_code(
    pool: &PgPool,
    master: &Key,
    user: Uuid,
    sealed: &str,
    code: &str,
) -> Result<Option<Used>, AppError> {
    let code = normalized(code);
    // Recovery codes still work when the master key was lost.
    let secret = totp_secret::open(master, user, sealed)
        .inspect_err(|e| tracing::error!(%user, "secret of the second factor: {e:#}"))
        .ok();
    if let Some(step) = secret.and_then(|secret| auth::totp_step(&secret, &code)) {
        let new = sqlx::query(
            "UPDATE users SET totp_last_step = $1 \
             WHERE id = $2 AND (totp_last_step IS NULL OR totp_last_step < $1)",
        )
        .bind(step)
        .bind(user)
        .execute(pool)
        .await?;
        return Ok((new.rows_affected() == 1).then_some(Used::App));
    }
    let new = sqlx::query(
        "UPDATE recovery_codes SET used_at = now() \
         WHERE user_id = $1 AND code_hash = $2 AND used_at IS NULL",
    )
    .bind(user)
    .bind(auth::token_hash(&code))
    .execute(pool)
    .await?;
    Ok((new.rows_affected() == 1).then_some(Used::RecoveryCode))
}

/// The QR code of a text, black on white whatever the theme.
fn qr_svg(text: &str) -> Result<String, AppError> {
    /// White modules that scanners need around the code.
    const MARGIN: i32 = 4;
    let qr = QrCode::encode_text(text, QrCodeEcc::Medium)
        .map_err(|e| AppError::Internal(format!("QR code: {e}")))?;
    let size = qr.size() + 2 * MARGIN;
    let mut path = String::new();
    for y in 0..qr.size() {
        for x in (0..qr.size()).filter(|&x| qr.get_module(x, y)) {
            path += &format!("M{},{}h1v1h-1z", x + MARGIN, y + MARGIN);
        }
    }
    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {size} {size}\" \
         shape-rendering=\"crispEdges\"><path fill=\"#fff\" d=\"M0,0h{size}v{size}H0z\"/>\
         <path d=\"{path}\"/></svg>"
    ))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use super::*;
    use crate::test_support::{TestApp, Token};

    const PASSWORD: &str = "right password";

    async fn sign_in(app: &TestApp, email: &str, code: Option<&str>) -> (StatusCode, Value) {
        let body = json!({ "email": email, "password": PASSWORD, "totp_code": code });
        let nobody = Token(String::new());
        app.post_any(&nobody, "/auth/login", body).await
    }

    /// Signs someone up, and gives their address and session.
    async fn person(app: &TestApp) -> (String, Token) {
        let email = format!("{}@example.org", Uuid::new_v4());
        sqlx::query("INSERT INTO users (email, password_hash) VALUES ($1, $2)")
            .bind(&email)
            .bind(auth::hash_password(PASSWORD).unwrap())
            .execute(&app.pool)
            .await
            .unwrap();
        let (_, answer) = sign_in(app, &email, None).await;
        (email, Token(answer["token"].as_str().unwrap().to_string()))
    }

    fn password() -> Value {
        json!({ "password": PASSWORD })
    }

    /// Turns the second factor on, and gives the secret and the recovery codes.
    async fn turn_on(app: &TestApp, who: &Token) -> (String, String, Vec<String>) {
        let ready = app.post_json(who, "/auth/totp/setup", password()).await;
        let secret = ready["secret"].as_str().unwrap().to_string();
        let used = auth::totp_code(&secret, 0);
        let code = json!({ "code": used });
        let on = app.post_json(who, "/auth/totp/verify", code).await;
        let codes = serde_json::from_value(on["recovery_codes"].clone()).unwrap();
        (secret, used, codes)
    }

    #[sqlx::test]
    async fn the_first_code_cannot_be_guessed(pool: PgPool) {
        let app = TestApp::new(pool);
        let (_, who) = person(&app).await;
        app.post_json(&who, "/auth/totp/setup", password()).await;
        let verify = || app.post(&who, "/auth/totp/verify", json!({ "code": "12345" }));
        for _ in 0..5 {
            assert_eq!(verify().await, StatusCode::BAD_REQUEST);
        }
        assert_eq!(verify().await, StatusCode::TOO_MANY_REQUESTS);
    }

    #[sqlx::test]
    async fn the_app_is_asked_for_once_it_is_set_up(pool: PgPool) {
        let app = TestApp::new(pool);
        let (email, who) = person(&app).await;
        let wrong = json!({ "password": "no" });
        let (status, answer) = app.post_any(&who, "/auth/totp/setup", wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(answer["code"], "wrong_password");

        let ready = app.post_json(&who, "/auth/totp/setup", password()).await;
        assert!(ready["qr_svg"].as_str().unwrap().starts_with("<svg"));
        let (status, answer) = app
            .post_any(&who, "/auth/totp/verify", json!({ "code": "12345" }))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(answer["code"], "wrong_code");
        // Nothing is asked for yet.
        assert!(sign_in(&app, &email, None).await.1["token"].is_string());

        let (secret, used, codes) = turn_on(&app, &who).await;
        assert_eq!(codes.len(), RECOVERY_CODES);
        let state = app.get_json(&who, "/auth/totp").await;
        assert_eq!(state, json!({ "enabled": true, "recovery_codes": 10 }));
        let (_, answer) = sign_in(&app, &email, None).await;
        assert_eq!(answer, json!({ "totp_required": true }));
        // The code that turned it on has been used.
        let (status, _) = sign_in(&app, &email, Some(&used)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let next = auth::totp_code(&secret, 1);
        let spaced = format!("{} {}", &next[..3], &next[3..]);
        assert!(sign_in(&app, &email, Some(&spaced)).await.1["token"].is_string());
        let (status, _) = sign_in(&app, &email, Some(&next)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // It cannot be replaced without being turned off.
        let (status, answer) = app.post_any(&who, "/auth/totp/setup", password()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(answer["code"], "already_on");
    }

    #[sqlx::test]
    async fn recovery_codes_replace_the_app_once(pool: PgPool) {
        let app = TestApp::new(pool);
        let (email, who) = person(&app).await;
        let (_, _, codes) = turn_on(&app, &who).await;
        let typed = codes[0].replace('-', " ").to_uppercase();
        let (_, answer) = sign_in(&app, &email, Some(&typed)).await;
        let after = Token(answer["token"].as_str().unwrap().to_string());
        let (status, _) = sign_in(&app, &email, Some(&codes[0])).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let state = app.get_json(&after, "/auth/totp").await;
        assert_eq!(state["recovery_codes"], 9);

        // Nobody else can use them.
        let (other, other_session) = person(&app).await;
        turn_on(&app, &other_session).await;
        let (status, _) = sign_in(&app, &other, Some(&codes[1])).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        let path = "/auth/totp/recovery-codes";
        let new = app.post_json(&after, path, password()).await;
        let (status, _) = sign_in(&app, &email, Some(&codes[1])).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let new = new["recovery_codes"][0].as_str().unwrap();
        assert!(sign_in(&app, &email, Some(new)).await.1["token"].is_string());

        // Without the app any more, the password is enough to turn it off.
        let wrong = json!({ "password": "no" });
        let status = app.post(&after, "/auth/totp/disable", wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        app.post_json(&after, "/auth/totp/disable", password())
            .await;
        assert!(sign_in(&app, &email, None).await.1["token"].is_string());
        let state = app.get_json(&after, "/auth/totp").await;
        assert_eq!(state, json!({ "enabled": false, "recovery_codes": 0 }));
        let status = app.post(&after, path, password()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test]
    async fn the_secret_is_not_readable_in_the_database(pool: PgPool) {
        let app = TestApp::new(pool);
        let (email, who) = person(&app).await;
        let stored = |column: &str| {
            let sql = format!("SELECT {column} FROM users WHERE email = $1::citext");
            sqlx::query_scalar::<_, Option<String>>(sqlx::AssertSqlSafe(sql))
                .bind(email.clone())
                .fetch_one(&app.pool)
        };
        let ready = app.post_json(&who, "/auth/totp/setup", password()).await;
        let secret = ready["secret"].as_str().unwrap();
        let pending = stored("totp_pending_secret").await.unwrap().unwrap();
        assert!(!pending.contains(secret));

        let (secret, _, codes) = turn_on(&app, &who).await;
        let on = stored("totp_secret").await.unwrap().unwrap();
        assert!(!on.contains(&secret));

        // That of someone else, put in its place, opens nothing.
        let (other, other_session) = person(&app).await;
        turn_on(&app, &other_session).await;
        sqlx::query("UPDATE users SET totp_secret = $1 WHERE email = $2::citext")
            .bind(on)
            .bind(&other)
            .execute(&app.pool)
            .await
            .unwrap();
        let next = auth::totp_code(&secret, 1);
        let (status, _) = sign_in(&app, &other, Some(&next)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // Recovery codes work without the secret.
        sqlx::query("UPDATE users SET totp_secret = 'v1:lost' WHERE email = $1::citext")
            .bind(&email)
            .execute(&app.pool)
            .await
            .unwrap();
        assert!(sign_in(&app, &email, Some(&codes[0])).await.1["token"].is_string());
    }

    #[sqlx::test]
    async fn the_password_cannot_be_guessed_from_a_session(pool: PgPool) {
        let app = TestApp::new(pool);
        let (_, who) = person(&app).await;
        let mut statuses = Vec::new();
        for _ in 0..6 {
            let wrong = json!({ "password": "no" });
            statuses.push(app.post(&who, "/auth/totp/disable", wrong).await);
        }
        assert_eq!(statuses[4], StatusCode::BAD_REQUEST);
        assert_eq!(statuses[5], StatusCode::TOO_MANY_REQUESTS);
    }

    #[sqlx::test]
    async fn attempts_at_the_same_time_are_all_counted(pool: PgPool) {
        let app = TestApp::new(pool);
        let (email, _) = person(&app).await;
        let nobody = Token(String::new());
        let attempts = (0..20).map(|i| {
            // As the database sees it, the same address.
            let email = if i % 2 == 0 {
                email.to_uppercase()
            } else {
                email.clone()
            };
            app.post(
                &nobody,
                "/auth/login",
                json!({ "email": email, "password": "no" }),
            )
        });
        let statuses = futures_util::future::join_all(attempts).await;
        let checked = statuses.iter().filter(|s| **s == StatusCode::UNAUTHORIZED);
        assert_eq!(checked.count(), 5);
        let blocked = statuses
            .iter()
            .filter(|s| **s == StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(blocked.count(), 15);
    }

    #[test]
    fn codes_are_understood_however_they_are_typed() {
        assert_eq!(normalized(" 123 456 "), "123456");
        assert_eq!(normalized("AbCd–efgh - 2345"), "abcdefgh2345");
        let code = new_code();
        assert_eq!(code.len(), RECOVERY_CODE_LEN);
        assert_eq!(normalized(&code), code);
    }
}
