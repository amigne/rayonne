//! What global administrators do with accounts, once these exist.

use axum::extract::{Path, State};
use axum::routing::{get, patch};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{passwords, AppState};
use crate::auth::{self, SessionUser};
use crate::error::AppError;
use crate::{audit, db, discarded, settings};

const MAX_NAME: usize = 100;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/admin/users/:id",
            patch(change_account).delete(delete_account),
        )
        .route("/admin/users/:id/deletion", get(preview_deletion))
}

fn no_account() -> AppError {
    AppError::rejected("account_not_found", "no such account")
}

/// Lets one change at a time happen to accounts, so that two administrators cannot
/// each remove the other, then names the account in the audit log.
async fn lock_account(db: &mut PgConnection, id: Uuid) -> Result<(), AppError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('rayonne accounts'))")
        .execute(&mut *db)
        .await?;
    let email: String =
        sqlx::query_scalar("SELECT email::text FROM users WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(db)
            .await?
            .ok_or_else(no_account)?;
    audit::target("user", Some(id), &email);
    Ok(())
}

/// Refuses what was just done if nobody can manage the server any more.
async fn keep_an_administrator(db: &mut PgConnection) -> Result<(), AppError> {
    let left: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users WHERE is_global_admin AND deactivated_at IS NULL)",
    )
    .fetch_one(db)
    .await?;
    if left {
        return Ok(());
    }
    Err(AppError::rejected(
        "last_global_admin",
        "the server keeps at least one active global administrator",
    ))
}

/// What is absent does not change.
#[derive(Deserialize)]
struct Change {
    name: Option<String>,
    email: Option<String>,
    is_global_admin: Option<bool>,
    active: Option<bool>,
}

async fn change_account(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Path(id): Path<Uuid>,
    Json(change): Json<Change>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let name = change.name.as_deref().map(str::trim);
    if name.is_some_and(|name| name.contains('\0')) {
        return Err(AppError::malformed("a name cannot contain this character"));
    }
    if name.is_some_and(|name| name.chars().count() > MAX_NAME) {
        return Err(AppError::rejected("name_too_long", "the name is too long"));
    }
    let email = change.email.as_deref().map(str::trim);
    if let Some(email) = email {
        settings::validate_email(email)?;
    }
    let mut tx = state.pool.begin().await?;
    lock_account(&mut tx, id).await?;
    audit::fields(&[("name", name.is_some()), ("email", email.is_some())]);
    if let Some(admin) = change.is_global_admin {
        audit::detail("global_admin", admin);
    }
    if let Some(active) = change.active {
        audit::detail("active", active);
    }
    let moved: Option<bool> = sqlx::query_scalar(
        "SELECT email <> COALESCE($2::citext, email) FROM users WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .bind(email)
    .fetch_optional(&mut *tx)
    .await?;
    let changed = sqlx::query(
        "UPDATE users SET \
             name = CASE WHEN $2::text IS NULL THEN name ELSE NULLIF($2, '') END, \
             email = COALESCE($3::citext, email), \
             is_global_admin = COALESCE($4, is_global_admin), \
             deactivated_at = CASE WHEN $5 THEN NULL \
                                   WHEN NOT $5 THEN COALESCE(deactivated_at, now()) \
                                   ELSE deactivated_at END \
         WHERE id = $1",
    )
    .bind(id)
    .bind(name)
    .bind(email)
    .bind(change.is_global_admin)
    .bind(change.active)
    .execute(&mut *tx)
    .await;
    match changed {
        Err(e)
            if e.as_database_error()
                .is_some_and(|e| e.is_unique_violation()) =>
        {
            return Err(AppError::rejected(
                "email_taken",
                "this email address already has an account",
            ))
        }
        other => other?,
    };
    keep_an_administrator(&mut tx).await?;
    if change.active == Some(false) {
        // Activating the account again must not open them again.
        passwords::end_sessions(&mut tx, id, None).await?;
    }
    if change.active == Some(false) || moved == Some(true) {
        // It can have been sent to a wrong address.
        passwords::forget_link(&mut tx, id).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({ "id": id })))
}

/// A library that nobody else administers, deleted with the account.
#[derive(Serialize, sqlx::FromRow)]
struct Lost {
    id: Uuid,
    name: String,
    /// Those in the trash are not counted.
    books: i64,
    /// Addresses of the others who have access to it.
    people: Vec<String>,
}

/// The libraries to delete with an account. Locks them, so that nobody joins one
/// before the end of the transaction, nor becomes its administrator.
async fn lost_libraries(db: &mut PgConnection, account: Uuid) -> Result<Vec<Lost>, AppError> {
    // Adding a member waits for the library, and changing one for this member.
    sqlx::query(
        "SELECT 1 FROM libraries WHERE id IN \
             (SELECT library_id FROM library_members WHERE user_id = $1 AND role = 'admin') \
         ORDER BY id FOR UPDATE",
    )
    .bind(account)
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "SELECT 1 FROM library_members WHERE library_id IN \
             (SELECT library_id FROM library_members WHERE user_id = $1 AND role = 'admin') \
         ORDER BY library_id, user_id FOR UPDATE",
    )
    .bind(account)
    .execute(&mut *db)
    .await?;
    let lost = sqlx::query_as(
        "SELECT l.id, l.name, \
             (SELECT count(*) FROM books b \
              WHERE b.library_id = l.id AND b.deleted_at IS NULL) AS books, \
             ARRAY(SELECT u.email::text FROM library_members o JOIN users u ON u.id = o.user_id \
                   WHERE o.library_id = l.id AND o.user_id <> $1 ORDER BY u.email) AS people \
         FROM libraries l JOIN library_members m ON m.library_id = l.id \
         WHERE m.user_id = $1 AND m.role = 'admin' \
           AND NOT EXISTS (SELECT 1 FROM library_members o \
                           WHERE o.library_id = l.id AND o.user_id <> $1 AND o.role = 'admin') \
         ORDER BY l.name, l.id",
    )
    .bind(account)
    .fetch_all(db)
    .await?;
    Ok(lost)
}

/// The libraries that stay, but that nobody can manage until another account is active again.
async fn unmanaged_libraries(db: &mut PgConnection, account: Uuid) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT l.name FROM libraries l JOIN library_members m ON m.library_id = l.id \
         JOIN users me ON me.id = m.user_id \
         JOIN library_members o ON o.library_id = l.id AND o.user_id <> $1 AND o.role = 'admin' \
         JOIN users u ON u.id = o.user_id \
         WHERE m.user_id = $1 AND m.role = 'admin' AND me.deactivated_at IS NULL \
         GROUP BY l.id, l.name HAVING bool_and(u.deactivated_at IS NOT NULL) ORDER BY l.name, l.id",
    )
    .bind(account)
    .fetch_all(db)
    .await
}

/// Stands for a list of libraries and people, to know whether it is still the one
/// that was shown. The number of books is left out: it can change all the time.
fn confirmation(lost: &[Lost]) -> String {
    let list: Vec<_> = lost.iter().map(|l| (l.id, &l.name, &l.people)).collect();
    let list = serde_json::to_vec(&list).expect("a list is JSON");
    hex::encode(Sha256::digest(list))
}

/// What deleting an account would delete.
async fn preview_deletion(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let mut tx = state.pool.begin().await?;
    lock_account(&mut tx, id).await?;
    let lost = lost_libraries(&mut tx, id).await?;
    let unmanaged = unmanaged_libraries(&mut tx, id).await?;
    Ok(Json(json!({
        "libraries": lost,
        "unmanaged": unmanaged,
        "confirmation": confirmation(&lost),
    })))
}

#[derive(Deserialize)]
struct Deletion {
    /// What `preview_deletion` gave.
    confirmation: String,
}

/// Deletes an account, everything personal in it, and the libraries that nobody
/// else administers. Refused when these are not the ones that were shown.
async fn delete_account(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Path(id): Path<Uuid>,
    Json(request): Json<Deletion>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let mut tries = 1;
    let libraries = loop {
        match delete_once(&state.pool, id, &request).await {
            // Someone changed a book of these libraries at the same time.
            Err(AppError::Database(e)) if db::is_deadlock(&e) && tries < db::TRIES => tries += 1,
            done => break done?,
        }
    };

    // The account is gone. If storage does not answer, the server tries again later.
    if let Err(e) = discarded::remove_some(&state.pool, &state.store).await {
        tracing::warn!(error = %e, "removing the files of deleted libraries");
    }
    Ok(Json(json!({ "id": id, "libraries": libraries })))
}

/// Gives the libraries that are gone too.
async fn delete_once(
    pool: &sqlx::PgPool,
    id: Uuid,
    request: &Deletion,
) -> Result<Vec<Uuid>, AppError> {
    let mut tx = pool.begin().await?;
    lock_account(&mut tx, id).await?;
    let lost = lost_libraries(&mut tx, id).await?;
    if request.confirmation != confirmation(&lost) {
        return Err(AppError::rejected(
            "deletion_changed",
            "the libraries or the people affected have changed",
        ));
    }
    let libraries: Vec<Uuid> = lost.iter().map(|l| l.id).collect();
    let names: Vec<&str> = lost.iter().map(|l| l.name.as_str()).collect();
    audit::detail("libraries", names);

    // Locks the books, so that none gets a file that would be forgotten, then their files, like the
    // tasks that write about them.
    for lock in [
        "SELECT FROM books WHERE library_id = ANY($1) ORDER BY id FOR NO KEY UPDATE",
        "SELECT FROM book_formats WHERE book_id IN \
         (SELECT id FROM books WHERE library_id = ANY($1)) ORDER BY book_id, format FOR UPDATE",
    ] {
        sqlx::query(lock).bind(&libraries).execute(&mut *tx).await?;
    }
    sqlx::query(
        "INSERT INTO discarded_files (object_key) \
         SELECT cover_object_key FROM books \
         WHERE library_id = ANY($1) AND cover_object_key IS NOT NULL \
         UNION \
         SELECT previous_cover_key FROM books \
         WHERE library_id = ANY($1) AND previous_cover_key IS NOT NULL \
         UNION \
         SELECT f.object_key FROM book_formats f JOIN books b ON b.id = f.book_id \
         WHERE b.library_id = ANY($1) AND f.object_key IS NOT NULL \
         ON CONFLICT DO NOTHING",
    )
    .bind(&libraries)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM libraries WHERE id = ANY($1)")
        .bind(&libraries)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    keep_an_administrator(&mut tx).await?;
    tx.commit().await?;
    Ok(libraries)
}

#[cfg(test)]
mod tests {
    use axum::http::{Method, StatusCode};
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{TestApp, Token};

    async fn id(app: &TestApp, who: &Token) -> Uuid {
        let me = app.get_json(who, "/me").await;
        me["id"].as_str().unwrap().parse().unwrap()
    }

    async fn global_admin(app: &TestApp) -> Token {
        let admin = app.user().await;
        sqlx::query("UPDATE users SET is_global_admin = true WHERE id = $1")
            .bind(id(app, &admin).await)
            .execute(&app.pool)
            .await
            .unwrap();
        admin
    }

    /// Sends a change, and gives the status and the code.
    async fn change(app: &TestApp, who: &Token, id: Uuid, to: Value) -> (u16, String) {
        let path = format!("/admin/users/{id}");
        let (status, answer) = app.raw(who, Method::PATCH, &path, &to.to_string()).await;
        let answer: Value = serde_json::from_slice(&answer).unwrap();
        (
            status.as_u16(),
            answer["code"].as_str().unwrap_or_default().to_string(),
        )
    }

    async fn delete(app: &TestApp, who: &Token, id: Uuid, shown: &Value) -> (StatusCode, Value) {
        let body = json!({ "confirmation": shown["confirmation"] });
        app.delete_json(who, &format!("/admin/users/{id}"), body)
            .await
    }

    #[sqlx::test]
    async fn only_a_global_admin_manages_accounts(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let library = app.library().await;
        let owner = app.member(library, "admin", true).await;
        let other = id(&app, &app.user().await).await;
        let program = app.program(&admin, None, None).await;

        for who in [&owner, &program] {
            let deletion = format!("/admin/users/{other}/deletion");
            assert_eq!(app.get(who, &deletion).await.0, StatusCode::FORBIDDEN);
            assert_eq!(change(&app, who, other, json!({})).await.0, 403);
            let (status, _) = delete(&app, who, other, &json!({ "confirmation": "" })).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        let nobody = Uuid::new_v4();
        let answer = change(&app, &admin, nobody, json!({})).await;
        assert_eq!(answer, (400, "account_not_found".to_string()));
    }

    #[sqlx::test]
    async fn an_account_is_edited(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let user = app.user().await;
        let (admin_id, user_id) = (id(&app, &admin).await, id(&app, &user).await);

        let to = json!({ "name": " Ada ", "email": "ada@example.org", "is_global_admin": true });
        assert_eq!(change(&app, &admin, user_id, to).await.0, 200);
        let users = app.get_json(&user, "/admin/users").await;
        let ada = &users["users"][1];
        assert_eq!(ada["name"], "Ada");
        assert_eq!(ada["email"], "ada@example.org");
        assert_eq!(ada["active"], true);

        // The case of an address does not matter.
        for (email, code) in [("ADA@example.org", "email_taken"), ("ada", "email_invalid")] {
            let answer = change(&app, &admin, admin_id, json!({ "email": email })).await;
            assert_eq!(answer, (400, code.to_string()));
        }
        // What is absent does not change.
        let to = json!({ "is_global_admin": false });
        assert_eq!(change(&app, &admin, user_id, to).await.0, 200);
        assert_eq!(app.get_json(&user, "/me").await["email"], "ada@example.org");
    }

    #[sqlx::test]
    async fn an_administrator_always_remains(pool: PgPool) {
        let app = TestApp::new(pool);
        let first = global_admin(&app).await;
        let second = global_admin(&app).await;
        let (first_id, second_id) = (id(&app, &first).await, id(&app, &second).await);

        let off = json!({ "active": false });
        assert_eq!(change(&app, &first, second_id, off.clone()).await.0, 200);
        // The other one is deactivated, and does not count.
        let last = (400, "last_global_admin".to_string());
        assert_eq!(change(&app, &first, first_id, off).await, last);
        let to = json!({ "is_global_admin": false });
        assert_eq!(change(&app, &first, first_id, to).await, last);
        let shown = app
            .get_json(&first, &format!("/admin/users/{first_id}/deletion"))
            .await;
        let (_, answer) = delete(&app, &first, first_id, &shown).await;
        assert_eq!(answer["code"], "last_global_admin");
        assert_eq!(app.get(&first, "/me").await.0, StatusCode::OK);
    }

    #[sqlx::test]
    async fn a_deactivated_account_is_closed_but_complete(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let library = app.library().await;
        let user = app.member(library, "read", true).await;
        let user_id = id(&app, &user).await;
        let hash = crate::auth::hash_password("password").unwrap();
        sqlx::query("UPDATE users SET password_hash = $1, email = 'u@example.org' WHERE id = $2")
            .bind(hash)
            .bind(user_id)
            .execute(&app.pool)
            .await
            .unwrap();
        let program = app.program(&user, None, None).await;
        let sign_in = |password: &str| json!({ "email": "u@example.org", "password": password });

        let off = json!({ "active": false });
        assert_eq!(change(&app, &admin, user_id, off).await.0, 200);
        for who in [&user, &program] {
            assert_eq!(app.get(who, "/libraries").await.0, StatusCode::UNAUTHORIZED);
        }
        let nobody = Token(String::new());
        for (password, code) in [
            ("password", "account_deactivated"),
            // Those who do not know the password learn nothing.
            ("guess", "wrong_credentials"),
        ] {
            let (_, answer) = app
                .post_any(&nobody, "/auth/login", sign_in(password))
                .await;
            assert_eq!(answer["code"], code);
        }

        let on = json!({ "active": true });
        assert_eq!(change(&app, &admin, user_id, on).await.0, 200);
        // The former session stays closed.
        assert_eq!(app.get(&user, "/me").await.0, StatusCode::UNAUTHORIZED);
        let session = app
            .post_json(&nobody, "/auth/login", sign_in("password"))
            .await;
        let session = Token(session["token"].as_str().unwrap().to_string());
        for who in [&session, &program] {
            let libraries = app.get_json(who, "/libraries").await;
            assert_eq!(libraries["libraries"].as_array().unwrap().len(), 1);
        }
    }

    #[sqlx::test]
    async fn an_account_whose_files_a_task_reads_is_deleted(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let library = app.library().await;
        let owner = app.member(library, "admin", true).await;
        let owner = id(&app, &owner).await;
        app.book(library, "PDF", b"one").await;
        let path = format!("/admin/users/{owner}/deletion");
        let shown = app.get_json(&admin, &path).await;

        // As the task that writes the text of a file: twice in its row.
        let mut task = app.pool.begin().await.unwrap();
        // It is not the one that gives up.
        sqlx::query("SET LOCAL deadlock_timeout = '30s'")
            .execute(&mut *task)
            .await
            .unwrap();
        let write = "UPDATE book_formats SET index_tries = index_tries + 1";
        sqlx::query(write).execute(&mut *task).await.unwrap();
        let meet = async {
            let waits = "SELECT count(*) FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock'";
            while sqlx::query_scalar::<_, i64>(waits)
                .fetch_one(&app.pool)
                .await
                .unwrap()
                == 0
            {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            sqlx::query(write).execute(&mut *task).await.unwrap();
            task.commit().await.unwrap();
        };
        let both = async { tokio::join!(delete(&app, &admin, owner, &shown), meet) };
        let both = tokio::time::timeout(std::time::Duration::from_secs(30), both).await;
        let ((status, _), ()) = both.expect("the deletion waits for the task");
        assert_eq!(status, StatusCode::OK);
        app.remove_replaced().await;
        assert_eq!(app.stored_objects(), 0);
    }

    #[sqlx::test]
    async fn deleting_an_account_deletes_what_was_shown(pool: PgPool) {
        let app = TestApp::new(pool);
        let admin = global_admin(&app).await;
        let (alone, shared) = (app.library().await, app.library().await);
        let owner = app.member(alone, "admin", true).await;
        let owner_id = id(&app, &owner).await;
        let friend = app.member(alone, "read_write", true).await;
        app.member(shared, "admin", true).await;
        let join = "INSERT INTO library_members (user_id, library_id, role) VALUES ($1, $2, $3::library_role)";
        sqlx::query(join)
            .bind(owner_id)
            .bind(shared)
            .bind("admin")
            .execute(&app.pool)
            .await
            .unwrap();
        app.book(alone, "PDF", b"one").await;
        let trashed = app.book(alone, "PDF", b"two").await;
        sqlx::query("UPDATE books SET deleted_at = now(), cover_object_key = $2 WHERE id = $1")
            .bind(trashed)
            .bind(app.store.store(b"cover").unwrap())
            .execute(&app.pool)
            .await
            .unwrap();
        let kept = app.book(shared, "PDF", b"three").await;
        assert_eq!(app.stored_objects(), 4);

        let path = format!("/admin/users/{owner_id}/deletion");
        let shown = app.get_json(&admin, &path).await;
        let friend_email = app.get_json(&friend, "/me").await["email"].clone();
        assert_eq!(shown["libraries"].as_array().unwrap().len(), 1);
        assert_eq!(shown["libraries"][0]["id"], json!(alone));
        assert_eq!(shown["libraries"][0]["books"], 1);
        assert_eq!(shown["libraries"][0]["people"], json!([friend_email]));

        // Someone joins between the screen and the confirmation.
        app.member(alone, "read", false).await;
        let (_, answer) = delete(&app, &admin, owner_id, &shown).await;
        assert_eq!(answer["code"], "deletion_changed");
        assert_eq!(app.stored_objects(), 4);
        assert_eq!(app.get(&owner, "/me").await.0, StatusCode::OK);

        let shown = app.get_json(&admin, &path).await;
        assert_eq!(shown["libraries"][0]["people"].as_array().unwrap().len(), 2);
        assert_eq!(shown["unmanaged"], json!([]));
        // Those who could manage the other library cannot sign in: it stays, and this is told.
        let others = |active: bool| {
            let sql = "UPDATE users u SET deactivated_at = CASE WHEN NOT $3 THEN now() END \
                       FROM library_members m WHERE m.user_id = u.id AND m.library_id = $1 \
                       AND u.id <> $2";
            let sql = sqlx::query(sql).bind(shared).bind(owner_id).bind(active);
            sql.execute(&app.pool)
        };
        others(false).await.unwrap();
        let told = app.get_json(&admin, &path).await;
        assert_eq!(told["unmanaged"].as_array().unwrap().len(), 1);
        assert_eq!(told["libraries"], shown["libraries"]);
        others(true).await.unwrap();
        let (status, answer) = delete(&app, &admin, owner_id, &shown).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(app.stored_objects(), 1);
        assert_eq!(app.get(&owner, "/me").await.0, StatusCode::UNAUTHORIZED);
        let left: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM books")
            .fetch_all(&app.pool)
            .await
            .unwrap();
        assert_eq!(left, [kept]);
        let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM discarded_files")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(waiting, 0);
        // The log still tells what happened.
        let log = app.get_json(&admin, "/admin/audit").await.to_string();
        assert!(log.contains("account.delete"));
    }
}
