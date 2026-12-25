//! Personal API tokens, which can be revoked. They cannot manage tokens themselves.

use axum::extract::{Path, State};
use axum::routing::{delete, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::AppState;
use crate::audit;
use crate::auth::{self, SessionUser};
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/tokens", post(create_token).get(list_tokens))
        .route("/tokens/:id", delete(revoke_token))
}

const MAX_NAME_CHARS: usize = 100;

#[derive(Deserialize)]
struct CreateToken {
    name: String,
}

/// Crée un jeton ; la valeur en clair n'est renvoyée qu'une seule fois.
async fn create_token(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<CreateToken>,
) -> Result<Json<Value>, AppError> {
    let name = req.name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        let message = "a name of up to 100 characters is needed".to_string();
        return Err(AppError::Rejected("token_name", message));
    }
    let token = format!("rayonne_{}", auth::generate_token());
    let hash = auth::token_hash(&token);
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO api_tokens (user_id, name, token_hash) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(user.id)
    .bind(name)
    .bind(&hash)
    .fetch_one(&state.pool)
    .await?;
    audit::target("token", Some(id), name);
    Ok(Json(json!({ "id": id, "name": name, "token": token })))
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
    SessionUser(user): SessionUser,
) -> Result<Json<Value>, AppError> {
    let rows: Vec<TokenRow> = sqlx::query_as(
        "SELECT id, name, to_json(created_at)#>>'{}' AS created_at, \
         to_json(last_used_at)#>>'{}' AS last_used_at, revoked FROM api_tokens WHERE user_id = $1 ORDER BY created_at DESC",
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
    SessionUser(user): SessionUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let name: Option<String> = sqlx::query_scalar(
        "UPDATE api_tokens SET revoked = true WHERE id = $1 AND user_id = $2 RETURNING name",
    )
    .bind(id)
    .bind(user.id)
    .fetch_optional(&state.pool)
    .await?;
    let name = name.ok_or_else(|| AppError::rejected("token_not_found", "no such token"))?;
    audit::target("token", Some(id), &name);
    Ok(Json(json!({ "status": "revoked" })))
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};
    use base64::Engine;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{TestApp, Token};

    #[sqlx::test]
    async fn tokens_work_until_they_are_revoked(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let who = app.member(library, "read", true).await;
        let book = app.book(library, "EPUB", b"content").await;
        let status = app.post(&who, "/tokens", json!({ "name": " " })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let new = app
            .post_json(&who, "/tokens", json!({ "name": "Phone" }))
            .await;
        let value = new["token"].as_str().unwrap();
        let token = Token(value.to_string());
        assert_eq!(app.get(&token, "/me").await.0, StatusCode::OK);
        let list = app.get_json(&who, "/tokens").await;
        assert!(!list.to_string().contains(value));
        assert!(list["tokens"][0]["last_used_at"]
            .as_str()
            .unwrap()
            .contains('T'));

        // A token cannot outlive itself, nor weaken the account.
        for path in ["/tokens", "/auth/totp"] {
            assert_eq!(app.get(&token, path).await.0, StatusCode::FORBIDDEN);
        }
        let status = app.post(&token, "/tokens", json!({ "name": "x" })).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        for action in ["setup", "disable", "recovery-codes"] {
            let body = json!({ "password": "x" });
            let status = app
                .post(&token, &format!("/auth/totp/{action}"), body)
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{action}");
        }

        // Reading applications send it as a password.
        let nobody = Token(String::new());
        let basic = base64::engine::general_purpose::STANDARD.encode(format!("me:{value}"));
        let basic = format!("Basic {basic}");
        let file = format!("/books/{book}/formats/EPUB");
        let feed = format!("/opds/libraries/{library}");
        let read = [("/opds", 200), (&feed, 200), (&file, 200), ("/me", 401)];
        for (path, expected) in read {
            let headers = [("Authorization", basic.as_str())];
            let (status, ..) = app.get_with(&nobody, path, &headers).await;
            assert_eq!(status, expected, "{path}");
        }

        let id = new["id"].as_str().unwrap();
        let other = app.user().await;
        let path = format!("/tokens/{id}");
        assert_eq!(app.delete(&other, &path).await, StatusCode::BAD_REQUEST);
        assert_eq!(app.delete(&who, &path).await, StatusCode::OK);
        assert_eq!(app.get(&token, "/me").await.0, StatusCode::UNAUTHORIZED);
        for path in ["/opds", &file] {
            let headers = [("Authorization", basic.as_str())];
            let (status, answer, _) = app.get_with(&nobody, path, &headers).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
            assert!(answer.contains_key(header::WWW_AUTHENTICATE));
        }
        // The browser must not ask for a password when a session is over.
        let over = Token("over".to_string());
        let (status, answer, _) = app.get_with(&over, &file, &[]).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(!answer.contains_key(header::WWW_AUTHENTICATE));
    }
}
