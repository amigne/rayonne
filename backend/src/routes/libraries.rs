use axum::extract::{Path, State};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::AppState;
use crate::audit;
use crate::auth::{self, AuthUser, SessionUser};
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
        .route("/libraries/:id/import/nextcloud", post(start_nextcloud))
        .route(
            "/libraries/:id/import/nextcloud/:ticket",
            get(nextcloud_state).delete(end_nextcloud),
        )
}

#[derive(sqlx::FromRow)]
struct LibRow {
    id: uuid::Uuid,
    name: String,
    role: String,
    can_download: bool,
}

/// Lists the libraries of the user, with their role.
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

/// Creates a library. Anyone who is signed in can, becomes its administrator, and then
/// decides who shares it.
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
        Some((_, true)) => Err(AppError::rejected(
            "already_member",
            "this person already has access",
        )),
        None => Err(AppError::rejected(
            "no_such_account",
            "no account has this address",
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
        return Err(AppError::rejected(
            "last_admin",
            "a library keeps at least one administrator",
        ));
    }
    Ok(())
}

/// Gives someone access to a library, or changes it.
async fn upsert_member(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Path(library_id): Path<uuid::Uuid>,
    Json(req): Json<MemberInput>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    if !matches!(req.role.as_str(), "read" | "read_write" | "admin") {
        return Err(AppError::rejected("role_unknown", "unknown role"));
    }
    let member = match (req.user_id, req.email.as_deref()) {
        (Some(id), None) => id,
        (None, Some(email)) => account_to_add(&state.pool, library_id, email).await?,
        _ => {
            return Err(AppError::rejected(
                "member_needed",
                "give either `user_id` or `email`",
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
    Ok(Json(json!({ "status": "saved" })))
}

/// Takes away someone's access to a library.
async fn remove_member(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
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
    Ok(Json(json!({ "status": "removed" })))
}

#[derive(sqlx::FromRow)]
struct MemberRow {
    id: uuid::Uuid,
    email: String,
    role: String,
    can_download: bool,
}

/// Lists the members of a library.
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
    state.calibre_dir.as_ref().ok_or_else(|| {
        AppError::rejected(
            "server_paths_off",
            "server paths are disabled on this server",
        )
    })
}

#[derive(Deserialize)]
struct ImportRequest {
    /// Folder of the Calibre library (containing metadata.db), inside `RAYONNE_CALIBRE_DIR`.
    /// For a folder of the server. Not with `webdav`.
    #[serde(default)]
    path: Option<String>,
    /// WebDAV source: the content is downloaded, then imported.
    #[serde(default)]
    webdav: Option<crate::webdav::WebDavSource>,
    /// Same, from a Nextcloud where the user has agreed.
    #[serde(default)]
    nextcloud: Option<NextcloudSource>,
    /// False (default) only gives the report, true imports.
    #[serde(default)]
    commit: bool,
}

#[derive(Deserialize)]
struct NextcloudSource {
    ticket: uuid::Uuid,
    /// Remote folder of the Calibre library, which contains metadata.db.
    remote_path: String,
}

#[derive(Deserialize)]
struct NextcloudAddress {
    url: String,
}

/// Starts the sign-in on the page of a Nextcloud.
async fn start_nextcloud(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<uuid::Uuid>,
    Json(req): Json<NextcloudAddress>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let limits = crate::webdav::Limits::from_env(0)?;
    let started = state
        .nextcloud
        .start(user.id, &req.url, &limits.local_hosts)
        .await?;
    Ok(Json(
        json!({ "ticket": started.ticket, "login": started.login }),
    ))
}

/// Whether the user has agreed. Only for the one who started.
async fn nextcloud_state(
    State(state): State<AppState>,
    user: AuthUser,
    Path((_, ticket)): Path<(uuid::Uuid, uuid::Uuid)>,
) -> Result<Json<Value>, AppError> {
    let granted = state.nextcloud.granted(ticket, user.id).await?;
    Ok(Json(json!({ "granted": granted })))
}

/// Ends the agreement, and tells whether its app password is deleted.
async fn end_nextcloud(
    State(state): State<AppState>,
    user: AuthUser,
    Path((_, ticket)): Path<(uuid::Uuid, uuid::Uuid)>,
) -> Result<Json<Value>, AppError> {
    let deleted = state.nextcloud.cancel(ticket, user.id).await?;
    Ok(Json(json!({ "deleted": deleted })))
}

/// Imports a library over WebDAV, or reports what this would do.
async fn import_webdav(
    state: &AppState,
    user: &AuthUser,
    library_id: uuid::Uuid,
    source: &crate::webdav::WebDavSource,
    commit: bool,
) -> Result<Json<Value>, AppError> {
    let limits = crate::webdav::Limits::from_env(state.max_upload_bytes as u64)?;
    // Downloaded to a temporary folder, then imported like any other.
    let fetched = crate::webdav::fetch(source, &limits, user.id, commit).await?;
    let lib = &fetched.library;
    if !commit {
        let report = crate::import::report(&state.pool, library_id, lib).await?;
        return Ok(Json(
            json!({ "dry_run": true, "report": serde_json::to_value(report).unwrap() }),
        ));
    }
    let outcome = crate::import::import(&state.pool, &state.store, library_id, lib).await?;
    audit::detail("books", outcome.imported);
    Ok(Json(
        json!({ "dry_run": false, "outcome": serde_json::to_value(outcome).unwrap() }),
    ))
}

/// Imports a Calibre library, or reports what this would do.
/// From a folder of the server, from a Nextcloud or from a WebDAV server.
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
    let source = if req.nextcloud.is_some() {
        "nextcloud"
    } else if req.webdav.is_some() {
        "webdav"
    } else {
        "server"
    };
    audit::detail("source", source);
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;

    if let Some(from) = &req.nextcloud {
        let agreements = &state.nextcloud;
        let open = agreements.open(from.ticket, user.id, &from.remote_path, req.commit);
        let (source, using) = open.await?;
        let done = import_webdav(&state, &user, library_id, &source, req.commit).await;
        let refused = matches!(done, Err(AppError::Rejected("webdav_refused", _)));
        using.finish(refused).await;
        if refused {
            let message = "Nextcloud does not accept the access any more";
            return Err(AppError::rejected("nextcloud_refused", message));
        }
        return done;
    }
    match (req.path.as_deref(), req.webdav.as_ref()) {
        (_, Some(source)) => import_webdav(&state, &user, library_id, source, req.commit).await,
        // A folder of the server.
        (Some(path), None) => {
            let folder = calibre_dir(&state)?
                .existing(path)
                .map_err(|e| AppError::Rejected("folder_not_found", e.to_string()))?;
            if !folder.join("metadata.db").exists() {
                let message = "there is no metadata.db in this folder";
                return Err(AppError::rejected("folder_no_library", message));
            }
            let lib = crate::calibre::CalibreLibrary::open_chosen(folder)?;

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
        (None, None) => Err(AppError::rejected(
            "import_source_needed",
            "give `path`, `nextcloud` or `webdav`",
        )),
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;
    use sqlx::PgPool;

    use crate::export::tests::{calibre_library, upgrade_to_calibre_9};
    use crate::test_support::{Log, TestApp, Token};

    #[sqlx::test]
    async fn a_folder_of_the_server_is_imported_or_tells_why_not(pool: PgPool) {
        let calibre = std::env::temp_dir().join(format!("rayonne-{}", uuid::Uuid::new_v4()));
        for name in ["eight", "nine"] {
            calibre_library(&calibre.join(name));
        }
        upgrade_to_calibre_9(&calibre.join("nine"));
        for name in ["secret-folder", "empty"] {
            std::fs::create_dir_all(calibre.join(name)).unwrap();
        }
        std::fs::write(calibre.join("secret-folder/metadata.db"), "not a database").unwrap();
        let app = TestApp::with_calibre_dir(pool, &calibre);

        for name in ["eight", "nine"] {
            let library = app.library().await;
            let admin = app.member(library, "admin", true).await;
            let path = format!("/libraries/{library}/import");
            let import = |commit| json!({ "path": name, "commit": commit });
            let answer = app.post_json(&admin, &path, import(false)).await;
            assert_eq!(answer["report"]["new_books"], 2, "{name}");
            let answer = app.post_json(&admin, &path, import(true)).await;
            assert_eq!(answer["outcome"]["imported"], 2, "{name}");
            assert_eq!(answer["outcome"]["covers_stored"], 1, "{name}");
            let isbns: Vec<Option<String>> = sqlx::query_scalar(
                "SELECT nullif(isbn, '') FROM books WHERE library_id = $1 ORDER BY title",
            )
            .bind(library)
            .fetch_all(&app.pool)
            .await
            .unwrap();
            let expected = (name == "nine").then(|| "9782070000000".to_string());
            assert_eq!(isbns, [expected, None], "{name}");
        }

        let library = app.library().await;
        let admin = app.member(library, "admin", true).await;
        let path = format!("/libraries/{library}/import");
        let (log, guard) = Log::start();
        for (name, code) in [
            ("secret-folder", "import_failed"),
            ("empty", "folder_no_library"),
            ("missing", "folder_not_found"),
        ] {
            let (_, body) = app.post_any(&admin, &path, json!({ "path": name })).await;
            assert_eq!(body["code"], code, "{name}");
            assert!(!body["error"].as_str().unwrap().contains(name));
        }
        drop(guard);
        let log = log.text();
        assert!(log.contains("file is not a database"), "{log}");
        assert!(!log.contains("secret-folder"), "{log}");
        std::fs::remove_dir_all(&calibre).ok();
    }

    #[sqlx::test]
    async fn nextcloud_is_for_the_administrators_of_the_library(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let path = format!("/libraries/{library}/import/nextcloud");
        let start = || json!({ "url": "http://example.org" });
        for who in [
            app.user().await,
            app.member(library, "read", true).await,
            app.member(library, "read_write", true).await,
        ] {
            let status = app.post(&who, &path, start()).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        let admin = app.member(library, "admin", true).await;
        let (_, body) = app.post_any(&admin, &path, start()).await;
        assert_eq!(body["code"], "webdav_address");

        // Nothing is known about a ticket that is not one's own.
        let ticket = uuid::Uuid::new_v4();
        let one = format!("{path}/{ticket}");
        let (status, _) = app.get(&admin, &one).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let end = app.delete_json(&admin, &one, json!({}));
        assert_eq!(end.await, (StatusCode::OK, json!({ "deleted": false })));
        let source = json!({ "nextcloud": { "ticket": ticket, "remote_path": "/Books" } });
        let import = format!("/libraries/{library}/import");
        let (_, body) = app.post_any(&admin, &import, source).await;
        assert_eq!(body["code"], "nextcloud_over");
    }

    async fn email_of(app: &TestApp, who: &Token) -> String {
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
    async fn an_api_token_does_not_share(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "admin", true).await;
        let guest = app.user().await;
        let new = app.post_json(&owner, "/tokens", json!({ "name": "Script" }));
        let token = Token(new.await["token"].as_str().unwrap().to_string());
        let members = format!("/libraries/{library}/members");
        let share = json!({ "email": email_of(&app, &guest).await, "role": "admin" });
        let status = app.post(&token, &members, share.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(app.post(&owner, &members, share).await, StatusCode::OK);

        let id = app.get_json(&guest, "/me").await["id"].clone();
        let member = format!("{members}/{}", id.as_str().unwrap());
        assert_eq!(app.delete(&token, &member).await, StatusCode::FORBIDDEN);
        assert_eq!(app.delete(&owner, &member).await, StatusCode::OK);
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

    /// What a global administrator can do in a library: only what its members can.
    #[sqlx::test]
    async fn a_global_admin_has_no_rights_on_the_libraries_of_others(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "admin", true).await;
        let book = app.book(library, "PDF", b"%PDF-1.4 content").await;
        let admin = app.user().await;
        let me = app.get_json(&admin, "/me").await["id"].clone();
        sqlx::query("UPDATE users SET is_global_admin = true WHERE id = $1::uuid")
            .bind(me.as_str().unwrap())
            .execute(&app.pool)
            .await
            .unwrap();

        let members = format!("/libraries/{library}/members");
        let file = format!("/books/{book}/formats/PDF");
        let record = format!("/books/{book}");
        let audit = format!("/libraries/{library}/audit");
        let books = format!("/libraries/{library}/books");
        let search = format!("/libraries/{library}/search?q=test");
        let feed = format!("/opds/libraries/{library}");
        let reads = [&books, &search, &record, &feed];
        let owned = [&members, &audit];
        let itself = json!({ "user_id": me, "role": "admin", "can_download": true });
        let change = json!({ "title": "Changed" });
        let sees = || async {
            let listed = app.get_json(&admin, "/libraries").await["libraries"].clone();
            let (_, root) = app.get(&admin, "/opds").await;
            let catalogue = String::from_utf8(root).unwrap();
            let everywhere = app.get_json(&admin, "/books").await.to_string();
            [
                !listed.as_array().unwrap().is_empty(),
                catalogue.contains(&library.to_string()),
                everywhere.contains(&book.to_string()),
            ]
        };

        // Not a member: nothing at all.
        for path in reads.iter().chain(&owned).chain([&&file]) {
            let status = app.get(&admin, path).await.0;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
        assert_eq!(sees().await, [false; 3]);
        let forbidden = StatusCode::FORBIDDEN;
        assert_eq!(app.patch(&admin, &record, change.clone()).await, forbidden);
        let trash = format!("{record}/trash");
        assert_eq!(app.post(&admin, &trash, json!({})).await, forbidden);
        let discarded = app.book(library, "PDF", b"%PDF-1.4 discarded").await;
        let discarded = format!("/books/{discarded}");
        let discard = format!("{discarded}/trash");
        assert_eq!(app.post(&owner, &discard, json!({})).await, StatusCode::OK);
        assert_eq!(app.delete(&admin, &discarded).await, forbidden);
        let status = app
            .upload(&admin, library, "New.pdf", b"%PDF-1.4 other")
            .await;
        assert_eq!(status, forbidden);
        let export = format!("/libraries/{library}/export");
        assert_eq!(app.post(&admin, &export, json!({})).await, forbidden);
        assert_eq!(app.post(&admin, &members, itself.clone()).await, forbidden);
        let theirs = app.get_json(&owner, &members).await["members"][0]["id"].clone();
        let theirs = format!("{members}/{}", theirs.as_str().unwrap());
        assert_eq!(app.delete(&admin, &theirs).await, forbidden);

        // A member: the rights of the role, and those only.
        app.join(library, &admin, "read", false).await;
        for path in reads {
            assert_eq!(app.get(&admin, path).await.0, StatusCode::OK, "{path}");
        }
        for path in owned.into_iter().chain([&file]) {
            assert_eq!(app.get(&admin, path).await.0, forbidden, "{path}");
        }
        assert_eq!(sees().await, [true; 3]);
        assert_eq!(app.patch(&admin, &record, change.clone()).await, forbidden);
        assert_eq!(app.post(&admin, &members, itself.clone()).await, forbidden);

        app.join(library, &admin, "read_write", true).await;
        assert_eq!(app.get(&admin, &file).await.0, StatusCode::OK);
        assert_eq!(app.patch(&admin, &record, change).await, StatusCode::OK);
        assert_eq!(app.post(&admin, &members, itself.clone()).await, forbidden);

        // An owner like any other.
        app.join(library, &admin, "admin", true).await;
        assert_eq!(app.get(&admin, &members).await.0, StatusCode::OK);
        assert_eq!(app.delete(&admin, &theirs).await, StatusCode::OK);
        let last = format!("{members}/{}", me.as_str().unwrap());
        assert_eq!(app.delete(&admin, &last).await, StatusCode::BAD_REQUEST);
    }
}
