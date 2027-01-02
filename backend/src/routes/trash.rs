//! Trash: books are first hidden, then restored or permanently deleted.

use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as Jsonb;
use uuid::Uuid;

use super::books::book_library;
use super::AppState;
use crate::audit;
use crate::auth::{self, AuthUser};
use crate::batches;
use crate::db::Tries;
use crate::discarded;
use crate::error::AppError;
use crate::issues::{ISSUE, PERIODICAL};
use crate::kind::Kind;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries/:id/trash", get(list_trash))
        .route("/books/:id/trash", post(trash_book))
        .route("/books/:id/restore", post(restore_book))
        // Merged with the other methods of the same path.
        .route("/books/:id", delete(purge_book))
}

pub async fn trashed_book_library(pool: &sqlx::PgPool, book_id: Uuid) -> Result<Uuid, AppError> {
    sqlx::query_scalar("SELECT library_id FROM books WHERE id = $1 AND deleted_at IS NOT NULL")
        .bind(book_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(not_in_trash)
}

fn not_in_trash() -> AppError {
    AppError::rejected("not_in_trash", "this book is not in the trash")
}

/// Books of the trash that are given at once.
const PAGE: usize = 200;

#[derive(Deserialize)]
struct Shown {
    /// What the former answer gave as `next`.
    after: Option<String>,
}

/// The place of a book in the trash: when it came, in microseconds, then its title. Others can leave
/// in the meantime, which a number of books would not follow.
#[derive(Serialize, Deserialize)]
struct Place(i64, String, Uuid);

async fn list_trash(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library_id): Path<Uuid>,
    Query(Shown { after }): Query<Shown>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, library_id).await?;
    let after = after.map(|text| serde_json::from_str::<Place>(&text));
    let after = after
        .transpose()
        .map_err(|_| AppError::rejected("bad_request", "`after` is not the `next` of an answer"))?;
    let (at, title, id) = match after {
        Some(Place(at, title, id)) => (Some(at), Some(title), Some(id)),
        None => (None, None, None),
    };
    type Trashed = (
        Uuid,
        Kind,
        String,
        Option<Jsonb<Value>>,
        Vec<String>,
        String,
        i64,
    );
    let mut books: Vec<Trashed> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT b.id, b.kind, b.title, CASE WHEN {PERIODICAL} THEN {ISSUE} END, \
         ARRAY(SELECT a.name FROM book_authors ba JOIN authors a ON a.id = ba.author_id \
               WHERE ba.book_id = b.id AND ba.main \
         AND b.kind NOT IN ('newspaper', 'magazine') ORDER BY ba.position LIMIT 10), \
         to_char(b.deleted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), \
         (extract(epoch FROM b.deleted_at) * 1000000)::bigint \
         FROM books b WHERE b.library_id = $1 AND b.deleted_at IS NOT NULL \
         AND ($3::bigint IS NULL \
           OR b.deleted_at < 'epoch'::timestamptz + $3 * interval '1 microsecond' \
           OR (b.deleted_at = 'epoch'::timestamptz + $3 * interval '1 microsecond' \
             AND (b.title, b.id) > ($4, $5))) \
         ORDER BY b.deleted_at DESC, b.title, b.id LIMIT $2"
    )))
    .bind(library_id)
    .bind(PAGE as i64 + 1)
    .bind(at)
    .bind(title)
    .bind(id)
    .fetch_all(&state.pool)
    .await?;
    let more = books.len() > PAGE;
    books.truncate(PAGE);
    let last = books.last().filter(|_| more);
    let next = last.map(|(id, _, title, .., at)| json!(Place(*at, title.clone(), *id)).to_string());
    let books: Vec<Value> = books
        .into_iter()
        .map(|(id, kind, title, issue, authors, deleted_at, _)| {
            json!({ "id": id, "type": kind, "title": title, "issue": issue, "authors": authors,
                "deleted_at": deleted_at })
        })
        .collect();
    Ok(Json(json!({ "books": books, "next": next })))
}

async fn trash_book(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    trash(&state, &user, book_id).await?;
    Ok(Json(json!({ "id": book_id })))
}

pub async fn trash(state: &AppState, user: &AuthUser, book_id: Uuid) -> Result<(), AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::ensure_library_write(&state.pool, user, library_id).await?;
    // It can have moved to another library since.
    let done = sqlx::query(
        "UPDATE books SET deleted_at = now() \
         WHERE id = $1 AND library_id = $2 AND deleted_at IS NULL",
    )
    .bind(book_id)
    .bind(library_id)
    .execute(&state.pool)
    .await?;
    // Someone else did it at the same moment.
    if done.rows_affected() == 0 {
        audit::skip();
    }
    Ok(())
}

pub async fn restore_book(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let library_id = trashed_book_library(&state.pool, book_id).await?;
    auth::ensure_library_write(&state.pool, &user, library_id).await?;
    restore(&state.pool, library_id, book_id).await?;
    Ok(Json(json!({ "id": book_id })))
}

/// What the log says of a file that kept the books inside it, because it was in the trash.
pub fn left_in_trash() -> Value {
    json!({ "decisions": [{ "code": "epub_in_trash" }] })
}

/// Takes a book out of the trash of a library. The caller checks the rights.
pub async fn restore(pool: &sqlx::PgPool, library: Uuid, book: Uuid) -> Result<(), AppError> {
    // The other books that its file holds were left in it: they can be taken out now.
    let done = sqlx::query(
        "WITH back AS (UPDATE books SET deleted_at = NULL \
           WHERE id = $1 AND library_id = $2 AND deleted_at IS NOT NULL RETURNING id), \
         again AS (UPDATE book_formats f SET clean_key = NULL, clean_tries = 0 FROM back \
           WHERE f.book_id = back.id \
           AND f.clean_log @> $3) \
         SELECT FROM back",
    )
    .bind(book)
    .bind(library)
    .bind(left_in_trash())
    .execute(pool)
    .await?;
    // It was restored or deleted for good in the meantime.
    match done.rows_affected() {
        0 => Err(not_in_trash()),
        _ => Ok(()),
    }
}

/// Permanently deletes a trashed book, its files and everything attached to it.
pub async fn purge_book(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let library_id = trashed_book_library(&state.pool, book_id).await?;
    auth::ensure_library_admin(&state.pool, &user, library_id).await?;
    let mut tries = Tries::default();
    loop {
        match purge(&state.pool, library_id, book_id).await {
            Err(AppError::Database(e)) if tries.again(&e) => {}
            done => break done?,
        }
    }
    if let Err(e) = discarded::remove_some(&state.pool, &state.store).await {
        tracing::warn!(error = %e, "removing the files of a book");
    }
    Ok(Json(json!({ "id": book_id })))
}

async fn purge(pool: &sqlx::PgPool, library_id: Uuid, book_id: Uuid) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    // Locks the book, so that it cannot be restored or get a new cover meanwhile.
    let covers: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT cover_object_key, previous_cover_key FROM books \
         WHERE id = $1 AND library_id = $2 AND deleted_at IS NOT NULL \
         FOR NO KEY UPDATE",
    )
    .bind(book_id)
    .bind(library_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(not_in_trash)?;
    let files: Vec<String> = sqlx::query_scalar(
        "SELECT object_key FROM book_formats WHERE book_id = $1 AND object_key IS NOT NULL \
         ORDER BY format FOR UPDATE",
    )
    .bind(book_id)
    .fetch_all(&mut *tx)
    .await?;

    // Their keys are kept until they are removed, even when storage does not answer.
    let keys = files.into_iter().chain(covers.0).chain(covers.1);
    sqlx::query(
        "INSERT INTO discarded_files (object_key) SELECT unnest($1::text[]) \
         ON CONFLICT DO NOTHING",
    )
    .bind(keys.collect::<Vec<_>>())
    .execute(&mut *tx)
    .await?;
    batches::forget(&mut tx, book_id).await?;
    sqlx::query("DELETE FROM books WHERE id = $1")
        .bind(book_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{TestApp, Token};

    const EMPTY: Value = Value::Null;

    #[sqlx::test]
    async fn restoring_tells_when_nothing_was(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"content").await;
        let refused = async |library, id| {
            let refused = restore(&app.pool, library, id).await.unwrap_err();
            assert_eq!(refused.describe()["code"], "not_in_trash");
        };
        refused(library, book).await;
        refused(library, Uuid::new_v4()).await;
        // Another library than the one whose rights were checked.
        sqlx::query("UPDATE books SET deleted_at = now()")
            .execute(&app.pool)
            .await
            .unwrap();
        refused(app.library().await, book).await;
        restore(&app.pool, library, book).await.unwrap();
    }

    /// Titles or sizes seen through every endpoint that lists books.
    async fn visible(app: &TestApp, who: &Token, library: Uuid, other: Uuid) -> [usize; 6] {
        let lib = format!("/libraries/{library}");
        let len = |v: &Value| v.as_array().unwrap().len();
        let books = app.get_json(who, &format!("{lib}/books")).await;
        assert_eq!(books["total"], len(&books["books"]));
        let search = app.get_json(who, &format!("{lib}/search?q=test")).await;
        let similar = app.get_json(who, &format!("/books/{other}/similar")).await;
        let suggested = app
            .get_json(who, &format!("{lib}/suggestions?field=tags&q=only"))
            .await;
        let (status, feed) = app.get(who, &format!("/opds{lib}")).await;
        assert_eq!(status, StatusCode::OK);
        let feed = String::from_utf8(feed).unwrap();
        let out = std::env::temp_dir().join(format!("rayonne-trash-{}", Uuid::new_v4()));
        let exported = crate::export::export(&app.pool, &app.store, library, &out)
            .await
            .unwrap();
        std::fs::remove_dir_all(&out).ok();
        [
            len(&books["books"]),
            len(&search["results"]),
            len(&similar["results"]),
            len(&suggested["values"]),
            feed.matches("<entry>").count(),
            exported,
        ]
    }

    #[sqlx::test]
    async fn a_trashed_book_disappears_and_comes_back_intact(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"one").await;
        let other = app.book(library, "EPUB", b"two").await;
        let writer = app.member(library, "read_write", true).await;
        let path = format!("/books/{book}");
        app.patch(&writer, &path, json!({ "tags": ["Only here"] }))
            .await;
        let _server = crate::test_support::embeddings_server(&app).await;
        crate::test_support::index(&app).await.unwrap();
        let note = json!({ "format": "EPUB", "location": { "cfi": "x" }, "note": "n" });
        let status = app
            .post(&writer, &format!("{path}/annotations"), note)
            .await;
        assert_eq!(status, StatusCode::OK);
        app.put_json(
            &writer,
            &format!("{path}/appreciation"),
            json!({ "rating": 5 }),
        )
        .await;
        let notes = app.get_json(&writer, &format!("{path}/annotations")).await;
        let rating = app.get_json(&writer, &format!("{path}/appreciation")).await;
        assert!(notes.to_string().contains("\"n\""), "{notes}");
        assert!(rating.to_string().contains('5'), "{rating}");
        let recommended = "/recommendations";
        let found = app.get_json(&writer, recommended).await;
        assert_eq!(found["results"][0]["id"], json!(other));
        assert_eq!(
            visible(&app, &writer, library, other).await,
            [2, 2, 1, 1, 2, 2]
        );

        let status = app.post(&writer, &format!("{path}/trash"), EMPTY).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            visible(&app, &writer, library, other).await,
            [1, 1, 0, 0, 1, 1]
        );
        // The only liked book is in the trash: nothing to base suggestions on.
        let found = app.get_json(&writer, recommended).await;
        assert_eq!(found["results"], json!([]));
        for suffix in [
            "",
            "/cover",
            "/formats/EPUB",
            "/formats/EPUB/read",
            "/annotations",
            "/appreciation",
            "/similar",
            "/position?format=EPUB",
        ] {
            let (status, _) = app.get(&writer, &format!("{path}{suffix}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{suffix}");
        }
        let status = app.patch(&writer, &path, json!({ "title": "x" })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let trash = app
            .get_json(&writer, &format!("/libraries/{library}/trash"))
            .await;
        assert_eq!(trash["books"][0]["id"], json!(book));
        assert_eq!(trash["next"], Value::Null);

        let status = app.post(&writer, &format!("{path}/restore"), EMPTY).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            visible(&app, &writer, library, other).await,
            [2, 2, 1, 1, 2, 2]
        );
        let again = app.get_json(&writer, &format!("{path}/annotations")).await;
        assert_eq!(again, notes);
        let again = app.get_json(&writer, &format!("{path}/appreciation")).await;
        assert_eq!(again, rating);
    }

    #[sqlx::test]
    async fn only_an_admin_purges_and_nothing_remains(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"content").await;
        let admin = app.member(library, "admin", false).await;
        let writer = app.member(library, "read_write", false).await;
        let reader = app.member(library, "read", true).await;
        let outsider = app.member(app.library().await, "admin", true).await;
        let path = format!("/books/{book}");
        let cover = [0xFF, 0xD8, 0xFF];
        app.put_bytes(&writer, &format!("{path}/cover"), &cover)
            .await;
        assert_eq!(app.stored_objects(), 2);

        // A book must go through the trash first.
        assert_eq!(app.delete(&admin, &path).await, StatusCode::BAD_REQUEST);
        for who in [&reader, &outsider] {
            let status = app.post(who, &format!("{path}/trash"), EMPTY).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        app.post(&writer, &format!("{path}/trash"), EMPTY).await;
        for who in [&reader, &outsider] {
            let status = app.post(who, &format!("{path}/restore"), EMPTY).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            let trash = app.get(who, &format!("/libraries/{library}/trash")).await;
            assert_eq!(trash.0, StatusCode::FORBIDDEN);
        }
        for who in [&writer, &reader, &outsider] {
            assert_eq!(app.delete(who, &path).await, StatusCode::FORBIDDEN);
        }
        assert_eq!(app.stored_objects(), 2);

        assert_eq!(app.delete(&admin, &path).await, StatusCode::OK);
        assert_eq!(app.stored_objects(), 0);
        let rows: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM books) + (SELECT count(*) FROM book_formats)",
        )
        .fetch_one(&app.pool)
        .await
        .unwrap();
        assert_eq!(rows, 0);
    }

    #[sqlx::test]
    async fn uploading_a_trashed_book_restores_it(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        app.upload(&writer, library, "a.pdf", b"%PDF-same").await;
        let list = format!("/libraries/{library}/books");
        let before = app.get_json(&writer, &list).await;
        let id = before["books"][0]["id"].as_str().unwrap().to_string();
        app.post(&writer, &format!("/books/{id}/trash"), EMPTY)
            .await;
        assert_eq!(app.get_json(&writer, &list).await["total"], 0);
        // A program that can only add does not bring it back.
        let adding = app
            .program(&writer, Some(&["catalogue", "add"]), None)
            .await;
        let status = app.upload(&adding, library, "a.pdf", b"%PDF-same").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(app.get_json(&writer, &list).await["total"], 0);
        app.upload(&writer, library, "a.pdf", b"%PDF-same").await;
        assert_eq!(app.get_json(&writer, &list).await, before);
    }

    #[sqlx::test]
    async fn importing_again_leaves_trashed_books_in_the_trash(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        for content in [b"one", b"two"] {
            app.book(library, "EPUB", content).await;
        }
        sqlx::query("UPDATE books SET calibre_uuid = id::text")
            .execute(&app.pool)
            .await
            .unwrap();
        let dir = std::env::temp_dir().join(format!("rayonne-reimport-{}", Uuid::new_v4()));
        crate::export::export(&app.pool, &app.store, library, &dir)
            .await
            .unwrap();
        let source = crate::calibre::CalibreLibrary::open(&dir).unwrap();
        sqlx::query(
            "UPDATE books SET deleted_at = now() WHERE id = (SELECT id FROM books LIMIT 1)",
        )
        .execute(&app.pool)
        .await
        .unwrap();

        let report = crate::import::report(&app.pool, library, &source)
            .await
            .unwrap();
        assert_eq!((report.duplicate_books, report.trashed_books), (2, 1));
        let outcome = crate::import::import(&app.pool, &app.store, library, &source)
            .await
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(
            (
                outcome.imported,
                outcome.skipped_duplicates,
                outcome.skipped_trashed
            ),
            (0, 1, 1)
        );
    }

    #[sqlx::test]
    async fn a_large_trash_comes_in_parts(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        sqlx::query(
            "INSERT INTO books (library_id, title, deleted_at) \
             SELECT $1, 'Book ' || n, now() FROM generate_series(1, 250) n",
        )
        .bind(library)
        .execute(&app.pool)
        .await
        .unwrap();
        let mut found = std::collections::HashSet::new();
        let path = format!("/libraries/{library}/trash");
        let trash = app.get_json(&writer, &path).await;
        let books = trash["books"].as_array().unwrap();
        assert_eq!(books.len(), 200);
        found.extend(books.iter().map(|b| b["id"].as_str().unwrap().to_string()));
        // Someone else restores some of them, the last one too: none of the others is skipped.
        for book in books.iter().rev().take(3) {
            let path = format!("/books/{}/restore", book["id"].as_str().unwrap());
            assert_eq!(app.post(&writer, &path, EMPTY).await, StatusCode::OK);
        }
        let after = [("after", trash["next"].as_str().unwrap())];
        let after = reqwest::Url::parse_with_params("http://localhost", after).unwrap();
        let path_after = format!("{path}?{}", after.query().unwrap());
        let trash = app.get_json(&writer, &path_after).await;
        let books = trash["books"].as_array().unwrap();
        assert_eq!((books.len(), &trash["next"]), (50, &Value::Null));
        found.extend(books.iter().map(|b| b["id"].as_str().unwrap().to_string()));
        assert_eq!(found.len(), 250);
        let (status, _) = app.get(&writer, &format!("{path}?after=x")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
