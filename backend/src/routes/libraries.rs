use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use super::AppState;
use crate::auth::AuthUser;
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new().route("/libraries", get(list_my_libraries))
}

#[derive(sqlx::FromRow)]
struct LibRow {
    id: uuid::Uuid,
    name: String,
    role: String,
    can_download: bool,
}

/// Liste les bibliothèques accessibles à l'utilisateur courant, avec son rôle.
async fn list_my_libraries(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    let rows: Vec<LibRow> = sqlx::query_as(
        "SELECT l.id, l.name, m.role::text AS role, m.can_download \
         FROM libraries l JOIN library_members m ON m.library_id = l.id \
         WHERE m.user_id = $1 ORDER BY l.name",
    )
    .bind(user.id)
    .fetch_all(&state.pool)
    .await?;

    let libraries: Vec<Value> = rows
        .into_iter()
        .map(|r| json!({ "id": r.id, "name": r.name, "role": r.role, "can_download": r.can_download }))
        .collect();
    Ok(Json(json!({ "libraries": libraries })))
}
