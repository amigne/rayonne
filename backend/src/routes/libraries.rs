use axum::extract::{Path, State};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::AppState;
use crate::audit;
use crate::auth::{self, AuthUser};
use crate::calibre_dir::CalibreDir;
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries", get(list_my_libraries).post(create_library))
        .route(
            "/libraries/:id/members",
            post(upsert_member).get(list_members),
        )
        .route("/libraries/:id/members/:user_id", delete(remove_member))
        .route("/libraries/:id/import", post(import_library))
        .route("/libraries/:id/export", post(export_library))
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
    Ok(Json(json!({
        "libraries": libraries,
        "server_paths": state.calibre_dir.is_some(),
    })))
}

#[derive(Deserialize)]
struct CreateLibrary {
    name: String,
}

/// Crée une bibliothèque. Tout utilisateur authentifié peut créer la sienne ;
/// il en devient automatiquement l'administrateur et décide ensuite des partages.
async fn create_library(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<CreateLibrary>,
) -> Result<Json<Value>, AppError> {
    let mut tx = state.pool.begin().await?;
    let id: uuid::Uuid =
        sqlx::query_scalar("INSERT INTO libraries (name) VALUES ($1) RETURNING id")
            .bind(&req.name)
            .fetch_one(&mut *tx)
            .await?;
    sqlx::query(
        "INSERT INTO library_members (user_id, library_id, role, can_download) \
         VALUES ($1, $2, 'admin'::library_role, true)",
    )
    .bind(user.id)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    audit::library(id);
    audit::target("library", Some(id), &req.name);
    Ok(Json(json!({ "id": id, "name": req.name, "role": "admin" })))
}

#[derive(Deserialize)]
struct MemberInput {
    user_id: uuid::Uuid,
    role: String,
    #[serde(default)]
    can_download: bool,
}

/// Names a user in the audit log.
async fn audit_user(state: &AppState, id: uuid::Uuid) -> Result<(), AppError> {
    let email: Option<String> = sqlx::query_scalar("SELECT email::text FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?;
    audit::target("user", Some(id), email.as_deref().unwrap_or("?"));
    Ok(())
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
    audit_user(&state, req.user_id).await?;
    audit::detail("role", req.role.as_str());
    audit::detail("can_download", req.can_download);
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

/// Retire l'accès d'un utilisateur à une bibliothèque
/// (administrateur de la bibliothèque ou administrateur global).
async fn remove_member(
    State(state): State<AppState>,
    user: AuthUser,
    Path((library_id, user_id)): Path<(uuid::Uuid, uuid::Uuid)>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    audit_user(&state, user_id).await?;
    let mut tx = state.pool.begin().await?;
    // What they shared goes back to private: they could no longer undo it.
    for query in [
        "UPDATE annotations SET shared = false WHERE shared AND user_id = $2 \
         AND book_id IN (SELECT id FROM books WHERE library_id = $1)",
        "UPDATE appreciations SET shared = false WHERE shared AND user_id = $2 \
         AND book_id IN (SELECT id FROM books WHERE library_id = $1)",
        "DELETE FROM library_members WHERE library_id = $1 AND user_id = $2",
    ] {
        sqlx::query(query)
            .bind(library_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Json(json!({ "status": "accès retiré" })))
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

/// Folder allowed for server paths, or an error if the operator did not set one.
fn calibre_dir(state: &AppState) -> Result<&CalibreDir, AppError> {
    state
        .calibre_dir
        .as_ref()
        .ok_or_else(|| AppError::BadRequest("server paths are disabled on this server".to_string()))
}

#[derive(Deserialize)]
struct ImportRequest {
    /// Folder of the Calibre library (containing metadata.db), inside `RAYONNE_CALIBRE_DIR`.
    /// Réservé à une source locale ; mutuellement exclusif avec `webdav`.
    #[serde(default)]
    path: Option<String>,
    /// Source WebDAV (p. ex. Nextcloud) : le contenu est téléchargé puis importé.
    #[serde(default)]
    webdav: Option<crate::webdav::WebDavSource>,
    /// Si false (défaut), renvoie seulement le rapport ; si true, importe.
    #[serde(default)]
    commit: bool,
}

/// Importe une bibliothèque Calibre (rapport avant écriture, puis import).
/// Deux sources possibles : un chemin serveur local, ou un serveur WebDAV.
async fn import_library(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<uuid::Uuid>,
    Json(req): Json<ImportRequest>,
) -> Result<Json<Value>, AppError> {
    if !req.commit {
        // Only a report: nothing changes.
        audit::skip();
    }
    // Not the address, which can hold a password.
    let source = if req.webdav.is_some() {
        "webdav"
    } else {
        "server"
    };
    audit::detail("source", source);
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;

    match (req.path.as_deref(), req.webdav.as_ref()) {
        // Source WebDAV : téléchargement dans un dossier temporaire, puis pipeline habituel.
        (_, Some(source)) => {
            let (tmp, lib) = crate::webdav::fetch_metadata(source)
                .await
                .map_err(|e| AppError::BadRequest(format!("import WebDAV : {e:#}")))?;

            if !req.commit {
                let report = crate::import::report(&state.pool, library_id, &lib).await?;
                return Ok(Json(
                    json!({ "dry_run": true, "report": serde_json::to_value(report).unwrap() }),
                ));
            }

            crate::webdav::fetch_referenced(source, &tmp, &lib)
                .await
                .map_err(|e| AppError::BadRequest(format!("import WebDAV : {e:#}")))?;
            let outcome =
                crate::import::import(&state.pool, &state.store, library_id, &lib).await?;
            audit::detail("books", outcome.imported);
            Ok(Json(
                json!({ "dry_run": false, "outcome": serde_json::to_value(outcome).unwrap() }),
            ))
        }
        // Source locale : chemin serveur.
        (Some(path), None) => {
            let folder = calibre_dir(&state)?
                .existing(path)
                .map_err(|e| AppError::BadRequest(e.to_string()))?;
            let lib = crate::calibre::CalibreLibrary::open(folder)
                .map_err(|e| AppError::BadRequest(format!("lecture Calibre : {e}")))?;

            if !req.commit {
                let report = crate::import::report(&state.pool, library_id, &lib).await?;
                return Ok(Json(
                    json!({ "dry_run": true, "report": serde_json::to_value(report).unwrap() }),
                ));
            }

            let outcome =
                crate::import::import(&state.pool, &state.store, library_id, &lib).await?;
            audit::detail("books", outcome.imported);
            Ok(Json(
                json!({ "dry_run": false, "outcome": serde_json::to_value(outcome).unwrap() }),
            ))
        }
        (None, None) => Err(AppError::BadRequest(
            "source d'import manquante : « path » ou « webdav »".to_string(),
        )),
    }
}

#[derive(Deserialize)]
struct ExportRequest {
    /// Folder to create, inside `RAYONNE_CALIBRE_DIR`. It must not exist yet.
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
    let folder = calibre_dir(&state)?
        .create(&req.path)
        .map_err(|e| AppError::BadRequest(e.to_string()))?;
    let result = crate::export::export(&state.pool, &state.store, library_id, &folder).await;
    if result.is_err() {
        // The folder was created just above: do not leave a partial export behind.
        let _ = std::fs::remove_dir_all(&folder);
    }
    let outcome = result?;
    audit::detail("books", outcome.books);
    Ok(Json(
        json!({ "outcome": serde_json::to_value(outcome).unwrap() }),
    ))
}
