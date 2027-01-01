//! Keeping the names of a library consistent. See [`crate::names`].

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::AppState;
use crate::audit;
use crate::auth::{self, AuthUser};
use crate::db;
use crate::error::AppError;
use crate::names::{self, Field};
use crate::routes::edit::MAX_NAME_CHARS;
use crate::words::Turn;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/libraries/:id/names/duplicates", get(duplicates))
        .route("/libraries/:id/names/merge", post(merge))
        .route("/libraries/:id/names/distinct", post(distinct))
}

const MAX_NAMES: usize = 200;
/// Groups given for each field. Merging some makes room for others.
const MAX_GROUPS: usize = 200;

async fn duplicates(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, library).await?;
    let turn = Turn::take(user.who()).await?;
    let fields = turn.run(async move {
        let mut fields = Map::new();
        for field in Field::ALL {
            let groups = names::duplicates(&state.pool, field, library).await?;
            let shown = groups.iter().take(MAX_GROUPS).map(|group| {
                let names = group.iter();
                names
                    .map(|(name, books)| json!({ "name": name, "books": books }))
                    .collect::<Value>()
            });
            let shown: Value = shown.collect();
            let answer = json!({ "total": groups.len(), "groups": shown });
            fields.insert(field.name().to_string(), answer);
        }
        Ok(fields)
    });
    Ok(Json(Value::Object(fields.await?)))
}

/// All together: the audit log keeps them.
const MAX_NAMES_BYTES: usize = 64 << 10;
/// Of the names that are told to be different, for each field of a library.
const MAX_DISTINCT_BYTES: i64 = 2 << 20;

#[derive(Deserialize)]
struct Names {
    field: String,
    names: Vec<String>,
}

impl Names {
    fn check(&self) -> Result<Field, AppError> {
        let bytes: usize = self.names.iter().map(String::len).sum();
        if self.names.is_empty() || self.names.len() > MAX_NAMES || bytes > MAX_NAMES_BYTES {
            return Err(AppError::rejected("names_invalid", "invalid names"));
        }
        Field::parse(&self.field)
            .ok_or_else(|| AppError::rejected("field_unknown", "unknown field"))
    }
}

#[derive(Deserialize)]
struct Merge {
    #[serde(flatten)]
    old: Names,
    /// The name to use instead, new or not.
    into: String,
}

async fn merge(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
    Json(request): Json<Merge>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, library).await?;
    let field = request.old.check()?;
    let into = request.into.trim();
    if into.is_empty() || into.chars().count() > MAX_NAME_CHARS {
        return Err(AppError::rejected("name_invalid", "invalid name"));
    }
    audit::target(field.name(), None, into);

    let mut tries = 0;
    let merged = loop {
        let mut tx = state.pool.begin().await?;
        match names::merge(&mut tx, field, library, into, &request.old.names).await {
            Ok(merged) => {
                tx.commit().await?;
                break merged;
            }
            Err(e) => {
                let e = e.downcast::<sqlx::Error>().map_err(AppError::from)?;
                // Someone saves a book with one of these names, and each waits for the other.
                tries += 1;
                if !db::is_deadlock(&e) || tries == db::TRIES {
                    return Err(e.into());
                }
            }
        }
    };
    audit::detail("books", merged.books);
    Ok(Json(
        json!({ "books": merged.books, "unknown": merged.unknown }),
    ))
}

/// These names look alike, but are not the same. They are no longer proposed.
async fn distinct(
    State(state): State<AppState>,
    user: AuthUser,
    Path(library): Path<Uuid>,
    Json(mut request): Json<Names>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, library).await?;
    let field = request.check()?;
    request.names.sort();
    request.names.dedup();
    if request.names.len() < 2 || request.names[0].is_empty() {
        return Err(AppError::rejected("names_invalid", "invalid names"));
    }
    // They are all read to look for names that are alike.
    let is_full: bool = sqlx::query_scalar(
        "SELECT COALESCE(sum(octet_length(array_to_string(names, '')) + 100 * cardinality(names)), 0) > $3 \
         FROM distinct_names WHERE library_id = $1 AND field = $2",
    )
    .bind(library)
    .bind(field.name())
    .bind(MAX_DISTINCT_BYTES)
    .fetch_one(&state.pool)
    .await?;
    if is_full {
        return Err(AppError::rejected("too_large", "too many different names"));
    }
    sqlx::query(
        "INSERT INTO distinct_names (library_id, field, names) SELECT $1, $2, $3 \
         WHERE NOT EXISTS (SELECT FROM distinct_names \
           WHERE library_id = $1 AND field = $2 AND names = $3)",
    )
    .bind(library)
    .bind(field.name())
    .bind(&request.names)
    .execute(&state.pool)
    .await?;
    Ok(Json(json!({ "status": "ok" })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::TestApp;

    #[sqlx::test]
    async fn merging_changes_all_the_books(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let reader = app.member(library, "read", true).await;
        let mut books = Vec::new();
        for (i, edit) in [
            json!({ "authors": ["J. K. Rowling"], "tags": ["Fantasy"], "series": "Harry Potter" }),
            json!({ "authors": ["X", "Rowling, J.K.", "J. K. Rowling"], "tags": ["fantasy", "Fantasy", "Art"] }),
            json!({ "authors": ["J. K. Rowling", "Y"], "tags": ["fantasy", "Arts"], "publisher": "Gallimard" }),
            json!({ "authors": ["Rowling, J.K."], "publisher": "Éditions Gallimard", "series": "Harry  Potter" }),
        ]
        .into_iter()
        .enumerate()
        {
            let book = app.book(library, "PDF", &[i as u8]).await;
            let path = format!("/books/{book}");
            app.patch(&writer, &path, edit).await;
            books.push(path);
        }
        // Another library has its own names.
        let other = app.library().await;
        let elsewhere = app.member(other, "read_write", false).await;
        let foreign = format!("/books/{}", app.book(other, "PDF", b"other").await);
        app.patch(&elsewhere, &foreign, json!({ "tags": ["fantasy"] }))
            .await;
        let view = json!({ "name": "V", "settings": { "mode": "grid", "sort": "title", "order": "asc",
            "filters": { "tag": ["fantasy"] } } });
        assert_eq!(app.post(&writer, "/views", view).await, StatusCode::OK);

        let path = |rest: &str| format!("/libraries/{library}/names/{rest}");
        let found = app.get_json(&writer, &path("duplicates")).await;
        let one = |a: &str, n: i64, b: &str, m: i64| json!([{ "name": a, "books": n }, { "name": b, "books": m }]);
        assert_eq!(
            found["authors"]["groups"],
            json!([one("J. K. Rowling", 3, "Rowling, J.K.", 2)])
        );
        assert_eq!(found["tags"]["total"], 2);
        assert_eq!(found["publishers"]["total"], 1);
        assert_eq!(found["series"]["total"], 1);

        let distinct = json!({ "field": "tags", "names": ["Arts", "Art"] });
        app.post_json(&writer, &path("distinct"), distinct.clone())
            .await;
        // Long ones too, once.
        let long: Vec<String> = (0..60).map(|n| format!("{n}{}", "é".repeat(498))).collect();
        for _ in 0..2 {
            let long = json!({ "field": "series", "names": long });
            app.post_json(&writer, &path("distinct"), long).await;
        }
        let known: i64 =
            sqlx::query_scalar("SELECT count(*) FROM distinct_names WHERE field = 'series'")
                .fetch_one(&app.pool)
                .await
                .unwrap();
        assert_eq!(known, 1);
        // A name alone, or none, is not different from anything.
        for names in [json!(["Art"]), json!(["Art", "Art"]), json!(["", "Art"])] {
            let wrong = json!({ "field": "tags", "names": names });
            let status = app.post(&writer, &path("distinct"), wrong).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }
        // Up to some size.
        sqlx::query(
            "INSERT INTO distinct_names (library_id, field, names) \
             SELECT $1, 'tags', ARRAY[n || repeat('x', 60000)] FROM generate_series(1, 40) n",
        )
        .bind(library)
        .execute(&app.pool)
        .await
        .unwrap();
        let status = app.post(&writer, &path("distinct"), distinct).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let found = app.get_json(&writer, &path("duplicates")).await;
        assert_eq!(
            found["tags"]["groups"],
            json!([one("fantasy", 2, "Fantasy", 2)])
        );

        let merge = |field: &str, names: Value, into: &str| json!({ "field": field, "names": names, "into": into });
        let tags = merge("tags", json!(["Fantasy", "fantasy"]), "Fantasy");
        let status = app.post(&reader, &path("merge"), tags.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let status = app.get(&reader, &path("duplicates")).await.0;
        assert_eq!(status, StatusCode::FORBIDDEN);
        for wrong in [
            merge("languages", json!(["a"]), "b"),
            merge("tags", json!([]), "b"),
            merge("tags", json!(["a"]), " "),
            merge("tags", json!(["a".repeat(MAX_NAMES_BYTES + 1)]), "b"),
            merge("tags", json!(["a"]), &"b".repeat(MAX_NAME_CHARS + 1)),
        ] {
            let status = app.post(&writer, &path("merge"), wrong).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }

        // Those in the trash too, since they can come back.
        app.post(&writer, &format!("{}/trash", books[2]), json!({}))
            .await;
        assert_eq!(
            app.post_json(&writer, &path("merge"), tags).await["books"],
            2
        );
        let authors = merge(
            "authors",
            json!(["J. K. Rowling", "Rowling, J.K."]),
            "J.K. Rowling",
        );
        assert_eq!(
            app.post_json(&writer, &path("merge"), authors).await["books"],
            4
        );
        let publishers = json!(["Nobody", "Éditions Gallimard", "Nobody"]);
        let publishers = merge("publishers", publishers, "Gallimard");
        assert_eq!(
            app.post_json(&writer, &path("merge"), publishers).await,
            json!({ "books": 1, "unknown": ["Nobody"] })
        );
        let series = merge("series", json!(["Harry  Potter"]), "Harry Potter");
        app.post_json(&writer, &path("merge"), series).await;
        app.post(&writer, &format!("{}/restore", books[2]), json!({}))
            .await;

        let mut after = Vec::new();
        for book in &books {
            let book = app.get_json(&writer, book).await;
            after.push(json!([
                book["authors"],
                book["tags"],
                book["publisher"],
                book["series"]
            ]));
        }
        let name = "J.K. Rowling";
        assert_eq!(
            Value::from(after),
            json!([
                [[name], ["Fantasy"], null, "Harry Potter"],
                [["X", name], ["Art", "Fantasy"], null, null],
                [[name, "Y"], ["Arts", "Fantasy"], "Gallimard", null],
                [[name], [], "Gallimard", "Harry Potter"]
            ])
        );
        let sorts: Vec<String> = sqlx::query_scalar(
            "SELECT author_sort FROM books WHERE library_id = $1 ORDER BY author_sort",
        )
        .bind(library)
        .fetch_all(&app.pool)
        .await
        .unwrap();
        assert_eq!(
            sorts,
            [
                "Rowling, J.K.",
                "Rowling, J.K.",
                "Rowling, J.K. & Y",
                "X & Rowling, J.K."
            ]
        );
        let found = app.get_json(&writer, &path("duplicates")).await;
        for field in Field::ALL {
            assert_eq!(found[field.name()]["total"], 0, "{field:?}");
        }
        assert_eq!(
            app.get_json(&elsewhere, &foreign).await["tags"],
            json!(["fantasy"])
        );
        let views = app.get_json(&writer, "/views").await;
        assert_eq!(
            views["views"][0]["settings"]["filters"]["tag"],
            json!(["fantasy", "Fantasy"])
        );
        // The search finds the new name.
        let found = app
            .get_json(&writer, &format!("/libraries/{library}/search?q=rowling"))
            .await;
        assert_eq!(found["results"].as_array().unwrap().len(), 4);
        let details: Vec<String> = sqlx::query_scalar(
            "SELECT target || ' ' || details::text FROM audit_log \
             WHERE action = 'library.merge' AND outcome = 'success' AND target_kind = 'tags'",
        )
        .fetch_all(&app.pool)
        .await
        .unwrap();
        assert_eq!(details, [r#"Fantasy {"books": 2, "names": ["fantasy"]}"#]);
    }
}
