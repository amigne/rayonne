//! Personal API tokens, which can be revoked. They cannot manage tokens themselves.
//! See `auth/rights.rs` for what they can do.

use axum::extract::{Path, State};
use axum::routing::{delete, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{oauth, AppState};
use crate::audit;
use crate::auth::{self, rights::Right, SessionUser};
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/tokens", post(create_token).get(list_tokens))
        .route("/tokens/:id", delete(revoke_token).patch(reduce_token))
}

const MAX_NAME_CHARS: usize = 100;

/// Tokens that end sooner than this are told to their owner.
const SOON: &str = "7 days";

#[derive(Deserialize)]
struct CreateToken {
    name: String,
    rights: Vec<Right>,
    /// Null for all those of the owner, later ones included.
    libraries: Option<Vec<Uuid>>,
    /// Moment, in ISO 8601. Null for never.
    expires_at: Option<String>,
}

/// Creates a token. Its value is only given this once.
async fn create_token(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(req): Json<CreateToken>,
) -> Result<Json<Value>, AppError> {
    let name = req.name.trim();
    if name.is_empty() || name.contains('\0') || name.chars().count() > MAX_NAME_CHARS {
        let message = "a name of up to 100 characters is needed".to_string();
        return Err(AppError::Rejected("token_name", message));
    }
    let token = format!("rayonne_{}", auth::generate_token());
    let limits = Limits {
        rights: &req.rights,
        libraries: req.libraries.as_deref(),
        expires_at: req.expires_at.as_deref(),
    };
    let mut tx = state.pool.begin().await?;
    let id = insert(&mut tx, user.id, name, Secret::Token(&token), limits).await?;
    tx.commit().await?;
    audit::target("token", Some(id), name);
    Ok(Json(json!({ "id": id, "name": name, "token": token })))
}

/// How whoever has a token proves it.
pub enum Secret<'a> {
    /// With this value.
    Token(&'a str),
    /// With secrets that change, for the assistant that has this identifier.
    Assistant(&'a str),
}

pub struct Limits<'a> {
    pub rights: &'a [Right],
    pub libraries: Option<&'a [Uuid]>,
    pub expires_at: Option<&'a str>,
}

/// Creates a token with its limits.
pub async fn insert(
    db: &mut PgConnection,
    owner: Uuid,
    name: &str,
    secret: Secret<'_>,
    limits: Limits<'_>,
) -> Result<Uuid, AppError> {
    let rights = names(limits.rights)?;
    let (hash, client) = match secret {
        Secret::Token(token) => (Some(auth::token_hash(token)), None),
        Secret::Assistant(client) => (None, Some(client)),
    };
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO api_tokens (user_id, name, token_hash, client_id, rights, all_libraries) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(owner)
    .bind(name)
    .bind(hash)
    .bind(client)
    .bind(&rights)
    .bind(limits.libraries.is_none())
    .fetch_one(&mut *db)
    .await?;
    if let Some(libraries) = limits.libraries {
        limit(db, id, owner, libraries).await?;
    }
    if let Some(end) = limits.expires_at {
        end_at(db, id, end).await?;
    }
    audit::detail("rights", rights);
    Ok(id)
}

/// The rights as they are stored: each one once.
fn names(rights: &[Right]) -> Result<Vec<&'static str>, AppError> {
    let rights = Right::ALL.iter().filter(|right| rights.contains(right));
    let rights: Vec<&str> = rights.map(|right| right.name()).collect();
    match rights.is_empty() {
        true => Err(AppError::rejected("token_rights", "a token needs a right")),
        false => Ok(rights),
    }
}

/// Gives a token the only libraries that it reaches, among those of its owner.
async fn limit(
    db: &mut PgConnection,
    token: Uuid,
    owner: Uuid,
    libraries: &[Uuid],
) -> Result<(), AppError> {
    if libraries.is_empty() {
        let message = "choose a library, or all of them";
        return Err(AppError::rejected("token_rights", message));
    }
    sqlx::query("DELETE FROM api_token_libraries WHERE token_id = $1")
        .bind(token)
        .execute(&mut *db)
        .await?;
    let kept: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO api_token_libraries (token_id, library_id) \
         SELECT $1, library_id FROM library_members WHERE user_id = $2 AND library_id = ANY($3) \
         RETURNING library_id",
    )
    .bind(token)
    .bind(owner)
    .bind(libraries)
    .fetch_all(db)
    .await?;
    match libraries.iter().all(|library| kept.contains(library)) {
        true => Ok(()),
        false => Err(AppError::Forbidden),
    }
}

async fn end_at(db: &mut PgConnection, token: Uuid, end: &str) -> Result<(), AppError> {
    let is_later: bool = sqlx::query_scalar(
        "UPDATE api_tokens SET expires_at = $2::timestamptz WHERE id = $1 \
         RETURNING expires_at > now() AND isfinite(expires_at)",
    )
    .bind(token)
    .bind(end)
    .fetch_one(db)
    .await
    .map_err(crate::words::error)?;
    match is_later {
        true => Ok(()),
        false => Err(AppError::rejected("token_ended", "this end is in the past")),
    }
}

#[derive(sqlx::FromRow)]
struct TokenRow {
    id: Uuid,
    name: String,
    client_id: Option<String>,
    created_at: String,
    last_used_at: Option<String>,
    revoked: bool,
    rights: Option<Vec<String>>,
    libraries: Option<Vec<Uuid>>,
    expires_at: Option<String>,
    ended: bool,
    ends_soon: bool,
}

async fn list_tokens(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
) -> Result<Json<Value>, AppError> {
    let rows: Vec<TokenRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, name, client_id, to_json(created_at)#>>'{{}}' AS created_at, \
         to_json(last_used_at)#>>'{{}}' AS last_used_at, revoked, rights, \
         CASE WHEN NOT all_libraries THEN ARRAY(SELECT l.library_id \
           FROM api_token_libraries l WHERE l.token_id = t.id AND l.library_id <> ALL($2) \
           ORDER BY 1) END AS libraries, \
         to_json(expires_at)#>>'{{}}' AS expires_at, \
         COALESCE(expires_at <= now(), false) AS ended, \
         COALESCE(expires_at <= now() + interval '{SOON}', false) AS ends_soon \
         FROM api_tokens t WHERE user_id = $1 AND {CONNECTED} ORDER BY t.created_at DESC"
    )))
    .bind(user.id)
    .bind(&user.hidden)
    .fetch_all(&state.pool)
    .await?;
    let tokens: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id, "name": r.name,
                // The domain of an assistant that was connected by signing in. Null for the
                // others, whose value was copied.
                "assistant": r.client_id.map(|id| domain(&id)),
                "created_at": r.created_at,
                "last_used_at": r.last_used_at, "revoked": r.revoked,
                // Null for a token made when there was no choice: it has full access.
                "rights": r.rights,
                // Null for all of them.
                "libraries": r.libraries,
                "expires_at": r.expires_at, "ended": r.ended, "ends_soon": r.ends_soon,
            })
        })
        .collect();
    // Whether assistants can connect by signing in, or why not.
    let sign_in = oauth::status(&state).await?.name();
    Ok(Json(json!({ "tokens": tokens, "sign_in": sign_in })))
}

/// An assistant is only connected once it has used its code, and as long as it can go on.
/// One whose end was chosen is still told as ended for a while.
const CONNECTED: &str = "(client_id IS NULL OR EXISTS (SELECT FROM oauth_secrets s \
    WHERE s.token_id = t.id AND s.kind = 'refresh' \
    AND (s.expires_at > now() OR t.expires_at <= now())))";

fn domain(client: &str) -> String {
    let url = reqwest::Url::parse(client).ok();
    let domain = url.as_ref().and_then(|url| url.host_str());
    domain.unwrap_or_default().to_string()
}

/// The names of the tokens of a person that end soon.
pub async fn ending(pool: &sqlx::PgPool, user: Uuid) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT name FROM api_tokens t WHERE user_id = $1 AND NOT revoked AND {CONNECTED} \
         AND expires_at > now() AND expires_at <= now() + interval '{SOON}' ORDER BY expires_at"
    )))
    .bind(user)
    .fetch_all(pool)
    .await
}

#[derive(Deserialize)]
struct ReduceToken {
    /// Those to keep. Unchanged when missing, as the others.
    rights: Option<Vec<Right>>,
    libraries: Option<Vec<Uuid>>,
    expires_at: Option<String>,
}

/// Takes rights away from a token, which keeps its value. It cannot get others: whoever
/// has it could then do more than its owner knew when giving it.
async fn reduce_token(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Path(id): Path<Uuid>,
    Json(req): Json<ReduceToken>,
) -> Result<Json<Value>, AppError> {
    type Now = (String, bool, Option<Vec<String>>, Option<Vec<Uuid>>);
    let more = || AppError::rejected("token_limits", "a token cannot get more: create another");
    let mut tx = state.pool.begin().await?;
    let now: Option<Now> = sqlx::query_as(
        "SELECT name, client_id IS NOT NULL, rights, CASE WHEN NOT all_libraries THEN ARRAY(SELECT l.library_id \
           FROM api_token_libraries l WHERE l.token_id = t.id) END \
         FROM api_tokens t WHERE id = $1 AND user_id = $2 AND NOT revoked FOR UPDATE",
    )
    .bind(id)
    .bind(user.id)
    .fetch_optional(&mut *tx)
    .await?;
    let (name, is_assistant, rights, libraries) = now.ok_or_else(no_token)?;
    if is_assistant {
        audit::action_is("assistant.change");
    }
    audit::target("token", Some(id), &name);
    if let Some(wanted) = &req.rights {
        let wanted = names(wanted)?;
        let has = |right: &&str| rights.iter().flatten().any(|name| name == right);
        if rights.is_some() && !wanted.iter().all(has) {
            return Err(more());
        }
        sqlx::query("UPDATE api_tokens SET rights = $2 WHERE id = $1")
            .bind(id)
            .bind(&wanted)
            .execute(&mut *tx)
            .await?;
        audit::detail("rights", wanted);
    } else if rights.is_none() && req.libraries.is_some() {
        // Full access goes beyond libraries.
        let message = "choose the rights of this token too";
        return Err(AppError::rejected("token_rights", message));
    }
    if let Some(wanted) = &req.libraries {
        match libraries {
            Some(known) if !wanted.iter().all(|library| known.contains(library)) => {
                return Err(more());
            }
            // Its owner may have lost some of them since, which does not prevent this.
            Some(_) if !wanted.is_empty() => {
                sqlx::query(
                    "DELETE FROM api_token_libraries WHERE token_id = $1 AND library_id <> ALL($2) \
                     AND library_id <> ALL($3)",
                )
                .bind(id)
                .bind(wanted)
                .bind(&user.hidden)
                .execute(&mut *tx)
                .await?;
            }
            _ => {
                limit(&mut tx, id, user.id, wanted).await?;
                sqlx::query("UPDATE api_tokens SET all_libraries = false WHERE id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
    }
    if let Some(end) = &req.expires_at {
        let is_sooner: bool = sqlx::query_scalar(
            "SELECT COALESCE($2::timestamptz <= expires_at, true) FROM api_tokens WHERE id = $1",
        )
        .bind(id)
        .bind(end)
        .fetch_one(&mut *tx)
        .await
        .map_err(crate::words::error)?;
        if !is_sooner {
            return Err(more());
        }
        end_at(&mut tx, id, end).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({ "status": "changed" })))
}

fn no_token() -> AppError {
    AppError::rejected("token_not_found", "no such token")
}

async fn revoke_token(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let token: Option<(String, bool)> = sqlx::query_as(
        "UPDATE api_tokens SET revoked = true WHERE id = $1 AND user_id = $2 \
         RETURNING name, client_id IS NOT NULL",
    )
    .bind(id)
    .bind(user.id)
    .fetch_optional(&state.pool)
    .await?;
    let (name, is_assistant) = token.ok_or_else(no_token)?;
    if is_assistant {
        audit::action_is("assistant.disconnect");
    }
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

    async fn code(app: &TestApp, who: &Token, path: &str) -> (StatusCode, Value) {
        let (status, body) = app.get(who, path).await;
        let body: Value = serde_json::from_slice(&body).unwrap_or_default();
        (status, body["params"]["right"].clone())
    }

    #[sqlx::test]
    async fn a_token_only_does_what_was_chosen(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "admin", true).await;
        let book = app.book(library, "CBZ", b"content").await;
        let path = format!("/books/{book}");
        let file = format!("{path}/formats/CBZ");
        // What each right opens. The answer can be a failure, but never a refusal.
        let edit = json!({ "title": "Other" });
        let routes = [
            ("catalogue", "GET", path.clone(), Value::Null),
            (
                "catalogue",
                "GET",
                format!("/libraries/{library}/search?q=a"),
                Value::Null,
            ),
            ("catalogue", "GET", "/opds".to_string(), Value::Null),
            ("download", "GET", file.clone(), Value::Null),
            ("read_online", "GET", format!("{file}/read"), Value::Null),
            ("read_online", "GET", format!("{file}/pages"), Value::Null),
            (
                "add",
                "POST",
                format!("/libraries/{library}/books"),
                Value::Null,
            ),
            ("edit", "PATCH", path.clone(), edit),
            (
                "personal",
                "GET",
                format!("{path}/position?format=CBZ"),
                Value::Null,
            ),
            (
                "personal",
                "PUT",
                format!("{path}/status"),
                json!({ "status": "read" }),
            ),
            (
                "personal",
                "GET",
                format!("{path}/annotations"),
                Value::Null,
            ),
            (
                "trash",
                "GET",
                format!("/libraries/{library}/trash"),
                Value::Null,
            ),
            ("trash", "POST", format!("{path}/trash"), json!({})),
            ("delete", "DELETE", path.clone(), Value::Null),
        ];
        for (right, method, route, body) in &routes {
            let others: Vec<&str> = Right::ALL.iter().map(|r| r.name()).collect();
            let others: Vec<&str> = others.into_iter().filter(|other| other != right).collect();
            let without = app.program(&owner, Some(&others), None).await;
            let with = app.program(&owner, Some(&[right]), None).await;
            let send = |who| app.any(who, method, route, body.clone());
            let (status, answer) = send(&without).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {route}");
            assert_eq!(answer["code"], "token_right_missing");
            assert_eq!(answer["params"]["right"], *right, "{method} {route}");
            let (status, _) = send(&with).await;
            assert_ne!(status, StatusCode::FORBIDDEN, "{method} {route}");
        }
        // What nobody can choose: the account, and the management of libraries.
        let every: Vec<&str> = Right::ALL.iter().map(|r| r.name()).collect();
        let every = app.program(&owner, Some(&every), None).await;
        let old = app.program(&owner, None, None).await;
        for path in [
            "/me",
            "/me/export",
            "/recommendations",
            "/catalogues",
            "/imports",
        ] {
            let refused = (StatusCode::FORBIDDEN, json!("full_access"));
            assert_eq!(code(&app, &every, path).await, refused, "{path}");
            assert_eq!(app.get(&old, path).await.0, StatusCode::OK, "{path}");
        }
        let scans = format!("/libraries/{library}/scans");
        assert_eq!(app.get(&every, &scans).await.0, StatusCode::FORBIDDEN);
        assert_eq!(app.get(&old, &scans).await.0, StatusCode::OK);
    }

    #[sqlx::test]
    async fn personal_data_are_not_in_the_catalogue(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "read_write", true).await;
        let book = app.book(library, "EPUB", b"content").await;
        let path = format!("/books/{book}");
        let read = json!({ "status": "read" });
        app.put_json(&owner, &format!("{path}/status"), read).await;
        let opinion = json!({ "criterion": "overall", "rating": 4 });
        app.put_json(&owner, &format!("{path}/appreciation"), opinion)
            .await;

        let known = app
            .program(&owner, Some(&["catalogue", "personal"]), None)
            .await;
        let list = app.get_json(&known, "/books").await["books"][0].clone();
        assert_eq!(
            (&list["status"], &list["rating"]),
            (&json!("read"), &json!(4.0))
        );
        let program = app.program(&owner, Some(&["catalogue"]), None).await;
        let list = app.get_json(&program, "/books").await["books"][0].clone();
        assert_eq!(
            (&list["status"], &list["rating"]),
            (&Value::Null, &Value::Null)
        );
        let record = app.get_json(&program, &path).await;
        assert_eq!(record["status"], Value::Null);
        // Nor can they be guessed.
        for query in ["status=read", "sort=status"] {
            let refused = (StatusCode::FORBIDDEN, json!("personal"));
            assert_eq!(
                code(&app, &program, &format!("/books?{query}")).await,
                refused
            );
        }
        let list = app.get_json(&program, "/books?rating=4").await;
        assert_eq!(list["total"], 0);
        // A replaced file is lost: adding is not enough.
        let add = app.program(&owner, Some(&["add"]), None).await;
        let files = format!("{path}/formats?replace=true");
        let (status, body) = app.send_file(&add, &files, "a.txt", b"New").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["params"]["right"], "edit");
    }

    #[sqlx::test]
    async fn a_token_sees_only_its_libraries(pool: PgPool) {
        let app = TestApp::new(pool);
        let (one, other) = (app.library().await, app.library().await);
        let owner = app.member(one, "admin", true).await;
        app.join(other, &owner, "admin", true).await;
        let (seen, hidden) = (
            app.book(one, "EPUB", b"one").await,
            app.book(other, "EPUB", b"other").await,
        );
        let note =
            json!({ "format": "EPUB", "location": { "cfi": "x" }, "excerpt": "a", "note": "b" });
        let notes = format!("/books/{hidden}/annotations");
        let note = app.post_json(&owner, &notes, note).await;
        let every: Vec<&str> = Right::ALL.iter().map(|r| r.name()).collect();
        let program = app.program(&owner, Some(&every), Some(&[one])).await;

        let libraries = app.get_json(&program, "/libraries").await;
        assert_eq!(libraries["libraries"].as_array().unwrap().len(), 1);
        let books = app.get_json(&program, "/books").await;
        assert_eq!(
            (&books["total"], &books["books"][0]["id"]),
            (&json!(1), &json!(seen))
        );
        let asked = format!("/books?library={other}");
        assert_eq!(app.get_json(&program, &asked).await["total"], 0);
        let found = app.get_json(&program, "/search?q=test").await;
        assert!(!found.to_string().contains(&hidden.to_string()));
        let (_, feed) = app.get(&program, "/opds").await;
        let feed = String::from_utf8(feed).unwrap();
        assert!(feed.contains(&one.to_string()) && !feed.contains(&other.to_string()));
        for path in [
            format!("/books/{hidden}"),
            format!("/books/{hidden}/cover"),
            format!("/books/{hidden}/formats/EPUB"),
            format!("/books/{hidden}/formats/EPUB/read"),
            format!("/books/{hidden}/position?format=EPUB"),
            format!("/libraries/{other}/books"),
            format!("/libraries/{other}/trash"),
            format!("/opds/libraries/{other}"),
        ] {
            assert_eq!(
                app.get(&program, &path).await.0,
                StatusCode::FORBIDDEN,
                "{path}"
            );
        }
        let note = format!("/annotations/{}", note["id"].as_str().unwrap());
        let edit = json!({ "note": "c" });
        assert_eq!(app.put_json(&program, &note, edit.clone()).await, 400);
        assert_eq!(app.delete(&program, &note).await, StatusCode::BAD_REQUEST);
        assert_eq!(app.put_json(&owner, &note, edit).await, StatusCode::OK);

        // Once its library is deleted, it does not reach the others.
        sqlx::query("DELETE FROM libraries WHERE id = $1")
            .bind(one)
            .execute(&app.pool)
            .await
            .unwrap();
        assert_eq!(app.get_json(&program, "/books").await["total"], 0);
        // One's own libraries only.
        let body =
            json!({ "name": "a", "rights": ["catalogue"], "libraries": [app.library().await] });
        assert_eq!(
            app.post(&owner, "/tokens", body).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            app.get_json(&owner, "/tokens").await["tokens"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[sqlx::test]
    async fn a_token_has_no_more_than_its_owner(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "read_write", true).await;
        let book = app.book(library, "EPUB", b"content").await;
        let every: Vec<&str> = Right::ALL.iter().map(|r| r.name()).collect();
        let program = app.program(&owner, Some(&every), None).await;
        let path = format!("/books/{book}");
        let file = format!("{path}/formats/EPUB");
        let edit = || app.patch(&program, &path, json!({ "title": "a" }));
        assert_eq!(app.get(&program, &file).await.0, StatusCode::OK);
        assert_eq!(edit().await, StatusCode::OK);
        // Its owner loses the right to download, then to write, then the library.
        let change = |set: &'static str| sqlx::query(set).execute(&app.pool);
        change("UPDATE library_members SET can_download = false")
            .await
            .unwrap();
        assert_eq!(app.get(&program, &file).await.0, StatusCode::FORBIDDEN);
        assert_eq!(
            app.get(&program, &format!("{file}/read")).await.0,
            StatusCode::OK
        );
        assert_eq!(app.get_json(&program, &path).await["can_download"], false);
        change("UPDATE library_members SET role = 'read'")
            .await
            .unwrap();
        assert_eq!(edit().await, StatusCode::FORBIDDEN);
        change("DELETE FROM library_members").await.unwrap();
        assert_eq!(app.get(&program, &path).await.0, StatusCode::FORBIDDEN);
        // Records tell what the token can do, too.
        app.join(library, &owner, "read", true).await;
        let program = app.program(&owner, Some(&["catalogue"]), None).await;
        assert_eq!(app.get_json(&program, &path).await["can_download"], false);
    }

    #[sqlx::test]
    async fn a_token_can_end_and_be_reduced(pool: PgPool) {
        let app = TestApp::new(pool);
        let (one, other) = (app.library().await, app.library().await);
        let owner = app.member(one, "read", true).await;
        app.join(other, &owner, "read", true).await;
        let new = |end: &str| json!({ "name": "Soon", "rights": ["catalogue", "download"], "expires_at": end });
        for (end, code) in [
            ("2020-01-01T00:00:00Z", "token_ended"),
            ("infinity", "token_ended"),
            ("x", "date_invalid"),
        ] {
            let (_, answer) = app.post_any(&owner, "/tokens", new(end)).await;
            assert_eq!(answer["code"], code);
        }
        let none = json!({ "name": "a", "rights": [] });
        assert_eq!(
            app.post_any(&owner, "/tokens", none).await.1["code"],
            "token_rights"
        );
        let pool = &app.pool;
        let end = |days: i32| async move {
            let moment = "SELECT to_json(now() + make_interval(days => $1))#>>'{}'";
            let moment = sqlx::query_scalar::<_, String>(moment).bind(days);
            moment.fetch_one(pool).await.unwrap()
        };
        let created = app.post_json(&owner, "/tokens", new(&end(90).await)).await;
        let program = Token(created["token"].as_str().unwrap().to_string());
        let path = format!("/tokens/{}", created["id"].as_str().unwrap());
        assert_eq!(
            app.get_json(&owner, "/me").await["tokens_ending"],
            json!([])
        );

        // Never more.
        for more in [
            json!({ "rights": ["catalogue", "edit"] }),
            json!({ "expires_at": end(91).await }),
        ] {
            let (status, answer) = app.patch_any(&owner, &path, more).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(answer["code"], "token_limits");
        }
        let less =
            json!({ "rights": ["catalogue"], "libraries": [one], "expires_at": end(2).await });
        assert_eq!(
            app.patch(&program, &path, less.clone()).await,
            StatusCode::FORBIDDEN
        );
        let stranger = app.user().await;
        assert_eq!(app.patch(&stranger, &path, less.clone()).await, 400);
        assert_eq!(app.patch(&owner, &path, less).await, StatusCode::OK);
        let (_, answer) = app
            .patch_any(&owner, &path, json!({ "libraries": [other] }))
            .await;
        assert_eq!(answer["code"], "token_limits");
        let known = &app.get_json(&owner, "/tokens").await["tokens"][0];
        assert_eq!(known["rights"], json!(["catalogue"]));
        assert_eq!(known["libraries"], json!([one]));
        assert_eq!(
            (&known["ends_soon"], &known["ended"]),
            (&json!(true), &json!(false))
        );
        assert_eq!(
            app.get_json(&owner, "/me").await["tokens_ending"],
            json!(["Soon"])
        );
        assert_eq!(app.get(&program, "/libraries").await.0, StatusCode::OK);

        sqlx::query("UPDATE api_tokens SET expires_at = now()")
            .execute(&app.pool)
            .await
            .unwrap();
        assert_eq!(
            app.get(&program, "/libraries").await.0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            app.get_json(&owner, "/tokens").await["tokens"][0]["ended"],
            true
        );

        // An old one can be reduced too, its rights first.
        app.program(&owner, None, None).await;
        let known = app.get_json(&owner, "/tokens").await["tokens"][0].clone();
        assert_eq!(known["rights"], Value::Null);
        let path = format!("/tokens/{}", known["id"].as_str().unwrap());
        let (_, answer) = app
            .patch_any(&owner, &path, json!({ "libraries": [one] }))
            .await;
        assert_eq!(answer["code"], "token_rights");
        let less = json!({ "libraries": [one], "rights": ["edit"] });
        assert_eq!(app.patch(&owner, &path, less).await, StatusCode::OK);
    }

    #[sqlx::test]
    async fn a_token_is_reduced_after_its_owner_left_a_library(pool: PgPool) {
        let app = TestApp::new(pool);
        let (one, other) = (app.library().await, app.library().await);
        let owner = app.member(one, "read", true).await;
        app.join(other, &owner, "read", true).await;
        app.program(
            &owner,
            Some(&["catalogue", "download"]),
            Some(&[one, other]),
        )
        .await;
        sqlx::query("DELETE FROM library_members WHERE library_id = $1")
            .bind(other)
            .execute(&app.pool)
            .await
            .unwrap();
        let known = app.get_json(&owner, "/tokens").await["tokens"][0].clone();
        let path = format!("/tokens/{}", known["id"].as_str().unwrap());
        let less = json!({ "rights": ["catalogue"], "libraries": [one] });
        assert_eq!(app.patch(&owner, &path, less).await, StatusCode::OK);
        let (_, answer) = app
            .patch_any(&owner, &path, json!({ "libraries": [other] }))
            .await;
        assert_eq!(answer["code"], "token_limits");
    }

    #[sqlx::test]
    async fn the_log_tells_which_token_did_it(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "read_write", true).await;
        let book = app.book(library, "EPUB", b"content").await;
        let program = app.program(&owner, Some(&["edit"]), None).await;
        let path = format!("/books/{book}");
        app.patch(&program, &path, json!({ "title": "a" })).await;
        app.post(&program, &format!("{path}/trash"), json!({}))
            .await;
        let entries: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT action, outcome, details->>'api_token' FROM audit_log ORDER BY id",
        )
        .fetch_all(&app.pool)
        .await
        .unwrap();
        let by = |action: &str, outcome: &str, token: Option<&str>| {
            (
                action.to_string(),
                outcome.to_string(),
                token.map(String::from),
            )
        };
        assert_eq!(
            entries,
            [
                by("token.create", "success", None),
                by("book.edit", "success", Some("Script")),
                by("book.trash", "refused", Some("Script")),
            ]
        );
    }

    #[sqlx::test]
    async fn tokens_work_until_they_are_revoked(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let who = app.member(library, "read", true).await;
        let book = app.book(library, "EPUB", b"content").await;
        let status = app
            .post(
                &who,
                "/tokens",
                json!({ "name": " ", "rights": ["catalogue"] }),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let rights = ["catalogue", "download"];
        let new = json!({ "name": "Phone", "rights": rights });
        let new = app.post_json(&who, "/tokens", new).await;
        let value = new["token"].as_str().unwrap();
        let token = Token(value.to_string());
        assert_eq!(app.get(&token, "/libraries").await.0, StatusCode::OK);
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
        let read = [
            ("/opds", 200),
            (&feed, 200),
            (&file, 200),
            ("/libraries", 401),
        ];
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
        assert_eq!(
            app.get(&token, "/libraries").await.0,
            StatusCode::UNAUTHORIZED
        );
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
