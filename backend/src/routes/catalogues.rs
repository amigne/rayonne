//! What users save to browse their books: catalogues, which are sets of
//! libraries, views, which are ways of showing books, and the display last used.

use axum::extract::{Path, State};
use axum::routing::{delete, get, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as Jsonb;
use sqlx::PgConnection;
use uuid::Uuid;

use super::AppState;
use crate::auth::AuthUser;
use crate::error::AppError;
use crate::filters::{Order, Sort, Status};
use crate::issues::Frequency;
use crate::kind::Kind;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/catalogues", get(list_catalogues).post(create_catalogue))
        .route(
            "/catalogues/:id",
            put(change_catalogue).delete(delete_catalogue),
        )
        .route("/me/display", get(get_display).put(put_display))
        .route("/views", get(list_views).post(save_view))
        .route("/views/:id", delete(delete_view))
}

const MAX_NAME_CHARS: usize = 100;

pub(super) fn valid_name(name: &str) -> Result<&str, AppError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        let message = "a name of up to 100 characters is needed".to_string();
        return Err(AppError::Rejected("name", message));
    }
    Ok(name)
}

fn name_taken() -> AppError {
    AppError::Rejected("name_taken", "this name is already used".to_string())
}

fn not_found() -> AppError {
    AppError::rejected("catalogue_not_found", "no such catalogue or view")
}

#[derive(Serialize, sqlx::FromRow)]
struct Catalogue {
    id: Uuid,
    name: String,
    /// Empty once the user has lost access to all of them.
    libraries: Vec<Uuid>,
}

async fn list_catalogues(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    let catalogues: Vec<Catalogue> = sqlx::query_as(
        "SELECT c.id, c.name, ARRAY(SELECT l.library_id FROM catalogue_libraries l \
           WHERE l.catalogue_id = c.id AND l.library_id <> ALL($2) ORDER BY l.library_id) \
           AS libraries FROM catalogues c WHERE c.user_id = $1 AND (EXISTS ( \
             SELECT FROM catalogue_libraries l WHERE l.catalogue_id = c.id \
             AND l.library_id <> ALL($2)) \
           OR NOT EXISTS (SELECT FROM catalogue_libraries l WHERE l.catalogue_id = c.id)) \
         ORDER BY c.name",
    )
    .bind(user.id)
    .bind(&user.hidden)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!({ "catalogues": catalogues })))
}

#[derive(Deserialize)]
struct CatalogueBody {
    name: String,
    libraries: Vec<Uuid>,
}

/// Puts libraries in a catalogue, provided that the user can access them all.
async fn fill(
    db: &mut PgConnection,
    user: &AuthUser,
    catalogue: Uuid,
    libraries: &[Uuid],
) -> Result<(), AppError> {
    let mut wanted = libraries.to_vec();
    wanted.sort();
    wanted.dedup();
    if wanted.is_empty() {
        let message = "a catalogue needs at least one library".to_string();
        return Err(AppError::Rejected("no_library", message));
    }
    let added = sqlx::query(
        "INSERT INTO catalogue_libraries (catalogue_id, user_id, library_id) \
         SELECT $1, user_id, library_id FROM library_members \
         WHERE user_id = $2 AND library_id = ANY($3) AND library_id <> ALL($4)",
    )
    .bind(catalogue)
    .bind(user.id)
    .bind(&wanted)
    .bind(&user.hidden)
    .execute(db)
    .await?
    .rows_affected();
    if added as usize == wanted.len() {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

async fn create_catalogue(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<CatalogueBody>,
) -> Result<Json<Value>, AppError> {
    let name = valid_name(&body.name)?;
    let mut tx = state.pool.begin().await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO catalogues (user_id, name) VALUES ($1, $2) \
         ON CONFLICT DO NOTHING RETURNING id",
    )
    .bind(user.id)
    .bind(name)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(name_taken)?;
    fill(&mut tx, &user, id, &body.libraries).await?;
    tx.commit().await?;
    Ok(Json(json!({ "id": id })))
}

/// Replaces the name and the libraries of a catalogue.
async fn change_catalogue(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<CatalogueBody>,
) -> Result<Json<Value>, AppError> {
    let name = valid_name(&body.name)?;
    let mut tx = state.pool.begin().await?;
    let changed = sqlx::query("UPDATE catalogues SET name = $3 WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .bind(name)
        .execute(&mut *tx)
        .await;
    match changed {
        Ok(done) if done.rows_affected() == 0 => return Err(not_found()),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => return Err(name_taken()),
        other => other?,
    };
    // Those that are hidden stay, without a word about them.
    sqlx::query(
        "DELETE FROM catalogue_libraries WHERE catalogue_id = $1 AND library_id <> ALL($2)",
    )
    .bind(id)
    .bind(&user.hidden)
    .execute(&mut *tx)
    .await?;
    fill(&mut tx, &user, id, &body.libraries).await?;
    tx.commit().await?;
    Ok(Json(json!({ "id": id })))
}

async fn delete_catalogue(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    sqlx::query("DELETE FROM catalogues WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    List,
    Grid,
    Shelves,
    Carousel,
}

/// The filters as the user chose them. Unlike those of a request, the days are
/// not turned into moments, which depend on where the user is.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct ViewFilters {
    r#type: Vec<Kind>,
    author: Vec<String>,
    series: Vec<String>,
    publication: Vec<String>,
    frequency: Vec<Frequency>,
    tag: Vec<String>,
    publisher: Vec<String>,
    language: Vec<String>,
    format: Vec<String>,
    status: Vec<Status>,
    /// '' for any.
    rating: String,
    from: String,
    to: String,
    published_from: String,
    published_to: String,
    to_check: bool,
}

#[derive(Serialize, Deserialize)]
struct ViewSettings {
    mode: Mode,
    sort: Sort,
    #[serde(default)]
    order: Order,
    #[serde(default)]
    filters: ViewFilters,
}

/// Columns of the list, next to the title.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Column {
    Type,
    Author,
    Series,
    Tags,
    Publisher,
    Published,
    Language,
    Format,
    Pages,
    Rating,
    Status,
    Added,
    Library,
}

/// How a user displays books, found again at the next visit.
#[derive(Serialize, Deserialize)]
struct Display {
    mode: Mode,
    sort: Sort,
    #[serde(default)]
    order: Order,
    columns: Vec<Column>,
    /// Width of the covers in the grid, in pixels.
    cover_size: u16,
    /// How long the carousel goes on after a throw: 0 for none, 100 for the longest.
    #[serde(default = "usual_inertia")]
    inertia: u8,
}

fn usual_inertia() -> u8 {
    50
}

async fn get_display(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    // Read as what it is, so that settings saved before others existed get their defaults.
    let display: Option<Jsonb<Display>> =
        sqlx::query_scalar("SELECT display FROM users WHERE id = $1")
            .bind(user.id)
            .fetch_one(&state.pool)
            .await?;
    Ok(Json(json!({ "display": display })))
}

async fn put_display(
    State(state): State<AppState>,
    user: AuthUser,
    Json(display): Json<Display>,
) -> Result<Json<Value>, AppError> {
    if !(80..=300).contains(&display.cover_size)
        || display.inertia > 100
        || display.columns.len() > 13
    {
        return Err(AppError::rejected(
            "display_invalid",
            "invalid display settings",
        ));
    }
    sqlx::query("UPDATE users SET display = $2 WHERE id = $1")
        .bind(user.id)
        .bind(Jsonb(display))
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Serialize, sqlx::FromRow)]
struct View {
    id: Uuid,
    name: String,
    settings: Jsonb<ViewSettings>,
}

async fn list_views(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    let views: Vec<View> =
        sqlx::query_as("SELECT id, name, settings FROM views WHERE user_id = $1 ORDER BY name")
            .bind(user.id)
            .fetch_all(&state.pool)
            .await?;
    Ok(Json(json!({ "views": views })))
}

#[derive(Deserialize)]
struct ViewBody {
    name: String,
    settings: ViewSettings,
}

/// Of a person. The list has them whole.
const MAX_VIEWS: i64 = 200;
const MAX_VIEW_BYTES: usize = 32 << 10;

/// Saves a view, in place of the one that has the same name.
async fn save_view(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<ViewBody>,
) -> Result<Json<Value>, AppError> {
    let too_large = || AppError::rejected("too_large", "too many views, or too many filters");
    let size = serde_json::to_vec(&body.settings).map_err(anyhow::Error::from)?;
    if size.len() > MAX_VIEW_BYTES {
        return Err(too_large());
    }
    let id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO views (user_id, name, settings) SELECT $1, $2, $3 \
         WHERE (SELECT count(*) FROM views WHERE user_id = $1 AND name <> $2) < $4 \
         ON CONFLICT (user_id, name) DO UPDATE SET settings = EXCLUDED.settings RETURNING id",
    )
    .bind(user.id)
    .bind(valid_name(&body.name)?)
    .bind(Jsonb(&body.settings))
    .bind(MAX_VIEWS)
    .fetch_optional(&state.pool)
    .await?;
    let id = id.ok_or_else(too_large)?;
    Ok(Json(json!({ "id": id })))
}

async fn delete_view(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    sqlx::query("DELETE FROM views WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{TestApp, Token};

    async fn join(app: &TestApp, who: &Token, library: Uuid) {
        let me = app.get_json(who, "/me").await;
        sqlx::query("INSERT INTO library_members (user_id, library_id) VALUES ($1::uuid, $2)")
            .bind(me["id"].as_str().unwrap())
            .bind(library)
            .execute(&app.pool)
            .await
            .unwrap();
    }

    /// Libraries of the books found, in order, after checking their number.
    async fn origins(app: &TestApp, who: &Token, path: &str) -> Vec<Value> {
        let found = app.get_json(who, path).await;
        let books = found["books"].as_array().unwrap();
        assert_eq!(found["total"], books.len(), "{path}");
        books.iter().map(|b| b["library_id"].clone()).collect()
    }

    #[sqlx::test]
    async fn only_accessible_libraries_are_combined(pool: PgPool) {
        let app = TestApp::new(pool);
        let (one, two, hidden) = (
            app.library().await,
            app.library().await,
            app.library().await,
        );
        for library in [one, two, hidden] {
            app.book(library, "EPUB", b"x").await;
            let writer = app.member(library, "read_write", false).await;
            let tag = json!({ "tags": ["Common", library.to_string()] });
            let books = app
                .get_json(&writer, &format!("/libraries/{library}/books"))
                .await;
            let path = format!("/books/{}", books["books"][0]["id"].as_str().unwrap());
            assert_eq!(app.patch(&writer, &path, tag).await, StatusCode::OK);
        }
        let user = app.member(one, "read", false).await;
        join(&app, &user, two).await;

        let mut all = origins(&app, &user, "/books").await;
        all.sort_by_key(|id| id != &json!(one));
        assert_eq!(all, [json!(one), json!(two)]);
        let some = |libraries: &[Uuid]| {
            let names: Vec<String> = libraries.iter().map(|l| format!("library={l}")).collect();
            format!("/books?{}", names.join("&"))
        };
        assert_eq!(origins(&app, &user, &some(&[two])).await, [json!(two)]);
        assert_eq!(origins(&app, &user, &some(&[one, two])).await.len(), 2);
        assert_eq!(
            origins(&app, &user, &some(&[one, hidden])).await,
            [json!(one)]
        );
        // Not the same as asking for no library in particular.
        assert!(origins(&app, &user, &some(&[hidden])).await.is_empty());
        let filtered = format!("{}&tag={two}", some(&[one, two]));
        assert_eq!(origins(&app, &user, &filtered).await, [json!(two)]);

        let found = app.get_json(&user, "/search?q=common").await;
        assert_eq!(found["results"].as_array().unwrap().len(), 2);
        let found = app
            .get_json(
                &user,
                &format!("/search?q=common&library={two}&library={hidden}"),
            )
            .await;
        assert_eq!(found["results"].as_array().unwrap().len(), 1);
        assert_eq!(found["results"][0]["library_id"], json!(two));

        let values = app.get_json(&user, "/suggestions?field=tags&q=").await;
        let values = values["values"].as_array().unwrap();
        assert_eq!(values.len(), 3, "{values:?}");
        assert!(!values.contains(&json!(hidden)));

        for path in ["books?", "search?q=x", "suggestions?field=tags&q="] {
            let path = format!("/libraries/{hidden}/{path}&library={one}");
            assert_eq!(app.get(&user, &path).await.0, StatusCode::FORBIDDEN);
        }
        let nobody = Token(String::new());
        assert_eq!(app.get(&nobody, "/books").await.0, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn catalogues_follow_the_access_of_their_user(pool: PgPool) {
        let app = TestApp::new(pool);
        let (one, two, hidden) = (
            app.library().await,
            app.library().await,
            app.library().await,
        );
        let user = app.member(one, "read", false).await;
        join(&app, &user, two).await;
        let other = app.member(one, "read", false).await;
        let body = |name: &str, libraries: &[Uuid]| json!({ "name": name, "libraries": libraries });

        for (name, libraries, code) in [(" ", vec![one], "name"), ("None", vec![], "no_library")] {
            let (status, answer) = app
                .post_any(&user, "/catalogues", body(name, &libraries))
                .await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(answer["code"], code);
        }
        let refused = app
            .post(&user, "/catalogues", body("All", &[one, hidden]))
            .await;
        assert_eq!(refused, StatusCode::FORBIDDEN);

        let made = app
            .post_json(&user, "/catalogues", body(" All ", &[one, two, one]))
            .await;
        let path = format!("/catalogues/{}", made["id"].as_str().unwrap());
        app.post_json(&user, "/catalogues", body("Two", &[two]))
            .await;
        let (_, answer) = app
            .post_any(&user, "/catalogues", body("All", &[one]))
            .await;
        assert_eq!(answer["code"], "name_taken");
        for (who, name, libraries, expected) in [
            (&user, "Two", vec![one], StatusCode::BAD_REQUEST),
            (&user, "Both", vec![hidden], StatusCode::FORBIDDEN),
            (&other, "Mine", vec![one], StatusCode::BAD_REQUEST),
            (&user, "Both", vec![two, one], StatusCode::OK),
        ] {
            let status = app.put_json(who, &path, body(name, &libraries)).await;
            assert_eq!(status, expected, "{name}");
        }
        app.delete(&other, &path).await;

        let list = |answer: Value| -> Vec<(String, usize)> {
            let all = answer["catalogues"].as_array().unwrap().iter();
            all.map(|c| {
                let count = c["libraries"].as_array().unwrap().len();
                (c["name"].as_str().unwrap().to_string(), count)
            })
            .collect()
        };
        let now = list(app.get_json(&user, "/catalogues").await);
        assert_eq!(now, [("Both".to_string(), 2), ("Two".to_string(), 1)]);
        assert!(list(app.get_json(&other, "/catalogues").await).is_empty());

        // Withdrawing an access takes effect at once.
        let me = app.get_json(&user, "/me").await["id"].clone();
        let admin = app.member(two, "admin", false).await;
        let member = format!("/libraries/{two}/members/{}", me.as_str().unwrap());
        assert_eq!(app.delete(&admin, &member).await, StatusCode::OK);
        let now = list(app.get_json(&user, "/catalogues").await);
        assert_eq!(now, [("Both".to_string(), 1), ("Two".to_string(), 0)]);
        assert_eq!(app.delete(&user, &path).await, StatusCode::OK);
        assert_eq!(list(app.get_json(&user, "/catalogues").await).len(), 1);
    }

    #[sqlx::test]
    async fn the_display_is_remembered_for_each_user(pool: PgPool) {
        let app = TestApp::new(pool);
        let (ada, bob) = (app.user().await, app.user().await);
        let display = json!({ "mode": "list", "sort": "pages", "order": "desc",
            "columns": ["author", "library"], "cover_size": 200, "inertia": 80 });
        assert!(app.get_json(&ada, "/me/display").await["display"].is_null());
        let status = app.put_json(&ada, "/me/display", display.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(app.get_json(&ada, "/me/display").await["display"], display);
        assert!(app.get_json(&bob, "/me/display").await["display"].is_null());

        // From a client that does not know the inertia, and saved before it existed.
        let mut former = display.clone();
        former.as_object_mut().unwrap().remove("inertia");
        let mut usual = display.clone();
        usual["inertia"] = json!(50);
        let status = app.put_json(&ada, "/me/display", former.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(app.get_json(&ada, "/me/display").await["display"], usual);
        sqlx::query("UPDATE users SET display = $1 WHERE display IS NOT NULL")
            .bind(&former)
            .execute(&app.pool)
            .await
            .unwrap();
        assert_eq!(app.get_json(&ada, "/me/display").await["display"], usual);

        for (field, value) in [
            ("cover_size", json!(5000)),
            ("inertia", json!(101)),
            ("columns", json!(["secret"])),
        ] {
            let mut wrong = display.clone();
            wrong[field] = value;
            let status = app.put_json(&ada, "/me/display", wrong).await;
            assert!(status.is_client_error(), "{field}");
        }
    }

    #[sqlx::test]
    async fn views_are_personal_and_replaced_by_name(pool: PgPool) {
        let app = TestApp::new(pool);
        let (user, other) = (app.user().await, app.user().await);
        let settings = |sort: &str| {
            json!({ "mode": "list", "sort": sort, "order": "desc", "filters": {
                "type": ["comic"],
                "author": ["Ada, B"], "series": [], "tag": [], "publisher": [], "language": [],
                "publication": ["Le Temps"], "frequency": ["weekly"],
                "format": ["EPUB"], "status": ["unread"], "rating": "4",
                "from": "2026-01-31", "to": "",
                "published_from": "2025-01-01", "published_to": "", "to_check": true } })
        };
        for (who, sort) in [(&user, "title"), (&user, "rating"), (&other, "added")] {
            let body = json!({ "name": "To read", "settings": settings(sort) });
            app.post_json(who, "/views", body).await;
        }
        let views = app.get_json(&user, "/views").await["views"].clone();
        assert_eq!(views.as_array().unwrap().len(), 1);
        assert_eq!(views[0]["settings"], settings("rating"));

        let wrong = json!({ "name": "x", "settings": { "mode": "tree", "sort": "title" } });
        let request = app.post(&user, "/views", wrong).await;
        assert!(request.is_client_error());

        // The list has them whole: neither too large nor too many.
        let mut large = settings("title");
        large["filters"]["type"] = json!(vec!["comic"; 10_000]);
        let large = json!({ "name": "Large", "settings": large });
        let status = app.post(&user, "/views", large).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        sqlx::query(
            "INSERT INTO views (user_id, name, settings) \
             SELECT user_id, 'View ' || n, settings FROM views, generate_series(1, 199) n",
        )
        .execute(&app.pool)
        .await
        .unwrap();
        for (name, expected) in [
            ("New", StatusCode::BAD_REQUEST),
            ("To read", StatusCode::OK),
        ] {
            let body = json!({ "name": name, "settings": settings("rating") });
            assert_eq!(app.post(&user, "/views", body).await, expected);
        }
        sqlx::query("DELETE FROM views WHERE name LIKE 'View %'")
            .execute(&app.pool)
            .await
            .unwrap();

        let path = format!("/views/{}", views[0]["id"].as_str().unwrap());
        for (who, left) in [(&other, 1), (&user, 0)] {
            app.delete(who, &path).await;
            let views = app.get_json(&user, "/views").await["views"].clone();
            assert_eq!(views.as_array().unwrap().len(), left);
        }
    }
}
