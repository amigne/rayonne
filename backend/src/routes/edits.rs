//! Changing the properties of many books at once, and putting them back.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::batches::MAX_CHOSEN;
use super::books::columns_of;
use super::AppState;
use crate::audit;
use crate::auth::{self, AuthUser};
use crate::complete::together::{self, Together};
use crate::db::{Patience, Tries};
use crate::error::AppError;

/// Changes of the same person that can go on at the same time.
const MAX_EDITS: i64 = 2;
/// Names in use among the books, for the form.
const MAX_NAMES: i64 = 200;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries/:id/books/shared", post(shared))
        .route("/libraries/:id/books/edit", post(start))
        .route("/edits/:id", get(progress))
        .route("/edits/:id/undo", post(undo))
}

fn check(books: &[Uuid]) -> Result<(), AppError> {
    match books.len() > MAX_CHOSEN {
        true => Err(AppError::rejected("too_many_chosen", "too many books")),
        false => Ok(()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chosen {
    books: Vec<Uuid>,
}

/// What these books have in common, and the names in use among them.
async fn shared(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
    Json(Chosen { books }): Json<Chosen>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, library).await?;
    check(&books)?;
    let mut value: Value = sqlx::query_scalar(
        "WITH b AS (SELECT * FROM books WHERE id = ANY($1) AND library_id = $2 \
           AND deleted_at IS NULL), \
         names (field, name, book) AS ( \
           SELECT 'authors', a.name, l.book_id FROM b JOIN book_authors l ON l.book_id = b.id \
             AND l.main JOIN authors a ON a.id = l.author_id \
           UNION ALL SELECT r.role, a.name, r.book_id FROM b JOIN book_roles r \
             ON r.book_id = b.id JOIN authors a ON a.id = r.author_id \
           UNION ALL SELECT 'tags', t.name, l.book_id FROM b JOIN book_tags l \
             ON l.book_id = b.id JOIN tags t ON t.id = l.tag_id \
           UNION ALL SELECT 'languages', v.code, l.book_id FROM b JOIN book_languages l \
             ON l.book_id = b.id JOIN languages v ON v.id = l.language_id \
           UNION ALL SELECT '#' || c.label, v.value, v.book_id FROM b JOIN custom_column_values v \
             ON v.book_id = b.id JOIN custom_columns c ON c.id = v.column_id AND c.is_multiple), \
         counted AS (SELECT field, name, count(DISTINCT book) AS books, row_number() OVER ( \
           PARTITION BY field ORDER BY count(DISTINCT book) DESC, name) AS place \
           FROM names GROUP BY field, name), \
         texts (field, value) AS ( \
           SELECT 'type', b.kind FROM b \
           UNION ALL SELECT 'series', s.name FROM b LEFT JOIN series s ON s.id = b.series_id \
           UNION ALL SELECT 'publisher', p.name FROM b \
             LEFT JOIN publishers p ON p.id = b.publisher_id \
           UNION ALL SELECT 'pubdate', issue_date(b.pubdate, b.date_precision) FROM b \
           UNION ALL SELECT '#' || c.label, v.value FROM b JOIN custom_columns c \
             ON c.library_id = b.library_id AND NOT c.is_multiple \
             LEFT JOIN custom_column_values v ON v.column_id = c.id AND v.book_id = b.id \
             WHERE c.datatype <> 'comments') \
         SELECT jsonb_build_object('total', (SELECT count(*) FROM b), \
           'names', (SELECT COALESCE(jsonb_object_agg(field, list), '{}') FROM \
             (SELECT field, jsonb_agg(jsonb_build_object('name', name, 'books', books) \
                ORDER BY place) AS list FROM counted WHERE place <= $3 GROUP BY field) n), \
           'values', (SELECT COALESCE(jsonb_object_agg(field, value), '{}') FROM \
             (SELECT field, CASE WHEN count(DISTINCT value) <= 1 AND (count(value) = 0 \
                OR count(value) = count(*)) THEN jsonb_build_object('value', min(value)) \
                ELSE '{\"several\": true}' END AS value FROM texts GROUP BY field) v))",
    )
    .bind(&books)
    .bind(library)
    .bind(MAX_NAMES)
    .fetch_one(&state.pool)
    .await?;
    value["columns"] = columns_of(&state.pool, library).await?.into();
    Ok(Json(value))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditOfMany {
    /// In the order of their numbers, if they get some.
    books: Vec<Uuid>,
    change: Together,
}

async fn start(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
    Json(EditOfMany { mut books, change }): Json<EditOfMany>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, library).await?;
    check(&books)?;
    let change = change.check()?;
    let mut seen = std::collections::HashSet::new();
    books.retain(|book| seen.insert(*book));

    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM book_edits WHERE seen_at < now() - interval '1 day'")
        .execute(&mut *tx)
        .await?;
    make_room(&mut tx, user.id).await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO book_edits (user_id, library_id, fields, total) VALUES ($1, $2, $3, $4) \
         RETURNING id",
    )
    .bind(user.id)
    .bind(library)
    .bind(change.fields())
    .bind(books.len() as i32)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    // Its entry is written at the end, with the number of books that changed.
    audit::skip();
    let total = books.len();
    let work = Work {
        id,
        user: user.id,
        library,
        fields: change.fields(),
        change: Some(change),
    };
    tokio::spawn(work.run(state.pool.clone(), books));
    Ok(Json(json!({ "id": id, "total": total })))
}

/// Refuses when the same person has too many of them going on. Their requests wait for each
/// other here.
async fn make_room(db: &mut PgConnection, user: Uuid) -> Result<(), AppError> {
    sqlx::query("SELECT FROM users WHERE id = $1 FOR NO KEY UPDATE")
        .bind(user)
        .execute(&mut *db)
        .await?;
    let going: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM book_edits WHERE user_id = $1 AND NOT is_over \
         AND seen_at > now() - interval '2 minutes'",
    )
    .bind(user)
    .fetch_one(db)
    .await?;
    match going < MAX_EDITS {
        true => Ok(()),
        false => Err(AppError::TooFast(5)),
    }
}

/// Puts back what a change replaced.
async fn undo(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let not_found = || AppError::rejected("edit_not_found", "no such change");
    // Before the transaction: it has the only connection that this request takes.
    let library: Option<Uuid> =
        sqlx::query_scalar("SELECT library_id FROM book_edits WHERE id = $1 AND user_id = $2")
            .bind(id)
            .bind(user.id)
            .fetch_optional(&state.pool)
            .await?;
    let library = library.ok_or_else(not_found)?;
    auth::ensure_library_write(&state.pool, &user, library).await?;
    let mut tx = state.pool.begin().await?;
    make_room(&mut tx, user.id).await?;
    let fields: Option<Vec<String>> = sqlx::query_scalar(
        "UPDATE book_edits SET is_undo = true, is_over = false, done = 0, changed = 0, \
         error = NULL, error_book = NULL, seen_at = now(), \
         total = (SELECT count(*) FROM book_edit_values WHERE edit_id = $1) \
         WHERE id = $1 AND user_id = $2 \
         AND (is_over OR seen_at < now() - interval '2 minutes') RETURNING fields",
    )
    .bind(id)
    .bind(user.id)
    .fetch_optional(&mut *tx)
    .await?;
    let fields = fields.ok_or_else(not_found)?;
    let books: Vec<Uuid> =
        sqlx::query_scalar("SELECT book_id FROM book_edit_values WHERE edit_id = $1")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    tx.commit().await?;
    audit::library(library);
    audit::skip();
    let total = books.len();
    let work = Work {
        id,
        user: user.id,
        library,
        fields,
        change: None,
    };
    tokio::spawn(work.run(state.pool.clone(), books));
    Ok(Json(json!({ "id": id, "total": total })))
}

/// A change says that it goes on.
const OFTEN: Duration = Duration::from_secs(30);
/// A change keeps the books that it changes, and one of the places: others wait for it.
const LONGEST: Duration = Duration::from_secs(3600);
/// For a second connection, while a change has one.
const PATIENCE: Duration = Duration::from_millis(100);

struct Work {
    id: Uuid,
    user: Uuid,
    library: Uuid,
    fields: Vec<String>,
    /// None to put the former values back.
    change: Option<Together>,
}

/// Why nothing was changed, and the book that prevented it.
type Failure = (AppError, Option<Uuid>);

impl Work {
    async fn run(self, pool: PgPool, books: Vec<Uuid>) {
        /// Each one keeps a connection until its end: the rest of the server needs some too.
        static PLACES: Semaphore = Semaphore::const_new(4);
        let work = async {
            let _place = PLACES.acquire().await;
            let done = tokio::time::timeout(LONGEST, self.change_surely(&pool, &books)).await;
            let done = done.unwrap_or_else(|_| {
                let why = "this change took too long, and nothing was changed";
                Err((AppError::rejected("edit_too_long", why), None))
            });
            let Err((why, book)) = done else { return };
            if matches!(why, AppError::Database(_) | AppError::Internal(_)) {
                tracing::error!(error = ?why, "changing many books");
            }
            let failure = (why.describe(), book);
            let patience = Patience::new();
            while let Err(e) = self.failed(&pool, &failure).await {
                if !patience.again(&e).await {
                    return tracing::error!(error = %e, "changing many books");
                }
            }
        };
        // It can wait for its turn, or for the books that another change has: it is not lost.
        let alive = async {
            loop {
                tokio::time::sleep(OFTEN).await;
                self.tell(&pool, None).await;
            }
        };
        tokio::select! {
            () = work => {}
            () = alive => {}
        }
    }

    /// How far it is, for others to see: not worth waiting or stopping for.
    async fn tell(&self, pool: &PgPool, changed: Option<i32>) {
        let told = sqlx::query(
            "UPDATE book_edits SET done = COALESCE($2, done), seen_at = now() WHERE id = $1",
        )
        .bind(self.id)
        .bind(changed);
        let Ok(Ok(mut free)) = tokio::time::timeout(PATIENCE, pool.acquire()).await else {
            return;
        };
        if let Err(e) = told.execute(&mut *free).await {
            tracing::warn!(error = %e, "the progress of a change is not saved");
        }
    }

    /// Same as [`Self::change_all`], even if others stop it.
    async fn change_surely(&self, pool: &PgPool, books: &[Uuid]) -> Result<(), Failure> {
        let mut tries = Tries::default();
        loop {
            match self.change_all(pool, books).await {
                Err((AppError::Database(e), _)) if tries.again(&e) => {}
                done => return done,
            }
        }
    }

    /// Changes all the books and says so, or nothing at all.
    async fn change_all(&self, pool: &PgPool, books: &[Uuid]) -> Result<(), Failure> {
        let whole = |e: AppError| (e, None);
        let mut tx = pool.begin().await.map_err(|e| whole(e.into()))?;
        // It can have been withdrawn since the request.
        let can_write: Option<bool> = sqlx::query_scalar(
            "SELECT true FROM library_members WHERE library_id = $1 AND user_id = $2 \
             AND role IN ('read_write', 'admin') FOR SHARE",
        )
        .bind(self.library)
        .bind(self.user)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| whole(e.into()))?;
        if can_write.is_none() {
            return Err(whole(AppError::Forbidden));
        }
        // Always in the same order, so that two changes cannot wait for each other. Books that
        // went elsewhere meanwhile are left out.
        let there: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM books WHERE id = ANY($1) AND library_id = $2 AND deleted_at IS NULL \
             ORDER BY id FOR NO KEY UPDATE",
        )
        .bind(books)
        .bind(self.library)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| whole(e.into()))?;
        let there: std::collections::HashSet<Uuid> = there.into_iter().collect();
        let books = books.iter().filter(|book| there.contains(book));

        let mut changed = 0;
        for (place, book) in books.enumerate() {
            let done = match &self.change {
                Some(change) => {
                    let which = (*book, place);
                    together::change(&mut tx, self.library, which, change, self.id).await
                }
                None => together::put_back(&mut tx, self.library, *book, self.id).await,
            };
            changed += usize::from(done.map_err(|e| (e, Some(*book)))?);
            if place % 20 == 19 {
                // Outside of the transaction, for others to see it.
                self.tell(pool, Some(place as i32 + 1)).await;
            }
        }
        // With the change itself: it could otherwise be made without anybody knowing it.
        self.changed(&mut tx, changed)
            .await
            .map_err(|e| whole(e.into()))?;
        tx.commit().await.map_err(|e| whole(e.into()))?;
        Ok(())
    }

    async fn changed(&self, db: &mut PgConnection, changed: usize) -> sqlx::Result<()> {
        sqlx::query(
            "UPDATE book_edits SET is_over = true, seen_at = now(), done = total, changed = $2 \
             WHERE id = $1",
        )
        .bind(self.id)
        .bind(changed as i32)
        .execute(&mut *db)
        .await?;
        match changed {
            0 => Ok(()),
            _ => self.write(db, "success", changed).await,
        }
    }

    async fn failed(&self, pool: &PgPool, (why, book): &(Value, Option<Uuid>)) -> sqlx::Result<()> {
        let mut tx = pool.begin().await?;
        let ended = sqlx::query(
            "UPDATE book_edits SET is_over = true, seen_at = now(), error = $2, \
             error_book = (SELECT title FROM books WHERE id = $3 AND library_id = $4) \
             WHERE id = $1 AND NOT is_over",
        )
        .bind(self.id)
        .bind(why)
        .bind(book)
        .bind(self.library)
        .execute(&mut *tx)
        .await?;
        // The database kept the change, and its answer was lost.
        if ended.rows_affected() == 0 {
            return Ok(());
        }
        self.write(&mut tx, "failed", 0).await?;
        tx.commit().await
    }

    /// Writes the entry of the journal.
    async fn write(
        &self,
        db: &mut PgConnection,
        outcome: &str,
        changed: usize,
    ) -> sqlx::Result<()> {
        let mut details = json!({ "fields": self.fields, "books": changed });
        if self.change.is_none() {
            details["undo"] = true.into();
        }
        let (library, user) = (Some(self.library), Some(self.user));
        audit::ended(db, "book.edit", outcome, library, user, details).await
    }
}

/// How far a change is, for the one who asked for it.
async fn progress(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let state: Option<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('total', total, 'done', done, 'changed', changed, \
           'error', error, 'error_book', error_book, \
           'interrupted', NOT is_over AND seen_at < now() - interval '2 minutes', \
           'over', is_over OR seen_at < now() - interval '2 minutes') \
         FROM book_edits WHERE id = $1 AND user_id = $2 AND library_id <> ALL($3)",
    )
    .bind(id)
    .bind(user.id)
    .bind(&user.hidden)
    .fetch_optional(&state.pool)
    .await?;
    state
        .map(Json)
        .ok_or_else(|| AppError::rejected("edit_not_found", "no such change"))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use super::*;
    use crate::test_support::{TestApp, Token};

    async fn books(app: &TestApp, library: Uuid, count: usize) -> Vec<Uuid> {
        let titles: Vec<String> = (0..count).map(|i| format!("Book {i:04}")).collect();
        let sql =
            "INSERT INTO books (library_id, title) SELECT $1, unnest($2::text[]) RETURNING id";
        let query = sqlx::query_scalar(sql).bind(library).bind(titles);
        query.fetch_all(&app.pool).await.unwrap()
    }

    /// Asks for a change, or to put it back, and waits for the end.
    async fn done(app: &TestApp, who: &Token, path: &str, asked: Value) -> (Value, Value) {
        let started = app.post_json(who, path, asked).await;
        let at = format!("/edits/{}", started["id"].as_str().unwrap());
        for _ in 0..1200 {
            let now = app.get_json(who, &at).await;
            if now["over"] == true {
                return (started["id"].clone(), now);
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("still changing");
    }
    async fn record(app: &TestApp, who: &Token, book: Uuid) -> Value {
        app.get_json(who, &format!("/books/{book}")).await
    }
    fn undo_of(id: &Value) -> String {
        format!("/edits/{}/undo", id.as_str().unwrap())
    }

    #[sqlx::test]
    async fn undoing_takes_one_connection(
        options: sqlx::postgres::PgPoolOptions,
        database: sqlx::postgres::PgConnectOptions,
    ) {
        let options = options
            .max_connections(1)
            .acquire_timeout(std::time::Duration::from_secs(3));
        let app = TestApp::new(options.connect_with(database).await.unwrap());
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let all = books(&app, library, 45).await;
        let asked = json!({ "books": all, "change": { "tags": { "add": ["New"] } } });
        let path = format!("/libraries/{library}/books/edit");
        let start = std::time::Instant::now();
        let (id, _) = done(&app, &writer, &path, asked).await;
        let (_, end) = done(&app, &writer, &undo_of(&id), json!({})).await;
        assert_eq!(end["changed"], 45);
        // Nothing waited for a second one.
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
    }

    #[sqlx::test]
    async fn many_books_get_a_tag_a_series_and_numbers(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let all = books(&app, library, 30).await;
        for (i, book) in all.iter().enumerate() {
            let edit = json!({ "tags": [format!("Own {i}"), "Old"], "series": "Saga",
                "series_index": 7, "authors": ["Ann"], "publisher": format!("House {}", i % 2) });
            app.patch(&writer, &format!("/books/{book}"), edit).await;
        }
        let path = format!("/libraries/{library}/books");
        let chosen = json!({ "books": all });
        let shared = app
            .post_json(&writer, &format!("{path}/shared"), chosen)
            .await;
        assert_eq!(shared["total"], 30);
        assert_eq!(
            shared["names"]["tags"][0],
            json!({ "name": "Old", "books": 30 })
        );
        assert_eq!(shared["values"]["series"], json!({ "value": "Saga" }));
        assert_eq!(shared["values"]["publisher"], json!({ "several": true }));
        assert_eq!(shared["values"]["pubdate"], json!({ "value": null }));

        // Backwards, as someone could show them.
        let order: Vec<&Uuid> = all.iter().rev().collect();
        let asked = json!({ "books": order, "change": { "series": "Cycle", "number_from": 1,
            "tags": { "add": ["New"], "remove": ["Old"] }, "empty": ["authors"] } });
        let (id, end) = done(&app, &writer, &format!("{path}/edit"), asked).await;
        assert_eq!((&end["changed"], &end["error"]), (&json!(30), &Value::Null));
        for (i, book) in all.iter().enumerate() {
            let now = record(&app, &writer, *book).await;
            assert_eq!(now["tags"], json!(["New", format!("Own {i}")]));
            assert_eq!(now["series"], "Cycle");
            assert_eq!(now["series_index"], json!((30 - i) as f64));
            assert_eq!(now["publisher"], format!("House {}", i % 2));
            assert_eq!(now["authors"], json!([]));
        }
        let entry: (Value, i64) = sqlx::query_as(
            "SELECT max(details::text)::jsonb, count(*) FROM audit_log \
             WHERE action = 'book.edit' AND details ? 'books'",
        )
        .fetch_one(&app.pool)
        .await
        .unwrap();
        let fields = json!(["authors", "series", "series_index", "tags"]);
        assert_eq!(entry, (json!({ "fields": fields, "books": 30 }), 1));

        // What someone changed since stays, and only that.
        let since = json!({ "tags": ["Mine"] });
        app.patch(&writer, &format!("/books/{}", all[3]), since)
            .await;
        let (_, end) = done(&app, &writer, &undo_of(&id), json!({})).await;
        assert_eq!(end["changed"], 30);
        for (i, book) in all.iter().enumerate() {
            let now = record(&app, &writer, *book).await;
            let tags = match i {
                3 => json!(["Mine"]),
                _ => json!(["Old", format!("Own {i}")]),
            };
            assert_eq!(now["tags"], tags);
            assert_eq!(
                (&now["series"], &now["series_index"]),
                (&json!("Saga"), &json!(7.0))
            );
            assert_eq!(now["authors"], json!(["Ann"]));
        }
        // Once only.
        let (_, end) = done(&app, &writer, &undo_of(&id), json!({})).await;
        assert_eq!(end["changed"], 0);
    }

    #[sqlx::test]
    async fn dates_say_what_is_known_of_many_books(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let all = books(&app, library, 3).await;
        let own = [json!("1971-01-01"), json!("1971-03"), Value::Null];
        for (book, date) in all.iter().zip(&own).take(2) {
            let edit = json!({ "pubdate": date });
            app.patch(&writer, &format!("/books/{book}"), edit).await;
        }
        let path = format!("/libraries/{library}/books");
        let unknown = json!({ "empty": ["pubdate"] });
        for (change, shown) in [
            (json!({ "pubdate": "1971" }), json!("1971")),
            (json!({ "pubdate": "1971-01-01" }), json!("1971-01-01")),
            (unknown, Value::Null),
        ] {
            let asked = json!({ "books": all, "change": change });
            let (id, end) = done(&app, &writer, &format!("{path}/edit"), asked).await;
            assert_eq!(end["error"], Value::Null);
            let chosen = json!({ "books": all });
            let shared = app
                .post_json(&writer, &format!("{path}/shared"), chosen)
                .await;
            assert_eq!(shared["values"]["pubdate"], json!({ "value": shown }));
            for book in &all {
                let now = record(&app, &writer, *book).await;
                assert_eq!(now["pubdate"], shown);
                // Also when it had none: the sources are not asked for it again.
                let origin = &now["completion"]["origins"]["pubdate"]["origin"];
                assert_eq!(origin, "person");
            }
            done(&app, &writer, &undo_of(&id), json!({})).await;
            for (book, date) in all.iter().zip(&own) {
                assert_eq!(record(&app, &writer, *book).await["pubdate"], *date);
            }
            let last = record(&app, &writer, all[2]).await;
            assert_eq!(last["completion"]["origins"]["pubdate"], Value::Null);
        }
    }

    #[sqlx::test]
    async fn all_the_books_change_or_none(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let elsewhere = app.library().await;
        let all = books(&app, library, 3).await;
        let other = books(&app, elsewhere, 1).await[0];
        sqlx::query(
            "INSERT INTO custom_columns (library_id, label, name, datatype, is_multiple) VALUES \
             ($1, 'shelf', 'Shelf', 'text', false), ($1, 'moods', 'Moods', 'text', true), \
             ($1, 'count', 'Count', 'int', false)",
        )
        .bind(library)
        .execute(&app.pool)
        .await
        .unwrap();
        let first = format!("/books/{}", all[0]);
        let own = json!({ "tags": ["A"], "custom": { "shelf": ["B2"], "moods": ["sad", "slow"] } });
        assert_eq!(app.patch(&writer, &first, own).await, StatusCode::OK);
        let before = record(&app, &writer, all[0]).await;
        let path = format!("/libraries/{library}/books/edit");
        for (change, code) in [
            (
                json!({ "languages": { "add": ["blabla"] } }),
                "book_language_unknown",
            ),
            (json!({ "pubdate": "yesterday" }), "date_invalid"),
            (
                json!({ "custom": { "count": { "replace": ["many"] } } }),
                "column_value",
            ),
            (
                json!({ "custom": { "shelf": { "replace": ["a", "b"] } } }),
                "column_single",
            ),
            (
                json!({ "custom": { "gone": { "replace": ["a"] } } }),
                "column_not_found",
            ),
        ] {
            let mut change = change;
            change["tags"] = json!({ "add": ["B"] });
            let asked = json!({ "books": all, "change": change });
            let (_, end) = done(&app, &writer, &path, asked).await;
            assert_eq!(end["error"]["code"], code);
            assert_eq!(end["error_book"], "Book 0000");
            assert_eq!(end["changed"], 0);
        }
        let tags: i64 = sqlx::query_scalar("SELECT count(*) FROM book_tags")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(tags, 1);

        // Those of another library are left alone.
        let change = json!({ "type": "comic", "empty": ["#shelf"], "publisher": "House",
            "roles": { "writer": { "add": ["Ann"] } },
            "custom": { "moods": { "add": ["odd"], "remove": ["sad"] } } });
        let asked = json!({ "books": [all[0], other, all[1]], "change": change });
        let (id, end) = done(&app, &writer, &path, asked).await;
        assert_eq!((&end["changed"], &end["error"]), (&json!(2), &Value::Null));
        let now = record(&app, &writer, all[0]).await;
        assert_eq!(
            (&now["type"], &now["authors"]),
            (&json!("comic"), &json!(["Ann"]))
        );
        let moods = |record: &Value| -> Vec<Value> {
            let all = record["custom"].as_array().unwrap().iter();
            all.map(|value| value["value"].clone()).collect()
        };
        assert_eq!(moods(&now), ["slow", "odd"]);
        let (_, end) = done(&app, &writer, &undo_of(&id), json!({})).await;
        assert_eq!(end["changed"], 2);
        let now = record(&app, &writer, all[0]).await;
        for field in [
            "type",
            "authors",
            "roles",
            "publisher",
            "custom",
            "origins",
            "tags",
        ] {
            assert_eq!(now[field], before[field], "{field}");
        }
    }

    #[sqlx::test]
    async fn only_those_who_change_books_change_many(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let reader = app.member(library, "read", true).await;
        let all = books(&app, library, 2).await;
        let path = format!("/libraries/{library}/books");
        let asked = json!({ "books": all, "change": { "publisher": "House" } });
        let edit = format!("{path}/edit");
        assert_eq!(
            app.post(&reader, &edit, asked.clone()).await,
            StatusCode::FORBIDDEN
        );
        let shared = json!({ "books": all });
        let path = format!("{path}/shared");
        assert_eq!(
            app.post(&reader, &path, shared).await,
            StatusCode::FORBIDDEN
        );
        for (wrong, code) in [
            (json!({ "books": all, "change": {} }), "nothing_to_change"),
            (
                json!({ "books": all, "change": { "series": "" } }),
                "value_needed",
            ),
            (
                json!({ "books": vec![Uuid::nil(); MAX_CHOSEN + 1], "change": { "series": "A" } }),
                "too_many_chosen",
            ),
        ] {
            assert_eq!(app.post_any(&writer, &edit, wrong).await.1["code"], code);
        }
        let (id, _) = done(&app, &writer, &edit, asked).await;
        // It is not theirs.
        let (_, refused) = app.post_any(&reader, &undo_of(&id), json!({})).await;
        assert_eq!(refused["code"], "edit_not_found");
        let at = format!("/edits/{}", id.as_str().unwrap());
        assert_eq!(app.get(&reader, &at).await.0, StatusCode::BAD_REQUEST);
        sqlx::query("UPDATE library_members SET role = 'read' WHERE library_id = $1")
            .bind(library)
            .execute(&app.pool)
            .await
            .unwrap();
        assert_eq!(
            app.post(&writer, &undo_of(&id), json!({})).await,
            StatusCode::FORBIDDEN
        );
    }

    #[sqlx::test]
    async fn a_change_is_made_with_its_end_or_not_at_all(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let all = books(&app, library, 3).await;
        let path = format!("/libraries/{library}/books/edit");
        let asked = json!({ "books": all, "change": { "tags": { "add": ["New"] } } });
        let end = "UPDATE ON book_edits FOR EACH ROW WHEN (NEW.is_over AND NEW.error IS NULL)";
        app.fail(end, "P0001", 1).await;
        let (_, failed) = done(&app, &writer, &path, asked.clone()).await;
        assert!(failed["error"]["code"].is_string(), "{failed}");
        assert_eq!(record(&app, &writer, all[0]).await["tags"], json!([]));

        // Another change stopped it, and then the database was absent when the failure was written.
        app.fail(end, "40P01", 2).await;
        let (_, made) = done(&app, &writer, &path, asked.clone()).await;
        assert_eq!(
            (&made["error"], &made["changed"]),
            (&Value::Null, &json!(3))
        );
        app.fail(end, "P0001", 1).await;
        let failure = "UPDATE ON book_edits FOR EACH ROW WHEN (NEW.error IS NOT NULL)";
        app.fail(failure, "57P01", 1).await;
        let (_, failed) = done(&app, &writer, &path, asked).await;
        assert_eq!(failed["interrupted"], false);
        assert!(failed["error"]["code"].is_string());
    }

    #[sqlx::test]
    async fn changes_of_the_same_books_wait_for_each_other(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let one = app.member(library, "read_write", false).await;
        let other = app.member(library, "read_write", false).await;
        let all = books(&app, library, 120).await;
        let backwards: Vec<&Uuid> = all.iter().rev().collect();
        let path = format!("/libraries/{library}/books/edit");
        let add = |books: Value, tag: &str| json!({ "books": books, "change": { "tags": { "add": [tag] } } });
        let (a, b, c, d) = tokio::join!(
            done(&app, &one, &path, add(json!(all), "A")),
            done(&app, &other, &path, add(json!(backwards), "B")),
            done(&app, &one, &path, add(json!(backwards), "C")),
            done(&app, &other, &path, add(json!(all), "D")),
        );
        for (_, end) in [a, b, c, d] {
            assert_eq!(
                (&end["error"], &end["changed"]),
                (&Value::Null, &json!(120))
            );
        }
        for book in [all[0], all[119]] {
            let tags = record(&app, &one, book).await["tags"].clone();
            assert_eq!(tags, json!(["A", "B", "C", "D"]));
        }
    }
}
