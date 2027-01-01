//! Books that a user may like, among all their libraries.

use axum::extract::{Path, Query, State};
use axum::response::Response;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::books::book_library;
use super::{proposals, AppState};
use crate::absent::Outside;
use crate::auth::{self, AuthUser};
use crate::error::AppError;
use crate::filters::Scope;
use crate::shops;
use crate::taste::{self, Suggestions};
use crate::words::Turn;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/recommendations", get(recommendations))
        .route("/recommendations/absent", post(look_outside))
        .route(
            "/recommendations/absent/:source/:id/dismissal",
            put(dismiss_absent).delete(allow_absent),
        )
        .route("/recommendations/covers/:source/:cover", get(cover))
        .route("/books/:id/dismissal", put(dismiss).delete(allow))
}

#[derive(Deserialize)]
struct Limit {
    limit: Option<usize>,
}

/// From one or several libraries if asked, else from all of them. Sources are not
/// asked here, so that it never waits for them.
async fn recommendations(
    State(state): State<AppState>,
    scope: Scope,
    Query(query): Query<Limit>,
) -> Result<Json<Suggestions>, AppError> {
    let limit = query.limit.unwrap_or(12).clamp(1, 50);
    let outside = Outside::new(&state.settings).await?;
    let turn = Turn::take(scope.person).await?;
    let pool = state.pool.clone();
    let search = async move {
        let (user, libraries) = (scope.user, (&*scope.libraries, &*scope.hidden));
        let found = taste::suggest(&pool, user, libraries, limit, outside.as_ref()).await;
        Ok(found?)
    };
    let mut found = turn.run(search).await?;
    let shops = shops::all(&state.settings).await?;
    for suggestion in &mut found.absent {
        suggestion.book.offer(&shops);
    }
    Ok(Json(found))
}

/// Asks sources for books that the libraries lack, for the next recommendations.
async fn look_outside(
    State(state): State<AppState>,
    scope: Scope,
) -> Result<Json<Value>, AppError> {
    if let Some(outside) = Outside::new(&state.settings).await? {
        let turn = Turn::take(scope.person).await?;
        let pool = state.pool.clone();
        let search = async move {
            Ok(taste::questions(&pool, scope.user, (&scope.libraries, &scope.hidden)).await?)
        };
        let questions = turn.run(search).await?;
        outside.ask(&state.pool, &state.pace, &questions).await?;
    }
    Ok(Json(json!({ "ok": true })))
}

/// The cover of an absent book. It comes through the server, so that its source
/// does not see who looks at it.
async fn cover(
    State(state): State<AppState>,
    user: AuthUser,
    Path((source, cover)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let outside = Outside::new(&state.settings).await?;
    let outside = outside.filter(|outside| outside.source.id() == source);
    let Some(Outside { source, .. }) = outside else {
        return Err(AppError::Rejected(
            "source_not_configured",
            format!("{source} is not used"),
        ));
    };
    proposals::image(&state, &user, &source, &cover).await
}

/// Absent books that one person refused.
const MAX_REFUSED: i64 = 2000;
/// Of the texts of each one, all together.
const MAX_REFUSED_BYTES: usize = 8 << 10;

/// What tells an absent book from others, since the server does not keep it.
#[derive(Deserialize)]
struct Refused {
    title: String,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    series: Option<String>,
}

/// Never recommends an absent book again to this user, even once a library has it.
async fn dismiss_absent(
    State(state): State<AppState>,
    user: AuthUser,
    Path((source, id)): Path<(String, String)>,
    Json(book): Json<Refused>,
) -> Result<Json<Value>, AppError> {
    let texts = book.authors.iter().chain(&book.series).chain([&book.title]);
    let too_long = |text: &String| text.chars().count() > 1000;
    let bytes: usize = texts.clone().map(String::len).sum();
    if source.len() > 40 || id.len() > 40 || bytes > MAX_REFUSED_BYTES || { texts }.any(too_long) {
        return Err(AppError::rejected("book_not_found", "this is not a book"));
    }
    sqlx::query(
        "INSERT INTO absent_dismissals (user_id, source, source_id, title, authors, series) \
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
    )
    .bind(user.id)
    .bind(source)
    .bind(id)
    .bind(book.title)
    .bind(book.authors)
    .bind(book.series)
    .execute(&state.pool)
    .await?;
    // They are all read to look for absent books: the oldest are forgotten.
    sqlx::query(
        "DELETE FROM absent_dismissals WHERE user_id = $1 AND (source, source_id) IN ( \
           SELECT source, source_id FROM absent_dismissals WHERE user_id = $1 \
           ORDER BY created_at DESC OFFSET $2)",
    )
    .bind(user.id)
    .bind(MAX_REFUSED)
    .execute(&state.pool)
    .await?;
    Ok(Json(json!({ "ok": true })))
}

async fn allow_absent(
    State(state): State<AppState>,
    user: AuthUser,
    Path((source, id)): Path<(String, String)>,
) -> Result<Json<Value>, AppError> {
    sqlx::query(
        "DELETE FROM absent_dismissals WHERE user_id = $1 AND source = $2 AND source_id = $3",
    )
    .bind(user.id)
    .bind(source)
    .bind(id)
    .execute(&state.pool)
    .await?;
    Ok(Json(json!({ "ok": true })))
}

/// Never recommends a book again to this user.
async fn dismiss(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, &user, library_id).await?;
    sqlx::query("INSERT INTO dismissals (user_id, book_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(user.id)
        .bind(book_id)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

async fn allow(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    sqlx::query("DELETE FROM dismissals WHERE user_id = $1 AND book_id = $2")
        .bind(user.id)
        .bind(book_id)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use axum::http::{HeaderMap, StatusCode, Uri};
    use axum::response::IntoResponse;
    use sqlx::PgPool;

    use super::*;
    use crate::settings::{self, Settings};
    use crate::test_support::{embeddings_server, index, TestApp, Token, MASTER_KEY};

    /// Adds a book with these details.
    async fn book(app: &TestApp, library: Uuid, details: Value) -> Uuid {
        let writer = app.member(library, "read_write", false).await;
        let content = Uuid::new_v4();
        let book = app.book(library, "EPUB", content.as_bytes()).await;
        let status = app.patch(&writer, &format!("/books/{book}"), details).await;
        assert_eq!(status, StatusCode::OK);
        book
    }

    async fn rate(app: &TestApp, who: &Token, book: Uuid, rating: i32) {
        let path = format!("/books/{book}/appreciation");
        app.put_json(who, &path, json!({ "rating": rating })).await;
    }

    /// Each title, with what links it to which book.
    async fn found(app: &TestApp, who: &Token) -> Vec<(String, String, String)> {
        let answer = app.get_json(who, "/recommendations").await;
        let text = |v: &Value| v.as_str().unwrap().to_string();
        let results = answer["results"].as_array().unwrap().iter();
        results
            .map(|r| {
                (
                    text(&r["title"]),
                    text(&r["reason"]["kind"]),
                    text(&r["because"]["title"]),
                )
            })
            .collect()
    }

    fn lines(expected: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
        let own = |l: &(&str, &str, &str)| (l.0.into(), l.1.into(), l.2.into());
        expected.iter().map(own).collect()
    }

    #[sqlx::test]
    async fn each_interest_is_heard_and_explained(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", false).await;
        let mut liked = Vec::new();
        for (title, about) in [
            ("Dune", "desert planet empire spice worm galaxy prophecy"),
            ("Bread", "flour oven recipe butter sugar kitchen dough"),
        ] {
            liked.push(book(&app, library, json!({ "title": title, "comments": about })).await);
        }
        for (title, about) in [
            (
                "Hyperion",
                "desert planet empire pilgrim worm galaxy prophecy",
            ),
            (
                "Foundation",
                "distant planet empire spice future galaxy prophecy",
            ),
            ("Pastry", "flour oven recipe butter sugar kitchen cream"),
            (
                "Taxes",
                "income declaration forms deadline accountant office",
            ),
        ] {
            book(&app, library, json!({ "title": title, "comments": about })).await;
        }
        let _server = embeddings_server(&app).await;
        index(&app).await.unwrap();

        let answer = app.get_json(&reader, "/recommendations").await;
        let nothing = json!({ "results": [], "absent": [], "incomplete": false,
            "rated": 0, "liked": 0 });
        assert_eq!(answer, nothing);

        for id in &liked {
            rate(&app, &reader, *id, 5).await;
        }
        let mut suggested = found(&app, &reader).await;
        // One of each interest comes before a second one of the same.
        let first_two: Vec<&str> = suggested[..2].iter().map(|s| s.2.as_str()).collect();
        assert!(first_two.contains(&"Dune") && first_two.contains(&"Bread"));
        suggested.sort();
        let expected = [
            ("Foundation", "similar", "Dune"),
            ("Hyperion", "similar", "Dune"),
            ("Pastry", "similar", "Bread"),
        ];
        assert_eq!(suggested, lines(&expected));

        // What looks like a book that they disliked goes away.
        rate(&app, &reader, liked[1], 1).await;
        let suggested = found(&app, &reader).await;
        assert_eq!(suggested.len(), 2, "{suggested:?}");
        assert!(suggested.iter().all(|s| s.2 == "Dune"));

        // The rating of the other criteria counts as well.
        for criterion in ["writing", "content"] {
            let path = format!("/books/{}/appreciation", liked[0]);
            let body = json!({ "criterion": criterion, "rating": 1 });
            app.put_json(&reader, &path, body).await;
        }
        let answer = app.get_json(&reader, "/recommendations").await;
        assert_eq!(answer["liked"], 0, "average of 5, 5, 1 and 1");
    }

    #[sqlx::test]
    async fn news_is_only_for_those_who_like_it(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", false).await;
        let mut books = Vec::new();
        for (title, kind) in [
            ("Novel", "book"),
            ("Tale", "book"),
            ("Strip", "comic"),
            ("Daily", "newspaper"),
            ("Weekly", "magazine"),
            ("Monthly", "magazine"),
        ] {
            let details = json!({ "title": title, "type": kind, "tags": ["Sea"] });
            books.push(book(&app, library, details).await);
        }
        for n in 0..20 {
            // So that the tag says something.
            book(&app, library, json!({ "title": format!("Other {n}") })).await;
        }
        rate(&app, &reader, books[0], 5).await;
        let titles = |found: Vec<(String, String, String)>| {
            let mut titles: Vec<String> = found.into_iter().map(|f| f.0).collect();
            titles.sort();
            titles
        };
        assert_eq!(titles(found(&app, &reader).await), ["Strip", "Tale"]);
        rate(&app, &reader, books[4], 5).await;
        let now = titles(found(&app, &reader).await);
        assert_eq!(now, ["Monthly", "Strip", "Tale"]);
        let answer = app.get_json(&reader, "/recommendations").await;
        let results = answer["results"].as_array().unwrap();
        assert!(results.iter().any(|r| r["type"] == "magazine"));
    }

    #[sqlx::test]
    async fn names_are_enough_and_all_libraries_count(pool: PgPool) {
        let app = TestApp::new(pool);
        let (one, two) = (app.library().await, app.library().await);
        let reader = app.member(one, "read", false).await;
        let join = "INSERT INTO library_members (user_id, library_id, role) \
             SELECT user_id, $2, 'read' FROM library_members WHERE library_id = $1 AND role = 'read'";
        sqlx::query(join)
            .bind(one)
            .bind(two)
            .execute(&app.pool)
            .await
            .unwrap();
        let volume = |n: i32| {
            json!({ "title": format!("Saga {n}"), "authors": ["Ann Lee"], "series": "Saga",
                    "series_index": n })
        };
        let first = book(&app, one, volume(1)).await;
        for n in [4, 3, 2] {
            book(&app, one, volume(n)).await;
        }
        let other = json!({ "title": "Alone", "authors": ["Lee, Ann"] });
        let other = book(&app, two, other).await;
        // The same book in another library.
        book(&app, two, volume(1)).await;
        let bad = json!({ "title": "Bad", "authors": ["Bob Ray"], "tags": ["Rare"] });
        let bad = book(&app, one, bad).await;
        let worse = json!({ "title": "Worse", "authors": ["Bob Ray"], "tags": ["Rare", "Sea"] });
        book(&app, two, worse).await;
        let sea = json!({ "title": "Waves", "authors": ["Cy Fox"], "tags": ["Sea"] });
        let sea = book(&app, one, sea).await;
        let tides = json!({ "title": "Tides", "authors": ["Di Orr"], "tags": ["Sea"] });
        book(&app, two, tides).await;

        rate(&app, &reader, first, 5).await;
        rate(&app, &reader, bad, 1).await;
        rate(&app, &reader, sea, 4).await;
        let expected = [
            ("Saga 2", "series", "Saga 1"),
            ("Alone", "author", "Saga 1"),
            ("Tides", "tags", "Waves"),
        ];
        assert_eq!(found(&app, &reader).await, lines(&expected));
        let answer = app
            .get_json(&reader, &format!("/recommendations?library={two}"))
            .await;
        assert_eq!(answer["results"].as_array().unwrap().len(), 2);
        assert_eq!(answer["results"][0]["because"]["rating"], 5.0);

        // Read elsewhere: not news any more, and neither is the volume refused.
        let read = json!({ "status": "read" });
        app.put_json(&reader, &format!("/books/{other}/status"), read)
            .await;
        let answer = app.get_json(&reader, "/recommendations").await;
        let next = answer["results"][0]["id"].as_str().unwrap().to_string();
        let path = format!("/books/{next}/dismissal");
        app.put_json(&reader, &path, json!({})).await;
        let expected = [("Tides", "tags", "Waves")];
        assert_eq!(found(&app, &reader).await, lines(&expected));
        // Only for this reader, and they can change their mind.
        assert_eq!(app.delete(&reader, &path).await, StatusCode::OK);
        assert_eq!(found(&app, &reader).await.len(), 2);

        // A lost library gives neither books nor reasons.
        sqlx::query("DELETE FROM library_members WHERE library_id = $1 AND role = 'read'")
            .bind(one)
            .execute(&app.pool)
            .await
            .unwrap();
        assert_eq!(found(&app, &reader).await, []);
        let status = app.put_json(&reader, &path, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    /// Works that Open Library knows, and the questions that it got.
    #[derive(Default)]
    struct Public {
        asked: Mutex<Vec<String>>,
        out_of_order: AtomicBool,
    }

    async fn answer(State(public): State<Arc<Public>>, uri: Uri, headers: HeaderMap) -> Response {
        if uri.path().starts_with("/b/id/") {
            return crate::test_support::image(image::ImageFormat::Png, 40, 60).into_response();
        }
        let url = reqwest::Url::parse(&format!("http://x{uri}")).unwrap();
        let query = url.query_pairs().find(|(name, _)| name == "q").unwrap().1;
        assert!(!headers.contains_key("authorization") && !headers.contains_key("cookie"));
        public.asked.lock().unwrap().push(query.to_string());
        if public.out_of_order.load(Ordering::Relaxed) {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        let work = |id: u32, title: &str, french: &str, author: &str, volume: Option<&str>| {
            let mut work = json!({ "key": format!("/works/OL{id}W"), "title": title,
                "author_name": [author], "cover_i": id, "ratings_average": 4.5, "ratings_count": 90,
                "isbn": [format!("978000000{id:03}0")],
                "editions": { "docs": [{ "key": format!("/books/OL{id}M"), "title": french }] } });
            if let Some(volume) = volume {
                work["series_name"] = json!(["Saga"]);
                work["series_position"] = json!([volume]);
            }
            work
        };
        let docs = match query.as_ref() {
            "author:\"Ann Lee\" language:fre" => vec![
                work(1, "Beginning", "Le Début", "Ann Lee", Some("1")),
                work(2, "Middle", "Le Milieu", "Ann Lee", Some("2")),
                work(3, "End", "La Fin", "Ann Lee", Some("3")),
                work(4, "Alone", "Seule", "Ann Lee", None),
                work(5, "Owned", "À moi", "Ann Lee", None),
            ],
            "subject:\"sea\" language:fre" => vec![
                work(6, "Waves", "Vagues", "Cy Fox", None),
                work(4, "Alone", "Seule", "Ann Lee", None),
            ],
            _ => vec![],
        };
        Json(json!({ "numFound": docs.len(), "docs": docs })).into_response()
    }

    async fn public_source(app: &TestApp) -> Arc<Public> {
        let public = Arc::new(Public::default());
        let router = Router::new().fallback(answer).with_state(public.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let s = Settings::new(app.pool.clone(), MASTER_KEY);
        s.set_text(settings::OPEN_LIBRARY_URL, Some(&url))
            .await
            .unwrap();
        public
    }

    async fn absent(app: &TestApp, who: &Token) -> Vec<String> {
        let answer = app.get_json(who, "/recommendations").await;
        let list = |name: &str| answer[name].as_array().unwrap().clone();
        let titles = list("absent");
        let titles = titles.iter().map(|b| b["title"].as_str().unwrap().into());
        titles.collect()
    }

    #[sqlx::test]
    async fn absent_books_are_found_outside(pool: PgPool) {
        let app = TestApp::new(pool);
        let public = public_source(&app).await;
        let library = app.library().await;
        let reader = app.member(library, "read", false).await;
        let admin = app.member(library, "admin", false).await;
        sqlx::query(
            "UPDATE users SET is_global_admin = TRUE WHERE id = (SELECT user_id \
             FROM library_members WHERE library_id = $1 AND role = 'admin')",
        )
        .bind(library)
        .execute(&app.pool)
        .await
        .unwrap();
        let share = |share: u32| json!({ "share": share });
        let settings = "/admin/settings/absent";
        let first = json!({ "title": "Le Début", "authors": ["Lee, Ann"], "series": "Saga",
            "series_index": 1, "languages": ["fra"], "tags": ["Sea"] });
        let first = book(&app, library, first).await;
        for n in 0..6 {
            let details = json!({ "title": format!("Other {n}"), "tags": ["Sea"] });
            book(&app, library, details).await;
        }
        for n in 0..20 {
            book(&app, library, json!({ "title": format!("Filler {n}") })).await;
        }
        let own = json!({ "title": "OWNED (new edition)", "authors": ["Ann LEE"] });
        book(&app, library, own).await;

        // Nothing is asked before there is something to ask about, nor by the list.
        app.post_json(&reader, "/recommendations/absent", json!({}))
            .await;
        rate(&app, &reader, first, 5).await;
        let answer = app.get_json(&reader, "/recommendations").await;
        assert_eq!(answer["incomplete"], true);
        assert_eq!(answer["absent"], json!([]));
        assert_eq!(*public.asked.lock().unwrap(), [""; 0]);

        // Each question fails on its own, and will be asked again.
        public.out_of_order.store(true, Ordering::Relaxed);
        let path = "/recommendations/absent";
        let (_, refused) = app.post_any(&reader, path, json!({})).await;
        assert_eq!(refused["code"], "source_busy");
        public.out_of_order.store(false, Ordering::Relaxed);
        for _ in 0..2 {
            app.post_json(&reader, path, json!({})).await;
        }
        // The answers are kept. Nobody is named, and no rating.
        let questions = [
            "author:\"Ann Lee\" language:fre",
            "subject:\"sea\" language:fre",
        ];
        assert_eq!(
            *public.asked.lock().unwrap(),
            [questions, questions].concat()
        );

        // One in four at most, although there are three.
        let answer = app.get_json(&reader, "/recommendations").await;
        assert_eq!(answer["incomplete"], false);
        let present = answer["results"].as_array().unwrap().len();
        let titles = absent(&app, &reader).await;
        assert!(titles.len() * 4 <= titles.len() + present, "{answer}");
        assert_eq!(titles.len(), 2);
        app.put_json(&admin, settings, share(100)).await;
        let mut titles = absent(&app, &reader).await;
        titles.sort();
        // Neither the volume after the next one, nor what the library has.
        assert_eq!(titles, ["Le Milieu", "Seule", "Vagues"]);
        let answer = app.get_json(&reader, "/recommendations").await;
        let saga = answer["absent"].as_array().unwrap().iter();
        let saga = saga
            .into_iter()
            .find(|b| b["title"] == "Le Milieu")
            .unwrap();
        assert_eq!(saga["reason"], json!({ "kind": "series", "name": "Saga" }));
        assert_eq!(saga["because"]["id"], json!(first));
        let offers = json!([
            { "name": "Kobo", "url": "https://www.kobo.com/search?query=Le%20Milieu%20Ann%20Lee" },
            { "name": "Amazon.fr", "url": "https://www.amazon.fr/s?k=Le%20Milieu%20Ann%20Lee" },
            { "name": "Amazon.de", "url": "https://www.amazon.de/s?k=Le%20Milieu%20Ann%20Lee" },
            { "name": "Amazon.com", "url": "https://www.amazon.com/s?k=Le%20Milieu%20Ann%20Lee" } ]);
        assert_eq!(saga["offers"], offers);
        let cover = format!(
            "/recommendations/covers/open_library/{}",
            saga["cover"].as_str().unwrap()
        );
        assert_eq!(app.get(&reader, &cover).await.0, StatusCode::OK);
        let wrong = "/recommendations/covers/open_library/1a";
        assert_eq!(app.get(&reader, wrong).await.0, StatusCode::BAD_REQUEST);

        // Once a library that the user can open has it, it is not absent.
        let volume = json!({ "title": "Tome deux", "authors": ["Ann Lee"], "series": "Saga",
            "series_index": 2 });
        let closed = app.library().await;
        book(&app, closed, volume.clone()).await;
        assert!(absent(&app, &reader).await.contains(&"Le Milieu".into()));
        book(&app, library, volume).await;
        let mut titles = absent(&app, &reader).await;
        titles.sort();
        assert_eq!(titles, ["La Fin", "Seule", "Vagues"]);

        // Refused for good, unless the user changes their mind.
        let path = "/recommendations/absent/open_library/OL4W/dismissal";
        let refused = json!({ "title": "Seule", "authors": ["Ann Lee"], "series": null });
        app.put_json(&reader, path, refused).await;
        assert!(!absent(&app, &reader).await.contains(&"Seule".into()));
        assert_eq!(app.delete(&reader, path).await, StatusCode::OK);
        assert!(absent(&app, &reader).await.contains(&"Seule".into()));

        // The administrator can choose the shops, or do without all this.
        let shops = json!({ "shops": [{ "name": "Mine", "url": "https://x.org/{title}", "enabled": true }] });
        assert_eq!(
            app.put_json(&reader, settings, shops.clone()).await,
            StatusCode::FORBIDDEN
        );
        app.put_json(&admin, settings, shops).await;
        let answer = app.get_json(&reader, "/recommendations").await;
        let offers = answer["absent"][0]["offers"].as_array().unwrap();
        assert_eq!((offers.len(), &offers[0]["name"]), (1, &json!("Mine")));
        let wrong =
            json!({ "shops": [{ "name": "X", "url": "javascript:{title}", "enabled": true }] });
        let status = app.put_json(&admin, settings, wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        app.put_json(&admin, settings, share(0)).await;
        let answer = app.get_json(&reader, "/recommendations").await;
        assert_eq!(answer["absent"], json!([]));
        assert_eq!(answer["incomplete"], false);
    }
    #[sqlx::test]
    async fn the_oldest_refusals_are_forgotten(pool: PgPool) {
        let app = TestApp::new(pool);
        let user = app.user().await;
        let path = "/recommendations/absent/open_library/OL1W/dismissal";
        let book = |title: &str| json!({ "title": title, "authors": ["Ada"], "series": null });
        let status = app.put_json(&user, path, book(&"é".repeat(5000))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        sqlx::query(
            "INSERT INTO absent_dismissals (user_id, source, source_id, title, authors, created_at) \
             SELECT u.id, 'open_library', 'old-' || n, 'x', '{}', now() - make_interval(days => n) \
             FROM users u, generate_series(1, $1) n",
        )
        .bind(MAX_REFUSED as i32)
        .execute(&app.pool)
        .await
        .unwrap();
        assert_eq!(app.put_json(&user, path, book("New")).await, StatusCode::OK);
        let left: (i64, bool) = sqlx::query_as(
            "SELECT count(*), bool_or(source_id = 'OL1W') AND NOT bool_or(source_id = 'old-2000') \
             FROM absent_dismissals",
        )
        .fetch_one(&app.pool)
        .await
        .unwrap();
        assert_eq!(left, (MAX_REFUSED, true));
    }
}
