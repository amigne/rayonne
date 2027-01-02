//! New books completed by themselves: turning it on and off, starting it for books that
//! are already there, and checking or undoing what it did.

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::QueryBuilder;
use uuid::Uuid;

use super::batches::MAX_CHOSEN;
use super::edit::{lock_book, writable_book, BookEdit};
use super::AppState;
use crate::ai::{self, Model};
use crate::allowance;
use crate::audit;
use crate::auth::{self, AuthUser};
use crate::complete::{self, decide::Field, judge::Verdict};
use crate::error::AppError;
use crate::filters::Scope;
use crate::sources::periodicals::Catalogue;
use crate::sources::Source;
use crate::words;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/libraries/:id/completion",
            get(progress).put(switch).post(start),
        )
        .route("/libraries/:id/completion/stop", post(stop))
        .route("/libraries/:id/completion/undo", post(undo_run))
        .route("/libraries/:id/books/confirm", post(confirm_several))
        .route("/books/:id/confirm", post(confirm))
        .route("/books/:id/completion/undo", post(undo))
}

/// Runs that are shown, the latest first.
const MAX_RUNS: i64 = 10;

#[derive(sqlx::FromRow)]
struct Run {
    id: Uuid,
    kind: String,
    started_at: String,
    books: i64,
    waiting: i64,
    changed: i64,
    undoable: i64,
    undoing: i64,
}

async fn progress(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library).await?;
    let (enabled, with_ai, with_unknown): (bool, bool, bool) = sqlx::query_as(
        "SELECT completes, completes_with_ai, completes_unknown FROM libraries WHERE id = $1",
    )
    .bind(library)
    .fetch_one(&state.pool)
    .await?;
    let waiting: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM completions c JOIN books b ON b.id = c.book_id \
         WHERE b.library_id = $1 AND c.state = 'waiting' AND b.deleted_at IS NULL",
    )
    .bind(library)
    .fetch_one(&state.pool)
    .await?;
    let runs: Vec<Run> = sqlx::query_as(
        "SELECT r.id, r.kind, \
         to_char(r.started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS started_at, \
         count(c.*) AS books, count(*) FILTER (WHERE c.state = 'waiting') AS waiting, \
         count(*) FILTER (WHERE c.changed) AS changed, \
         count(*) FILTER (WHERE c.before IS NOT NULL) AS undoable, \
         count(*) FILTER (WHERE c.state = 'undoing') AS undoing \
         FROM completion_runs r JOIN completions c ON c.run_id = r.id \
         JOIN books b ON b.id = c.book_id AND b.deleted_at IS NULL \
         WHERE r.library_id = $1 GROUP BY r.id ORDER BY r.started_at DESC LIMIT $2",
    )
    .bind(library)
    .bind(MAX_RUNS)
    .fetch_all(&state.pool)
    .await?;
    let sources = usable(&state).await?;
    let catalogues = Catalogue::all(&state.settings).await?;
    let runs = runs.iter().map(|run| {
        json!({
            "id": run.id,
            "kind": run.kind,
            "started_at": run.started_at,
            "books": run.books,
            "waiting": run.waiting,
            "changed": run.changed,
            // Books with values to bring back.
            "undoable": run.undoable,
            "undoing": run.undoing,
        })
    });
    let mut ai = Value::Null;
    if let Some(model) = Model::resolve(&state.settings).await? {
        let (usage, measured) = complete::typical_usage(&state.pool, &model.name).await?;
        let price = ai::price(&state.settings, &model.name).await?;
        ai = json!({
            "model": model.name,
            "server": model.recipient(),
            "enabled": with_ai,
            // Whether it writes about the books that no source knows.
            "unknown": with_unknown,
            // For each book, if it is asked about it.
            "tokens": usage.input + usage.output,
            "dollars": price.map(|price| price.of(usage)),
            "measured": measured,
            // What the limits allow this month, or null.
            "left": allowance::left(&state.pool, model.limits, user.id).await?,
        });
    }
    Ok(Json(json!({
        "enabled": enabled,
        // Null if the administrator did not set one up.
        "ai": ai,
        "waiting": waiting,
        // Who would receive the ISBN, or the title and the author.
        "sources": sources.iter().map(Source::describe).collect::<Vec<_>>(),
        // Who would receive the ISSN and the name of a newspaper or a magazine.
        "periodical_sources": catalogues.iter().map(Catalogue::describe).collect::<Vec<_>>(),
        // For a source with a limit, or null.
        "comics_in_a_day": sources.iter().find_map(Source::in_a_day),
        "runs": runs.collect::<Vec<_>>(),
    })))
}

/// Those that the procedure asks.
async fn usable(state: &AppState) -> Result<Vec<Source>, AppError> {
    let mut sources = Source::all(&state.settings).await?;
    sources.retain(Source::completes);
    Ok(sources)
}

#[derive(Deserialize)]
struct Switch {
    #[serde(default)]
    enabled: Option<bool>,
    /// Whether the AI takes part.
    #[serde(default)]
    ai: Option<bool>,
    /// Whether it writes about the books that no source knows.
    #[serde(default)]
    unknown: Option<bool>,
}

async fn switch(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
    Json(change): Json<Switch>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library).await?;
    let (enabled, ai, unknown): (bool, bool, bool) = sqlx::query_as(
        "UPDATE libraries SET completes = COALESCE($2, completes), \
         completes_with_ai = COALESCE($3, completes_with_ai), \
         completes_unknown = COALESCE($4, completes_unknown) WHERE id = $1 \
         RETURNING completes, completes_with_ai, completes_unknown",
    )
    .bind(library)
    .bind(change.enabled)
    .bind(change.ai)
    .bind(change.unknown)
    .fetch_one(&state.pool)
    .await?;
    if change.enabled == Some(false) {
        give_up(&state, library).await?;
    }
    let on = |is_on| if is_on { "on" } else { "off" };
    audit::detail("state", on(enabled));
    audit::detail("ai", on(ai));
    audit::detail("unknown", on(unknown));
    Ok(Json(
        json!({ "enabled": enabled, "ai": ai, "unknown": unknown }),
    ))
}

/// Which books, among those of the filters in the address.
#[derive(Deserialize)]
pub(super) struct Chosen {
    /// Only these ones.
    #[serde(default)]
    pub(super) books: Option<Vec<Uuid>>,
}

impl Chosen {
    /// Selects the identifiers of the books.
    pub(super) fn select(&self, scope: &Scope) -> Result<QueryBuilder<sqlx::Postgres>, AppError> {
        if self.books.as_ref().is_some_and(|b| b.len() > MAX_CHOSEN) {
            return Err(AppError::rejected("too_many_chosen", "too many books"));
        }
        let mut query = QueryBuilder::new("SELECT b.id FROM books b WHERE ");
        scope.push(&mut query);
        if let Some(books) = &self.books {
            query.push(" AND b.id = ANY(").push_bind(books.clone());
            query.push(")");
        }
        Ok(query)
    }
}

/// Completes books that are already there.
async fn start(
    State(state): State<AppState>,
    user: AuthUser,
    scope: Scope,
    Json(chosen): Json<Chosen>,
) -> Result<Json<Value>, AppError> {
    let library = scope.libraries[0];
    auth::ensure_library_admin(&state.pool, &user, library).await?;
    let catalogues = Catalogue::all(&state.settings).await?;
    if usable(&state).await?.is_empty() && catalogues.is_empty() {
        return Err(AppError::rejected(
            "source_not_configured",
            "no source can be asked",
        ));
    }
    let mut query = chosen.select(&scope)?;
    let mut tx = state.pool.begin().await?;
    let books = query.build_query_scalar().fetch_all(&mut *tx).await;
    let books: Vec<Uuid> = books.map_err(words::error)?;
    let run = complete::new_run(&mut *tx, library, "books", Some(user.id)).await?;
    // Those that wait already keep their place.
    let started = sqlx::query(
        "INSERT INTO completions (book_id, run_id) SELECT unnest($1::uuid[]), $2 \
         ON CONFLICT (book_id) DO UPDATE SET run_id = $2, state = 'waiting', queued_at = now(), \
         ended_at = NULL, answers = '{}', tries = 0, resume_at = NULL, limited = false, \
         verdict = NULLIF(completions.verdict, $3), changed = false \
         WHERE completions.state NOT IN ('waiting', 'undoing')",
    )
    .bind(&books)
    .bind(run)
    // Where the AI said nothing that can be used, it is asked again.
    .bind(sqlx::types::Json(Verdict::default()))
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if started == 0 {
        return Err(AppError::rejected(
            "completion_empty",
            "no book to complete, or they already wait",
        ));
    }
    tx.commit().await?;
    audit::detail("books", started);
    Ok(Json(json!({ "books": started })))
}

/// Forgets the books that wait. What was done stays. Returns their number.
async fn give_up(state: &AppState, library: Uuid) -> Result<u64, AppError> {
    let stopped = sqlx::query(
        "UPDATE completions c SET state = 'left', answers = '{}', ended_at = now() FROM books b \
         WHERE b.id = c.book_id AND b.library_id = $1 AND c.state = 'waiting'",
    )
    .bind(library)
    .execute(&state.pool)
    .await?;
    Ok(stopped.rows_affected())
}

async fn stop(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library).await?;
    let books = give_up(&state, library).await?;
    if books == 0 {
        audit::skip();
    }
    audit::detail("books", books);
    Ok(Json(json!({ "books": books })))
}

#[derive(Deserialize)]
struct WhichRun {
    run: Uuid,
}

/// Brings back the values from before for all the books of a run, in the background.
async fn undo_run(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
    Json(which): Json<WhichRun>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_admin(&state.pool, &user, library).await?;
    let books = sqlx::query(
        "UPDATE completions c SET state = 'undoing', answers = '{}' FROM completion_runs r \
         WHERE r.id = c.run_id AND r.id = $1 AND r.library_id = $2 \
         AND c.state <> 'undone'",
    )
    .bind(which.run)
    .bind(library)
    .execute(&state.pool)
    .await?
    .rows_affected();
    if books == 0 {
        return Err(AppError::rejected("undo_empty", "nothing to bring back"));
    }
    audit::detail("books", books);
    Ok(Json(json!({ "books": books })))
}

async fn undo(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let library = writable_book(&state, &user, book).await?;
    let mut tx = state.pool.begin().await?;
    lock_book(&mut tx, library, book).await?;
    if !complete::undo(&mut tx, library, book).await? {
        return Err(AppError::rejected("undo_empty", "nothing to bring back"));
    }
    tx.commit().await?;
    Ok(Json(json!({ "id": book })))
}

#[derive(Deserialize)]
struct Confirmation {
    /// Corrections to make first, as for `PATCH /books/{id}`.
    #[serde(default)]
    changes: Option<BookEdit>,
    /// The fields that this person looked at. All of them otherwise.
    #[serde(default)]
    fields: Option<Vec<Field>>,
}

/// Says that a book is right, once corrected if need be.
async fn confirm(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book): Path<Uuid>,
    Json(mut confirmation): Json<Confirmation>,
) -> Result<Json<Value>, AppError> {
    let library = writable_book(&state, &user, book).await?;
    let mut tx = state.pool.begin().await?;
    lock_book(&mut tx, library, book).await?;
    sqlx::query("UPDATE books SET last_modified = now() WHERE id = $1")
        .bind(book)
        .execute(&mut *tx)
        .await?;
    if let Some(changes) = &mut confirmation.changes {
        complete::number_series(&mut tx, book, changes).await?;
        audit::detail("fields", changes.fields());
        complete::edit_by_person(&mut tx, library, book, changes).await?;
    }
    complete::confirm(&mut tx, &[book], confirmation.fields.as_deref()).await?;
    tx.commit().await?;
    Ok(Json(json!({ "id": book })))
}

async fn confirm_several(
    State(state): State<AppState>,
    user: AuthUser,
    scope: Scope,
    Json(chosen): Json<Chosen>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, scope.libraries[0]).await?;
    let mut query = chosen.select(&scope)?;
    query
        .push(" AND ")
        .push(complete::TO_CHECK)
        .push(" ORDER BY b.id FOR UPDATE");
    let mut tx = state.pool.begin().await?;
    let books = query.build_query_scalar().fetch_all(&mut *tx).await;
    let books: Vec<Uuid> = books.map_err(words::error)?;
    let confirmed = complete::confirm(&mut tx, &books, None).await?;
    tx.commit().await?;
    if confirmed == 0 {
        audit::skip();
    }
    audit::detail("books", confirmed);
    Ok(Json(json!({ "books": confirmed })))
}
