//! What is done to many books of a library at once: listing them, moving them to the trash,
//! taking them out of it, and moving them to another library.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, QueryBuilder};
use uuid::Uuid;

use super::batches::MAX_CHOSEN;
use super::books::{find_up_to, ListQuery};
use super::moves::{allowed, move_one, nobody_loses};
use super::{trash, AppState};
use crate::audit;
use crate::auth::rights::Right;
use crate::auth::{self, AuthUser};
use crate::db::{self, Patience, Tries};
use crate::error::AppError;
use crate::filters::Scope;
use crate::words;

/// Moves of the same person that can go on at the same time.
const MAX_MOVES: i64 = 3;
/// Books that could not be moved, which are named.
const MAX_NAMED: usize = 100;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries/:id/books/ids", get(list).post(among))
        .route("/libraries/:id/books/trash", post(trash))
        .route("/libraries/:id/books/restore", post(restore))
        .route("/libraries/:id/books/move", post(start))
        .route("/moves/:id", get(progress))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chosen {
    books: Vec<Uuid>,
}

fn check(books: &[Uuid]) -> Result<(), AppError> {
    match books.len() > MAX_CHOSEN {
        true => Err(AppError::rejected("too_many_chosen", "too many books")),
        false => Ok(()),
    }
}

/// The identifiers of the books of the filters, from one place to another in their order.
async fn list(
    State(state): State<AppState>,
    scope: Scope,
    Query(query): Query<ListQuery>,
) -> Result<Json<Value>, AppError> {
    let page = find_up_to(MAX_CHOSEN as i64, &state, &scope, &query).await?;
    Ok(Json(json!({ "books": page.books, "total": page.total })))
}

/// Those of these books that the filters keep, in the order asked.
async fn among(
    State(state): State<AppState>,
    scope: Scope,
    Query(order): Query<ListQuery>,
    Json(Chosen { books }): Json<Chosen>,
) -> Result<Json<Value>, AppError> {
    check(&books)?;
    let mut query = QueryBuilder::new("SELECT b.id FROM books b WHERE ");
    scope.push(&mut query);
    query.push(" AND b.id = ANY(").push_bind(books).push(")");
    order.push_order(&mut query, &scope)?;
    let mut tx = state.pool.begin().await?;
    words::set_limits(&mut tx).await?;
    let kept = query.build_query_scalar().fetch_all(&mut *tx).await;
    let kept: Vec<Uuid> = kept.map_err(words::error)?;
    Ok(Json(json!({ "books": kept })))
}

async fn trash(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
    Json(Chosen { books }): Json<Chosen>,
) -> Result<Json<Value>, AppError> {
    set_trashed(&state.pool, &user, library, &books, true).await
}

async fn restore(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
    Json(Chosen { books }): Json<Chosen>,
) -> Result<Json<Value>, AppError> {
    set_trashed(&state.pool, &user, library, &books, false).await
}

/// Gives the books that changed: the others are elsewhere, or were already so.
async fn set_trashed(
    pool: &PgPool,
    user: &AuthUser,
    library: Uuid,
    books: &[Uuid],
    trashed: bool,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(pool, user, library).await?;
    check(books)?;
    // Always in the same order, so that two requests cannot wait for each other.
    let changed: Vec<Uuid> = sqlx::query_scalar(
        "WITH held AS (SELECT id FROM books WHERE id = ANY($1) AND library_id = $2 \
           AND (deleted_at IS NULL) = $3 ORDER BY id FOR NO KEY UPDATE), \
         changed AS (UPDATE books b SET deleted_at = CASE WHEN $3 THEN now() END FROM held \
           WHERE b.id = held.id RETURNING b.id), \
         again AS (UPDATE book_formats f SET clean_key = NULL, clean_tries = 0 FROM changed \
           WHERE NOT $3 AND f.book_id = changed.id AND f.clean_log @> $4) \
         SELECT id FROM changed",
    )
    .bind(books)
    .bind(library)
    .bind(trashed)
    .bind(trash::left_in_trash())
    .fetch_all(pool)
    .await?;
    if changed.is_empty() {
        audit::skip();
    }
    audit::detail("books", changed.len());
    Ok(Json(json!({ "books": changed })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManyMoves {
    books: Vec<Uuid>,
    library: Uuid,
    /// Other people may lose access to the books.
    #[serde(default)]
    confirm: bool,
}

/// Starts to move books. Each one is moved by itself, so that other requests go on between
/// two of them, and those that cannot be moved stay.
async fn start(
    State(state): State<AppState>,
    user: AuthUser,
    Path(from): Path<Uuid>,
    Json(request): Json<ManyMoves>,
) -> Result<Json<Value>, AppError> {
    user.ensure(Right::Add)?;
    let ManyMoves {
        mut books,
        library: to,
        confirm,
    } = request;
    auth::ensure_library_write(&state.pool, &user, from).await?;
    auth::ensure_library_write(&state.pool, &user, to).await?;
    check(&books)?;
    if from == to {
        return Err(AppError::rejected(
            "move_same_library",
            "the books are already in this library",
        ));
    }
    books.sort_unstable();
    books.dedup();

    let mut tx = state.pool.begin().await?;
    allowed(&mut tx, user.id, from, to).await?;
    if !confirm {
        nobody_loses(&mut tx, from, to).await?;
    }
    sqlx::query("DELETE FROM book_moves WHERE seen_at < now() - interval '1 day'")
        .execute(&mut *tx)
        .await?;
    // Requests of the same person wait for each other here.
    sqlx::query("SELECT FROM users WHERE id = $1 FOR NO KEY UPDATE")
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    let id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO book_moves (user_id, from_library, to_library, books) \
         SELECT $1, $2, $3, $4 WHERE (SELECT count(*) FROM book_moves WHERE user_id = $1 \
           AND NOT is_over AND seen_at > now() - interval '2 minutes') < $5 RETURNING id",
    )
    .bind(user.id)
    .bind(from)
    .bind(to)
    .bind(&books)
    .bind(MAX_MOVES)
    .fetch_optional(&mut *tx)
    .await?;
    let id = id.ok_or(AppError::TooFast(5))?;
    tx.commit().await?;
    // Its entry is written at the end, with the number of books that were moved.
    audit::skip();
    let total = books.len();
    let work = Work {
        id,
        user: user.id,
        from,
        to,
    };
    tokio::spawn(async move {
        if let Err(e) = work.run(&state.pool, books).await {
            tracing::error!(error = %e, "moving books");
        }
    });
    Ok(Json(json!({ "id": id, "total": total })))
}

/// Whether other books may still be moved.
fn is_about_the_book(why: &AppError) -> bool {
    match why {
        AppError::Rejected(code, _) | AppError::RejectedWith(code, ..) => *code != "move_download",
        _ => false,
    }
}

struct Work {
    id: Uuid,
    user: Uuid,
    from: Uuid,
    to: Uuid,
}

impl Work {
    async fn run(&self, pool: &PgPool, books: Vec<Uuid>) -> sqlx::Result<()> {
        let (mut moved, mut stayed) = (0, 0);
        let mut error = None;
        for book in books {
            let done = self.move_surely(pool, book).await;
            let mut named = None;
            match done {
                Ok(()) => moved += 1,
                // About this book. The others can go.
                Err(why) if is_about_the_book(&why) => {
                    stayed += 1;
                    if stayed <= MAX_NAMED {
                        named = Some(self.named(pool, book, why).await);
                    }
                }
                Err(why) => {
                    if !matches!(why, AppError::Forbidden | AppError::Rejected(..)) {
                        tracing::error!(error = ?why, "moving a book among others");
                    }
                    error = Some(why.describe());
                    break;
                }
            }
            // Not worth stopping halfway for.
            let told = sqlx::query(
                "UPDATE book_moves SET done = done + 1, seen_at = now(), stayed_count = $2, \
                 stayed = CASE WHEN $3::jsonb IS NULL THEN stayed ELSE stayed || $3 END \
                 WHERE id = $1",
            )
            .bind(self.id)
            .bind(stayed as i32)
            .bind(named)
            .execute(pool)
            .await;
            if let Err(e) = told {
                tracing::warn!(error = %e, "the progress of a move is not saved");
            }
        }

        let patience = Patience::new();
        loop {
            match self.end(pool, moved, &error).await {
                Err(e) if patience.again(&e).await => {}
                done => return done,
            }
        }
    }

    /// Moves a book, even if others stop it or if the database is absent for a moment.
    async fn move_surely(&self, pool: &PgPool, book: Uuid) -> Result<(), AppError> {
        let (mut tries, patience) = (Tries::default(), Patience::new());
        let mut was_absent = false;
        loop {
            match move_one(pool, self.user, book, (self.from, self.to), true).await {
                Err(AppError::Database(e)) if db::is_absent(&e) => {
                    if !patience.again(&e).await {
                        return Err(e.into());
                    }
                    was_absent = true;
                    // It is not lost, as it would seem to whoever looks at it.
                    let alive = sqlx::query("UPDATE book_moves SET seen_at = now() WHERE id = $1");
                    alive.bind(self.id).execute(pool).await.ok();
                }
                Err(AppError::Database(e)) if tries.again(&e) => {}
                // The database kept the move, and its answer was lost.
                Err(AppError::Rejected("book_not_found", _))
                    if was_absent && self.is_there(pool, book).await? =>
                {
                    return Ok(())
                }
                done => return done,
            }
        }
    }

    async fn is_there(&self, pool: &PgPool, book: Uuid) -> sqlx::Result<bool> {
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM books WHERE id = $1 AND library_id = $2)")
            .bind(book)
            .bind(self.to)
            .fetch_one(pool)
            .await
    }

    async fn end(&self, pool: &PgPool, moved: i32, error: &Option<Value>) -> sqlx::Result<()> {
        let mut tx = pool.begin().await?;
        let ended = sqlx::query(
            "UPDATE book_moves SET is_over = true, seen_at = now(), error = $2 \
             WHERE id = $1 AND NOT is_over",
        )
        .bind(self.id)
        .bind(error)
        .execute(&mut *tx)
        .await?;
        // A first try was kept, and its answer was lost.
        if ended.rows_affected() == 0 {
            return Ok(());
        }
        let outcome = match error {
            Some(_) => "failed",
            None => "success",
        };
        if moved > 0 || error.is_some() {
            for library in [self.from, self.to] {
                let details = json!({ "books": moved });
                let library = Some(library);
                audit::ended(
                    &mut tx,
                    "book.move",
                    outcome,
                    library,
                    Some(self.user),
                    details,
                )
                .await?;
            }
        }
        tx.commit().await
    }

    /// A book that could not be moved, and why.
    async fn named(&self, pool: &PgPool, book: Uuid, why: AppError) -> Value {
        let title: sqlx::Result<Option<String>> =
            sqlx::query_scalar("SELECT title FROM books WHERE id = $1 AND library_id = $2")
                .bind(book)
                .bind(self.from)
                .fetch_optional(pool)
                .await;
        json!([{ "id": book, "title": title.ok().flatten(), "why": why.describe() }])
    }
}

/// How far a move is, for the one who asked for it.
async fn progress(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    type Row = (i32, i32, Value, i32, Option<Value>, bool, bool, Vec<Uuid>);
    let row: Option<Row> = sqlx::query_as(
        "SELECT cardinality(books), done, stayed, stayed_count, error, is_over, \
           NOT is_over AND seen_at < now() - interval '2 minutes', \
           CASE WHEN is_over OR seen_at < now() - interval '2 minutes' THEN ARRAY( \
             SELECT id FROM books b WHERE b.id = ANY(m.books) AND b.library_id = m.to_library) \
           ELSE '{}' END \
         FROM book_moves m WHERE id = $1 AND user_id = $2 AND NOT (to_library = ANY($3))",
    )
    .bind(id)
    .bind(user.id)
    .bind(&user.hidden)
    .fetch_optional(&state.pool)
    .await?;
    let Some((total, done, stayed, count, error, is_over, is_lost, moved)) = row else {
        return Err(AppError::rejected("move_not_found", "no such move"));
    };
    Ok(Json(json!({
        "total": total, "done": done,
        // The server stopped before the end.
        "interrupted": is_lost,
        "over": is_over || is_lost,
        // Only once it is over.
        "moved": moved,
        "stayed": stayed, "stayed_count": count,
        "error": error,
    })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use super::*;
    use crate::test_support::{TestApp, Token};

    async fn books(app: &TestApp, library: Uuid, count: usize) -> Vec<Uuid> {
        let titles: Vec<String> = (0..count).map(|i| format!("Book {i:04}")).collect();
        sqlx::query_scalar(
            "INSERT INTO books (library_id, title) SELECT $1, unnest($2::text[]) RETURNING id",
        )
        .bind(library)
        .bind(titles)
        .fetch_all(&app.pool)
        .await
        .unwrap()
    }

    async fn count(app: &TestApp, library: Uuid) -> (i64, i64) {
        sqlx::query_as(
            "SELECT count(*) FILTER (WHERE deleted_at IS NULL), count(deleted_at) FROM books \
             WHERE library_id = $1",
        )
        .bind(library)
        .fetch_one(&app.pool)
        .await
        .unwrap()
    }

    async fn over(app: &TestApp, who: &Token, id: &Value) -> Value {
        let path = format!("/moves/{}", id.as_str().unwrap());
        for _ in 0..600 {
            let now = app.get_json(who, &path).await;
            if now["over"] == true {
                return now;
            }
            assert_eq!(now["moved"], json!([]));
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("still moving");
    }

    #[sqlx::test]
    async fn the_books_of_a_range_or_of_filters_are_listed(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", false).await;
        let all = books(&app, library, 450).await;
        let path = format!("/libraries/{library}/books/ids");
        let range = format!("{path}?sort=title&order=desc&offset=20&limit=400");
        let answer = app.get_json(&reader, &range).await;
        let wanted: Vec<&Uuid> = all.iter().rev().skip(20).take(400).collect();
        assert_eq!(answer, json!({ "books": wanted, "total": 450 }));

        sqlx::query("UPDATE books SET kind = 'comic' WHERE title < 'Book 0003'")
            .execute(&app.pool)
            .await
            .unwrap();
        let asked = json!({ "books": [all[1], all[9]] });
        let kept = app
            .post_json(&reader, &format!("{path}?type=comic"), asked.clone())
            .await;
        assert_eq!(kept, json!({ "books": [all[1]] }));
        let asked = json!({ "books": [all[1], all[30], all[9]] });
        let ordered = format!("{path}?sort=title&order=desc");
        let kept = app.post_json(&reader, &ordered, asked.clone()).await;
        assert_eq!(kept, json!({ "books": [all[30], all[9], all[1]] }));

        let stranger = app.user().await;
        assert_eq!(app.get(&stranger, &path).await.0, StatusCode::FORBIDDEN);
        assert_eq!(
            app.post(&stranger, &path, asked).await,
            StatusCode::FORBIDDEN
        );
    }

    #[sqlx::test]
    async fn many_books_go_to_the_trash_and_come_back(pool: PgPool) {
        let app = TestApp::new(pool);
        let (library, other) = (app.library().await, app.library().await);
        let writer = app.member(library, "read_write", false).await;
        let reader = app.member(library, "read", false).await;
        let mut all = books(&app, library, 200).await;
        let elsewhere = books(&app, other, 1).await;
        all.sort();
        let both = [&all[..], &elsewhere[..]].concat();
        let asked = json!({ "books": both });
        for action in ["trash", "restore"] {
            let path = format!("/libraries/{library}/books/{action}");
            assert_eq!(
                app.post(&reader, &path, asked.clone()).await,
                StatusCode::FORBIDDEN
            );
            let answer = app.post_json(&writer, &path, asked.clone()).await;
            let mut changed: Vec<Uuid> = serde_json::from_value(answer["books"].clone()).unwrap();
            changed.sort();
            assert_eq!(changed, all);
            let expected = if action == "trash" {
                (0, 200)
            } else {
                (200, 0)
            };
            assert_eq!(count(&app, library).await, expected);
            // Nothing more to do, and nothing more in the log.
            let answer = app.post_json(&writer, &path, asked.clone()).await;
            assert_eq!(answer["books"], json!([]));
            let too_many = json!({ "books": vec![Uuid::nil(); MAX_CHOSEN + 1] });
            assert_eq!(
                app.post_any(&writer, &path, too_many).await.1["code"],
                "too_many_chosen"
            );
        }
        assert_eq!(count(&app, other).await, (1, 0));
        let entries: Vec<(String, Value)> = sqlx::query_as(
            "SELECT action, details->'books' FROM audit_log WHERE outcome = 'success' \
             AND action LIKE 'book.%' ORDER BY id",
        )
        .fetch_all(&app.pool)
        .await
        .unwrap();
        let expected = [("book.trash", 200), ("book.restore", 200)];
        assert_eq!(
            entries,
            expected.map(|(action, books)| (action.to_string(), json!(books)))
        );
    }

    #[sqlx::test]
    async fn many_books_are_moved_and_the_others_named(pool: PgPool) {
        let app = TestApp::new(pool);
        let (from, to) = (app.library().await, app.library().await);
        let writer = app.member(from, "read_write", true).await;
        app.join(to, &writer, "read_write", true).await;
        let all = books(&app, from, 50).await;
        for book in &all[..3] {
            sqlx::query("UPDATE books SET calibre_uuid = gen_random_uuid() WHERE id = $1")
                .bind(book)
                .execute(&app.pool)
                .await
                .unwrap();
        }
        sqlx::query(
            "INSERT INTO books (library_id, title, calibre_uuid) SELECT $1, 'Same', calibre_uuid \
             FROM books WHERE calibre_uuid IS NOT NULL",
        )
        .bind(to)
        .execute(&app.pool)
        .await
        .unwrap();

        let path = format!("/libraries/{from}/books/move");
        let ask = |confirm: bool| json!({ "books": all, "library": to, "confirm": confirm });
        let friend = app.member(from, "read", false).await;
        let (_, refused) = app.post_any(&writer, &path, ask(false)).await;
        assert_eq!(refused["code"], "move_access_lost");
        assert_eq!(refused["params"], json!({ "count": 1 }));
        assert_eq!(count(&app, from).await.0, 50);

        let started = app.post_json(&writer, &path, ask(true)).await;
        assert_eq!(started["total"], 50);
        let end = over(&app, &writer, &started["id"]).await;
        assert_eq!(
            (&end["done"], &end["stayed_count"]),
            (&json!(50), &json!(3))
        );
        assert_eq!(
            (&end["error"], &end["interrupted"]),
            (&Value::Null, &json!(false))
        );
        let moved = end["moved"].as_array().unwrap();
        assert_eq!(moved.len(), 47);
        for stayed in end["stayed"].as_array().unwrap() {
            assert!(all[..3].iter().any(|book| stayed["id"] == json!(book)));
            assert!(stayed["title"].as_str().unwrap().starts_with("Book "));
            assert_eq!(stayed["why"]["code"], "move_duplicate");
        }
        assert_eq!(
            (count(&app, from).await.0, count(&app, to).await.0),
            (3, 50)
        );
        // Only for the one who asked.
        let mine = format!("/moves/{}", started["id"].as_str().unwrap());
        assert_eq!(app.get(&friend, &mine).await.0, StatusCode::BAD_REQUEST);

        // All of them come back.
        let back = json!({ "books": moved, "library": from, "confirm": true });
        let path = format!("/libraries/{to}/books/move");
        let started = app.post_json(&writer, &path, back).await;
        let end = over(&app, &writer, &started["id"]).await;
        assert_eq!(end["moved"].as_array().unwrap().len(), 47);
        assert_eq!(count(&app, from).await.0, 50);
        let entries: Vec<(Uuid, Value)> = sqlx::query_as(
            "SELECT library_id, details->'books' FROM audit_log WHERE action = 'book.move' \
             AND outcome = 'success' ORDER BY id",
        )
        .fetch_all(&app.pool)
        .await
        .unwrap();
        let entry = |library| (library, json!(47));
        assert_eq!(entries, [entry(from), entry(to), entry(to), entry(from)]);
    }

    #[sqlx::test]
    async fn moving_many_books_needs_the_same_rights_as_one(pool: PgPool) {
        let app = TestApp::new(pool);
        let (from, to) = (app.library().await, app.library().await);
        let all = books(&app, from, 2).await;
        let path = format!("/libraries/{from}/books/move");
        let ask = json!({ "books": all, "library": to, "confirm": true });
        let reader = app.member(from, "read", true).await;
        app.join(to, &reader, "admin", true).await;
        assert_eq!(
            app.post(&reader, &path, ask.clone()).await,
            StatusCode::FORBIDDEN
        );
        let writer = app.member(from, "admin", true).await;
        app.join(to, &writer, "read", true).await;
        assert_eq!(
            app.post(&writer, &path, ask.clone()).await,
            StatusCode::FORBIDDEN
        );
        // They would be able to download them once moved.
        let curious = app.member(from, "read_write", false).await;
        app.join(to, &curious, "read_write", true).await;
        let (_, refused) = app.post_any(&curious, &path, ask).await;
        assert_eq!(refused["code"], "move_download");
        let same = json!({ "books": all, "library": from });
        let (_, refused) = app.post_any(&writer, &path, same).await;
        assert_eq!(refused["code"], "move_same_library");
        assert_eq!(count(&app, from).await.0, 2);
    }

    #[sqlx::test]
    async fn a_move_stops_when_the_right_is_withdrawn_or_with_the_server(pool: PgPool) {
        let app = TestApp::new(pool);
        let (from, to) = (app.library().await, app.library().await);
        let writer = app.member(from, "read_write", true).await;
        app.join(to, &writer, "read_write", true).await;
        let all = books(&app, from, 3).await;
        let add = "INSERT INTO book_moves (user_id, from_library, to_library, books, seen_at) \
             SELECT user_id, $1, $2, $3, now() - make_interval(mins => $4) FROM library_members \
             WHERE library_id = $1 RETURNING id, user_id";
        let begun = async |minutes: i32| -> (Uuid, Uuid) {
            sqlx::query_as(add)
                .bind(from)
                .bind(to)
                .bind(&all)
                .bind(minutes)
                .fetch_one(&app.pool)
                .await
                .unwrap()
        };
        let (id, user) = begun(0).await;
        let work = Work { id, user, from, to };
        move_one(&app.pool, user, all[0], (from, to), true)
            .await
            .unwrap();
        sqlx::query("UPDATE library_members SET role = 'read' WHERE library_id = $1")
            .bind(to)
            .execute(&app.pool)
            .await
            .unwrap();
        work.run(&app.pool, all[1..].to_vec()).await.unwrap();
        let end = over(&app, &writer, &json!(id)).await;
        assert_eq!(
            (&end["error"]["code"], &end["done"]),
            (&json!("forbidden"), &json!(0))
        );
        assert_eq!(end["moved"], json!([all[0]]));

        // What was moved before the server stopped can still be put back.
        let (id, _) = begun(10).await;
        let end = over(&app, &writer, &json!(id)).await;
        assert_eq!(
            (&end["interrupted"], &end["moved"]),
            (&json!(true), &json!([all[0]]))
        );

        // Only a few at once.
        sqlx::query("UPDATE library_members SET role = 'read_write' WHERE library_id = $1")
            .bind(to)
            .execute(&app.pool)
            .await
            .unwrap();
        for _ in 0..MAX_MOVES {
            begun(0).await;
        }
        let path = format!("/libraries/{from}/books/move");
        let ask = json!({ "books": [all[1]], "library": to, "confirm": true });
        assert_eq!(
            app.post(&writer, &path, ask).await,
            StatusCode::TOO_MANY_REQUESTS
        );
    }

    #[sqlx::test]
    async fn a_move_goes_on_after_the_failures_of_the_database(pool: PgPool) {
        let app = TestApp::new(pool);
        let (from, to) = (app.library().await, app.library().await);
        let writer = app.member(from, "read_write", true).await;
        app.join(to, &writer, "read_write", true).await;
        let all = books(&app, from, 3).await;
        let moved = "UPDATE ON books FOR EACH ROW WHEN (NEW.library_id <> OLD.library_id)";
        app.fail(moved, "40P01", 2).await;
        app.fail(moved, "57P01", 1).await;
        let end = "UPDATE ON book_moves FOR EACH ROW WHEN (NEW.is_over)";
        app.fail(end, "57P01", 1).await;

        let asked = json!({ "books": all, "library": to });
        let path = format!("/libraries/{from}/books/move");
        let started = app.post_json(&writer, &path, asked).await;
        let end = over(&app, &writer, &started["id"]).await;
        assert_eq!((&end["error"], &end["stayed"]), (&Value::Null, &json!([])));
        assert_eq!(end["interrupted"], false);
        assert_eq!(count(&app, to).await, (3, 0));
    }
}
