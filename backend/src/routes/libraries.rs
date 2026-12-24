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
    /// A member to change, or an account to add.
    #[serde(default)]
    user_id: Option<uuid::Uuid>,
    /// An account to add, for those who cannot list the accounts.
    #[serde(default)]
    email: Option<String>,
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

/// Finds the account to add from its exact address. Members are refused, so that
/// adding one again does not silently change their rights.
async fn account_to_add(
    pool: &sqlx::PgPool,
    library_id: uuid::Uuid,
    email: &str,
) -> Result<uuid::Uuid, AppError> {
    let account: Option<(uuid::Uuid, bool)> = sqlx::query_as(
        "SELECT u.id, EXISTS (SELECT 1 FROM library_members m \
                              WHERE m.user_id = u.id AND m.library_id = $1) \
         FROM users u WHERE u.email = $2::citext",
    )
    .bind(library_id)
    .bind(email.trim())
    .fetch_optional(pool)
    .await?;
    match account {
        Some((id, false)) => Ok(id),
        Some((_, true)) => Err(AppError::BadRequest(
            "cette personne a déjà accès à la bibliothèque".to_string(),
        )),
        None => Err(AppError::BadRequest(
            "aucun compte avec cette adresse".to_string(),
        )),
    }
}

/// Refuses to take its last administrator from a library: nobody could manage
/// it any more. Locks the administrators until the end of the transaction, so
/// that two of them cannot leave at the same time.
async fn keep_an_admin(
    tx: &mut sqlx::PgConnection,
    library_id: uuid::Uuid,
    leaving: uuid::Uuid,
) -> Result<(), AppError> {
    let admins: Vec<uuid::Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM library_members WHERE library_id = $1 AND role = 'admin' \
         ORDER BY user_id FOR UPDATE",
    )
    .bind(library_id)
    .fetch_all(tx)
    .await?;
    if admins == [leaving] {
        return Err(AppError::BadRequest(
            "la bibliothèque doit garder au moins un administrateur".to_string(),
        ));
    }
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
    let member = match (req.user_id, req.email.as_deref()) {
        (Some(id), None) => id,
        (None, Some(email)) => account_to_add(&state.pool, library_id, email).await?,
        _ => {
            return Err(AppError::BadRequest(
                "précisez « user_id » ou « email »".to_string(),
            ))
        }
    };
    audit_user(&state, member).await?;
    audit::detail("role", req.role.as_str());
    audit::detail("can_download", req.can_download);
    let mut tx = state.pool.begin().await?;
    if req.role != "admin" {
        keep_an_admin(&mut tx, library_id, member).await?;
    }
    sqlx::query(
        "INSERT INTO library_members (user_id, library_id, role, can_download) \
         VALUES ($1, $2, $3::library_role, $4) \
         ON CONFLICT (user_id, library_id) \
         DO UPDATE SET role = EXCLUDED.role, can_download = EXCLUDED.can_download",
    )
    .bind(member)
    .bind(library_id)
    .bind(&req.role)
    .bind(req.can_download)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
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
    keep_an_admin(&mut tx, library_id, user_id).await?;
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

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;
    use sqlx::PgPool;

    use crate::test_support::TestApp;

    async fn email_of(app: &TestApp, who: &crate::test_support::Token) -> String {
        app.get_json(who, "/me").await["email"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[sqlx::test]
    async fn an_owner_shares_a_library_by_email(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "admin", true).await;
        let guest = app.user().await;
        let email = email_of(&app, &guest).await;
        let members = format!("/libraries/{library}/members");
        let books = format!("/libraries/{library}/books");
        assert_eq!(app.get(&guest, &books).await.0, StatusCode::FORBIDDEN);

        // Case does not matter in an address.
        let share = json!({ "email": email.to_uppercase(), "role": "read_write" });
        assert_eq!(app.post(&owner, &members, share).await, StatusCode::OK);
        assert_eq!(app.get(&guest, &books).await.0, StatusCode::OK);

        // Adding them again does not lower their rights.
        let again = json!({ "email": email, "role": "read" });
        assert_eq!(
            app.post(&owner, &members, again).await,
            StatusCode::BAD_REQUEST
        );
        let list = app.get_json(&owner, &members).await;
        let roles: Vec<_> = list["members"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["email"] == email)
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["read_write"]);
    }

    #[sqlx::test]
    async fn only_library_admins_share(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        app.member(library, "admin", true).await;
        let writer = app.member(library, "read_write", true).await;
        let outsider = app.member(app.library().await, "admin", true).await;
        let email = email_of(&app, &app.user().await).await;
        let members = format!("/libraries/{library}/members");
        for who in [&writer, &outsider] {
            // The answer is the same whether or not the account exists.
            for address in [email.as_str(), "nobody@example.org"] {
                let share = json!({ "email": address, "role": "read" });
                assert_eq!(app.post(who, &members, share).await, StatusCode::FORBIDDEN);
            }
            assert_eq!(app.get(who, &members).await.0, StatusCode::FORBIDDEN);
        }
    }

    #[sqlx::test]
    async fn rejects_unknown_or_ambiguous_accounts(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "admin", true).await;
        let members = format!("/libraries/{library}/members");
        for share in [
            json!({ "email": "nobody@example.org", "role": "read" }),
            json!({ "role": "read" }),
            json!({ "email": "a@b.c", "user_id": library, "role": "read" }),
        ] {
            assert_eq!(
                app.post(&owner, &members, share).await,
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[sqlx::test]
    async fn a_library_keeps_an_admin(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "admin", true).await;
        let members = format!("/libraries/{library}/members");
        let owner_id = app.get_json(&owner, &members).await["members"][0]["id"].clone();
        let itself = format!("{members}/{}", owner_id.as_str().unwrap());
        let demote = json!({ "user_id": owner_id, "role": "read" });

        assert_eq!(
            app.post(&owner, &members, demote.clone()).await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(app.delete(&owner, &itself).await, StatusCode::BAD_REQUEST);
        // Other rights of the last administrator can change.
        let change = json!({ "user_id": owner_id, "role": "admin", "can_download": false });
        assert_eq!(app.post(&owner, &members, change).await, StatusCode::OK);

        // With a second administrator, the first one may leave.
        app.member(library, "admin", true).await;
        assert_eq!(app.post(&owner, &members, demote).await, StatusCode::OK);
        assert_eq!(app.delete(&owner, &itself).await, StatusCode::FORBIDDEN);
    }
}
