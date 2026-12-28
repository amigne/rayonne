use axum::extract::State;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use super::AppState;
use crate::auth::AuthUser;
use crate::languages::LANGUAGES;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/languages", get(languages))
}

/// The languages that documents can have, with their names.
async fn languages(_: AuthUser) -> impl IntoResponse {
    let kept = [(header::CACHE_CONTROL, "private, max-age=86400")];
    (kept, Json(json!({ "languages": *LANGUAGES })))
}

/// Tells whether the service and its database work.
async fn health(State(state): State<AppState>) -> Json<Value> {
    let db_up = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.pool)
        .await
        .is_ok();

    Json(json!({
        "status": "ok",
        "service": "rayonne",
        "database": if db_up { "up" } else { "down" },
    }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;
    use sqlx::PgPool;

    use crate::test_support::{TestApp, Token};

    #[sqlx::test]
    async fn languages_are_listed_for_users(pool: PgPool) {
        let app = TestApp::new(pool);
        let user = app.user().await;
        let answer = app.get_json(&user, "/languages").await;
        let languages = answer["languages"].as_array().unwrap();
        let french = languages.iter().find(|l| l["code"] == "fra").unwrap();
        let expected =
            json!({ "code": "fra", "en": "French", "fr": "français", "also": ["fr", "fre"] });
        assert_eq!(french, &expected);
        let nobody = app.get(&Token("nobody".into()), "/languages").await;
        assert_eq!(nobody.0, StatusCode::UNAUTHORIZED);
    }
}
