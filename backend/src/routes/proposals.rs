//! Proposals of metadata. Nothing is saved here: the user reviews them, and
//! saves those they accept like any other edit.
//!
//! Each source is asked on its own, so that one that fails or takes its time
//! does not hold the others back.

use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::edit::writable_book;
use super::AppState;
use crate::auth::AuthUser;
use crate::cover;
use crate::error::AppError;
use crate::sources::{self, valid_isbn, Facts, Lookup, Record, Source};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/books/:id/proposals", post(propose))
        .route("/books/:id/proposals/covers/:source/:cover", get(cover))
}

const MAX_SUMMARY_CHARS: usize = 5000;
const MAX_NAME_CHARS: usize = 200;
const MAX_TAGS: usize = 10;
/// Descriptions are rarely that long; the start says what the book is about.
const MAX_DESCRIPTION_CHARS: usize = 20_000;

#[derive(Deserialize)]
struct Request {
    /// One of the `sources` of the book.
    source: String,
    /// Language of what a model writes, as an ISO 639 code.
    language: String,
}

/// Values to choose from, under the names that `PATCH /books/{id}` takes. Those
/// without a proposal are absent.
#[derive(Default, Serialize)]
#[serde(default)]
struct Proposals {
    #[serde(skip_serializing_if = "Option::is_none")]
    comments: Option<String>,
    /// Only new ones.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    series: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    series_index: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    publisher: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pubdate: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    languages: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    isbn: Option<String>,
}

async fn propose(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(request): Json<Request>,
) -> Result<Json<Value>, AppError> {
    let library_id = writable_book(&state, &user, book_id).await?;
    let code = request.language.trim();
    if !matches!(code.len(), 2 | 3) || !code.bytes().all(|b| b.is_ascii_lowercase()) {
        return Err(AppError::BadRequest("langue invalide".to_string()));
    }
    let source = source(&state, &request.source).await?;

    let record = record(&state.pool, book_id).await?;
    tracing::info!(%book_id, user = %user.id, source = source.name(), "asking for metadata");
    let lookup = Lookup {
        pool: &state.pool,
        pace: &state.pace,
        record: &record,
        language: code,
    };
    let Some(found) = source.find(&lookup).await? else {
        return Ok(Json(
            json!({ "matched": null, "cover": null, "proposals": {} }),
        ));
    };
    // What the record says is only questioned by a source that has the same ISBN.
    let sure = found.matched.as_ref().is_some_and(|m| m.by_isbn);
    let proposals = check(&state.pool, library_id, &record, found.facts, sure).await?;
    Ok(Json(json!({
        "matched": found.matched,
        "cover": found.cover,
        "proposals": proposals,
    })))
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
    let image = match source.cover(&cover_id).await {
        Some(image) => tokio::task::spawn_blocking(move || cover::from_image(&image))
            .await
            .map_err(|e| AppError::Internal(e.to_string()))?,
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

async fn record(pool: &PgPool, book_id: Uuid) -> Result<Record, AppError> {
    let mut record: Record = sqlx::query_as(
        "SELECT b.title, b.isbn, b.comments AS description, \
         COALESCE((SELECT array_agg(a.name ORDER BY ba.position) FROM book_authors ba \
           JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id), '{}') AS authors, \
         (SELECT name FROM series s WHERE s.id = b.series_id) AS series, \
         (SELECT name FROM publishers p WHERE p.id = b.publisher_id) AS publisher, \
         to_char(b.pubdate AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS published, \
         COALESCE((SELECT array_agg(l.code ORDER BY bl.position) FROM book_languages bl \
           JOIN languages l ON l.id = bl.language_id WHERE bl.book_id = b.id), '{}') AS languages, \
         COALESCE((SELECT array_agg(t.name ORDER BY t.name) FROM book_tags bt \
           JOIN tags t ON t.id = bt.tag_id WHERE bt.book_id = b.id), '{}') AS tags \
         FROM books b WHERE b.id = $1",
    )
    .bind(book_id)
    .fetch_one(pool)
    .await?;
    record.description = record
        .description
        .map(|text| text.chars().take(MAX_DESCRIPTION_CHARS).collect());
    Ok(record)
}

/// Keeps what can be saved and would change something. Unless the source is
/// `sure` of the book, it only fills in what is missing, besides the summary.
async fn check(
    pool: &PgPool,
    library_id: Uuid,
    record: &Record,
    facts: Facts,
    sure: bool,
) -> Result<Proposals, AppError> {
    let text = |text: Option<String>, max: usize| {
        let text = text?.trim().to_string();
        // Models may write that they do not know instead of giving nothing.
        let nothing = ["", "null", "unknown", "n/a"].contains(&text.to_lowercase().as_str());
        (!nothing && text.chars().count() <= max).then_some(text)
    };
    // Whether a value would be another one, and not just another spelling.
    let new = |name: &str, current: &Option<String>| match current {
        Some(current) => sure && sources::plain(current) != sources::plain(name),
        None => true,
    };

    let mut proposals = Proposals {
        comments: text(facts.summary, MAX_SUMMARY_CHARS)
            .filter(|summary| record.description.as_ref() != Some(summary)),
        pubdate: facts
            .published
            .and_then(|date| sources::date(&date))
            .filter(|date| match &record.published {
                // A year alone does not question a whole date in this year.
                Some(current) => {
                    let known = date.trim_end_matches("-01");
                    sure && !current.starts_with(known)
                }
                None => true,
            }),
        languages: facts
            .language
            .and_then(|code| sources::language(&code))
            .filter(|code| {
                let mut current = record.languages.iter();
                let same = |c: &String| sources::language(c).as_ref() == Some(code);
                record.languages.is_empty() || sure && !current.any(same)
            })
            .into_iter()
            .collect(),
        isbn: facts
            .isbn
            .filter(|_| record.isbn.is_none())
            .and_then(|isbn| valid_isbn(&isbn)),
        ..Proposals::default()
    };
    let publisher = text(facts.publisher, MAX_NAME_CHARS);
    if let Some(publisher) = publisher.filter(|name| new(name, &record.publisher)) {
        proposals.publisher = Some(known(pool, "publishers", library_id, publisher).await?);
    }
    let series = text(facts.series, MAX_NAME_CHARS);
    if let Some(series) = series.filter(|name| new(name, &record.series)) {
        proposals.series = Some(known(pool, "series", library_id, series).await?);
        proposals.series_index = facts.series_number.filter(|n| *n >= 0.0);
    }
    let mut seen: Vec<String> = record.tags.iter().map(|t| t.to_lowercase()).collect();
    for tag in facts.tags {
        let tag = tag.trim();
        let length = tag.chars().count();
        if length == 0 || length > 60 || seen.contains(&tag.to_lowercase()) {
            continue;
        }
        seen.push(tag.to_lowercase());
        let tag = known(pool, "tags", library_id, tag.to_string()).await?;
        proposals.tags.push(tag);
        if proposals.tags.len() == MAX_TAGS {
            break;
        }
    }
    Ok(proposals)
}

/// The spelling that the library already uses for a name, if there is one.
async fn known(
    pool: &PgPool,
    table: &str,
    library_id: Uuid,
    name: String,
) -> Result<String, AppError> {
    let found: Option<String> = sqlx::query_scalar(&format!(
        "SELECT name FROM {table} WHERE library_id = $1 AND lower(name) = lower($2) \
         ORDER BY name = $2 DESC LIMIT 1"
    ))
    .bind(library_id)
    .bind(&name)
    .fetch_optional(pool)
    .await?;
    Ok(found.unwrap_or(name))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::http::{HeaderMap, StatusCode};

    use super::*;
    use crate::settings::{self, Settings};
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
            let rows: Vec<String> = sqlx::query_scalar(&query).fetch_all(pool).await.unwrap();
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
        let recipient = || async { app.get_json(&writer, &book).await["sources"][1].clone() };
        let expected = json!({ "id": "ai", "name": "claude-haiku-5-5", "server": "127.0.0.1" });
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
            json!({ "comments": "A second year.", "tags": ["Fantasy fiction"],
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
            json!({ "publisher": "Gallimard", "tags": ["Juvenile Fiction"] })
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
