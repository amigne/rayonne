use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use super::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route("/health", get(health))
}

/// Sonde de disponibilité : indique l'état du service et de la base.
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
