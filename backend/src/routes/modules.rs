//! The source modules that the administrator connects, and their names for everyone.

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as Stored;
use uuid::Uuid;

use super::AppState;
use crate::audit;
use crate::auth::{self, AuthUser, SessionUser};
use crate::error::AppError;
use crate::sources::modules::contract::Description;
use crate::sources::modules::{self, Address};

const MAX_MODULES: usize = 20;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/source-modules", get(names))
        .route("/admin/settings/modules", get(list).post(add))
        .route("/admin/settings/modules/test", post(test))
        .route("/admin/settings/modules/:id", patch(change).delete(remove))
        .layer(DefaultBodyLimit::max(super::MAX_SMALL_BODY))
}

/// The names of all modules, even of those that are gone: books tell what they gave.
async fn names(State(state): State<AppState>, _: AuthUser) -> Result<Json<Value>, AppError> {
    let all: Vec<(Uuid, Stored<Description>)> =
        sqlx::query_as("SELECT id, description FROM source_modules ORDER BY created_at, id")
            .fetch_all(&state.pool)
            .await?;
    let all: Vec<Value> = all
        .into_iter()
        .map(|(id, Stored(said))| {
            json!({ "id": modules::source_id(id), "name": said.name,
                "attribution": said.attribution })
        })
        .collect();
    Ok(Json(json!({ "modules": all })))
}

async fn list(State(state): State<AppState>, user: AuthUser) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let mut all = Vec::new();
    for row in modules::rows(&state.pool).await? {
        all.push(json!({
            "id": row.id,
            "url": row.url,
            "key_set": modules::has_key(&state.settings, row.id).await?,
            "enabled": row.enabled,
            "completes": row.completes,
            "description": row.description.0,
        }));
    }
    Ok(Json(json!({ "modules": all })))
}

#[derive(Deserialize)]
struct Tried {
    url: String,
    /// Missing for that of the module below, if it has one.
    key: Option<String>,
    /// The module that is changed.
    id: Option<Uuid>,
}

/// What a module says of itself, before it is saved.
async fn test(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(tried): Json<Tried>,
) -> Result<Json<Description>, AppError> {
    auth::ensure_global_admin(&user)?;
    let address = match tried.id {
        Some(id) => {
            let row = row(&state, id).await?;
            address(&state, &row, Some(&tried.url), tried.key).await?
        }
        None => Address::new(&tried.url, tried.key)?,
    };
    Ok(Json(address.describe().await?))
}

async fn row(state: &AppState, id: Uuid) -> Result<modules::Row, AppError> {
    let mut rows = modules::rows(&state.pool).await?.into_iter();
    rows.find(|row| row.id == id)
        .ok_or_else(|| AppError::rejected("module_not_found", "no such module"))
}

/// The address of a module with its changes. A key is only sent to the server it was given for.
async fn address(
    state: &AppState,
    row: &modules::Row,
    url: Option<&str>,
    key: Option<String>,
) -> Result<Address, AppError> {
    let mut new = Address::new(url.unwrap_or(&row.url), key.clone())?;
    if key.is_none() {
        let known = modules::key(&state.settings, row.id).await?;
        if known.is_some() && new.url != row.url {
            return Err(AppError::rejected(
                "module_key_again",
                "the key is needed again for another address",
            ));
        }
        new.key = known;
    }
    Ok(new)
}

#[derive(Deserialize)]
struct New {
    url: String,
    key: Option<String>,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    completes: bool,
}

fn yes() -> bool {
    true
}

async fn add(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Json(new): Json<New>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let address = Address::new(&new.url, new.key)?;
    let said = address.describe().await?;
    audit::detail("source", said.name.clone());
    refuse_twice(&state, &said, None).await?;
    if modules::rows(&state.pool).await?.len() >= MAX_MODULES {
        return Err(AppError::rejected("too_many_modules", "20 modules at most"));
    }
    let id = Uuid::new_v4();
    // Before it can be asked.
    modules::set_key(&state.settings, id, address.key.as_deref()).await?;
    sqlx::query(
        "INSERT INTO source_modules (id, url, description, enabled, completes) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(&address.url)
    .bind(Stored(&said))
    .bind(new.enabled)
    .bind(new.completes && said.may_be_kept)
    .execute(&state.pool)
    .await?;
    list(State(state), user).await
}

/// The same catalogue twice would agree with itself.
async fn refuse_twice(
    state: &AppState,
    said: &Description,
    itself: Option<Uuid>,
) -> Result<(), AppError> {
    let rows = modules::rows(&state.pool).await?;
    let is_other = |row: &modules::Row| Some(row.id) != itself && row.description.id == said.id;
    match rows.iter().any(is_other) {
        true => Err(AppError::rejected(
            "module_known",
            "this module is already there",
        )),
        false => Ok(()),
    }
}

#[derive(Deserialize)]
struct Change {
    url: Option<String>,
    /// Empty to remove it.
    key: Option<String>,
    enabled: Option<bool>,
    completes: Option<bool>,
}

async fn change(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Path(id): Path<Uuid>,
    Json(change): Json<Change>,
) -> Result<Json<Value>, AppError> {
    audit::fields(&[
        ("url", change.url.is_some()),
        ("key", change.key.is_some()),
        ("enabled", change.enabled.is_some()),
        ("completes", change.completes.is_some()),
    ]);
    auth::ensure_global_admin(&user)?;
    let old = row(&state, id).await?;
    audit::detail("source", old.description.name.clone());
    let is_moved = change.url.is_some() || change.key.is_some();
    let is_keyed = change.key.is_some();
    let address = address(&state, &old, change.url.as_deref(), change.key).await?;
    // One that is only turned off can be out of order.
    let said = match is_moved {
        true => address.describe().await?,
        false => old.description.0,
    };
    refuse_twice(&state, &said, Some(id)).await?;
    if is_keyed {
        modules::set_key(&state.settings, id, address.key.as_deref()).await?;
    }
    sqlx::query(
        "UPDATE source_modules SET url = $2, description = $3, enabled = $4, completes = $5, \
         checked_at = CASE WHEN $6 THEN now() ELSE checked_at END \
         WHERE id = $1 AND removed_at IS NULL",
    )
    .bind(id)
    .bind(&address.url)
    .bind(Stored(&said))
    .bind(change.enabled.unwrap_or(old.enabled))
    .bind(change.completes.unwrap_or(old.completes) && said.may_be_kept)
    .bind(is_moved)
    .execute(&state.pool)
    .await?;
    if is_moved {
        modules::forget(&state.pool, id).await?;
    }
    list(State(state), user).await
}

async fn remove(
    State(state): State<AppState>,
    SessionUser(user): SessionUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_global_admin(&user)?;
    let old = row(&state, id).await?;
    audit::detail("source", old.description.name.clone());
    sqlx::query(
        "UPDATE source_modules SET url = '', enabled = false, completes = false, \
         removed_at = now() WHERE id = $1",
    )
    .bind(id)
    .execute(&state.pool)
    .await?;
    modules::set_key(&state.settings, id, None).await?;
    modules::forget(&state.pool, id).await?;
    list(State(state), user).await
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;
    use std::sync::{Arc, Mutex};

    use axum::http::{header, HeaderMap, StatusCode, Uri};
    use axum::response::{IntoResponse, Response};
    use sqlx::PgPool;
    use tokio::io::{AsyncBufReadExt, BufReader};

    use super::*;
    use crate::complete::tests::work;
    use crate::settings::{self, Settings};
    use crate::sources::modules::check::check;
    use crate::test_support::{TestApp, Token, MASTER_KEY};

    const LIST: &str = "/admin/settings/modules";
    const ISBN: &str = "9780000000019";

    /// A module that answers what the test wants, and what it was asked.
    #[derive(Default)]
    struct Fake {
        source: Value,
        find: Value,
        /// Instead of both answers.
        response: Option<fn() -> Response>,
        asked: Vec<(String, HeaderMap, String)>,
    }
    type Shared = Arc<Mutex<Fake>>;

    async fn answer(
        State(fake): State<Shared>,
        uri: Uri,
        headers: HeaderMap,
        body: String,
    ) -> Response {
        let mut fake = fake.lock().unwrap();
        let path = uri.path().to_string();
        fake.asked.push((path.clone(), headers, body));
        match (fake.response, &*path) {
            (Some(response), _) => response(),
            (None, "/v1/source") => Json(fake.source.clone()).into_response(),
            (None, "/v1/find") => Json(fake.find.clone()).into_response(),
            _ => StatusCode::NOT_FOUND.into_response(),
        }
    }

    async fn fake() -> (Shared, String) {
        let fake = Shared::default();
        {
            let mut fake = fake.lock().unwrap();
            fake.source = json!({ "contract": 1, "id": "fake", "name": "Fake catalogue",
                "types": ["book"], "fields": ["title"], "may_be_kept": true,
                "seconds_between_requests": 0 });
            fake.find = json!({ "results": [{ "matched_by": "isbn", "title": "The Whale",
                "url": "https://fake.example/1", "publisher": "Harper",
                "summary": "<b>A whale</b> &amp; a captain." }] });
        }
        let router = Router::new().fallback(answer).with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (fake, url)
    }

    /// The example of the documentation, which stops with the test.
    async fn example() -> (tokio::process::Child, String) {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../docs/source-modules/example.py"
        );
        let mut child = tokio::process::Command::new("python3")
            .arg(path)
            .env("PORT", "0")
            .env("MODULE_KEY", "a-secret")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let url = lines.next_line().await.unwrap().unwrap();
        (child, url)
    }

    async fn admin(app: &TestApp) -> Token {
        let admin = app.user().await;
        sqlx::query("UPDATE users SET is_global_admin = true WHERE email = $1 || '@example.org'")
            .bind(&admin.0)
            .execute(&app.pool)
            .await
            .unwrap();
        // Nothing leaves the computer.
        let s = Settings::new(app.pool.clone(), MASTER_KEY);
        for off in [
            settings::OPEN_LIBRARY,
            settings::BNF,
            settings::DNB,
            settings::BNE,
            settings::GRAND_COMICS,
            settings::ZDB,
            settings::WIKIDATA,
        ] {
            s.set_bool(off, false).await.unwrap();
        }
        admin
    }

    async fn added(app: &TestApp, admin: &Token, module: Value) -> String {
        let all = app.post_json(admin, LIST, module).await;
        let last = all["modules"].as_array().unwrap().last().unwrap();
        last["id"].as_str().unwrap().to_string()
    }

    async fn book(app: &TestApp, writer: &Token, library: Uuid, title: &str) -> String {
        let book = format!(
            "/books/{}",
            app.book(library, "PDF", title.as_bytes()).await
        );
        let edit = json!({ "title": title, "authors": ["Ada Example"],
            "identifiers": [{ "type": "isbn", "val": ISBN }] });
        assert_eq!(app.patch(writer, &book, edit).await, StatusCode::OK);
        book
    }

    async fn kept(app: &TestApp) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM source_answers")
            .fetch_one(&app.pool)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn the_example_is_added_and_finds_a_book(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let admin = admin(&app).await;
        let (_running, url) = example().await;

        let tried = format!("{LIST}/test");
        let (status, said) = app.post_any(&admin, &tried, json!({ "url": url })).await;
        assert_eq!(
            (status, &said["code"]),
            (StatusCode::BAD_REQUEST, &json!("module_key"))
        );
        let right = json!({ "url": format!("{url}/"), "key": "a-secret" });
        let said = app.post_json(&admin, &tried, right.clone()).await;
        assert_eq!(said["name"], "Example catalogue");
        assert_eq!(said["fields"].as_array().unwrap().len(), 10);
        let id = added(&app, &admin, right).await;
        let shown = app.get_json(&admin, LIST).await;
        assert_eq!(shown["modules"][0]["key_set"], true);
        assert_eq!(shown["modules"][0]["completes"], false);
        assert!(!shown.to_string().contains("a-secret"));

        let book = book(&app, &writer, library, "Untitled").await;
        let source = format!("module-{id}");
        let shown = app.get_json(&writer, &book).await;
        let expected = json!({ "id": source, "name": "Example catalogue",
            "server": "example-catalogue", "language": null, "languages": [],
            "covers": true });
        assert_eq!(shown["sources"], json!([expected]));
        let ask = json!({ "source": source, "language": "en" });
        let found = app
            .post_json(&writer, &format!("{book}/proposals"), ask)
            .await;
        assert_eq!(found["matched"]["by_isbn"], true);
        assert_eq!(
            found["matched"]["url"],
            "https://catalogue.example.org/books/1"
        );
        assert_eq!(found["proposals"]["publisher"], "Invented Press");
        // It is asked for as it was told.
        assert_eq!(found["cover"], format!("{source}/1"));
        let cover = format!(
            "{book}/proposals/covers/{}",
            found["cover"].as_str().unwrap()
        );
        let (status, image) = app.get(&writer, &cover).await;
        assert_eq!(status, StatusCode::OK);
        assert!(image.starts_with(&[0xff, 0xd8]));

        // Everyone can name it, but not see where it is.
        let names = app.get_json(&writer, "/source-modules").await;
        assert_eq!(names["modules"][0]["id"], source);
        assert_eq!(
            names["modules"][0]["attribution"]["text"],
            "Invented by the example catalogue"
        );
        assert!(!names.to_string().contains("127.0.0.1"));

        let address = Address::new(&url, Some("a-secret".to_string())).unwrap();
        assert_eq!(check(&address, Some(ISBN), None).await, 0);
        assert_eq!(check(&address, None, Some("Not there")).await, 1);
    }

    #[sqlx::test]
    async fn only_the_administrator_manages_modules(pool: PgPool) {
        let app = TestApp::new(pool);
        let (admin, other) = (admin(&app).await, app.user().await);
        let (fake, url) = fake().await;
        let new = json!({ "url": url, "key": "first" });
        assert_eq!(app.get(&other, LIST).await.0, StatusCode::FORBIDDEN);
        for path in [LIST, "/admin/settings/modules/test"] {
            let refused = app.post(&other, path, new.clone()).await;
            assert_eq!(refused, StatusCode::FORBIDDEN);
        }
        assert!(fake.lock().unwrap().asked.is_empty());
        let one = format!("{LIST}/{}", added(&app, &admin, new.clone()).await);
        let off = json!({ "enabled": false });
        assert_eq!(
            app.patch(&other, &one, off.clone()).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(app.delete(&other, &one).await, StatusCode::FORBIDDEN);

        let code = |answer: (StatusCode, Value)| answer.1["code"].clone();
        assert_eq!(code(app.post_any(&admin, LIST, new).await), "module_known");
        for wrong in ["file:///etc", "http://a:b@c", "http://a/?b", "nothing"] {
            let answer = app.post_any(&admin, LIST, json!({ "url": wrong })).await;
            assert_eq!(code(answer), "module_url_invalid", "{wrong}");
        }
        // The key does not go to another server by itself.
        let (_, elsewhere) = self::fake().await;
        let moved = app
            .patch_any(&admin, &one, json!({ "url": elsewhere }))
            .await;
        assert_eq!(code(moved), "module_key_again");
        let test = json!({ "url": elsewhere, "id": one.rsplit('/').next() });
        let tried = app
            .post_any(&admin, "/admin/settings/modules/test", test)
            .await;
        assert_eq!(code(tried), "module_key_again");
        let moved = json!({ "url": elsewhere, "key": "" });
        let all = app.patch_any(&admin, &one, moved).await.1;
        assert_eq!(all["modules"][0]["key_set"], false);

        // One that is out of order can still be turned off and removed.
        fake.lock().unwrap().response = Some(|| StatusCode::BAD_GATEWAY.into_response());
        assert_eq!(app.patch(&admin, &one, off).await, StatusCode::OK);
        assert_eq!(app.delete(&admin, &one).await, StatusCode::OK);
        assert_eq!(app.get_json(&admin, LIST).await, json!({ "modules": [] }));
        assert_eq!(app.delete(&admin, &one).await, StatusCode::BAD_REQUEST);
        // What it gave can still be named.
        let names = app.get_json(&other, "/source-modules").await;
        assert_eq!(names["modules"][0]["name"], "Fake catalogue");

        let log: Vec<String> = sqlx::query_scalar("SELECT l::text FROM audit_log l")
            .fetch_all(&app.pool)
            .await
            .unwrap();
        let log = log.join("\n");
        for action in ["module_add", "module_change", "module_remove"] {
            assert!(log.contains(action), "{action}");
        }
        assert!(log.contains("Fake catalogue") && !log.contains("first"));
    }

    #[sqlx::test]
    async fn a_module_receives_only_what_the_contract_tells(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let admin = admin(&app).await;
        let (fake, url) = fake().await;
        let id = added(&app, &admin, json!({ "url": url, "key": "first" })).await;
        let book = book(&app, &writer, library, "Moby Dick").await;
        let ask = json!({ "source": format!("module-{id}"), "language": "en" });
        let path = format!("{book}/proposals");
        let found = app.post_json(&writer, &path, ask.clone()).await;
        assert_eq!(found["proposals"]["comments"], "A whale & a captain.");

        let contract = include_str!("../../../docs/source-modules/openapi-v1.json");
        let contract: Value = serde_json::from_str(contract).unwrap();
        let known = &contract["components"]["schemas"]["Question"]["properties"];
        let asked = std::mem::take(&mut fake.lock().unwrap().asked);
        let (path_asked, headers, body) = asked.last().unwrap();
        assert_eq!(path_asked, "/v1/find");
        assert_eq!(headers["authorization"], "Bearer first");
        let body: Value = serde_json::from_str(body).unwrap();
        let names = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(names(&body), names(known));
        assert_eq!(
            body,
            json!({ "type": "book", "isbn": ISBN, "title": "Moby Dick", "authors": ["Ada Example"],
                "series": null, "number": null, "language": null })
        );
        let sent = format!("{headers:?}");
        assert!(!sent.contains(&writer.0) && !sent.contains(&library.to_string()));

        // Asked once: the answer may be kept.
        app.post_json(&writer, &path, ask.clone()).await;
        assert!(fake.lock().unwrap().asked.is_empty());
        assert_eq!(kept(&app).await, 1);

        // It says the next day that its answers may not be kept any more.
        fake.lock().unwrap().source["may_be_kept"] = json!(false);
        sqlx::query("UPDATE source_modules SET checked_at = now() - interval '2 days'")
            .execute(&app.pool)
            .await
            .unwrap();
        app.post_json(&writer, &path, ask).await;
        assert_eq!(kept(&app).await, 0);
    }

    #[sqlx::test]
    async fn answers_that_are_wrong_are_told(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let admin = admin(&app).await;
        let (fake, url) = fake().await;
        let id = added(&app, &admin, json!({ "url": url })).await;
        let (_running, good) = example().await;
        let other = added(&app, &admin, json!({ "url": good, "key": "a-secret" })).await;
        let book = format!(
            "{}/proposals",
            book(&app, &writer, library, "The Whale").await
        );
        let ask = |id: &str| json!({ "source": format!("module-{id}"), "language": "en" });

        let long = || "[".repeat(2 << 20).into_response();
        type Answer = fn() -> Response;
        let cases: [(Answer, &str, &str); 7] = [
            (long, "module_wrong", "source_failed"),
            (|| "<html>".into_response(), "module_wrong", "source_failed"),
            (
                || Json(json!({ "contract": 9 })).into_response(),
                "module_version",
                "source_failed",
            ),
            (
                || {
                    let to = [(header::LOCATION, "http://127.0.0.1:1/v1/source")];
                    (StatusCode::FOUND, to).into_response()
                },
                "module_redirects",
                "source_failed",
            ),
            (
                || StatusCode::UNAUTHORIZED.into_response(),
                "module_key",
                "source_key",
            ),
            (
                || StatusCode::SERVICE_UNAVAILABLE.into_response(),
                "module_status",
                "source_busy",
            ),
            (
                || StatusCode::TOO_MANY_REQUESTS.into_response(),
                "module_status",
                "source_busy",
            ),
        ];
        for (response, tested, asked) in cases {
            fake.lock().unwrap().response = Some(response);
            let test = json!({ "url": url });
            let (_, said) = app
                .post_any(&admin, "/admin/settings/modules/test", test)
                .await;
            assert_eq!(said["code"], tested);
            let (_, said) = app.post_any(&writer, &book, ask(&id)).await;
            assert_eq!(said["code"], asked, "{tested}");
        }
        // Nobody listens any more.
        let nobody = json!({ "url": "http://127.0.0.1:1" });
        let (_, said) = app
            .post_any(&admin, "/admin/settings/modules/test", nobody)
            .await;
        assert_eq!(said["code"], "module_unreachable");
        let found = app.post_json(&writer, &book, ask(&other)).await;
        assert_eq!(found["matched"]["title"], "The Lighthouse of Paper");
    }

    #[sqlx::test]
    async fn modules_complete_new_books_if_they_may(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let admin = admin(&app).await;
        let (fake, url) = fake().await;
        let (_running, good) = example().await;
        let id = added(&app, &admin, json!({ "url": url, "completes": true })).await;
        let example = json!({ "url": good, "key": "a-secret", "completes": true });
        let example = added(&app, &admin, example).await;
        // Both say the same publisher.
        fake.lock().unwrap().find = json!({ "results": [{ "matched_by": "isbn",
            "title": "The Lighthouse of Paper", "authors": ["Ada Example"],
            "publisher": "Invented Press" }] });
        let complete = |title: &'static str| {
            let (app, writer) = (&app, &writer);
            async move {
                let book = book(app, writer, library, title).await;
                sqlx::query(
                    "INSERT INTO completions (book_id) SELECT id FROM books \
                             ON CONFLICT (book_id) DO UPDATE SET state = 'waiting', answers = '{}'",
                )
                .execute(&app.pool)
                .await
                .unwrap();
                work(app).await;
                app.get_json(writer, &book).await
            }
        };
        let done = complete("The Lighthouse of Paper").await;
        assert_eq!(done["publisher"], "Invented Press");
        assert_eq!(done["has_cover"], true);
        let origin = &done["completion"]["origins"]["publisher"];
        let mut sources: Vec<&str> = origin["sources"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        sources.sort_unstable();
        let mut expected = [format!("module-{id}"), format!("module-{example}")];
        expected.sort_unstable();
        assert_eq!(sources, expected);

        // One that must not be kept takes no part, even if the administrator wants it to.
        fake.lock().unwrap().source["may_be_kept"] = json!(false);
        let change = json!({ "url": url, "completes": true });
        let all = app
            .patch_any(&admin, &format!("{LIST}/{id}"), change)
            .await
            .1;
        assert_eq!(all["modules"][0]["completes"], false);
        let off = json!({ "enabled": false });
        app.patch(&admin, &format!("{LIST}/{example}"), off).await;
        fake.lock().unwrap().asked.clear();
        let done = complete("The Lighthouse of Paper, again").await;
        assert!(done["publisher"].is_null());
        assert!(fake.lock().unwrap().asked.is_empty());
        let batch = json!({ "sources": [format!("module-{id}")], "language": "fr" });
        let refused = app
            .post(&writer, &format!("/libraries/{library}/batches"), batch)
            .await;
        assert_ne!(refused, StatusCode::OK);
    }
}
