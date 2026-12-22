use axum::extract::{Path, State};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::AppState;
use crate::auth::{self, AuthUser};
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/users", post(create_user).get(list_users))
        .route("/admin/libraries", post(create_library))
        .route(
            "/admin/libraries/:id/members",
            post(upsert_member).get(list_members),
        )
        .route("/admin/libraries/:id/import", post(import_library))
        .route("/admin/libraries/:id/export", post(export_library))
}

#[derive(Deserialize)]
struct ImportRequest {
    /// Chemin, côté serveur, du dossier de la bibliothèque Calibre (contenant metadata.db).
    path: String,
    /// Si false (défaut), renvoie seulement le rapport ; si true, importe.
    #[serde(default)]
    commit: bool,
}

/// Importe une bibliothèque Calibre (rapport avant écriture, puis import).
async fn import_library(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<uuid::Uuid>,
    Json(req): Json<ImportRequest>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;

    let lib = crate::calibre::CalibreLibrary::open(&req.path)
        .map_err(|e| AppError::BadRequest(format!("lecture Calibre : {e}")))?;

    if !req.commit {
        let report = crate::import::report(&state.pool, library_id, &lib).await?;
        return Ok(Json(
            json!({ "dry_run": true, "report": serde_json::to_value(report).unwrap() }),
        ));
    }

    let outcome = crate::import::import(&state.pool, &state.store, library_id, &lib).await?;
    Ok(Json(
        json!({ "dry_run": false, "outcome": serde_json::to_value(outcome).unwrap() }),
    ))
}

#[derive(Deserialize)]
struct ExportRequest {
    /// Dossier de destination, côté serveur, où écrire l'arborescence Calibre.
    path: String,
}

/// Exporte une bibliothèque Rayonne vers une arborescence Calibre.
async fn export_library(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<uuid::Uuid>,
    Json(req): Json<ExportRequest>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let outcome = crate::export::export(
        &state.pool,
        &state.store,
        library_id,
        std::path::Path::new(&req.path),
    )
    .await?;
    Ok(Json(
        json!({ "outcome": serde_json::to_value(outcome).unwrap() }),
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

#[derive(Deserialize)]
struct CreateLibrary {
    name: String,
}

/// Crée une bibliothèque (administrateur global requis).
async fn create_library(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<CreateLibrary>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let id: uuid::Uuid =
        sqlx::query_scalar("INSERT INTO libraries (name) VALUES ($1) RETURNING id")
            .bind(&req.name)
            .fetch_one(&state.pool)
            .await?;
    Ok(Json(json!({ "id": id, "name": req.name })))
}

#[derive(Deserialize)]
struct MemberInput {
    user_id: uuid::Uuid,
    role: String,
    #[serde(default)]
    can_download: bool,
}

/// Ajoute ou met à jour l'accès d'un utilisateur à une bibliothèque
/// (administrateur de la bibliothèque ou administrateur global).
async fn upsert_member(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<uuid::Uuid>,
    Json(req): Json<MemberInput>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    if !matches!(req.role.as_str(), "read" | "read_write" | "admin") {
        return Err(AppError::BadRequest("rôle invalide".to_string()));
    }
    sqlx::query(
        "INSERT INTO library_members (user_id, library_id, role, can_download) \
         VALUES ($1, $2, $3::library_role, $4) \
         ON CONFLICT (user_id, library_id) \
         DO UPDATE SET role = EXCLUDED.role, can_download = EXCLUDED.can_download",
    )
    .bind(req.user_id)
    .bind(library_id)
    .bind(&req.role)
    .bind(req.can_download)
    .execute(&state.pool)
    .await?;
    Ok(Json(json!({ "status": "membre enregistré" })))
}

#[derive(sqlx::FromRow)]
struct MemberRow {
    id: uuid::Uuid,
    email: String,
    role: String,
    can_download: bool,
}

/// Liste les membres d'une bibliothèque (administrateur de la bibliothèque ou global).
async fn list_members(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<uuid::Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let rows: Vec<MemberRow> = sqlx::query_as(
        "SELECT u.id, u.email::text AS email, m.role::text AS role, m.can_download \
         FROM library_members m JOIN users u ON u.id = m.user_id \
         WHERE m.library_id = $1 ORDER BY u.email",
    )
    .bind(library_id)
    .fetch_all(&state.pool)
    .await?;
    let members: Vec<Value> = rows
        .into_iter()
        .map(|r| json!({ "id": r.id, "email": r.email, "role": r.role, "can_download": r.can_download }))
        .collect();
    Ok(Json(json!({ "members": members })))
}
