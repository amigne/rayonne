//! Cleaning of the files of a library, started and followed by its owners.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::AssertSqlSafe;
use uuid::Uuid;

use super::batches::MAX_CHOSEN;
use super::AppState;
use crate::audit;
use crate::auth::{self, AuthUser};
use crate::clean::log::{Kind, Log};
use crate::error::AppError;
use crate::issues::ISSUE;
use crate::kind::Kind as BookKind;

/// Files of the log in one answer.
const PAGE: i64 = 20;
/// Decisions about one file, unless all are asked for.
const FIRST: usize = 100;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries/:id/cleaning", get(progress).post(start))
        .route("/libraries/:id/cleaning/stop", post(stop))
        .route("/libraries/:id/cleaning/log", get(log))
}

#[derive(sqlx::FromRow)]
struct Progress {
    started_by: Option<String>,
    started_at: String,
    ended_at: Option<String>,
    stopped: bool,
    simulation: bool,
    files: i64,
    waiting: i64,
    cleaned: i64,
    unchanged: i64,
    failed: i64,
    given_up: i64,
    saved: i64,
}

/// The last cleaning that someone started, and how many files wait by themselves.
async fn progress(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let run: Option<Progress> = sqlx::query_as(
        "SELECT (SELECT u.name FROM users u \
           WHERE u.id = c.started_by) AS started_by, \
         to_char(c.started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS started_at, \
         to_char(c.ended_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS ended_at, \
         c.stopped, c.simulation, count(q.*) AS files, \
         count(q.*) FILTER (WHERE q.result IS NULL) AS waiting, \
         count(*) FILTER (WHERE q.result = 'cleaned') AS cleaned, \
         count(*) FILTER (WHERE q.result = 'unchanged') AS unchanged, \
         count(*) FILTER (WHERE q.result IN ('unavailable', 'interrupted')) AS failed, \
         count(*) FILTER (WHERE q.result = 'stopped') AS given_up, \
         COALESCE(sum(q.saved), 0)::bigint AS saved \
         FROM cleanings c LEFT JOIN cleaning_files q ON q.library_id = c.library_id \
         WHERE c.library_id = $1 GROUP BY c.library_id",
    )
    .bind(library_id)
    .fetch_optional(&state.pool)
    .await?;
    let new: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM book_formats f JOIN books b ON b.id = f.book_id \
         WHERE b.library_id = $1 AND f.object_key IS NOT NULL \
         AND f.clean_key IS DISTINCT FROM f.object_key AND f.format IN ('EPUB', 'CBZ')",
    )
    .bind(library_id)
    .fetch_one(&state.pool)
    .await?;
    Ok(Json(json!({
        "new": new,
        "run": run.map(|run| json!({
            "started_by": run.started_by,
            "started_at": run.started_at,
            "ended_at": run.ended_at,
            "stopped": run.stopped,
            "simulation": run.simulation,
            "files": run.files,
            "waiting": run.waiting,
            "cleaned": run.cleaned,
            "unchanged": run.unchanged,
            // Those that were left alone.
            "kept": run.files - run.waiting - run.cleaned - run.unchanged - run.failed
                - run.given_up,
            "failed": run.failed,
            "given_up": run.given_up,
            "saved": run.saved,
        })),
    })))
}

#[derive(Deserialize)]
struct Start {
    /// Only these ones, instead of the whole library.
    #[serde(default)]
    books: Option<Vec<Uuid>>,
    /// Only says what would be done.
    #[serde(default)]
    simulation: bool,
}

/// Looks at the files again, those that were already cleaned too.
async fn start(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Json(request): Json<Start>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    if request.books.as_ref().is_some_and(|b| b.len() > MAX_CHOSEN) {
        return Err(AppError::rejected("too_many_chosen", "too many books"));
    }
    let mut tx = state.pool.begin().await?;
    let started = sqlx::query(
        "INSERT INTO cleanings (library_id, started_by, simulation) VALUES ($1, $2, $3) \
         ON CONFLICT (library_id) DO UPDATE SET started_by = $2, started_at = now(), \
         ended_at = NULL, stopped = false, simulation = $3 WHERE cleanings.ended_at IS NOT NULL",
    )
    .bind(library_id)
    .bind(user.id)
    .bind(request.simulation)
    .execute(&mut *tx)
    .await?;
    if started.rows_affected() == 0 {
        return Err(AppError::rejected(
            "cleaning_running",
            "the files of this library are already being cleaned",
        ));
    }
    sqlx::query("DELETE FROM cleaning_files WHERE library_id = $1")
        .bind(library_id)
        .execute(&mut *tx)
        .await?;
    let files = sqlx::query(
        "INSERT INTO cleaning_files (library_id, book_id, format) \
         SELECT b.library_id, f.book_id, f.format \
         FROM book_formats f JOIN books b ON b.id = f.book_id \
         WHERE b.library_id = $1 AND f.object_key IS NOT NULL \
         AND ($2::uuid[] IS NULL OR b.id = ANY($2)) \
         ON CONFLICT (book_id, format) DO UPDATE \
         SET library_id = EXCLUDED.library_id, result = NULL, saved = 0, tries = 0, \
         detail = NULL, log = NULL, looked_at = NULL, number = NULL",
    )
    .bind(library_id)
    .bind(&request.books)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if files == 0 {
        return Err(AppError::rejected("cleaning_empty", "no file to clean"));
    }
    tx.commit().await?;
    audit::detail("files", files);
    if request.simulation {
        audit::detail("simulation", true);
    }
    Ok(Json(json!({ "files": files })))
}

/// The files that were already done stay so. Nothing happens to the others.
async fn stop(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let mut tx = state.pool.begin().await?;
    let stopped = sqlx::query(
        "UPDATE cleanings SET ended_at = now(), stopped = true \
         WHERE library_id = $1 AND ended_at IS NULL",
    )
    .bind(library_id)
    .execute(&mut *tx)
    .await?;
    let files = sqlx::query(
        "UPDATE cleaning_files SET result = 'stopped' WHERE library_id = $1 AND result IS NULL",
    )
    .bind(library_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    if stopped.rows_affected() == 0 {
        audit::skip();
    }
    audit::detail("files", files);
    Ok(Json(json!({ "files": files })))
}

#[derive(Deserialize)]
struct LogQuery {
    #[serde(default)]
    kind: Option<Kind>,
    #[serde(default)]
    book: Option<Uuid>,
    /// Only the files that were looked at before this one.
    #[serde(default)]
    before: Option<i64>,
    /// Or after this one: the oldest of them first.
    #[serde(default)]
    after: Option<i64>,
    /// All the decisions about each file.
    #[serde(default)]
    whole: bool,
    /// What the last simulation says, instead of what was done.
    #[serde(default)]
    simulation: bool,
}

#[derive(sqlx::FromRow)]
struct Line {
    number: i64,
    book_id: Uuid,
    kind: BookKind,
    title: String,
    issue: Option<Value>,
    format: String,
    at: String,
    result: String,
    detail: Option<Value>,
    log: Option<sqlx::types::Json<Log>>,
}

/// What was decided for each file, the last time that it was looked at, or by a simulation.
async fn log(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Query(query): Query<LogQuery>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let codes: Vec<String> = query
        .kind
        .map(|kind| kind.codes().iter().map(|code| code.name()).collect())
        .unwrap_or_default();
    let order = if query.after.is_some() { "ASC" } else { "DESC" };
    let looks = match query.simulation {
        true => {
            "SELECT q.book_id, q.format, q.number, q.looked_at AS at, q.result, q.detail, q.log \
             FROM cleaning_files q JOIN cleanings c ON c.library_id = q.library_id \
             WHERE c.library_id = $1 AND c.simulation"
        }
        false => {
            "SELECT book_id, format, clean_number AS number, cleaned_at AS at, \
             clean_result AS result, clean_detail AS detail, clean_log AS log FROM book_formats"
        }
    };
    let mut lines: Vec<Line> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT f.number, b.id AS book_id, b.kind, b.title, {ISSUE} AS issue, \
         f.format, \
         to_char(f.at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS at, \
         f.result, f.detail, f.log \
         FROM ({looks}) f JOIN books b ON b.id = f.book_id \
         WHERE b.library_id = $1 AND f.number IS NOT NULL AND f.result IS NOT NULL \
         AND ($2::uuid IS NULL OR b.id = $2) \
         AND ($3::bigint IS NULL OR f.number < $3) \
         AND ($4::bigint IS NULL OR f.number > $4) \
         AND ($5::boolean IS NULL OR $5 AND f.result NOT IN ('cleaned', 'unchanged') \
           OR EXISTS (SELECT FROM jsonb_array_elements(f.log -> 'decisions') d \
             WHERE d ->> 'code' = ANY($6))) \
         ORDER BY f.number {order} LIMIT $7"
    )))
    .bind(library_id)
    .bind(query.book)
    .bind(query.before)
    .bind(query.after)
    .bind(query.kind.map(|kind| kind == Kind::Kept))
    .bind(&codes)
    .bind(PAGE + 1)
    .fetch_all(&state.pool)
    .await?;
    let more = lines.len() as i64 > PAGE;
    lines.truncate(PAGE as usize);
    let files: Vec<Value> = lines
        .into_iter()
        .map(|line| {
            let mut log = line.log.map(|log| log.0).unwrap_or_default();
            if let Some(kind) = query.kind {
                log.decisions.retain(|d| kind.codes().contains(&d.code));
            }
            let count = log.decisions.len();
            if !query.whole {
                log.decisions.truncate(FIRST);
            }
            json!({
                "number": line.number,
                "book_id": line.book_id,
                "type": line.kind,
                "title": line.title,
                "issue": line.issue,
                "format": line.format,
                "at": line.at,
                "result": line.result,
                "detail": line.detail,
                "decisions": log.decisions,
                "hidden": count - log.decisions.len(),
                // There were too many to keep them all.
                "left_out": log.left_out,
            })
        })
        .collect();
    Ok(Json(json!({ "files": files, "more": more })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use image::ImageFormat;
    use sqlx::PgPool;

    use super::*;
    use crate::clean::job::Cleaner;
    use crate::test_support::{image, zip, TestApp, Token};

    fn comic(width: u32) -> Vec<u8> {
        let page = image(ImageFormat::Png, width, 80);
        zip(&[
            ("1.png", &page),
            ("Thumbs.db", &[7; 5000]),
            ("2.png", b"no image"),
        ])
    }

    fn cleaner(app: &TestApp) -> Cleaner {
        Cleaner::new(app.pool.clone(), app.store.clone())
    }

    async fn work(app: &TestApp) {
        let mut cleaner = cleaner(app);
        while cleaner.next().await.unwrap() {}
    }

    async fn run(app: &TestApp, who: &Token, library: Uuid) -> Value {
        let path = format!("/libraries/{library}/cleaning");
        app.get_json(who, &path).await["run"].clone()
    }

    #[sqlx::test]
    async fn owners_start_a_cleaning_and_follow_it(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "admin", false).await;
        let one = app.book(library, "CBZ", &comic(100)).await;
        let two = app.book(library, "CBZ", &comic(200)).await;
        app.book(library, "PDF", b"%PDF-1.4").await;
        let path = format!("/libraries/{library}/cleaning");
        assert_eq!(
            app.get_json(&owner, &path).await,
            json!({ "new": 2, "run": null })
        );

        let answer = app.post_json(&owner, &path, json!({})).await;
        assert_eq!(answer["files"], 3);
        let (status, again) = app.post_any(&owner, &path, json!({})).await;
        assert_eq!(
            (status, &again["code"]),
            (StatusCode::BAD_REQUEST, &json!("cleaning_running"))
        );
        work(&app).await;
        let end = run(&app, &owner, library).await;
        for (name, count) in [("files", 3), ("waiting", 0), ("cleaned", 2), ("kept", 1)] {
            assert_eq!(end[name], count, "{name} {end}");
        }
        assert!(end["saved"].as_i64().unwrap() > 0 && end["ended_at"].is_string());
        assert_eq!(end["stopped"], false);

        // The log, all of it or a part.
        let log = format!("{path}/log");
        let files = app.get_json(&owner, &log).await["files"].clone();
        assert_eq!(files.as_array().unwrap().len(), 3);
        let of = |query: String| {
            let (app, owner, log) = (&app, &owner, &log);
            async move { app.get_json(owner, &format!("{log}?{query}")).await["files"].clone() }
        };
        let removed = of("kind=removed".to_string()).await;
        assert_eq!(removed.as_array().unwrap().len(), 2);
        assert_eq!(removed[0]["decisions"][0]["code"], "removed_junk");
        assert_eq!(removed[0]["decisions"][0]["file"], "Thumbs.db");
        assert_eq!(removed[0]["decisions"].as_array().unwrap().len(), 1);
        let kept = of("kind=kept".to_string()).await;
        let format = kept
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["format"] == "PDF");
        assert_eq!(format.unwrap()["result"], "format");
        let first = of(format!("book={one}")).await;
        assert_eq!(first.as_array().unwrap().len(), 1);
        assert_eq!(first[0]["book_id"], one.to_string());
        let newest = files[0]["number"].as_i64().unwrap();
        assert_eq!(of(format!("after={newest}")).await, json!([]));
        assert_eq!(
            of(format!("before={newest}"))
                .await
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(of(format!("after={}", newest - 1)).await[0], files[0]);

        // There is nothing left to do, and the log says so.
        let answer = app
            .post_json(&owner, &path, json!({ "books": [two] }))
            .await;
        assert_eq!(answer["files"], 1);
        let key = "SELECT object_key FROM book_formats WHERE book_id = $1";
        let key = || {
            sqlx::query_scalar::<_, String>(key)
                .bind(two)
                .fetch_one(&app.pool)
        };
        let before = key().await.unwrap();
        work(&app).await;
        assert_eq!(key().await.unwrap(), before);
        assert_eq!(run(&app, &owner, library).await["unchanged"], 1);
        assert_eq!(of(format!("book={two}")).await[0]["result"], "unchanged");
        let elsewhere = app.library().await;
        let elsewhere = app.book(elsewhere, "CBZ", &comic(1)).await;
        let (_, empty) = app
            .post_any(&owner, &path, json!({ "books": [elsewhere] }))
            .await;
        assert_eq!(empty["code"], "cleaning_empty");
        assert_eq!(run(&app, &owner, library).await["files"], 1);

        // It goes with the book.
        sqlx::query("DELETE FROM books WHERE id = $1")
            .bind(two)
            .execute(&app.pool)
            .await
            .unwrap();
        assert_eq!(of(format!("book={two}")).await, json!([]));

        let audit = app
            .get_json(&owner, &format!("/libraries/{library}/audit"))
            .await;
        assert!(audit.to_string().contains("library.clean"), "{audit}");
    }

    #[sqlx::test]
    async fn epubs_left_as_damaged_by_the_first_versions_are_looked_at_again(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        for (format, content) in [("EPUB", "a"), ("CBZ", "b")] {
            app.book(library, format, content.as_bytes()).await;
        }
        let left = "UPDATE book_formats SET clean_key = object_key, clean_result = 'damaged'";
        sqlx::query(left).execute(&app.pool).await.unwrap();
        // What comes next in this migration was applied already.
        let migration = include_str!("../../migrations/0004_version_0_1_0.sql");
        let again = migration.split_inclusive(';').next().unwrap();
        sqlx::raw_sql(again).execute(&app.pool).await.unwrap();
        let waiting: Vec<String> =
            sqlx::query_scalar("SELECT format FROM book_formats WHERE clean_key IS NULL")
                .fetch_all(&app.pool)
                .await
                .unwrap();
        assert_eq!(waiting, ["EPUB"]);
    }

    #[sqlx::test]
    async fn a_cleaning_can_be_stopped_and_libraries_take_turns(pool: PgPool) {
        let app = TestApp::new(pool);
        let (large, small) = (app.library().await, app.library().await);
        let owner = app.member(large, "admin", false).await;
        app.join(small, &owner, "admin", false).await;
        for width in 1..5 {
            app.book(large, "CBZ", &comic(width)).await;
        }
        app.book(small, "CBZ", &comic(9)).await;
        work(&app).await;
        for library in [large, small] {
            let path = format!("/libraries/{library}/cleaning");
            app.post_json(&owner, &path, json!({})).await;
        }
        let mut cleaner = cleaner(&app);
        cleaner.next().await.unwrap();
        cleaner.next().await.unwrap();
        assert_eq!(run(&app, &owner, large).await["waiting"], 3);
        assert_eq!(run(&app, &owner, small).await["waiting"], 0);

        // New books do not wait for the others.
        let new = app.book(large, "CBZ", &comic(30)).await;
        cleaner.next().await.unwrap();
        let result: Option<String> =
            sqlx::query_scalar("SELECT clean_result FROM book_formats WHERE book_id = $1")
                .bind(new)
                .fetch_one(&app.pool)
                .await
                .unwrap();
        assert_eq!(result.as_deref(), Some("cleaned"));

        let path = format!("/libraries/{large}/cleaning/stop");
        assert_eq!(app.post_json(&owner, &path, json!({})).await["files"], 3);
        assert_eq!(app.post_json(&owner, &path, json!({})).await["files"], 0);
        work(&app).await;
        let end = run(&app, &owner, large).await;
        assert_eq!(
            (&end["stopped"], &end["given_up"]),
            (&json!(true), &json!(3))
        );
        assert_eq!(end["unchanged"], 1);
        // It can start again.
        let path = format!("/libraries/{large}/cleaning");
        assert_eq!(app.post_json(&owner, &path, json!({})).await["files"], 5);
    }

    #[sqlx::test]
    async fn only_owners_clean_and_read_the_log(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        app.book(library, "CBZ", &comic(1)).await;
        let global = app.user().await;
        sqlx::query("UPDATE users SET is_global_admin = true")
            .execute(&app.pool)
            .await
            .unwrap();
        let writer = app.member(library, "read_write", true).await;
        let reader = app.member(library, "read", true).await;
        for who in [&writer, &reader, &global, &Token(String::new())] {
            let path = format!("/libraries/{library}/cleaning");
            let logs = [format!("{path}/log"), format!("{path}/log?simulation=true")];
            for path in logs.iter().chain([&path]) {
                let status = app.get(who, path).await.0;
                assert!(matches!(status.as_u16(), 401 | 403), "{status}");
            }
            let simulation = json!({ "simulation": true });
            let status = app.post(who, &path, simulation).await;
            assert!(matches!(status.as_u16(), 401 | 403), "{status}");
            for path in [path.clone(), format!("{path}/stop")] {
                let status = app.post(who, &path, json!({})).await;
                assert!(matches!(status.as_u16(), 401 | 403), "{status}");
            }
        }
    }
}
