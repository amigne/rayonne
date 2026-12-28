//! Changing a password that is known, or one that was forgotten, and ending sessions.
//! See `docs/account-security.md`.

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::request::Parts;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::second_factor::{confirm, wrong_password};
use super::AppState;
use crate::auth::{self, SessionUser};

use crate::error::AppError;
use crate::mailer::Mailer;
use crate::{audit, settings};

/// How long a link to choose a password works.
pub const LINK_HOURS: i32 = 24;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/me/password", post(change))
        .route("/me/sessions/end", post(end_others))
        .route("/admin/users/:id/password-link", post(give_link))
        .route("/auth/password-links/:token", get(link_info))
        .route("/auth/password", post(choose))
        .layer(DefaultBodyLimit::max(super::MAX_SMALL_BODY))
}

/// Ends the sessions of an account, but the one of this token if there is one.
pub async fn end_sessions(
    db: &mut PgConnection,
    user: Uuid,
    but: Option<&str>,
) -> sqlx::Result<u64> {
    let ended =
        sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token_hash IS DISTINCT FROM $2")
            .bind(user)
            .bind(but.map(auth::token_hash))
            .execute(db)
            .await?;
    Ok(ended.rows_affected())
}

/// Writes a password. The links to choose one are over.
async fn write(db: &mut PgConnection, user: Uuid, hash: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(user)
        .bind(hash)
        .execute(&mut *db)
        .await?;
    forget_link(db, user).await
}

pub async fn forget_link(db: &mut PgConnection, user: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM password_links WHERE user_id = $1")
        .bind(user)
        .execute(db)
        .await?;
    Ok(())
}

#[derive(Deserialize)]
struct Change {
    password: String,
    new_password: String,
}

async fn change(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    parts: Parts,
    Json(req): Json<Change>,
) -> Result<Json<Value>, AppError> {
    let former = confirm(&state, &user, &req.password).await?;
    settings::validate_password(&req.new_password)?;
    let hash = auth::new_hash(&req.new_password).await?;
    let mut tx = state.pool.begin().await?;
    // Another one may have been chosen since.
    let same: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM users WHERE id = $1 AND password_hash = $2 AND deactivated_at IS NULL \
         FOR UPDATE",
    )
    .bind(user.id)
    .bind(former)
    .fetch_optional(&mut *tx)
    .await?;
    same.ok_or_else(wrong_password)?;
    write(&mut tx, user.id, &hash).await?;
    let ended = end_sessions(&mut tx, user.id, auth::authorization(&parts, "Bearer")).await?;
    tx.commit().await?;
    audit::detail("sessions", ended);
    Ok(Json(json!({ "sessions_ended": ended })))
}

async fn end_others(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    parts: Parts,
) -> Result<Json<Value>, AppError> {
    let mut db = state.pool.acquire().await?;
    let ended = end_sessions(&mut db, user.id, auth::authorization(&parts, "Bearer")).await?;
    audit::detail("sessions", ended);
    Ok(Json(json!({ "sessions_ended": ended })))
}

/// Makes a link for an account, which replaces the former one, and gives its token.
async fn make_link(pool: &PgPool, user: Uuid, made_by: Option<Uuid>) -> sqlx::Result<String> {
    let token = auth::generate_token();
    sqlx::query(
        "INSERT INTO password_links (user_id, token_hash, made_by, expires_at) \
         VALUES ($1, $2, $3, now() + make_interval(hours => $4)) \
         ON CONFLICT (user_id) DO UPDATE SET token_hash = EXCLUDED.token_hash, \
         made_by = EXCLUDED.made_by, expires_at = EXCLUDED.expires_at",
    )
    .bind(user)
    .bind(auth::token_hash(&token))
    .bind(made_by)
    .bind(LINK_HOURS)
    .execute(pool)
    .await?;
    Ok(token)
}

/// For the command of the server. None if there is no such account in use.
pub async fn link_for(pool: &PgPool, email: &str) -> sqlx::Result<Option<String>> {
    let user: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM users WHERE email = $1::citext AND deactivated_at IS NULL",
    )
    .bind(email)
    .fetch_optional(pool)
    .await?;
    match user {
        Some(user) => make_link(pool, user, None).await.map(Some),
        None => Ok(None),
    }
}

/// Where a link leads, below the address of the interface.
pub fn link_path(token: &str) -> String {
    format!("/?password={token}")
}

#[derive(Deserialize)]
struct GiveLink {
    /// Public address of the interface, for the link.
    base_url: String,
}

/// Gives a link that lets the person choose a password, and sends it to them if there is a
/// mail server.
async fn give_link(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Path(id): Path<Uuid>,
    Json(req): Json<GiveLink>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let account: Option<(String, bool)> =
        sqlx::query_as("SELECT email::text, deactivated_at IS NOT NULL FROM users WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?;
    let (email, deactivated) =
        account.ok_or_else(|| AppError::rejected("account_not_found", "no such account"))?;
    audit::target("user", Some(id), &email);
    if id == user.id {
        // Theirs changes with the current one, that whoever finds an open session ignores.
        return Err(AppError::Forbidden);
    }
    if deactivated {
        let message = "this account is deactivated";
        return Err(AppError::rejected("account_deactivated", message));
    }
    let token = make_link(&state.pool, id, Some(user.id)).await?;
    let link = format!(
        "{}{}",
        req.base_url.trim_end_matches('/'),
        link_path(&token)
    );
    let mailer = Mailer::resolve(&state.settings).await?;
    let mut sent = false;
    if let Some(mailer) = &mailer {
        let subject = "Rayonne — mot de passe / password";
        let body = format!(
            "Un administrateur vous permet de choisir un nouveau mot de passe pour Rayonne.\n\
             Ouvrez ce lien (valable {LINK_HOURS} heures, une seule fois) :\n{link}\n\n\
             An administrator lets you choose a new password for Rayonne.\n\
             Open this link (valid for {LINK_HOURS} hours, once):\n{link}\n"
        );
        sent = mailer.try_send(&email, subject, &body).await;
    }
    Ok(Json(json!({
        "link": link,
        "hours": LINK_HOURS,
        "email_sent": sent,
        "email_failed": mailer.is_some() && !sent,
    })))
}

/// Whose link it is. An administrator who left, or who no longer is one, gives nothing.
async fn find_link(db: &mut PgConnection, token: &str) -> Result<Option<(Uuid, String)>, AppError> {
    let found = sqlx::query_as(
        "SELECT u.id, u.email::text FROM password_links p JOIN users u ON u.id = p.user_id \
         LEFT JOIN users a ON a.id = p.made_by \
         WHERE p.token_hash = $1 AND p.expires_at > now() AND u.deactivated_at IS NULL \
         AND (p.made_by IS NULL OR a.is_global_admin AND a.deactivated_at IS NULL) \
         FOR UPDATE OF p",
    )
    .bind(auth::token_hash(token))
    .fetch_optional(db)
    .await?;
    Ok(found)
}

/// Whether the link works, and for which address. Public.
async fn link_info(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Json<Value>, AppError> {
    let mut db = state.pool.acquire().await?;
    Ok(Json(match find_link(&mut db, &token).await? {
        Some((_, email)) => json!({ "valid": true, "email": email }),
        None => json!({ "valid": false }),
    }))
}

#[derive(Deserialize)]
struct Choice {
    token: String,
    password: String,
}

/// Sets the password that the person chose with a link, and ends all their sessions. The
/// second factor stays. Public.
async fn choose(
    State(state): State<AppState>,
    Json(req): Json<Choice>,
) -> Result<Json<Value>, AppError> {
    let over = || AppError::rejected("link_over", "this link is over, or was already used");
    // Before the work, which must not keep a connection.
    let mut db = state.pool.acquire().await?;
    find_link(&mut db, &req.token).await?.ok_or_else(over)?;
    drop(db);
    settings::validate_password(&req.password)?;
    let hash = auth::new_hash(&req.password).await?;
    let mut tx = state.pool.begin().await?;
    let found = find_link(&mut tx, &req.token).await?;
    let (id, email) = found.ok_or_else(over)?;
    write(&mut tx, id, &hash).await?;
    let ended = end_sessions(&mut tx, id, None).await?;
    tx.commit().await?;
    // Those who forgot their password have often tried too many.
    state.limiter.reset(&format!("user:{id}"));
    state.limiter.reset(&format!("confirm:{id}"));
    audit::actor(id, &email);
    audit::target("user", Some(id), &email);
    audit::detail("sessions", ended);
    Ok(Json(json!({ "email": email })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use super::*;
    use crate::test_support::{TestApp, Token};

    struct Person {
        id: Uuid,
        email: String,
        session: Token,
    }

    fn nobody() -> Token {
        Token(String::new())
    }

    async fn sign_in(app: &TestApp, email: &str, password: &str) -> Value {
        let given = json!({ "email": email, "password": password });
        app.post_any(&nobody(), "/auth/login", given).await.1
    }

    /// Someone whose password is `password`.
    async fn person(app: &TestApp, admin: bool) -> Person {
        let email = format!("{}@example.org", Uuid::new_v4());
        let id = sqlx::query_scalar(
            "INSERT INTO users (email, password_hash, is_global_admin) VALUES ($1, $2, $3) \
             RETURNING id",
        )
        .bind(&email)
        .bind(auth::hash_password("password").unwrap())
        .bind(admin)
        .fetch_one(&app.pool)
        .await
        .unwrap();
        let session = session(app, &email).await;
        Person { id, email, session }
    }

    async fn session(app: &TestApp, email: &str) -> Token {
        let answer = sign_in(app, email, "password").await;
        Token(answer["token"].as_str().unwrap().to_string())
    }

    async fn works(app: &TestApp, who: &Token) -> bool {
        app.get(who, "/me").await.0 == StatusCode::OK
    }

    async fn link(app: &TestApp, admin: &Person, of: &Person) -> String {
        let path = format!("/admin/users/{}/password-link", of.id);
        let body = json!({ "base_url": "https://books.example.org/" });
        let answer = app.post_json(&admin.session, &path, body).await;
        assert_eq!(answer["email_sent"], false);
        let link = answer["link"].as_str().unwrap();
        let token = link.strip_prefix("https://books.example.org/?password=");
        token.unwrap().to_string()
    }

    #[sqlx::test]
    async fn changing_a_password_ends_the_other_sessions(pool: PgPool) {
        let app = TestApp::new(pool);
        let ada = person(&app, false).await;
        let other = session(&app, &ada.email).await;
        let stranger = person(&app, false).await;
        let program = app.program(&ada.session, None, None).await;

        let change =
            |password: &str, new: &str| json!({ "password": password, "new_password": new });
        for (body, code) in [
            (change("wrong", "new password"), "wrong_password"),
            (change("password", "short"), "password_too_short"),
        ] {
            let (_, answer) = app.post_any(&ada.session, "/me/password", body).await;
            assert_eq!(answer["code"], code);
        }
        let body = change("password", "new password");
        for path in ["/me/password", "/me/sessions/end"] {
            let status = app.post(&program, path, body.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
        assert!(works(&app, &other).await);

        let answer = app.post_json(&ada.session, "/me/password", body).await;
        assert_eq!(answer["sessions_ended"], 1);
        assert!(works(&app, &ada.session).await && !works(&app, &other).await);
        assert!(works(&app, &stranger.session).await);
        let refused = sign_in(&app, &ada.email, "password").await;
        assert_eq!(refused["code"], "wrong_credentials");
        assert!(sign_in(&app, &ada.email, "new password").await["token"].is_string());

        // Without a change.
        let answer = app
            .post_json(&ada.session, "/me/sessions/end", json!({}))
            .await;
        assert_eq!(answer["sessions_ended"], 1);
        assert!(works(&app, &ada.session).await && works(&app, &stranger.session).await);
    }

    #[sqlx::test]
    async fn a_forgotten_password_is_chosen_again_once(pool: PgPool) {
        let app = TestApp::new(pool);
        let (admin, ada) = (person(&app, true).await, person(&app, false).await);
        let own = format!("/admin/users/{}/password-link", ada.id);
        let body = json!({ "base_url": "https://books.example.org" });
        let status = app.post(&ada.session, &own, body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let own = format!("/admin/users/{}/password-link", admin.id);
        let status = app.post(&admin.session, &own, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // The mail server does not answer.
        let smtp = |host: &str| json!({ "smtp_host": host, "smtp_port": "1" });
        app.put_json(&admin.session, "/admin/settings/smtp", smtp("127.0.0.1"))
            .await;
        let base = json!({ "base_url": "https://books.example.org", "email": "new@example.org" });
        let path = format!("/admin/users/{}/password-link", ada.id);
        for (path, link) in [
            (path.as_str(), "link"),
            ("/admin/invitations", "accept_url"),
        ] {
            let answer = app.post_json(&admin.session, path, base.clone()).await;
            assert!(answer[link].as_str().unwrap().starts_with("https://"));
            assert_eq!(answer["email_sent"], false);
            assert_eq!(answer["email_failed"], true);
        }
        app.put_json(&admin.session, "/admin/settings/smtp", smtp(""))
            .await;

        // Sent to a wrong address, which is then corrected.
        let token = link(&app, &admin, &ada).await;
        let path = format!("/auth/password-links/{token}");
        let account = format!("/admin/users/{}", ada.id);
        for (email, valid) in [(ada.email.as_str(), true), ("right@example.org", false)] {
            let body = json!({ "email": email });
            app.patch(&admin.session, &account, body).await;
            let link = app.get_json(&nobody(), &path).await;
            assert_eq!(link["valid"], valid);
        }
        let back = json!({ "email": ada.email });
        app.patch(&admin.session, &account, back).await;

        // Too many attempts, and a second factor.
        for _ in 0..6 {
            sign_in(&app, &ada.email, "forgotten").await;
        }
        let blocked = sign_in(&app, &ada.email, "password").await;
        assert_eq!(blocked["code"], "too_many_requests");
        sqlx::query("UPDATE users SET totp_secret = 'secret' WHERE id = $1")
            .bind(ada.id)
            .execute(&app.pool)
            .await
            .unwrap();

        let former = link(&app, &admin, &ada).await;
        let token = link(&app, &admin, &ada).await;
        let info = async |token: &str| {
            let path = format!("/auth/password-links/{token}");
            app.get_json(&nobody(), &path).await
        };
        assert_eq!(info(&former).await, json!({ "valid": false }));
        assert_eq!(
            info(&token).await,
            json!({ "valid": true, "email": ada.email })
        );
        let choose = async |token: &str, password: &str| {
            let body = json!({ "token": token, "password": password });
            app.post_any(&nobody(), "/auth/password", body).await.1
        };
        assert_eq!(choose(&former, "new password").await["code"], "link_over");
        assert_eq!(choose(&token, "short").await["code"], "password_too_short");
        assert_eq!(choose(&token, "new password").await["email"], ada.email);
        assert_eq!(choose(&token, "new password").await["code"], "link_over");
        assert!(!works(&app, &ada.session).await && works(&app, &admin.session).await);
        let answer = sign_in(&app, &ada.email, "new password").await;
        assert_eq!(answer, json!({ "totp_required": true }));

        let log = app.get_json(&admin.session, "/admin/audit").await;
        let log = log.to_string();
        assert!(log.contains("account.password_link") && log.contains("account.password_choose"));
        assert!(!log.contains(&token) && !log.contains("new password"));
    }

    #[sqlx::test]
    async fn a_link_follows_its_account_its_author_and_the_time(pool: PgPool) {
        let app = TestApp::new(pool);
        let (admin, ada) = (person(&app, true).await, person(&app, false).await);
        let is_valid = async |token: &str| {
            let path = format!("/auth/password-links/{token}");
            app.get_json(&nobody(), &path).await["valid"] == true
        };
        let token = link(&app, &admin, &ada).await;
        for (without, with) in [
            (
                "UPDATE users SET is_global_admin = false WHERE id = $1",
                "UPDATE users SET is_global_admin = true WHERE id = $1",
            ),
            (
                "UPDATE users SET deactivated_at = now() WHERE id = $1",
                "UPDATE users SET deactivated_at = NULL WHERE id = $1",
            ),
        ] {
            for (sql, expected) in [(without, false), (with, true)] {
                let change = sqlx::query(sql).bind(admin.id);
                change.execute(&app.pool).await.unwrap();
                assert_eq!(is_valid(&token).await, expected, "{sql}");
            }
        }
        // It does not come back with the account.
        let account = format!("/admin/users/{}", ada.id);
        for active in [false, true] {
            app.patch(&admin.session, &account, json!({ "active": active }))
                .await;
            assert!(!is_valid(&token).await);
        }

        // The command of the server gives one too.
        let token = link_for(&app.pool, &ada.email.to_uppercase())
            .await
            .unwrap();
        let token = token.unwrap();
        assert!(is_valid(&token).await);
        let none = link_for(&app.pool, "nobody@example.org").await.unwrap();
        assert!(none.is_none());
        let end = "UPDATE password_links SET expires_at = now()";
        sqlx::query(end).execute(&app.pool).await.unwrap();
        assert!(!is_valid(&token).await);

        // What is over leaves the database.
        let end = "UPDATE sessions SET expires_at = now() - interval '1 second'";
        sqlx::query(end).execute(&app.pool).await.unwrap();
        session(&app, &ada.email).await;
        let left: (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM sessions), (SELECT count(*) FROM password_links)",
        )
        .fetch_one(&app.pool)
        .await
        .unwrap();
        assert_eq!(left, (1, 0));
    }
}
