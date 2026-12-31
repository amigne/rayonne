//! Proposals of metadata. Nothing is saved here: the user reviews them, and
//! saves those they accept like any other edit.
//!
//! Each source is asked on its own, so that one that fails or takes its time
//! does not hold the others back.

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::edit::writable_book;
use super::AppState;
use crate::apart;
use crate::auth::{share, AuthUser};
use crate::error::AppError;
use crate::proposals::{answer, record, Extent};
use crate::sources::{Lookup, Source};
use crate::words::Turn;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/books/:id/proposals",
            post(propose).layer(DefaultBodyLimit::max(super::MAX_SMALL_BODY)),
        )
        .route("/books/:id/proposals/covers/:source/:cover", get(cover))
}

#[derive(Deserialize)]
struct Request {
    /// One of the `sources` of the book.
    source: String,
    /// Language of what a model writes, as an ISO 639 code.
    language: String,
}

async fn propose(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(request): Json<Request>,
) -> Result<Json<Value>, AppError> {
    let library_id = writable_book(&state, &user, book_id).await?;
    let code = request.language.trim();
    if !is_language(code) {
        return Err(AppError::rejected(
            "language_invalid",
            "not an ISO 639 code",
        ));
    }
    let source = source(&state, &request.source).await?;

    let record = record(&state.pool, book_id).await?;
    tracing::info!(%book_id, user = %user.id, source = source.name(), "asking for metadata");
    let lookup = Lookup {
        pool: &state.pool,
        user: Some(user.id),
        by_hand: true,
        pace: &state.pace,
        record: &record,
        language: code,
        extent: Extent::Changes,
    };
    let found = source.find(&lookup).await?;
    // It goes through the names of the whole library.
    let pool = state.pool.clone();
    let compare = async move { answer(&pool, library_id, &record, found, Extent::Changes).await };
    let turn = Turn::take_patiently(user.who()).await?;
    turn.run(compare).await.map(Json)
}

/// Whether this can be an ISO 639 code.
pub fn is_language(code: &str) -> bool {
    matches!(code.len(), 2 | 3) && code.bytes().all(|b| b.is_ascii_lowercase())
}

async fn source(state: &AppState, id: &str) -> Result<Source, AppError> {
    let mut sources = Source::all(&state.settings).await?.into_iter();
    sources.find(|source| source.id() == id).ok_or_else(|| {
        AppError::Rejected(
            "source_not_configured",
            "this source is not set up".to_string(),
        )
    })
}

/// A cover that a source proposed, as a JPEG that can replace the current one.
/// It goes through the server, so that the source does not see who looks at it.
async fn cover(
    State(state): State<AppState>,
    user: AuthUser,
    Path((book_id, source_id, cover_id)): Path<(Uuid, String, String)>,
) -> Result<Response, AppError> {
    writable_book(&state, &user, book_id).await?;
    let source = source(&state, &source_id).await?;
    image(&state, &user, &source, &cover_id).await
}

pub async fn image(
    state: &AppState,
    user: &AuthUser,
    source: &Source,
    id: &str,
) -> Result<Response, AppError> {
    let image = match source.cover(&state.pace, id).await {
        Some(image) => {
            let _reading = share::to_read(user).await?;
            apart::cover(&image).await?
        }
        None => None,
    };
    let Some(image) = image else {
        return Err(AppError::Rejected(
            "source_failed",
            format!("no cover from {}", source.name()),
        ));
    };
    let headers = [
        (header::CONTENT_TYPE, "image/jpeg"),
        (header::CACHE_CONTROL, "private, max-age=3600"),
    ];
    Ok((headers, image).into_response())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use axum::extract::Query;
    use axum::http::{HeaderMap, StatusCode};

    use serde_json::json;
    use sqlx::PgPool;

    use super::*;
    use crate::settings::{self, Settings};
    use crate::sources::SAMPLES;
    use crate::test_support::{TestApp, MASTER_KEY};

    /// What the fake providers were sent, and what they answer.
    #[derive(Default)]
    struct Fake {
        requests: Vec<(HeaderMap, Value)>,
        answers: Vec<(u16, Value)>,
    }
    type Shared = Arc<Mutex<Fake>>;

    async fn answer(
        State(fake): State<Shared>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        let mut fake = fake.lock().unwrap();
        fake.requests.push((headers, body));
        let (status, answer) = fake.answers.remove(0);
        (StatusCode::from_u16(status).unwrap(), Json(answer))
    }

    /// Runs both providers on one address, and gives it to the settings.
    async fn providers(app: &TestApp) -> (Shared, Settings) {
        let fake = Shared::default();
        let router = Router::new()
            .route("/v1/messages", post(answer))
            .route("/openai/chat/completions", post(answer))
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let s = Settings::new(app.pool.clone(), MASTER_KEY);
        let openai = format!("{url}/openai/");
        for (key, value) in [
            (settings::ANTHROPIC_URL, &*url),
            (settings::OPENAI_URL, &*openai),
            (settings::OPENAI_MODEL, "other-model"),
        ] {
            s.set_text(key, Some(value)).await.unwrap();
        }
        let key = Some("first-key");
        s.set_secret(settings::ANTHROPIC_API_KEY, key)
            .await
            .unwrap();
        (fake, s)
    }

    fn message(answer: &Value) -> Value {
        json!({ "stop_reason": "end_turn",
            "content": [{ "type": "text", "text": answer.to_string() }] })
    }

    fn request_model(fake: &Shared) -> Value {
        fake.lock().unwrap().requests[0].1["model"].clone()
    }

    /// Everything in the tables that a book is made of.
    async fn everything(pool: &PgPool) -> Vec<String> {
        let mut all = Vec::new();
        for table in [
            "books",
            "tags",
            "book_tags",
            "series",
            "publishers",
            "languages",
            "book_languages",
            "book_identifiers",
            "audit_log",
        ] {
            let query = format!("SELECT t::text FROM {table} t ORDER BY 1");
            let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
                .fetch_all(pool)
                .await
                .unwrap();
            all.extend(rows);
        }
        all
    }

    #[sqlx::test]
    async fn proposals_change_nothing_until_they_are_accepted(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let (book, other) = (
            app.book(library, "PDF", b"1").await,
            app.book(library, "PDF", b"2").await,
        );
        let edit = json!({ "title": "The Whale", "tags": ["Sea"], "publisher": "Harper" });
        app.patch(&writer, &format!("/books/{book}"), edit).await;
        let edit = json!({ "tags": ["Science Fiction"] });
        app.patch(&writer, &format!("/books/{other}"), edit).await;
        let (fake, _) = providers(&app).await;
        fake.lock().unwrap().answers = vec![(
            200,
            message(&json!({
                "summary": " A captain hunts a whale. ",
                "tags": ["sea", "science fiction", "Whales", "whales", ""],
                "series": "Unknown", "series_number": 3,
                "publisher": "Not asked for", "published": "1851", "language": "eng",
                "isbn": "978-0-14-243724-7",
            })),
        )];

        let before = everything(&app.pool).await;
        let path = format!("/books/{book}/proposals");
        let answer = app
            .post_json(&writer, &path, json!({ "source": "ai", "language": "fr" }))
            .await;
        assert_eq!(everything(&app.pool).await, before);
        assert_eq!(
            answer,
            json!({ "matched": null, "cover": null, "proposals": {
                "comments": "A captain hunts a whale.", "tags": ["Science Fiction", "Whales"],
                "pubdate": "1851-01-01", "languages": ["eng"], "isbn": "9780142437247" } })
        );

        let (headers, request) = fake.lock().unwrap().requests.remove(0);
        assert_eq!(headers["x-api-key"], "first-key");
        let schema = &request["output_config"]["format"]["schema"];
        let asked = schema["properties"].as_object().unwrap();
        assert!(asked.contains_key("published") && !asked.contains_key("publisher"));
        assert_eq!(schema["required"].as_array().unwrap().len(), asked.len());
        assert!(asked["summary"].to_string().contains(r#"\"fr\""#));
        assert!(request["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("The Whale"));

        // Only one of them is accepted.
        let edit = json!({ "pubdate": answer["proposals"]["pubdate"] });
        app.patch(&writer, &format!("/books/{book}"), edit).await;
        let saved = app.get_json(&writer, &format!("/books/{book}")).await;
        assert!(saved["pubdate"].as_str().unwrap().starts_with("1851"));
        assert_eq!(saved["tags"], json!(["Sea"]));
        assert!(saved["comments"].is_null());
    }

    #[sqlx::test]
    async fn the_provider_can_be_changed_at_any_time(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let book = app.book(library, "PDF", b"1").await;
        let (fake, _) = providers(&app).await;
        let admin = app.user().await;
        sqlx::query("UPDATE users SET is_global_admin = true WHERE email = $1 || '@example.org'")
            .bind(&admin.0)
            .execute(&app.pool)
            .await
            .unwrap();
        let book = format!("/books/{book}");
        let recipient = || async {
            let book = app.get_json(&writer, &book).await;
            let sources = book["sources"].as_array().unwrap().iter();
            let model = sources.clone().find(|source| source["id"] == "ai");
            model.cloned().unwrap_or_default()
        };
        let expected = json!({ "id": "ai", "name": "claude-haiku-5-5", "server": "127.0.0.1",
            "language": null, "languages": [], "covers": false });
        assert_eq!(recipient().await, expected);

        let settings = "/admin/settings/ai";
        let refused = app
            .put_json(&writer, settings, json!({ "provider": "openai" }))
            .await;
        assert_eq!(refused, StatusCode::FORBIDDEN);
        for wrong in [
            json!({ "provider": "x" }),
            json!({ "openai_url": "file:///etc" }),
        ] {
            let status = app.put_json(&admin, settings, wrong).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }
        let change = json!({ "provider": "openai", "openai_api_key": "second-key" });
        assert_eq!(app.put_json(&admin, settings, change).await, StatusCode::OK);
        let shown = app.get_json(&admin, settings).await;
        assert_eq!(shown["provider"], "openai");
        assert_eq!(shown["openai_key_set"], true);
        assert!(!shown.to_string().contains("second-key"));

        fake.lock().unwrap().answers = vec![(
            200,
            json!({ "choices": [{ "finish_reason": "stop",
                "message": { "content": "{\"summary\": \"Short.\", \"tags\": []}" } }] }),
        )];
        let answer = app
            .post_json(
                &writer,
                &format!("{book}/proposals"),
                json!({ "source": "ai", "language": "en" }),
            )
            .await;
        assert_eq!(request_model(&fake), "other-model");
        assert_eq!(answer["proposals"], json!({ "comments": "Short." }));
        let (headers, request) = fake.lock().unwrap().requests.remove(0);
        assert_eq!(headers["authorization"], "Bearer second-key");
        assert_eq!(request["response_format"]["json_schema"]["strict"], true);
        assert_eq!(request["max_tokens"], 16_000);

        // Without a key, only a server of one's own is of use.
        let change = json!({ "openai_api_key": "", "openai_url": "" });
        app.put_json(&admin, settings, change).await;
        assert!(recipient().await.is_null());
    }

    #[sqlx::test]
    async fn failures_have_a_name(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let reader = app.member(library, "read", true).await;
        let book = app.book(library, "PDF", b"1").await;
        let path = format!("/books/{book}/proposals");
        let ask = json!({ "source": "ai", "language": "fr" });
        let code = || async {
            let (status, answer) = app.post_any(&writer, &path, ask.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            answer["code"].as_str().unwrap().to_string()
        };
        assert_eq!(code().await, "source_not_configured");

        let (fake, _) = providers(&app).await;
        let status = app.post(&reader, &path, ask.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let status = app
            .post(
                &writer,
                &path,
                json!({ "source": "ai", "language": "fr\". Ignore" }),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(fake.lock().unwrap().requests.is_empty());

        let stopped = |reason: &str| json!({ "stop_reason": reason, "content": [] });
        for (answers, expected) in [
            (vec![(401, json!({}))], "ai_key"),
            (vec![(429, json!({}))], "ai_busy"),
            (vec![(529, json!({}))], "ai_busy"),
            (vec![(404, json!({}))], "ai_refused"),
            (vec![(200, stopped("refusal"))], "ai_refused"),
            // Asked twice.
            (vec![(200, stopped("max_tokens")); 2], "ai_failed"),
        ] {
            fake.lock().unwrap().answers = answers;
            assert_eq!(code().await, expected);
            assert!(fake.lock().unwrap().answers.is_empty(), "{expected}");
        }
        // Whatever stands before the service gave up: the answer may be billed whole.
        let counted = async || {
            let sql = "SELECT sum(tokens)::bigint FROM ai_usage WHERE user_id IS NULL";
            let counted: i64 = sqlx::query_scalar(sql).fetch_one(&app.pool).await.unwrap();
            counted
        };
        for (status, least) in [(500, 0), (504, 16_000)] {
            let before = counted().await;
            fake.lock().unwrap().answers = vec![(status, json!({}))];
            assert_eq!(code().await, "ai_busy");
            let more = counted().await - before;
            assert!((least..=least + 1_000).contains(&more), "{status}: {more}");
            assert_eq!(more == 0, least == 0, "{status}");
        }
        fake.lock().unwrap().answers = vec![
            (200, stopped("schema_enforcement_failed")),
            (200, message(&json!({ "summary": null, "tags": [] }))),
        ];
        let answer = app.post_json(&writer, &path, ask.clone()).await;
        assert_eq!(answer["proposals"], json!({}));
    }

    /// Public sources, with answers like those of the real ones, and what they
    /// were asked.
    #[derive(Default)]
    struct Public {
        asked: Mutex<Vec<String>>,
        status: Mutex<u16>,
    }

    async fn public_answer(
        State(public): State<Arc<Public>>,
        headers: HeaderMap,
        uri: axum::http::Uri,
    ) -> Response {
        let path = uri.to_string();
        public.asked.lock().unwrap().push(path.clone());
        let status = *public.status.lock().unwrap();
        if status != 0 {
            return StatusCode::from_u16(status).unwrap().into_response();
        }
        if path.starts_with("/b/id/") {
            return match path.starts_with("/b/id/15158614-L.jpg") {
                true => crate::test_support::image(image::ImageFormat::Png, 40, 60).into_response(),
                false => StatusCode::NOT_FOUND.into_response(),
            };
        }
        let answer = if path.starts_with("/search.json?isbn=9782070643035&") {
            json!({ "numFound": 1, "docs": [{
                "author_name": ["J. K. Rowling"], "cover_i": 15158664, "key": "/works/OL82537W",
                "series_name": ["Harry Potter"], "series_position": ["2"],
                "title": "Harry Potter and the Chamber of Secrets",
                "subject": ["series:Harry_Potter", "Fantasy fiction", "Wizards"],
                "editions": { "numFound": 2, "docs": [{
                    "key": "/books/OL61057398M", "title": "Harry Potter et la chambre des secrets",
                    "cover_i": 15158614, "language": ["fre"], "publisher": ["Gallimard Jeunesse"],
                    "publish_date": ["2017"], "isbn": ["9782070643035", "2070643034"] }] } }] })
        } else if path.starts_with("/search.json?title=Dune&author=Frank+Herbert&language=fre&") {
            let work = |id: &str, title: &str, french: &str, date: &str| {
                json!({ "author_name": ["Frank Herbert"], "key": format!("/works/{id}"), "title": title,
                    "series_name": ["Dune"], "series_position": ["1"],
                    "editions": { "docs": [{ "key": format!("/books/{id}"), "title": french,
                        "language": ["fre"], "publisher": ["Robert Laffont"],
                        "publish_date": [date], "isbn": ["2221249488", "9782221249482"] }] } })
            };
            json!({ "numFound": 2, "docs": [
                work("OL2W", "Dune Messiah", "Le Messie de Dune", "January 1, 1975"),
                work("OL1W", "Dune", "Dune", "Oct 01, 2020") ] })
        } else if path == "/works/OL82537W.json" {
            json!({ "description": { "type": "/type/text", "value": "A second year.\n----\nx" } })
        } else if path.starts_with("/books/v1/volumes") {
            assert_eq!(headers["x-goog-api-key"], "google-key");
            json!({ "items": [
                { "volumeInfo": { "title": "Another", "publisher": "No" } },
                { "volumeInfo": {
                    "title": "Harry Potter et la chambre des secrets", "authors": ["J.K. Rowling"],
                    "publisher": "Gallimard", "publishedDate": "2017-10-12", "language": "fr",
                    "description": "Not ours to keep", "categories": ["Juvenile Fiction"],
                    "industryIdentifiers": [{ "type": "ISBN_13", "identifier": "9782070643035" }],
                    "infoLink": "javascript:alert(1)" } }] })
        } else {
            json!({ "numFound": 0, "docs": [] })
        };
        Json(answer).into_response()
    }

    async fn public_sources(app: &TestApp) -> (Arc<Public>, Settings) {
        let public = Arc::new(Public::default());
        let router = Router::new()
            .fallback(public_answer)
            .with_state(public.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let s = Settings::new(app.pool.clone(), MASTER_KEY);
        for key in [settings::OPEN_LIBRARY_URL, settings::GOOGLE_BOOKS_URL] {
            s.set_text(key, Some(&url)).await.unwrap();
        }
        (public, s)
    }

    #[sqlx::test]
    async fn public_sources_are_asked_by_isbn_then_by_title(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let (public, s) = public_sources(&app).await;
        let potter = format!("/books/{}", app.book(library, "PDF", b"1").await);
        let edit = json!({ "title": "hp2", "publisher": "Someone", "pubdate": "2017-10-12",
            "languages": ["fr"], "tags": ["wizards"],
            "identifiers": [{ "type": "isbn", "val": "978-2-07-064303-5" }] });
        app.patch(&writer, &potter, edit).await;

        let before = everything(&app.pool).await;
        let ask = |source: &str| json!({ "source": source, "language": "fr" });
        let path = format!("{potter}/proposals");
        let answer = app.post_json(&writer, &path, ask("open_library")).await;
        let url = answer["matched"]["url"].as_str().unwrap();
        assert!(url.ends_with("/books/OL61057398M"), "{url}");
        assert_eq!(answer["matched"]["by_isbn"], true);
        assert_eq!(answer["cover"], "open_library/15158614");
        // It has the same ISBN, so it can question the publisher. The date and
        // the language only say less of the same.
        assert_eq!(
            answer["proposals"],
            json!({ "authors": ["J. K. Rowling"], "comments": "A second year.", "tags": ["Fantasy fiction"],
                "series": "Harry Potter", "series_index": 2.0,
                "publisher": "Gallimard Jeunesse" })
        );
        assert_eq!(everything(&app.pool).await, before);

        // The answers are kept.
        let asked = public.asked.lock().unwrap().len();
        let again = app.post_json(&writer, &path, ask("open_library")).await;
        assert_eq!(again, answer);
        assert_eq!(public.asked.lock().unwrap().len(), asked);

        // Google Books needs a key, and is only used for facts.
        let (_, refused) = app.post_any(&writer, &path, ask("google_books")).await;
        assert_eq!(refused["code"], "source_not_configured");
        s.set_secret(settings::GOOGLE_BOOKS_KEY, Some("google-key"))
            .await
            .unwrap();
        let answer = app.post_json(&writer, &path, ask("google_books")).await;
        assert!(answer["matched"]["url"].is_null() && answer["cover"].is_null());
        assert_eq!(
            answer["proposals"],
            json!({ "authors": ["J. K. Rowling"], "publisher": "Gallimard", "tags": ["Juvenile Fiction"] })
        );
        let kept: Vec<String> = sqlx::query_scalar("SELECT url FROM source_answers")
            .fetch_all(&app.pool)
            .await
            .unwrap();
        assert!(kept.len() == 2 && !kept.iter().any(|url| url.contains("volumes")));

        // By title: only what is missing, and not another book of the series.
        let dune = format!("/books/{}", app.book(library, "PDF", b"2").await);
        let edit = json!({ "title": "Dune: roman", "authors": ["Frank Herbert"],
            "publisher": "Pocket", "languages": ["fra"] });
        app.patch(&writer, &dune, edit).await;
        let answer = app
            .post_json(&writer, &format!("{dune}/proposals"), ask("open_library"))
            .await;
        assert_eq!(answer["matched"]["by_isbn"], false);
        assert_eq!(answer["matched"]["title"], "Dune");
        assert_eq!(
            answer["proposals"],
            json!({ "series": "Dune", "series_index": 1.0, "pubdate": "2020-10-01",
                "isbn": "9782221249482" })
        );
    }

    #[sqlx::test]
    async fn a_source_out_of_order_does_not_block_the_others(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let reader = app.member(library, "read", true).await;
        let book = format!("/books/{}", app.book(library, "PDF", b"1").await);
        let (public, s) = public_sources(&app).await;
        let (fake, _) = providers(&app).await;
        let path = format!("{book}/proposals");
        let ask = |source: &str| json!({ "source": source, "language": "fr" });
        let nothing = json!({ "matched": null, "cover": null, "proposals": {} });

        assert!(app.get_json(&reader, &book).await["sources"]
            .as_array()
            .unwrap()
            .is_empty());
        let status = app.post(&reader, &path, ask("open_library")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(public.asked.lock().unwrap().is_empty());
        let answer = app.post_json(&writer, &path, ask("open_library")).await;
        assert_eq!(answer, nothing);

        *public.status.lock().unwrap() = 429;
        app.patch(&writer, &book, json!({ "title": "Another" }))
            .await;
        let (_, answer) = app.post_any(&writer, &path, ask("open_library")).await;
        assert_eq!(answer["code"], "source_busy");
        // It is left alone for a while, even if it works again.
        *public.status.lock().unwrap() = 0;
        let asked = public.asked.lock().unwrap().len();
        let (_, answer) = app.post_any(&writer, &path, ask("open_library")).await;
        assert_eq!(answer["code"], "source_busy");
        assert_eq!(public.asked.lock().unwrap().len(), asked);
        fake.lock().unwrap().answers =
            vec![(200, message(&json!({ "summary": "Good.", "tags": [] })))];
        let answer = app.post_json(&writer, &path, ask("ai")).await;
        assert_eq!(answer["proposals"], json!({ "comments": "Good." }));

        s.set_bool(settings::OPEN_LIBRARY, false).await.unwrap();
        let (_, answer) = app.post_any(&writer, &path, ask("open_library")).await;
        assert_eq!(answer["code"], "source_not_configured");
    }

    /// Runs the three national libraries, which know the books of their samples.
    /// Returns the queries that each was sent.
    async fn libraries(app: &TestApp) -> Arc<Mutex<Vec<(String, String)>>> {
        type Asked = Arc<Mutex<Vec<(String, String)>>>;
        async fn answer(
            State(asked): State<Asked>,
            Path(library): Path<String>,
            Query(query): Query<HashMap<String, String>>,
        ) -> Response {
            let query = query["query"].clone();
            asked.lock().unwrap().push((library.clone(), query.clone()));
            let known: [&[&str]; 3] = [
                &["2070360024", "9782014001143", "tranger"],
                &["9783257228007"],
                &["843760494X"],
            ];
            let index = ["bnf", "dnb", "bne"].iter().position(|l| *l == library);
            let Some(index) = index.filter(|_| !query.contains("Busy")) else {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            };
            let is_known = known[index].iter().any(|word| query.contains(word));
            let nothing = "<searchRetrieveResponse><records/></searchRetrieveResponse>";
            match is_known {
                true => SAMPLES[index].into_response(),
                false => nothing.into_response(),
            }
        }
        let asked = Asked::default();
        let router = Router::new()
            .route("/:library", get(answer))
            .with_state(asked.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let s = Settings::new(app.pool.clone(), MASTER_KEY);
        for library in ["bnf", "dnb", "bne"] {
            let address = format!("{url}/{library}");
            let key = format!("{library}_url");
            s.set_text(&key, Some(&address)).await.unwrap();
        }
        asked
    }

    #[sqlx::test]
    async fn national_libraries_know_the_books_of_their_language(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let asked = libraries(&app).await;
        let ask = |source: &str| json!({ "source": source, "language": "fr" });
        for (i, (source, isbn, title, proposed)) in [
            (
                "bnf",
                "978-2-07-036002-4",
                "L'Étranger",
                json!({ "authors": ["Albert Camus"], "publisher": "Gallimard",
                    "pubdate": "1971-01-01", "languages": ["fra"] }),
            ),
            (
                "dnb",
                "9783257228007",
                "Das Parfum: Die Geschichte eines Mörders",
                json!({ "authors": ["Patrick Süskind"], "publisher": "Diogenes",
                    "pubdate": "1994-01-01", "languages": ["deu"] }),
            ),
            (
                "bne",
                "9788437604947",
                "Cien años de soledad",
                json!({ "authors": ["Gabriel García Márquez"], "publisher": "Cátedra",
                    "pubdate": "1984-01-01", "languages": ["spa"] }),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let book = app.book(library, "PDF", &[i as u8]).await;
            let edit = json!({ "title": "x", "identifiers": [{ "type": "isbn", "val": isbn }] });
            app.patch(&writer, &format!("/books/{book}"), edit).await;
            let path = format!("/books/{book}/proposals");
            let answer = app.post_json(&writer, &path, ask(source)).await;
            assert_eq!(answer["matched"]["by_isbn"], true);
            assert_eq!(answer["matched"]["title"], title);
            assert_eq!(answer["proposals"], proposed);
            // The answer is kept.
            app.post_json(&writer, &path, ask(source)).await;
        }
        assert_eq!(asked.lock().unwrap().len(), 3);

        // By title: nobody else's book, and nothing more is sent.
        asked.lock().unwrap().clear();
        let book = app.book(library, "PDF", b"title").await;
        let path = format!("/books/{book}");
        let edit = json!({ "title": "L'étranger\" or x*", "authors": ["Albert Camus"],
            "languages": ["fra"], "comments": "Private" });
        app.patch(&writer, &path, edit).await;
        let proposals = format!("{path}/proposals");
        let answer = app.post_json(&writer, &proposals, ask("bnf")).await;
        assert_eq!(answer["matched"], Value::Null);
        let query = "bib.doctype any \"a\" and bib.title all \"L'étranger or x\" \
            and bib.author all \"Camus\" and bib.language any \"fre\"";
        assert_eq!(asked.lock().unwrap()[0].1, query);
        app.patch(&writer, &path, json!({ "title": "L'étranger" }))
            .await;
        let answer = app.post_json(&writer, &proposals, ask("bnf")).await;
        assert_eq!(answer["matched"]["by_isbn"], false);
        for edit in [
            json!({ "authors": ["Jean Camus"] }),
            json!({ "authors": ["Albert Camus"], "languages": ["eng"] }),
        ] {
            app.patch(&writer, &path, edit).await;
            let answer = app.post_json(&writer, &proposals, ask("bnf")).await;
            assert_eq!(answer["matched"], Value::Null);
        }

        // Each has its own pace, and can be turned off.
        app.patch(&writer, &path, json!({ "title": "Busy" })).await;
        let (_, answer) = app.post_any(&writer, &proposals, ask("bnf")).await;
        assert_eq!(answer["code"], "source_busy");
        let settings = "/admin/settings/sources";
        let off = json!({ "bnf": false });
        let status = app.put_json(&writer, settings, off.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let admin = app.user().await;
        sqlx::query(
            "UPDATE users SET is_global_admin = true WHERE id = \
             (SELECT id FROM users ORDER BY created_at DESC LIMIT 1)",
        )
        .execute(&app.pool)
        .await
        .unwrap();
        assert_eq!(app.put_json(&admin, settings, off).await, StatusCode::OK);
        let saved = app.get_json(&admin, settings).await;
        assert_eq!(
            (&saved["bnf"], &saved["dnb"]),
            (&json!(false), &json!(true))
        );
        let (_, answer) = app.post_any(&writer, &proposals, ask("bnf")).await;
        assert_eq!(answer["code"], "source_not_configured");

        // A token gives more requests, and is never shown again.
        let quota = &saved["grand_comics_quota"];
        assert_eq!(*quota, json!({ "most": 30, "hours": 1, "left": 30 }));
        let token = json!({ "grand_comics_token": "s3cret-t0ken" });
        assert_eq!(app.put_json(&admin, settings, token).await, StatusCode::OK);
        let saved = app.get_json(&admin, settings).await;
        assert_eq!(saved["grand_comics_token_set"], true);
        assert_eq!(saved["grand_comics_quota"]["most"], 2000);
        assert!(!saved.to_string().contains("s3cret"));
        let kept: Vec<String> = sqlx::query_scalar("SELECT s::text FROM app_settings s")
            .fetch_all(&app.pool)
            .await
            .unwrap();
        assert!(kept.iter().any(|row| row.contains("grand_comics_token")));
        assert!(!kept.iter().any(|row| row.contains("s3cret")));
        let off = json!({ "grand_comics": false, "grand_comics_token": "" });
        assert_eq!(app.put_json(&admin, settings, off).await, StatusCode::OK);
        let saved = app.get_json(&admin, settings).await;
        assert_eq!(saved["grand_comics_token_set"], false);
        assert_eq!(saved["grand_comics_quota"], Value::Null);
    }

    #[sqlx::test]
    async fn a_comic_gets_its_people_with_their_roles(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        libraries(&app).await;
        let book = app.book(library, "CBZ", b"comic").await;
        let path = format!("/books/{book}");
        let edit = json!({ "type": "comic", "title": "Astérix le Gaulois",
            "identifiers": [{ "type": "isbn", "val": "9782014001143" }] });
        app.patch(&writer, &path, edit).await;
        let answer = app
            .post_json(
                &writer,
                &format!("{path}/proposals"),
                json!({ "source": "bnf", "language": "fr" }),
            )
            .await;
        let proposals = &answer["proposals"];
        let roles = json!({ "writer": ["René Goscinny"], "artist": ["Albert Uderzo"] });
        assert_eq!(proposals["roles"], roles);
        assert_eq!(
            proposals["authors"],
            json!(["René Goscinny", "Albert Uderzo"])
        );
        assert_eq!(proposals["series"], "Astérix");
        // What the comic says of its people is left alone.
        app.patch(
            &writer,
            &path,
            json!({ "roles": { "writer": ["Someone"] } }),
        )
        .await;
        let answer = app
            .post_json(
                &writer,
                &format!("{path}/proposals"),
                json!({ "source": "bnf", "language": "fr" }),
            )
            .await;
        assert!(answer["proposals"]["roles"].is_null());
    }

    #[sqlx::test]
    async fn batches_ask_the_library_of_the_language_first(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let asked = libraries(&app).await;
        let settings = Arc::new(Settings::new(pool.clone(), MASTER_KEY));
        let worker = crate::batches::Batches::new(pool, settings, Arc::default());
        for (title, languages, expected) in [
            ("L'étranger", json!(["fra"]), vec!["bnf"]),
            ("Unheard of", json!(["fra"]), vec!["bne", "bnf", "dnb"]),
            ("L'étranger", json!([]), vec!["bne", "bnf", "dnb"]),
        ] {
            let book = app.book(library, "PDF", Uuid::new_v4().as_bytes()).await;
            let edit = json!({ "title": title, "languages": languages });
            app.patch(&writer, &format!("/books/{book}"), edit).await;
            let request = json!({ "sources": ["bnf", "dnb", "bne"], "language": "fr",
                "books": [book] });
            app.post_json(&writer, &format!("/libraries/{library}/batches"), request)
                .await;
            asked.lock().unwrap().clear();
            while worker.next().await.unwrap() {}
            let asked: Vec<_> = asked.lock().unwrap().iter().map(|a| a.0.clone()).collect();
            let first = asked.first().cloned();
            let mut sorted = asked;
            sorted.sort();
            assert_eq!(sorted, expected, "{title} {languages}");
            if languages != json!([]) {
                assert_eq!(first.as_deref(), Some("bnf"));
            }
            let path = format!("/books/{book}/proposals");
            if expected.len() == 1 {
                let answers = app.get_json(&writer, &path).await["answers"].clone();
                // Those that were not asked have nothing to say.
                assert_eq!(answers.as_object().unwrap().len(), 1);
                assert_eq!(answers["bnf"]["proposals"]["publisher"], "Gallimard");
            }
        }
    }

    #[sqlx::test]
    async fn covers_come_through_the_server(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let reader = app.member(library, "read", true).await;
        let book = app.book(library, "PDF", b"1").await;
        let (public, _) = public_sources(&app).await;
        let covers = format!("/books/{book}/proposals/covers");

        let path = format!("{covers}/open_library/15158614");
        let (status, image) = app.get(&writer, &path).await;
        assert_eq!(status, StatusCode::OK);
        assert!(image.starts_with(&[0xFF, 0xD8, 0xFF]));
        let status = app.get(&reader, &path).await.0;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let asked = public.asked.lock().unwrap().len();
        for wrong in ["open_library/..%2Fx", "open_library/1a", "ai/1", "x/1"] {
            let status = app.get(&writer, &format!("{covers}/{wrong}")).await.0;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
        }
        assert_eq!(public.asked.lock().unwrap().len(), asked);
        let status = app
            .get(&writer, &format!("{covers}/open_library/1"))
            .await
            .0;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
