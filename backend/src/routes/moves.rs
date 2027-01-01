//! Moves a book to another library, with everything that belongs to it.

use axum::extract::{Path, State};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{AssertSqlSafe, PgConnection, PgPool};
use uuid::Uuid;

use super::books::{book_library, MAX_COLUMNS};
use super::AppState;
use crate::audit;
use crate::auth::rights::Right;
use crate::auth::{self, AuthUser};
use crate::batches;
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new().route("/books/:id/move", post(move_book))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    pub library: Uuid,
    /// Other people may lose access to the book.
    #[serde(default)]
    pub confirm: bool,
}

pub async fn move_book(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book): Path<Uuid>,
    Json(Destination { library, confirm }): Json<Destination>,
) -> Result<Json<Value>, AppError> {
    user.ensure(Right::Add)?;
    let from = book_library(&state.pool, book).await?;
    auth::ensure_library_write(&state.pool, &user, from).await?;
    auth::ensure_library_write(&state.pool, &user, library).await?;
    if library == from {
        return Err(AppError::rejected(
            "move_same_library",
            "the book is already in this library",
        ));
    }

    move_one(&state.pool, user.id, book, (from, library), confirm).await?;
    audit::moved_to(library);
    Ok(Json(json!({ "id": book, "library": library })))
}

/// Moves a book for someone whose rights were checked, and checks them again.
pub async fn move_one(
    pool: &PgPool,
    user: Uuid,
    book: Uuid,
    (from, library): (Uuid, Uuid),
    confirm: bool,
) -> Result<(), AppError> {
    // One move at a time: two of them could wait for the names of each other. The others wait
    // without a connection, which other requests need, then for those of another server.
    static MOVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _moving = MOVING.lock().await;
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('rayonne move'))")
        .execute(&mut *tx)
        .await?;
    // From here on, what changes the book waits, then finds it in its new library.
    let held: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM books WHERE id = $1 AND library_id = $2 AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(book)
    .bind(from)
    .fetch_optional(&mut *tx)
    .await?;
    if held.is_none() {
        return Err(AppError::rejected("book_not_found", "no such book"));
    }
    allowed(&mut tx, user, from, library).await?;
    not_there(&mut tx, book, library).await?;
    if !confirm {
        nobody_loses(&mut tx, from, library).await?;
    }
    move_columns(&mut tx, book, library).await?;
    // Changing the names looks like a new text, although it is the same: what was computed
    // from it is put back.
    sqlx::query(AssertSqlSafe(format!(
        "CREATE TEMP TABLE moved_embedding ON COMMIT DROP AS \
         SELECT * FROM book_embeddings WHERE book_id = '{book}'"
    )))
    .execute(&mut *tx)
    .await?;
    move_names(&mut tx, book, from, library).await?;
    sqlx::query("INSERT INTO book_embeddings SELECT * FROM moved_embedding ON CONFLICT DO NOTHING")
        .execute(&mut *tx)
        .await?;
    move_work(&mut tx, book, library).await?;
    tx.commit().await?;
    Ok(())
}

/// Refuses when people see the books of a library, and not those of the other one.
pub async fn nobody_loses(db: &mut PgConnection, from: Uuid, to: Uuid) -> Result<(), AppError> {
    let people: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM library_members m WHERE m.library_id = $1 AND NOT EXISTS \
         (SELECT FROM library_members o WHERE o.library_id = $2 AND o.user_id = m.user_id)",
    )
    .bind(from)
    .bind(to)
    .fetch_one(db)
    .await?;
    if people == 0 {
        return Ok(());
    }
    audit::skip();
    Err(AppError::RejectedWith(
        "move_access_lost",
        "people would lose access to the book: ask again with `confirm`".to_string(),
        json!({ "count": people }),
    ))
}

/// Checks the rights again, now that nobody can change them before the end. Whoever
/// cannot download the book must not be able to because it moved, at once or once they gave
/// themself this right.
pub async fn allowed(
    db: &mut PgConnection,
    user: Uuid,
    from: Uuid,
    to: Uuid,
) -> Result<(), AppError> {
    let rights: Vec<(Uuid, bool, bool)> = sqlx::query_as(
        "SELECT library_id, can_download, role = 'admin' FROM library_members WHERE user_id = $1 \
         AND library_id IN ($2, $3) AND role IN ('read_write', 'admin') FOR SHARE",
    )
    .bind(user)
    .bind(from)
    .bind(to)
    .fetch_all(db)
    .await?;
    let of = |library| rights.iter().find(|right| right.0 == library);
    match (of(from), of(to)) {
        (Some((_, false, _)), Some((_, downloads, is_admin))) if *downloads || *is_admin => {
            Err(AppError::rejected(
                "move_download",
                "you cannot download from this library, so you cannot move its books where you can",
            ))
        }
        (Some(_), Some(_)) => Ok(()),
        _ => Err(AppError::Forbidden),
    }
}

/// Refuses a book that the library already has, in its trash too.
async fn not_there(db: &mut PgConnection, book: Uuid, to: Uuid) -> Result<(), AppError> {
    let same: Option<(Uuid, String, bool)> = sqlx::query_as(
        // Each search has its index: a large library is not read whole for each book.
        "WITH content AS (SELECT unnest(ARRAY[sha256, original_sha256]) AS hash \
           FROM book_formats WHERE book_id = $1) \
         SELECT o.id, o.title, o.deleted_at IS NOT NULL FROM books o \
         WHERE o.library_id = $2 AND o.id IN ( \
           SELECT s.id FROM books b JOIN books s ON s.library_id = $2 \
             AND s.calibre_uuid = b.calibre_uuid WHERE b.id = $1 \
           UNION ALL SELECT f.book_id FROM content JOIN book_formats f ON f.sha256 = hash \
           UNION ALL SELECT f.book_id FROM content JOIN book_formats f \
             ON f.original_sha256 = hash) \
         ORDER BY o.deleted_at NULLS FIRST LIMIT 1",
    )
    .bind(book)
    .bind(to)
    .fetch_optional(db)
    .await?;
    let Some((id, title, trashed)) = same else {
        return Ok(());
    };
    let (code, message) = match trashed {
        true => ("move_in_trash", "the library has this book in its trash"),
        false => ("move_duplicate", "the library already has this book"),
    };
    let params = json!({ "title": title, "id": id });
    Err(AppError::RejectedWith(code, message.to_string(), params))
}

/// The values of custom columns go to those with the same label, made if needed.
async fn move_columns(db: &mut PgConnection, book: Uuid, to: Uuid) -> Result<(), AppError> {
    const USED: &str = "SELECT column_id FROM custom_column_values WHERE book_id = $1";
    let made = sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO custom_columns \
         (library_id, label, name, datatype, is_multiple, display, normalized, editable) \
         SELECT $2, label, name, datatype, is_multiple, display, normalized, editable \
         FROM custom_columns WHERE id IN ({USED}) ORDER BY label \
         ON CONFLICT (library_id, label) DO NOTHING"
    )))
    .bind(book)
    .bind(to)
    .execute(&mut *db)
    .await?;
    if made.rows_affected() > 0 {
        let columns: i64 =
            sqlx::query_scalar("SELECT count(*) FROM custom_columns WHERE library_id = $1")
                .bind(to)
                .fetch_one(&mut *db)
                .await?;
        if columns > MAX_COLUMNS {
            return Err(AppError::RejectedWith(
                "move_columns_full",
                format!("the library would have more than {MAX_COLUMNS} custom columns"),
                json!({ "max": MAX_COLUMNS }),
            ));
        }
    }
    let other: Option<String> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT o.name FROM custom_columns o JOIN custom_columns n \
         ON n.library_id = $2 AND n.label = o.label WHERE o.id IN ({USED}) \
         AND (n.datatype, n.is_multiple) <> (o.datatype, o.is_multiple) ORDER BY o.name LIMIT 1"
    )))
    .bind(book)
    .bind(to)
    .fetch_optional(&mut *db)
    .await?;
    if let Some(column) = other {
        return Err(AppError::RejectedWith(
            "move_column",
            format!("the column {column} has another type in this library"),
            json!({ "column": column }),
        ));
    }
    sqlx::query(
        "UPDATE custom_column_values v SET column_id = n.id FROM custom_columns o, \
         custom_columns n WHERE v.book_id = $1 AND o.id = v.column_id AND n.library_id = $2 \
         AND n.label = o.label",
    )
    .bind(book)
    .bind(to)
    .execute(db)
    .await?;
    Ok(())
}

/// A table of names, each of which belongs to a library.
struct Names {
    table: &'static str,
    /// What identifies a name in its library.
    key: &'static str,
    /// What is known of a name, and how to add it to one that is already there.
    more: &'static [(&'static str, &'static str)],
    /// Those of book `$1`.
    used: &'static str,
    /// Whether another book has the name `o`.
    kept: &'static str,
}

const LINK: (&str, &str) = ("link", "COALESCE(NULLIF(t.link, ''), EXCLUDED.link)");
const SORT: (&str, &str) = ("sort", "COALESCE(t.sort, EXCLUDED.sort)");

const NAMES: [Names; 5] = [
    Names {
        table: "authors",
        key: "name",
        more: &[SORT, LINK],
        used: "SELECT author_id FROM book_authors WHERE book_id = $1",
        kept: "SELECT FROM book_authors WHERE author_id = o.id",
    },
    Names {
        table: "tags",
        key: "name",
        more: &[LINK],
        used: "SELECT tag_id FROM book_tags WHERE book_id = $1",
        kept: "SELECT FROM book_tags WHERE tag_id = o.id",
    },
    Names {
        table: "languages",
        key: "code",
        more: &[],
        used: "SELECT language_id FROM book_languages WHERE book_id = $1",
        kept: "SELECT FROM book_languages WHERE language_id = o.id",
    },
    Names {
        table: "series",
        key: "name",
        more: &[
            SORT,
            LINK,
            ("frequency", "COALESCE(t.frequency, EXCLUDED.frequency)"),
            ("issn", "COALESCE(t.issn, EXCLUDED.issn)"),
            (
                "other_issns",
                "CASE WHEN t.issn IS NULL AND t.other_issns = '{}' THEN EXCLUDED.other_issns \
                 ELSE t.other_issns END",
            ),
        ],
        used: "SELECT series_id FROM books WHERE id = $1",
        kept: "SELECT FROM books WHERE series_id = o.id",
    },
    Names {
        table: "publishers",
        key: "name",
        more: &[SORT, LINK],
        used: "SELECT publisher_id FROM books WHERE id = $1",
        kept: "SELECT FROM books WHERE publisher_id = o.id",
    },
];

/// Gives the book the names of its new library, then removes from the former one those
/// that no book has any more.
async fn move_names(
    db: &mut PgConnection,
    book: Uuid,
    from: Uuid,
    to: Uuid,
) -> Result<(), AppError> {
    let mut old = Vec::new();
    for Names {
        table,
        key,
        more,
        used,
        ..
    } in &NAMES
    {
        let ids: Vec<Uuid> = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT id FROM {table} WHERE id IN ({used})"
        )))
        .bind(book)
        .fetch_all(&mut *db)
        .await?;
        let columns: String = more.iter().map(|(name, _)| format!(", {name}")).collect();
        let filled: String = more
            .iter()
            .map(|(name, value)| format!(", {name} = {value}"))
            .collect();
        sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO {table} AS t (library_id, {key}{columns}) \
             SELECT $2, {key}{columns} FROM {table} WHERE id = ANY($1) ORDER BY {key} \
             ON CONFLICT (library_id, {key}) DO UPDATE SET {key} = EXCLUDED.{key}{filled}"
        )))
        .bind(&ids)
        .bind(to)
        .execute(&mut *db)
        .await?;
        old.push(ids);
    }

    // They depend on the authors, whose names stay the same.
    let roles: Vec<(String, String, i32)> = sqlx::query_as(
        "WITH gone AS (DELETE FROM book_roles WHERE book_id = $1 RETURNING *) \
         SELECT a.name, g.role, g.position FROM gone g JOIN authors a ON a.id = g.author_id",
    )
    .bind(book)
    .fetch_all(&mut *db)
    .await?;
    for (table, column, names, key) in [
        ("book_authors", "author_id", "authors", "name"),
        ("book_tags", "tag_id", "tags", "name"),
        ("book_languages", "language_id", "languages", "code"),
    ] {
        sqlx::query(AssertSqlSafe(format!(
            "UPDATE {table} u SET {column} = n.id FROM {names} o, {names} n \
             WHERE u.book_id = $1 AND o.id = u.{column} AND n.library_id = $2 AND n.{key} = o.{key}"
        )))
        .bind(book)
        .bind(to)
        .execute(&mut *db)
        .await?;
    }
    for (name, role, position) in roles {
        sqlx::query(
            "INSERT INTO book_roles (book_id, author_id, role, position) \
             SELECT $1, id, $4, $5 FROM authors WHERE library_id = $2 AND name = $3",
        )
        .bind(book)
        .bind(to)
        .bind(name)
        .bind(role)
        .bind(position)
        .execute(&mut *db)
        .await?;
    }
    sqlx::query(
        "UPDATE books b SET library_id = $2, \
         series_id = (SELECT n.id FROM series o JOIN series n ON n.name = o.name \
           WHERE o.id = b.series_id AND n.library_id = $2), \
         publisher_id = (SELECT n.id FROM publishers o JOIN publishers n ON n.name = o.name \
           WHERE o.id = b.publisher_id AND n.library_id = $2) WHERE b.id = $1",
    )
    .bind(book)
    .bind(to)
    .execute(&mut *db)
    .await?;

    for (names, ids) in NAMES.iter().zip(old) {
        let Names {
            table,
            key,
            more,
            kept,
            ..
        } = names;
        // First hold them: the next query sees the books that got one in the meantime.
        sqlx::query(AssertSqlSafe(format!(
            "SELECT FROM {table} WHERE id = ANY($1) ORDER BY id FOR UPDATE"
        )))
        .bind(&ids)
        .execute(&mut *db)
        .await?;
        // One that is known differently in the other library stays, to be found again
        // if the book comes back.
        let same: String = more
            .iter()
            .map(|(name, _)| format!(" AND n.{name} IS NOT DISTINCT FROM o.{name}"))
            .collect();
        sqlx::query(AssertSqlSafe(format!(
            "DELETE FROM {table} o USING {table} n WHERE o.id = ANY($1) AND o.library_id = $2 \
             AND n.library_id = $3 AND n.{key} = o.{key}{same} AND NOT EXISTS ({kept})"
        )))
        .bind(&ids)
        .bind(from)
        .bind(to)
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

/// What the server still had to do about the book. Its files are cleaned and its pages
/// are read wherever it is.
async fn move_work(db: &mut PgConnection, book: Uuid, to: Uuid) -> Result<(), AppError> {
    // They belong to a request, or to a cleaning, about the former library.
    batches::forget(&mut *db, book).await?;
    for query in [
        "DELETE FROM cleaning_files WHERE book_id = $1",
        // An import must not add a file to a book of another library.
        "UPDATE import_problems SET book_id = NULL, final = true WHERE book_id = $1",
        "UPDATE completions SET run_id = NULL WHERE book_id = $1",
    ] {
        sqlx::query(query).bind(book).execute(&mut *db).await?;
    }
    sqlx::query(
        "UPDATE completions SET state = 'left', answers = '{}', ended_at = now() \
         WHERE book_id = $1 AND state = 'waiting' \
         AND NOT (SELECT completes FROM libraries WHERE id = $2)",
    )
    .bind(book)
    .bind(to)
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{TestApp, Token};

    /// Two libraries whose writer is the same person, and a book in the first one.
    async fn two(app: &TestApp) -> (Uuid, Uuid, Token, Uuid) {
        let (from, to) = (app.library().await, app.library().await);
        let writer = app.member(from, "read_write", true).await;
        app.join(to, &writer, "read_write", true).await;
        let book = app.book(from, "EPUB", b"content").await;
        (from, to, writer, book)
    }

    async fn go(app: &TestApp, who: &Token, book: Uuid, to: Uuid) -> (StatusCode, Value) {
        let body = json!({ "library": to });
        app.post_any(who, &format!("/books/{book}/move"), body)
            .await
    }

    async fn count(app: &TestApp, query: &'static str) -> i64 {
        sqlx::query_scalar(query)
            .fetch_one(&app.pool)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn everything_follows_the_book_and_comes_back(pool: PgPool) {
        let app = TestApp::new(pool);
        let (from, to, writer, book) = two(&app).await;
        let path = format!("/books/{book}");
        for library in [from, to] {
            sqlx::query(
                "INSERT INTO custom_columns (library_id, label, name, datatype) \
                 VALUES ($1, 'shelf', 'Shelf', 'text')",
            )
            .bind(library)
            .execute(&app.pool)
            .await
            .unwrap();
        }
        let record = json!({
            "type": "comic", "title": "Watchmen", "series": "Rare", "series_index": 2,
            "roles": { "writer": ["Alan Moore"], "artist": ["Dave Gibbons"] },
            "publisher": "DC", "languages": ["eng"], "tags": ["Shared", "Only here"],
            "comments": "A story", "custom": { "shelf": ["B2"] },
        });
        assert_eq!(app.patch(&writer, &path, record).await, StatusCode::OK);
        // Another book keeps one of the names, and the other library knows one.
        let other = app.book(from, "EPUB", b"other").await;
        let tags = json!({ "tags": ["Shared"] });
        app.patch(&writer, &format!("/books/{other}"), tags).await;
        let there = app.book(to, "EPUB", b"there").await;
        let known = json!({ "authors": ["Alan Moore"] });
        app.patch(&writer, &format!("/books/{there}"), known).await;
        let _server = crate::test_support::embeddings_server(&app).await;
        crate::test_support::index(&app).await.unwrap();

        let place = json!({ "format": "EPUB", "location": { "cfi": "x" }, "progress": 0.5 });
        app.put_json(&writer, &format!("{path}/position"), place)
            .await;
        app.put_json(
            &writer,
            &format!("{path}/status"),
            json!({ "status": "reading" }),
        )
        .await;
        let note = json!({ "format": "EPUB", "location": { "cfi": "x" }, "note": "n" });
        app.post(&writer, &format!("{path}/annotations"), note)
            .await;
        app.put_json(
            &writer,
            &format!("{path}/appreciation"),
            json!({ "rating": 5 }),
        )
        .await;

        let seen = |library: Uuid| {
            let (app, writer, path) = (&app, &writer, &path);
            async move {
                let mut all = vec![app.get_json(writer, path).await];
                assert_eq!(all[0]["library_id"], json!(library));
                all[0]["library_id"] = Value::Null;
                for part in ["position?format=EPUB", "annotations", "appreciation"] {
                    all.push(app.get_json(writer, &format!("{path}/{part}")).await);
                }
                all
            }
        };
        let vectors = "SELECT count(*) FROM book_embeddings";
        let before = (
            seen(from).await,
            count(&app, vectors).await,
            app.stored_objects(),
        );
        assert!(before.1 > 0);

        let (status, answer) = go(&app, &writer, book, to).await;
        assert_eq!((status, &answer["library"]), (StatusCode::OK, &json!(to)));
        assert_eq!(seen(to).await, before.0);
        // Nothing is stored nor computed again.
        assert_eq!(count(&app, vectors).await, before.1);
        assert_eq!(app.stored_objects(), before.2);
        for (library, found) in [(from, 0), (to, 1)] {
            let search = format!("/libraries/{library}/search?q=Watchmen");
            let results = app.get_json(&writer, &search).await["results"].clone();
            let results = results.as_array().unwrap();
            let is_book = |r: &&Value| r["id"] == json!(book);
            assert_eq!(results.iter().filter(is_book).count(), found);
        }
        // Names are those of the new library; the former one keeps what it uses.
        let left: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM (SELECT library_id, name FROM authors UNION ALL \
             SELECT library_id, name FROM tags UNION ALL SELECT library_id, name FROM series \
             UNION ALL SELECT library_id, name FROM publishers) n WHERE library_id = $1",
        )
        .bind(from)
        .fetch_all(&app.pool)
        .await
        .unwrap();
        assert_eq!(left, ["Shared"]);
        let twice = "SELECT count(*) FROM authors WHERE name = 'Alan Moore'";
        assert_eq!(count(&app, twice).await, 1);

        assert_eq!(go(&app, &writer, book, from).await.0, StatusCode::OK);
        assert_eq!(seen(from).await, before.0);
        assert_eq!(count(&app, vectors).await, before.1);
    }

    #[sqlx::test]
    async fn what_was_shared_is_not_shown_to_others(pool: PgPool) {
        let app = TestApp::new(pool);
        let (from, to, writer, book) = two(&app).await;
        let author = app.member(from, "read", false).await;
        let reader = app.member(to, "read", false).await;
        let path = format!("/books/{book}");
        let note = json!({ "format": "EPUB", "location": {}, "note": "n", "shared": true });
        let review = json!({ "rating": 5, "review": "r", "shared": true });
        for who in [&author, &writer] {
            app.post(who, &format!("{path}/annotations"), note.clone())
                .await;
            app.put_json(who, &format!("{path}/appreciation"), review.clone())
                .await;
        }
        let mine = app.get_json(&author, &format!("{path}/annotations")).await;
        let seen = |who: &Token| {
            let (app, who, path) = (&app, Token(who.0.clone()), &path);
            async move {
                let notes = app.get_json(&who, &format!("{path}/annotations")).await;
                let ratings = app.get_json(&who, &format!("{path}/appreciations")).await;
                (
                    notes["shared"].as_array().unwrap().len(),
                    ratings["reviews"].as_array().unwrap().len(),
                    ratings["averages"][0]["count"].clone(),
                )
            }
        };
        assert_eq!(seen(&writer).await, (1, 2, json!(2)));
        let there = json!({ "library": to, "confirm": true });
        assert_eq!(
            app.post(&writer, &format!("{path}/move"), there).await,
            StatusCode::OK
        );
        // Only what the writer shared, who is in both.
        assert_eq!(seen(&reader).await, (1, 1, json!(1)));
        // Nor can the author publish something there.
        let id = mine["annotations"][0]["id"].as_str().unwrap();
        let change = json!({ "note": "new", "shared": true });
        app.put_json(&author, &format!("/annotations/{id}"), change)
            .await;
        assert_eq!(seen(&reader).await, (1, 1, json!(1)));

        // Back where it was, everything is as before.
        let back = json!({ "library": from, "confirm": true });
        app.post(&writer, &format!("{path}/move"), back).await;
        assert_eq!(seen(&writer).await, (1, 2, json!(2)));
    }

    #[sqlx::test]
    async fn both_libraries_must_be_writable(pool: PgPool) {
        let app = TestApp::new(pool);
        let (from, to, writer, book) = two(&app).await;
        for (here, there) in [("read", "admin"), ("admin", "read")] {
            app.join(from, &writer, here, true).await;
            app.join(to, &writer, there, true).await;
            assert_eq!(go(&app, &writer, book, to).await.0, StatusCode::FORBIDDEN);
        }
        let stranger = app.user().await;
        assert_eq!(go(&app, &stranger, book, to).await.0, StatusCode::FORBIDDEN);
        // The right to download is not won by moving a book.
        app.join(from, &writer, "admin", false).await;
        app.join(to, &writer, "admin", true).await;
        assert_eq!(go(&app, &writer, book, to).await.1["code"], "move_download");
        app.join(to, &writer, "admin", false).await;
        assert_eq!(go(&app, &writer, book, to).await.1["code"], "move_download");
        app.join(from, &writer, "admin", true).await;
        // A program needs both rights, and both libraries.
        for (rights, libraries, expected) in [
            (&["edit"][..], None, 403),
            (&["add"][..], None, 403),
            (&["edit", "add"][..], Some(&[from][..]), 403),
            (&["edit", "add"][..], Some(&[from, to][..]), 200),
        ] {
            let program = app.program(&writer, Some(rights), libraries).await;
            assert_eq!(go(&app, &program, book, to).await.0, expected, "{rights:?}");
        }
    }

    #[sqlx::test]
    async fn what_cannot_be_moved_stays_whole(pool: PgPool) {
        let app = TestApp::new(pool);
        let (from, to, writer, _) = two(&app).await;
        let send = |library: Uuid, name: &'static str| {
            let (app, writer) = (&app, &writer);
            async move {
                let path = format!("/libraries/{library}/books");
                let (_, sent) = app.send_file(writer, &path, name, b"%PDF-same").await;
                sent["book_id"].as_str().unwrap().parse::<Uuid>().unwrap()
            }
        };
        let book = send(from, "a.pdf").await;
        assert_eq!(
            go(&app, &writer, book, from).await.1["code"],
            "move_same_library"
        );

        // The same file is there, then in the trash there.
        let same = send(to, "b.pdf").await;
        let (status, answer) = go(&app, &writer, book, to).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            (&answer["code"], &answer["params"]["id"]),
            (&json!("move_duplicate"), &json!(same))
        );
        let there = format!("/books/{}", same);
        app.post(&writer, &format!("{there}/trash"), Value::Null)
            .await;
        assert_eq!(go(&app, &writer, book, to).await.1["code"], "move_in_trash");
        sqlx::query("DELETE FROM books WHERE library_id = $1")
            .bind(to)
            .execute(&app.pool)
            .await
            .unwrap();

        // A column that is something else there.
        for (library, datatype) in [(from, "text"), (to, "int")] {
            sqlx::query(
                "INSERT INTO custom_columns (library_id, label, name, datatype) \
                 VALUES ($1, 'shelf', 'Shelf', $2)",
            )
            .bind(library)
            .bind(datatype)
            .execute(&app.pool)
            .await
            .unwrap();
        }
        let path = format!("/books/{book}");
        let edit = json!({ "custom": { "shelf": ["B2"] }, "authors": ["Someone"] });
        assert_eq!(app.patch(&writer, &path, edit).await, StatusCode::OK);
        let (_, answer) = go(&app, &writer, book, to).await;
        assert_eq!(
            (&answer["code"], &answer["params"]["column"]),
            (&json!("move_column"), &json!("Shelf"))
        );
        let record = app.get_json(&writer, &path).await;
        assert_eq!(
            (&record["library_id"], &record["authors"]),
            (&json!(from), &json!(["Someone"]))
        );

        app.post(&writer, &format!("{path}/trash"), Value::Null)
            .await;
        assert_eq!(
            go(&app, &writer, book, to).await.1["code"],
            "book_not_found"
        );
    }

    #[sqlx::test]
    async fn people_who_would_lose_the_book_are_counted_first(pool: PgPool) {
        let app = TestApp::new(pool);
        let (from, to, writer, book) = two(&app).await;
        let reader = app.member(from, "read", true).await;
        let both = app.member(from, "read", true).await;
        app.join(to, &both, "read", true).await;
        let path = format!("/books/{book}");
        app.put_json(
            &reader,
            &format!("{path}/appreciation"),
            json!({ "rating": 4 }),
        )
        .await;

        let (_, answer) = go(&app, &writer, book, to).await;
        assert_eq!(answer["code"], "move_access_lost");
        assert_eq!(answer["params"]["count"], 1);
        let sure = |library: Uuid| json!({ "library": library, "confirm": true });
        assert_eq!(
            app.post(&writer, &format!("{path}/move"), sure(to)).await,
            StatusCode::OK
        );
        assert_eq!(app.get(&reader, &path).await.0, StatusCode::FORBIDDEN);
        assert_eq!(app.get(&both, &path).await.0, StatusCode::OK);
        // What they wrote waits for them.
        app.post(&writer, &format!("{path}/move"), sure(from)).await;
        let kept = app.get_json(&reader, &format!("{path}/appreciation")).await;
        assert!(kept.to_string().contains('4'), "{kept}");

        // Each library knows of it, without the name of the other.
        let entries: Vec<(Uuid, String, Value)> = sqlx::query_as(
            "SELECT library_id, outcome, details FROM audit_log WHERE action = 'book.move' ORDER BY id",
        )
        .fetch_all(&app.pool)
        .await
        .unwrap();
        let entry = |library, way: &str| (library, "success".to_string(), json!({ "move": way }));
        let (out, back) = ("out", "in");
        assert_eq!(
            entries,
            [
                entry(from, out),
                entry(to, back),
                entry(to, out),
                entry(from, back)
            ]
        );
    }

    #[sqlx::test]
    async fn work_in_progress_follows_or_stops(pool: PgPool) {
        let app = TestApp::new(pool);
        let (from, to, writer, book) = two(&app).await;
        for (query, id) in [
            ("INSERT INTO completions (book_id) VALUES ($1)", book),
            ("UPDATE libraries SET completes = false WHERE id = $1", to),
            ("INSERT INTO cleanings (library_id) VALUES ($1)", from),
        ] {
            sqlx::query(query)
                .bind(id)
                .execute(&app.pool)
                .await
                .unwrap();
        }
        sqlx::query(
            "INSERT INTO cleaning_files (library_id, book_id, format) VALUES ($1, $2, 'EPUB')",
        )
        .bind(from)
        .bind(book)
        .execute(&app.pool)
        .await
        .unwrap();
        assert_eq!(go(&app, &writer, book, to).await.0, StatusCode::OK);
        let waiting = "SELECT (SELECT count(*) FROM completions WHERE state = 'waiting') \
                       + (SELECT count(*) FROM cleaning_files)";
        assert_eq!(count(&app, waiting).await, 0);

        // A task that read the former library before the move writes nothing.
        let mut db = app.pool.acquire().await.unwrap();
        let edit = serde_json::from_value(json!({ "authors": ["Late"] })).unwrap();
        let late = crate::routes::edit::apply(&mut db, from, book, &edit).await;
        assert!(matches!(late, Err(AppError::Rejected("book_not_found", _))));
        assert_eq!(count(&app, "SELECT count(*) FROM authors").await, 0);
    }

    #[sqlx::test]
    async fn two_moves_at_once_leave_one_place(pool: PgPool) {
        let app = TestApp::new(pool);
        let (_, to, writer, book) = two(&app).await;
        let third = app.library().await;
        app.join(third, &writer, "admin", true).await;
        let tags = json!({ "tags": ["One"] });
        app.patch(&writer, &format!("/books/{book}"), tags).await;
        let (a, b) = tokio::join!(go(&app, &writer, book, to), go(&app, &writer, book, third));
        let done = [&a, &b].iter().filter(|r| r.0 == StatusCode::OK).count();
        // One after the other, or one refused.
        assert!(done >= 1, "{a:?} {b:?}");
        let names = "SELECT count(*) FROM tags t JOIN book_tags u ON u.tag_id = t.id \
                     JOIN books b ON b.id = u.book_id AND b.library_id = t.library_id";
        assert_eq!(count(&app, names).await, 1);
        assert_eq!(count(&app, "SELECT count(*) FROM tags").await, 1);
    }

    #[sqlx::test]
    async fn a_library_does_not_get_too_many_columns(pool: PgPool) {
        let app = TestApp::new(pool);
        let (from, to, writer, book) = two(&app).await;
        sqlx::query(
            "INSERT INTO custom_columns (library_id, label, name, datatype) \
             SELECT $1, 'c' || n, 'c', 'text' FROM generate_series(1, $2) n",
        )
        .bind(to)
        .bind(MAX_COLUMNS)
        .execute(&app.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO custom_columns (library_id, label, name, datatype) \
             VALUES ($1, 'mine', 'Mine', 'text'), ($1, 'c1', 'c', 'text')",
        )
        .bind(from)
        .execute(&app.pool)
        .await
        .unwrap();
        let path = format!("/books/{book}");
        app.patch(&writer, &path, json!({ "custom": { "mine": ["x"] } }))
            .await;
        let (status, error) = go(&app, &writer, book, to).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["code"], "move_columns_full");
        assert_eq!(error["params"]["max"], MAX_COLUMNS);
        // Those that it already has are not a problem.
        let edit = json!({ "custom": { "mine": [], "c1": ["x"] } });
        app.patch(&writer, &path, edit).await;
        assert_eq!(go(&app, &writer, book, to).await.0, StatusCode::OK);
    }
}
