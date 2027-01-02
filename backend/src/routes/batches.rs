//! Metadata for many books at once: starting batches, following them, and going
//! through what they found.

use axum::extract::{Path, State};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use super::edit::writable_book;
use super::proposals::is_language;
use super::AppState;
use crate::ai::{self, Usage};
use crate::allowance::{self, Limits};
use crate::audit;
use crate::auth::{self, AuthUser};
use crate::batches;
use crate::error::AppError;
use crate::filters::Scope;
use crate::proposals;
use crate::sources::Source;
use crate::words;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries/:id/batches", get(list).post(start))
        .route("/libraries/:id/batches/estimate", post(estimate))
        .route("/libraries/:id/review", get(queue))
        .route("/batches/:id", delete(discard))
        .route("/batches/:id/stop", post(stop))
        .route("/batches/:id/retry", post(retry))
        // Merged with the POST handler of `proposals`.
        .route("/books/:id/proposals", get(review).delete(reviewed))
}

const MAX_BOOKS: i64 = 10_000;
/// Books whose identifiers can be given one by one.
pub const MAX_CHOSEN: usize = 5000;
/// Batches are shown for this long after their last book was reviewed, and help
/// to estimate the next ones.
const KEPT_DAYS: i32 = 90;
/// What a model takes for a book, as long as it has not been measured: the
/// instructions with a short record, and an answer after some thinking.
const TYPICAL: Usage = Usage {
    input: 1200,
    output: 800,
};
/// Answers after which its own average is more reliable.
const ENOUGH_ANSWERS: i64 = 5;

/// Which books to ask about, among those of the filters in the address.
#[derive(Deserialize)]
struct Request {
    sources: Vec<String>,
    language: String,
    /// Only books that do not have this field.
    #[serde(default)]
    lacking: Option<Lacking>,
    /// Only these ones.
    #[serde(default)]
    books: Option<Vec<Uuid>>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Lacking {
    Authors,
    Comments,
    Cover,
    Isbn,
    Languages,
    Pubdate,
    Publisher,
    Tags,
}

impl Request {
    /// Adds the conditions on `books b`.
    fn push(&self, scope: &Scope, query: &mut QueryBuilder<Postgres>) {
        scope.push(query);
        if let Some(books) = &self.books {
            query.push(" AND b.id = ANY(").push_bind(books.clone());
            query.push(")");
        }
        if let Some(lacking) = self.lacking {
            query.push(match lacking {
                Lacking::Authors => {
                    " AND NOT EXISTS (SELECT FROM book_authors l WHERE l.book_id = b.id)"
                }
                Lacking::Comments => " AND NULLIF(b.comments, '') IS NULL",
                Lacking::Cover => " AND NOT b.has_cover",
                Lacking::Isbn => " AND NULLIF(b.isbn, '') IS NULL",
                Lacking::Languages => {
                    " AND NOT EXISTS (SELECT FROM book_languages l WHERE l.book_id = b.id)"
                }
                Lacking::Pubdate => " AND b.pubdate IS NULL",
                Lacking::Publisher => " AND b.publisher_id IS NULL",
                Lacking::Tags => " AND NOT EXISTS (SELECT FROM book_tags l WHERE l.book_id = b.id)",
            });
        }
    }

    /// The sources asked for, if all of them can be.
    async fn sources(&self, state: &AppState) -> Result<Vec<Source>, AppError> {
        if !is_language(&self.language) {
            return Err(AppError::rejected(
                "language_invalid",
                "not an ISO 639 code",
            ));
        }
        if self.books.as_ref().is_some_and(|b| b.len() > MAX_CHOSEN) {
            return Err(AppError::rejected("too_many_chosen", "too many books"));
        }
        let mut sources = Source::all(&state.settings).await?;
        sources.retain(|s| s.can_be_kept() && self.sources.iter().any(|id| id == s.id()));
        let known = |id: &String| sources.iter().any(|s| s.id() == id);
        if sources.is_empty() || !self.sources.iter().all(known) {
            return Err(AppError::Rejected(
                "source_not_configured",
                "a source is not set up, or cannot be asked about many books".to_string(),
            ));
        }
        Ok(sources)
    }
}

/// Books that already wait for an answer or for a review are left as they are.
const NOT_QUEUED: &str = " AND NOT EXISTS (SELECT FROM batch_books q \
     WHERE q.book_id = b.id AND q.state <> 'failed')";

/// What a batch would do, and roughly cost. Nothing is sent to any source.
async fn estimate(
    State(state): State<AppState>,
    user: AuthUser,
    scope: Scope,
    Json(request): Json<Request>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, scope.libraries[0]).await?;
    let sources = request.sources(&state).await?;

    let count = |condition: &'static str| {
        let mut query = QueryBuilder::new("SELECT count(*) FROM books b WHERE ");
        request.push(&scope, &mut query);
        query.push(condition);
        query
    };
    let all: i64 = count("")
        .build_query_scalar()
        .fetch_one(&state.pool)
        .await
        .map_err(words::error)?;
    let books: i64 = count(NOT_QUEUED)
        .build_query_scalar()
        .fetch_one(&state.pool)
        .await?;

    // A source with a limit only knows comics.
    let comics_in_a_day = sources.iter().find_map(Source::in_a_day);
    let comics: i64 = match comics_in_a_day {
        Some(_) => {
            let mut query = count(NOT_QUEUED);
            query.push(" AND b.kind IN ('comic', 'manga')");
            query.build_query_scalar().fetch_one(&state.pool).await?
        }
        None => 0,
    };

    let model = sources.iter().find(|source| source.id() == "ai");
    let mut cost = Value::Null;
    if let Some(model) = model.map(Source::name) {
        let measured: (i64, i64, i64) = sqlx::query_as(
            "SELECT COALESCE(sum(answers), 0)::bigint, COALESCE(sum(input_tokens), 0)::bigint, \
             COALESCE(sum(output_tokens), 0)::bigint FROM batches WHERE model = $1",
        )
        .bind(model)
        .fetch_one(&state.pool)
        .await?;
        let (answers, input, output) = measured;
        // Some servers do not tell what they use.
        let is_measured = answers >= ENOUGH_ANSWERS && input > 0;
        let usage = match is_measured {
            true => Usage {
                input: input * books / answers,
                output: output * books / answers,
            },
            false => Usage {
                input: TYPICAL.input * books,
                output: TYPICAL.output * books,
            },
        };
        let price = ai::price(&state.settings, model).await?;
        cost = json!({
            "model": model,
            "tokens": usage.input + usage.output,
            "dollars": price.map(|price| price.of(usage)),
            "measured": is_measured,
            // What the limits allow this month, or null.
            "left": allowance::left(&state.pool, Limits::load(&state.settings).await?, user.id)
                .await?,
        });
    }
    Ok(Json(json!({
        "books": books,
        "queued": all - books,
        "max": MAX_BOOKS,
        "cost": cost,
        // How long a source with a limit needs, null without one.
        "comics": comics_in_a_day.map(|in_a_day| json!({
            "books": comics,
            "in_a_day": in_a_day,
        })),
    })))
}

async fn start(
    State(state): State<AppState>,
    user: AuthUser,
    scope: Scope,
    Json(request): Json<Request>,
) -> Result<Json<Value>, AppError> {
    let library = scope.libraries[0];
    auth::ensure_library_write(&state.pool, &user, library).await?;
    let sources = request.sources(&state).await?;
    let ids: Vec<&str> = sources.iter().map(Source::id).collect();
    if ids.contains(&"ai") {
        let limits = Limits::load(&state.settings).await?;
        allowance::ensure_some_left(&state.pool, limits, user.id).await?;
    }
    audit::detail("sources", ids.clone());

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "DELETE FROM batches b WHERE created_at < now() - make_interval(days => $1) \
         AND NOT EXISTS (SELECT FROM batch_books q WHERE q.batch_id = b.id)",
    )
    .bind(KEPT_DAYS)
    .execute(&mut *tx)
    .await?;
    let model = sources.iter().find(|source| source.id() == "ai");
    let batch: Uuid = sqlx::query_scalar(
        "INSERT INTO batches (library_id, started_by, sources, language, model, books) \
         VALUES ($1, $2, $3, $4, $5, 0) RETURNING id",
    )
    .bind(library)
    .bind(user.id)
    .bind(&ids)
    .bind(&request.language)
    .bind(model.map(Source::name))
    .fetch_one(&mut *tx)
    .await?;

    // The books that failed leave their former batch.
    let mut query = QueryBuilder::new(
        "WITH taken AS (SELECT q.batch_id FROM batch_books q JOIN books b ON b.id = q.book_id \
         WHERE q.state = 'failed' AND ",
    );
    request.push(&scope, &mut query);
    query.push(
        " FOR UPDATE OF q) UPDATE batches SET books = batches.books - t.books FROM \
         (SELECT batch_id, count(*)::int AS books FROM taken GROUP BY batch_id) t \
         WHERE id = t.batch_id",
    );
    let left = query.build().execute(&mut *tx).await;
    left.map_err(words::error)?;

    // Books of the same author and series are reviewed one after the other.
    let mut query =
        QueryBuilder::new("INSERT INTO batch_books (book_id, batch_id, position) SELECT b.id, ");
    query.push_bind(batch).push(
        ", row_number() OVER (ORDER BY lower(b.author_sort), b.series_id, b.series_index, \
         lower(COALESCE(b.title_sort, b.title)), b.id) FROM books b WHERE ",
    );
    request.push(&scope, &mut query);
    query.push(NOT_QUEUED);
    query.push(
        " ON CONFLICT (book_id) DO UPDATE SET batch_id = EXCLUDED.batch_id, \
         position = EXCLUDED.position, state = 'waiting', answers = '{}', tries = 0, \
         limited = false \
         WHERE batch_books.state = 'failed'",
    );
    let books = query.build().execute(&mut *tx).await;
    let books = books.map_err(words::error)?.rows_affected() as i64;
    if books == 0 || books > MAX_BOOKS {
        return Err(match books {
            0 => AppError::Rejected("batch_empty", "no book to ask about".to_string()),
            _ => AppError::RejectedWith(
                "batch_too_big",
                format!("more than {MAX_BOOKS} books"),
                json!({ "max": MAX_BOOKS }),
            ),
        });
    }
    sqlx::query("UPDATE batches SET books = $2 WHERE id = $1")
        .bind(batch)
        .bind(books as i32)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    audit::detail("books", books);
    Ok(Json(json!({ "id": batch, "books": books })))
}

#[derive(Serialize, sqlx::FromRow)]
struct Batch {
    id: Uuid,
    started_by: Option<String>,
    created_at: String,
    sources: Vec<String>,
    model: Option<String>,
    books: i32,
    waiting: i64,
    ready: i64,
    failed: i64,
    nothing: i32,
    stopped: bool,
    problem: Option<String>,
    #[serde(skip)]
    input_tokens: i64,
    #[serde(skip)]
    output_tokens: i64,
    #[sqlx(skip)]
    tokens: i64,
    /// Spent so far, if the price of the model is known.
    #[sqlx(skip)]
    dollars: Option<f64>,
}

async fn list(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, library).await?;
    let mut batches: Vec<Batch> = sqlx::query_as(
        "SELECT b.id, u.name AS started_by, \
         to_char(b.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created_at, \
         b.sources, b.model, b.books - q.trashed AS books, b.nothing, b.stopped, b.problem, \
         b.input_tokens, b.output_tokens, q.waiting, q.ready, q.failed \
         FROM batches b LEFT JOIN users u ON u.id = b.started_by \
         CROSS JOIN LATERAL (SELECT count(*) FILTER (WHERE q.state = 'waiting') AS waiting, \
           count(*) FILTER (WHERE q.state = 'ready') AS ready, \
           count(*) FILTER (WHERE q.state = 'failed') AS failed, \
           count(*) FILTER (WHERE q.state IS NULL)::int AS trashed \
           FROM (SELECT q.batch_id, CASE WHEN k.deleted_at IS NULL THEN q.state END AS state \
             FROM batch_books q JOIN books k ON k.id = q.book_id) q \
           WHERE q.batch_id = b.id) q \
         WHERE b.library_id = $1 ORDER BY b.created_at DESC LIMIT 20",
    )
    .bind(library)
    .fetch_all(&state.pool)
    .await?;
    for batch in &mut batches {
        let usage = Usage {
            input: batch.input_tokens,
            output: batch.output_tokens,
        };
        batch.tokens = usage.input + usage.output;
        if let Some(model) = &batch.model {
            let price = ai::price(&state.settings, model).await?;
            batch.dollars = price.map(|price| price.of(usage));
        }
    }
    // Those of older batches too.
    let ready: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM batch_books q JOIN batches b ON b.id = q.batch_id \
         JOIN books k ON k.id = q.book_id \
         WHERE b.library_id = $1 AND q.state = 'ready' AND k.deleted_at IS NULL",
    )
    .bind(library)
    .fetch_one(&state.pool)
    .await?;
    let sources = Source::all(&state.settings).await?;
    let sources: Vec<Value> = sources
        .iter()
        .filter(|source| source.can_be_kept())
        .map(Source::describe)
        .collect();
    Ok(Json(
        json!({ "batches": batches, "ready": ready, "sources": sources }),
    ))
}

/// The library of a batch, if the user can change it.
async fn writable_batch(state: &AppState, user: &AuthUser, id: Uuid) -> Result<Uuid, AppError> {
    let library: Option<Uuid> = sqlx::query_scalar("SELECT library_id FROM batches WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?;
    let library = library.ok_or_else(|| AppError::rejected("batch_not_found", "no such batch"))?;
    audit::library(library);
    auth::ensure_library_write(&state.pool, user, library).await?;
    Ok(library)
}

/// Gives up the books that wait for an answer. What was found can be reviewed.
async fn stop(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    writable_batch(&state, &user, id).await?;
    let mut tx = state.pool.begin().await?;
    let given_up = sqlx::query("DELETE FROM batch_books WHERE batch_id = $1 AND state = 'waiting'")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected() as i32;
    sqlx::query(
        "UPDATE batches SET stopped = true, books = books - $2, problem = NULL, \
         resume_at = NULL, failures = 0 WHERE id = $1",
    )
    .bind(id)
    .bind(given_up)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    audit::detail("books", given_up);
    Ok(Json(json!({ "books": given_up })))
}

/// Asks again about the books for which no source answered, and at once if the
/// batch was waiting.
async fn retry(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    writable_batch(&state, &user, id).await?;
    let mut tx = state.pool.begin().await?;
    let books = sqlx::query(
        "UPDATE batch_books SET state = 'waiting', answers = '{}', tries = 0 \
         WHERE batch_id = $1 AND state = 'failed'",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    sqlx::query(
        "UPDATE batches SET problem = NULL, resume_at = NULL, failures = 0, \
         stopped = stopped AND $2 = 0 WHERE id = $1",
    )
    .bind(id)
    .bind(books as i64)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    audit::detail("books", books);
    Ok(Json(json!({ "books": books })))
}

/// Forgets a batch, with what it found and nobody reviewed.
async fn discard(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    writable_batch(&state, &user, id).await?;
    let mut tx = state.pool.begin().await?;
    let books = sqlx::query("DELETE FROM batch_books WHERE batch_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    // Without books, it only serves to estimate the next ones.
    sqlx::query(
        "UPDATE batches SET stopped = true, books = 0, nothing = 0, problem = NULL WHERE id = $1",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    audit::detail("books", books);
    Ok(Json(json!({ "books": books })))
}

#[derive(Serialize, sqlx::FromRow)]
struct Waiting {
    id: Uuid,
    title: String,
}

/// The first books to review.
async fn queue(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, library).await?;
    let books: Vec<Waiting> = sqlx::query_as(
        "SELECT k.id, k.title FROM batch_books q JOIN batches b ON b.id = q.batch_id \
         JOIN books k ON k.id = q.book_id \
         WHERE b.library_id = $1 AND q.state = 'ready' AND k.deleted_at IS NULL \
         ORDER BY b.created_at, b.id, q.position LIMIT 500",
    )
    .bind(library)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!({ "books": books })))
}

/// What a batch found for a book.
async fn review(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let library = writable_book(&state, &user, book).await?;
    let found: Option<(String, Option<String>, bool)> = sqlx::query_as(
        "SELECT q.answers, b.model, k.has_cover FROM batch_books q \
         JOIN batches b ON b.id = q.batch_id JOIN books k ON k.id = q.book_id \
         WHERE q.book_id = $1 AND q.state = 'ready'",
    )
    .bind(book)
    .fetch_optional(&state.pool)
    .await?;
    let Some((answers, model, has_cover)) = found else {
        return Ok(Json(json!({ "answers": {}, "model": null })));
    };
    let answers: Map<String, Value> = serde_json::from_str(&answers)
        .map_err(|e| AppError::Internal(format!("kept answers: {e}")))?;
    let record = proposals::record(&state.pool, book).await?;
    let answers = batches::review(&state.pool, library, &record, has_cover, &answers).await?;
    Ok(Json(json!({ "answers": answers, "model": model })))
}

/// Someone has looked at what was found, and saved what they wanted.
async fn reviewed(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    writable_book(&state, &user, book).await?;
    sqlx::query("DELETE FROM batch_books WHERE book_id = $1 AND state = 'ready'")
        .bind(book)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "status": "ok" })))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::http::{StatusCode, Uri};
    use axum::response::{IntoResponse, Response};
    use sqlx::PgPool;

    use super::*;
    use crate::batches::Batches;
    use crate::settings::{self, Settings};
    use crate::test_support::{TestApp, Token, MASTER_KEY};

    /// A server that plays both the model and Open Library.
    #[derive(Default)]
    struct Fake {
        /// Titles that the model was asked about, and searches.
        asked: Vec<String>,
        /// Status of the answers of the model, if it is not 200.
        down: Option<u16>,
        properties: Vec<String>,
    }
    type Shared = Arc<Mutex<Fake>>;

    async fn model(State(fake): State<Shared>, Json(body): Json<Value>) -> Response {
        let mut fake = fake.lock().unwrap();
        if let Some(status) = fake.down {
            return StatusCode::from_u16(status).unwrap().into_response();
        }
        let question = body["messages"][1]["content"].as_str().unwrap();
        let record: Value = serde_json::from_str(question).unwrap();
        let title = record["record"]["title"].as_str().unwrap();
        fake.asked.push(title.to_string());
        let schema = &body["response_format"]["json_schema"]["schema"]["properties"];
        fake.properties = schema.as_object().unwrap().keys().cloned().collect();
        let content = json!({
            "summary": format!("About {title}."),
            "tags": if title == "Empty" { vec![] } else { vec!["science fiction"] },
            "authors": ["VERNE, Jules"],
        });
        let content = match title {
            "Empty" => json!({ "summary": null, "tags": [] }).to_string(),
            "Broken" => "?".to_string(),
            _ => content.to_string(),
        };
        Json(json!({
            "choices": [{ "finish_reason": "stop", "message": { "content": content } }],
            "usage": { "prompt_tokens": 1000, "completion_tokens": 100 },
        }))
        .into_response()
    }

    async fn library(State(fake): State<Shared>, uri: Uri) -> Json<Value> {
        fake.lock().unwrap().asked.push(uri.path().to_string());
        Json(json!({ "numFound": 0, "docs": [] }))
    }

    struct Setting {
        app: TestApp,
        library: Uuid,
        writer: Token,
        fake: Shared,
        settings: Arc<Settings>,
        worker: Batches,
    }

    impl Setting {
        async fn new(pool: PgPool) -> Self {
            let app = TestApp::new(pool.clone());
            let library_id = app.library().await;
            let writer = app.member(library_id, "read_write", false).await;
            let fake = Shared::default();
            let router = Router::new()
                .route("/chat/completions", post(model))
                .fallback(library)
                .with_state(fake.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            let settings = Arc::new(Settings::new(pool.clone(), MASTER_KEY));
            for (key, value) in [
                (settings::AI_PROVIDER, "openai"),
                (settings::OPENAI_URL, &url),
                (settings::OPENAI_MODEL, "small"),
                (settings::OPEN_LIBRARY_URL, &url),
            ] {
                settings.set_text(key, Some(value)).await.unwrap();
            }
            let worker = Batches::new(pool, settings.clone(), Arc::default());
            Self {
                app,
                library: library_id,
                writer,
                fake,
                settings,
                worker,
            }
        }

        async fn book(&self, edit: Value) -> Uuid {
            let content = Uuid::new_v4();
            let book = self.app.book(self.library, "PDF", content.as_bytes()).await;
            self.app
                .patch(&self.writer, &format!("/books/{book}"), edit)
                .await;
            book
        }

        fn path(&self, rest: &str) -> String {
            format!("/libraries/{}/{rest}", self.library)
        }

        async fn work(&self) {
            for _ in 0..20 {
                if !self.worker.next().await.unwrap() {
                    return;
                }
            }
            panic!("it does not end");
        }

        async fn batch(&self) -> Value {
            let answer = self.app.get_json(&self.writer, &self.path("batches")).await;
            answer["batches"][0].clone()
        }

        /// All that batches must not change.
        async fn books(&self) -> Vec<String> {
            let mut all = Vec::new();
            for table in ["books", "tags", "book_tags", "authors", "book_authors"] {
                let query = format!("SELECT t::text FROM {table} t ORDER BY 1");
                let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
                    .fetch_all(&self.app.pool)
                    .await
                    .unwrap();
                all.extend(rows);
            }
            all
        }
    }

    #[sqlx::test]
    async fn comics_wait_for_the_limit_of_their_database(pool: PgPool) {
        let s = Setting::new(pool).await;
        let (app, writer) = (&s.app, &s.writer);
        let (comics, url) = crate::sources::grand_comics::tests::Fake::start().await;
        let address = settings::GRAND_COMICS_URL;
        s.settings.set_text(address, Some(&url)).await.unwrap();
        for _ in 0..6 {
            let comic = json!({ "type": "comic", "title": "Blacksad", "series": "Blacksad",
                "series_index": 1, "languages": ["fra"] });
            s.book(comic).await;
        }
        s.book(json!({ "title": "Zadig" })).await;
        let request = json!({ "sources": ["grand_comics"], "language": "fr" });
        let estimate = s.path("batches/estimate");
        let answer = app.post_json(writer, &estimate, request.clone()).await;
        assert_eq!(answer["comics"], json!({ "books": 6, "in_a_day": 120 }));

        sqlx::query(
            "INSERT INTO source_requests (access) \
             SELECT 'grand_comics' FROM generate_series(1, 20)",
        )
        .execute(&app.pool)
        .await
        .unwrap();
        app.post_json(writer, &s.path("batches"), request).await;
        s.work().await;
        // The book does not wait behind the comics.
        let batch = s.batch().await;
        assert_eq!(batch["problem"], "source_limit");
        assert_eq!(
            (&batch["waiting"], &batch["nothing"]),
            (&json!(6), &json!(1))
        );
        assert!(comics.asked().is_empty());

        for query in [
            "UPDATE source_requests SET at = at - interval '2 hours'",
            "UPDATE batches SET resume_at = now()",
        ] {
            sqlx::query(query).execute(&app.pool).await.unwrap();
        }
        s.work().await;
        let batch = s.batch().await;
        assert_eq!((&batch["ready"], &batch["failed"]), (&json!(6), &json!(0)));
        // What was found for the first one served for the others.
        assert_eq!(comics.asked().len(), 3);
    }

    #[sqlx::test]
    async fn the_ai_stops_at_the_limit(pool: PgPool) {
        let s = Setting::new(pool).await;
        let (app, writer) = (&s.app, &s.writer);
        let mut books = Vec::new();
        for title in ["One", "Two", "Three", "Four", "Five"] {
            books.push(s.book(json!({ "title": title })).await);
        }
        let limit = async |user: i64| {
            let limits = Limits {
                user: Some(user),
                server: None,
            };
            limits.save(&s.settings).await.unwrap();
        };
        // Each question sets about 17,000 tokens aside, and takes 1,100.
        limit(20_000).await;
        let request = json!({ "sources": ["ai"], "language": "fr" });
        app.post_json(writer, &s.path("batches"), request.clone())
            .await;
        for _ in 0..5 {
            s.worker.next().await.unwrap();
            sqlx::query("UPDATE batches SET resume_at = NULL")
                .execute(&app.pool)
                .await
                .unwrap();
        }
        let asked = s.fake.lock().unwrap().asked.len();
        assert!((1..5).contains(&asked), "{asked}");
        let batch = s.batch().await;
        assert_eq!(batch["problem"], "ai_limit");
        // The books are not at fault: they still wait.
        assert_eq!(batch["waiting"], 5 - asked);
        assert_eq!(batch["failed"], 0);

        // Neither a question about one book nor giving the batch up helps.
        let path = format!("/books/{}/proposals", books[4]);
        let one = json!({ "source": "ai", "language": "fr" });
        limit(1000).await;
        let (status, answer) = app.post_any(writer, &path, one.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(answer["code"], "ai_limit");
        let id = batch["id"].as_str().unwrap();
        app.delete(writer, &format!("/batches/{id}")).await;
        let (_, answer) = app
            .post_any(writer, &s.path("batches"), request.clone())
            .await;
        assert_eq!(answer["code"], "ai_limit");
        assert_eq!(s.fake.lock().unwrap().asked.len(), asked);

        // Others have their own limit, and a higher one applies at once.
        limit(100_000).await;
        let estimate = app
            .post_json(writer, &s.path("batches/estimate"), request)
            .await;
        assert_eq!(estimate["cost"]["left"], 100_000 - 1100 * asked as i64);
        assert_eq!(app.post(writer, &path, one).await, StatusCode::OK);
    }

    #[sqlx::test]
    async fn batches_only_write_what_someone_accepts(pool: PgPool) {
        let s = Setting::new(pool).await;
        let (app, writer) = (&s.app, &s.writer);
        let first = s.book(json!({ "title": "First" })).await;
        let second = s
            .book(json!({ "title": "Second", "comments": "Known.", "authors": ["Jules Verne"] }))
            .await;
        s.book(json!({ "title": "Empty", "comments": "x" })).await;
        let tagged = json!({ "title": "Tagged", "tags": ["Other"] });
        s.book(tagged).await;
        let request =
            json!({ "sources": ["ai", "open_library"], "language": "fr", "lacking": "tags" });

        // Nothing is asked to show what it would cost.
        let path = s.path("batches/estimate");
        let answer = app.post_json(writer, &path, request.clone()).await;
        assert_eq!(
            (&answer["books"], &answer["queued"]),
            (&json!(3), &json!(0))
        );
        assert_eq!(answer["cost"]["dollars"], Value::Null);
        let price = ai::Price {
            input: 1.0,
            output: 10.0,
        };
        ai::set_price(&s.settings, "small", Some(price))
            .await
            .unwrap();
        let answer = app.post_json(writer, &path, request.clone()).await;
        assert_eq!(
            answer["cost"],
            json!({ "model": "small", "tokens": 6000, "dollars": 0.0276, "measured": false, "left": 2_000_000 })
        );
        assert!(s.fake.lock().unwrap().asked.is_empty());

        let before = s.books().await;
        let started = app
            .post_json(writer, &s.path("batches"), request.clone())
            .await;
        assert_eq!(started["books"], 3);
        s.work().await;
        assert_eq!(s.books().await, before);
        let batch = s.batch().await;
        for (name, value) in [
            ("books", json!(3)),
            ("waiting", json!(0)),
            ("ready", json!(2)),
            ("nothing", json!(1)),
            ("tokens", json!(3300)),
            ("dollars", json!(0.006)),
        ] {
            assert_eq!(batch[name], value, "{name}");
        }

        // Books that wait for a review are not asked about again.
        let answer = app.post_json(writer, &path, request.clone()).await;
        assert_eq!(
            (&answer["books"], &answer["queued"]),
            (&json!(1), &json!(2))
        );

        let queue = app.get_json(writer, &s.path("review")).await;
        assert_eq!(queue["books"].as_array().unwrap().len(), 2);
        let proposals = format!("/books/{first}/proposals");
        let answer = app.get_json(writer, &proposals).await;
        assert_eq!(answer["model"], "small");
        // The author is written as the library does.
        assert_eq!(
            answer["answers"]["ai"]["proposals"],
            json!({ "authors": ["Jules Verne"], "comments": "About First.", "tags": ["science fiction"] })
        );
        assert_eq!(answer["answers"]["open_library"]["matched"], Value::Null);
        // A spelling accepted for a book counts for the next ones.
        let edit = json!({ "tags": ["Science-fiction"] });
        app.patch(writer, &format!("/books/{first}"), edit).await;
        app.delete(writer, &proposals).await;
        let answer = app
            .get_json(writer, &format!("/books/{second}/proposals"))
            .await;
        assert_eq!(
            answer["answers"]["ai"]["proposals"],
            json!({ "tags": ["Science-fiction"] })
        );
        let queue = app.get_json(writer, &s.path("review")).await;
        assert_eq!(queue["books"], json!([{ "id": second, "title": "Second" }]));

        // Readers, and members of other libraries, have no part in this.
        let reader = app.member(s.library, "read", true).await;
        let stranger = app.user().await;
        let id = batch["id"].as_str().unwrap();
        for who in [&reader, &stranger] {
            for path in [&s.path("batches"), &s.path("review"), &proposals] {
                assert_eq!(app.get(who, path).await.0, StatusCode::FORBIDDEN, "{path}");
            }
            for path in [&s.path("batches"), &path, &format!("/batches/{id}/stop")] {
                let status = app.post(who, path, request.clone()).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
            }
            let status = app.delete(who, &format!("/batches/{id}")).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        app.delete(writer, &format!("/batches/{id}")).await;
        let queue = app.get_json(writer, &s.path("review")).await;
        assert_eq!(queue["books"], json!([]));
    }

    #[sqlx::test]
    async fn a_book_that_fails_does_not_lose_the_answers_of_the_others(pool: PgPool) {
        let s = Setting::new(pool).await;
        for title in ["One", "Two", "Three"] {
            s.book(json!({ "title": title })).await;
        }
        let request = json!({ "sources": ["open_library"], "language": "fr" });
        s.app
            .post_json(&s.writer, &s.path("batches"), request)
            .await;
        // Nobody can read this one.
        let wrong = "UPDATE batch_books SET answers = '{\"open_library\": 5}' WHERE position = \
             (SELECT min(position) FROM batch_books)";
        sqlx::query(wrong).execute(&s.app.pool).await.unwrap();
        s.work().await;
        let batch = s.batch().await;
        assert_eq!(
            (&batch["waiting"], &batch["failed"]),
            (&json!(1), &json!(0))
        );
        // It is not tried for ever.
        for _ in 0..5 {
            sqlx::query("UPDATE batches SET resume_at = NULL")
                .execute(&s.app.pool)
                .await
                .unwrap();
            s.work().await;
        }
        let batch = s.batch().await;
        assert_eq!(
            (&batch["waiting"], &batch["failed"]),
            (&json!(0), &json!(1))
        );
    }

    #[sqlx::test]
    async fn batches_wait_stop_and_start_again(pool: PgPool) {
        let s = Setting::new(pool).await;
        let (app, writer) = (&s.app, &s.writer);
        let mut books = Vec::new();
        for title in ["A", "B", "Broken", "D", "E"] {
            books.push(s.book(json!({ "title": title, "comments": "x" })).await);
        }
        let start = |sources: Value, books: &[Uuid]| {
            let request = json!({ "sources": sources, "language": "fr", "books": books });
            let path = s.path("batches");
            async move { app.post_any(writer, &path, request).await }
        };
        for (sources, code) in [
            (json!([]), "source_not_configured"),
            (json!(["google_books"]), "source_not_configured"),
        ] {
            assert_eq!(start(sources, &books).await.1["code"], code);
        }
        assert_eq!(start(json!(["ai"]), &[]).await.1["code"], "batch_empty");

        // The model is out of order: Open Library is only asked once, and the
        // batch waits.
        s.fake.lock().unwrap().down = Some(503);
        let (_, answer) = start(json!(["ai", "open_library"]), &books[..4]).await;
        let id = answer["id"].as_str().unwrap().to_string();
        assert_eq!(answer["books"], 4);
        s.work().await;
        let batch = s.batch().await;
        assert_eq!(
            (&batch["problem"], &batch["waiting"]),
            (&json!("ai_busy"), &json!(4))
        );
        assert_eq!(s.fake.lock().unwrap().asked.len(), 3);

        // Another batch goes on in the meantime, but not with the same books.
        let (_, answer) = start(json!(["open_library"]), &books).await;
        assert_eq!(answer["books"], 1);
        s.work().await;
        assert_eq!(s.batch().await["nothing"], 1);

        s.fake.lock().unwrap().down = None;
        let again = |what: &str| format!("/batches/{id}/{what}");
        let answer = app.post_json(writer, &again("retry"), json!({})).await;
        assert_eq!(answer["books"], 0);
        s.work().await;
        let fake = std::mem::take(&mut s.fake.lock().unwrap().asked);
        // Two answers that cannot be read, since it is asked twice.
        assert_eq!(fake.iter().filter(|a| *a == "Broken").count(), 2);
        assert_eq!(fake.iter().filter(|a| a.starts_with('/')).count(), 5);
        // The description is there: it is not asked for.
        let properties = s.fake.lock().unwrap().properties.clone();
        assert!(
            !properties.contains(&"summary".to_string()),
            "{properties:?}"
        );

        // Broken has the answer of Open Library, which is that it has nothing.
        let list = app.get_json(writer, &s.path("batches")).await;
        let batch = &list["batches"][1];
        let counts = |b: &Value| [&b["ready"], &b["failed"], &b["nothing"]].map(|n| n.as_i64());
        assert_eq!(counts(batch), [Some(3), Some(0), Some(1)]);

        // Alone, the model fails for good, and can be asked again.
        let (_, answer) = start(json!(["ai"]), &books[2..3]).await;
        s.work().await;
        assert_eq!(counts(&s.batch().await), [Some(0), Some(1), Some(0)]);
        let retry = format!("/batches/{}/retry", answer["id"].as_str().unwrap());
        assert_eq!(app.post_json(writer, &retry, json!({})).await["books"], 1);
        assert_eq!(s.batch().await["waiting"], 1);

        let stop = retry.replace("retry", "stop");
        assert_eq!(app.post_json(writer, &stop, json!({})).await["books"], 1);
        s.fake.lock().unwrap().asked.clear();
        s.work().await;
        assert!(s.fake.lock().unwrap().asked.is_empty());
        let batch = s.batch().await;
        assert_eq!(
            (&batch["stopped"], &batch["waiting"]),
            (&json!(true), &json!(0))
        );

        // A source that is taken away stops the work, not the server.
        let (_, answer) = start(json!(["open_library"]), &books[2..3]).await;
        assert_eq!(answer["books"], 1);
        let settings = &s.settings;
        settings
            .set_bool(settings::OPEN_LIBRARY, false)
            .await
            .unwrap();
        s.work().await;
        assert_eq!(s.batch().await["problem"], "source_not_configured");

        // Books in the trash are left alone.
        let trash = format!("/books/{}/trash", books[2]);
        app.post(writer, &trash, json!({})).await;
        app.post_json(
            writer,
            &format!("/batches/{}/retry", answer["id"].as_str().unwrap()),
            json!({}),
        )
        .await;
        s.work().await;
        let batch = s.batch().await;
        assert_eq!(
            (&batch["problem"], &batch["waiting"]),
            (&Value::Null, &json!(0))
        );
    }

    #[sqlx::test]
    async fn batches_count_the_books_that_they_have(pool: PgPool) {
        let s = Setting::new(pool).await;
        let (app, writer) = (&s.app, &s.writer);
        let admin = app.member(s.library, "admin", false).await;
        let mut books = Vec::new();
        for title in ["Broken", "A", "B", "C"] {
            books.push(s.book(json!({ "title": title, "comments": "x" })).await);
        }
        let start = |books: &[Uuid]| {
            let request = json!({ "sources": ["ai"], "language": "fr", "books": books });
            let path = s.path("batches");
            async move { app.post_json(writer, &path, request).await }
        };
        start(&books).await;
        s.work().await;
        let batch = s.batch().await;
        assert_eq!(
            (&batch["books"], &batch["ready"], &batch["failed"]),
            (&json!(4), &json!(3), &json!(1))
        );

        // A book that failed goes to the next one.
        assert_eq!(start(&books[..1]).await["books"], 1);
        s.work().await;
        let list = app.get_json(writer, &s.path("batches")).await;
        assert_eq!(list["batches"][1]["books"], 3);

        // So do those that leave for the trash, for good or not.
        for (book, books_left) in [(books[1], 2), (books[2], 1)] {
            let path = format!("/books/{book}");
            app.post(writer, &format!("{path}/trash"), json!({})).await;
            let list = app.get_json(writer, &s.path("batches")).await;
            assert_eq!(list["batches"][1]["books"], books_left);
            assert_eq!(app.delete(&admin, &path).await, StatusCode::OK);
            let list = app.get_json(writer, &s.path("batches")).await;
            assert_eq!(list["batches"][1]["books"], books_left);
        }

        // Those of old requests, which are not shown, are still to review.
        sqlx::query(
            "INSERT INTO batches (library_id, sources, language, books, created_at) \
             SELECT library_id, sources, language, 0, now() + n * interval '1 second' \
             FROM batches, generate_series(1, 20) n",
        )
        .execute(&app.pool)
        .await
        .unwrap();
        let list = app.get_json(writer, &s.path("batches")).await;
        assert_eq!(list["batches"].as_array().unwrap().len(), 20);
        assert_eq!(list["ready"], 1);
    }

    #[sqlx::test]
    async fn what_cannot_be_kept_does_not_hold_the_others(pool: PgPool) {
        let s = Setting::new(pool).await;
        let (app, writer) = (&s.app, &s.writer);
        for title in ["A", "Bad", "C"] {
            s.book(json!({ "title": title, "comments": "x" })).await;
        }
        // Nothing can be saved about this one.
        let bad: Uuid = sqlx::query_scalar("SELECT id FROM books WHERE title = 'Bad'")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        let check =
            format!("ALTER TABLE batch_books ADD CHECK (book_id <> '{bad}' OR state <> 'ready')");
        sqlx::query(sqlx::AssertSqlSafe(check))
            .execute(&app.pool)
            .await
            .unwrap();
        let request = json!({ "sources": ["ai"], "language": "fr" });
        app.post_json(writer, &s.path("batches"), request).await;
        for _ in 0..10 {
            s.work().await;
            sqlx::query("UPDATE batches SET resume_at = NULL")
                .execute(&app.pool)
                .await
                .unwrap();
        }
        let batch = s.batch().await;
        let counts = ["ready", "failed", "waiting"].map(|name| batch[name].clone());
        assert_eq!(counts, [json!(2), json!(1), json!(0)]);
    }

    #[sqlx::test]
    async fn a_date_that_is_none_is_told(pool: PgPool) {
        let s = Setting::new(pool).await;
        s.book(json!({ "title": "First" })).await;
        let request = json!({ "sources": ["open_library"], "language": "fr" });
        let path = s.path("batches?added_from=soon");
        let (status, answer) = s.app.post_any(&s.writer, &path, request).await;
        assert_eq!(
            (status, &answer["code"]),
            (StatusCode::BAD_REQUEST, &json!("date_invalid"))
        );
    }
}
