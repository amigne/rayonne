//! Books that a user may like, among all their libraries.

use axum::extract::{Path, Query, State};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::books::book_library;
use super::AppState;
use crate::auth::{self, AuthUser};
use crate::error::AppError;
use crate::filters::Scope;
use crate::taste::{self, Suggestions};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/recommendations", get(recommendations))
        .route("/books/:id/dismissal", put(dismiss).delete(allow))
}

#[derive(Deserialize)]
struct Limit {
    limit: Option<usize>,
}

/// From one or several libraries if asked, else from all of them.
async fn recommendations(
    State(state): State<AppState>,
    scope: Scope,
    Query(query): Query<Limit>,
) -> Result<Json<Suggestions>, AppError> {
    let limit = query.limit.unwrap_or(12).clamp(1, 50);
    let found = taste::suggest(&state.pool, scope.user, &scope.libraries, limit).await?;
    Ok(Json(found))
}

/// Never recommends a book again to this user.
async fn dismiss(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, &user, library_id).await?;
    sqlx::query("INSERT INTO dismissals (user_id, book_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(user.id)
        .bind(book_id)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

async fn allow(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    sqlx::query("DELETE FROM dismissals WHERE user_id = $1 AND book_id = $2")
        .bind(user.id)
        .bind(book_id)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{embeddings_server, index, TestApp, Token};

    /// Adds a book with these details.
    async fn book(app: &TestApp, library: Uuid, details: Value) -> Uuid {
        let writer = app.member(library, "read_write", false).await;
        let content = Uuid::new_v4();
        let book = app.book(library, "EPUB", content.as_bytes()).await;
        let status = app.patch(&writer, &format!("/books/{book}"), details).await;
        assert_eq!(status, StatusCode::OK);
        book
    }

    async fn rate(app: &TestApp, who: &Token, book: Uuid, rating: i32) {
        let path = format!("/books/{book}/appreciation");
        app.put_json(who, &path, json!({ "rating": rating })).await;
    }

    /// Each title, with what links it to which book.
    async fn found(app: &TestApp, who: &Token) -> Vec<(String, String, String)> {
        let answer = app.get_json(who, "/recommendations").await;
        let text = |v: &Value| v.as_str().unwrap().to_string();
        let results = answer["results"].as_array().unwrap().iter();
        results
            .map(|r| {
                (
                    text(&r["title"]),
                    text(&r["reason"]["kind"]),
                    text(&r["because"]["title"]),
                )
            })
            .collect()
    }

    fn lines(expected: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
        let own = |l: &(&str, &str, &str)| (l.0.into(), l.1.into(), l.2.into());
        expected.iter().map(own).collect()
    }

    #[sqlx::test]
    async fn each_interest_is_heard_and_explained(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", false).await;
        let mut liked = Vec::new();
        for (title, about) in [
            ("Dune", "desert planet empire spice worm galaxy prophecy"),
            ("Bread", "flour oven recipe butter sugar kitchen dough"),
        ] {
            liked.push(book(&app, library, json!({ "title": title, "comments": about })).await);
        }
        for (title, about) in [
            (
                "Hyperion",
                "desert planet empire pilgrim worm galaxy prophecy",
            ),
            (
                "Foundation",
                "distant planet empire spice future galaxy prophecy",
            ),
            ("Pastry", "flour oven recipe butter sugar kitchen cream"),
            (
                "Taxes",
                "income declaration forms deadline accountant office",
            ),
        ] {
            book(&app, library, json!({ "title": title, "comments": about })).await;
        }
        let _server = embeddings_server(&app).await;
        index(&app).await.unwrap();

        let answer = app.get_json(&reader, "/recommendations").await;
        assert_eq!(answer, json!({ "results": [], "rated": 0, "liked": 0 }));

        for id in &liked {
            rate(&app, &reader, *id, 5).await;
        }
        let mut suggested = found(&app, &reader).await;
        // One of each interest comes before a second one of the same.
        let first_two: Vec<&str> = suggested[..2].iter().map(|s| s.2.as_str()).collect();
        assert!(first_two.contains(&"Dune") && first_two.contains(&"Bread"));
        suggested.sort();
        let expected = [
            ("Foundation", "similar", "Dune"),
            ("Hyperion", "similar", "Dune"),
            ("Pastry", "similar", "Bread"),
        ];
        assert_eq!(suggested, lines(&expected));

        // What looks like a book that they disliked goes away.
        rate(&app, &reader, liked[1], 1).await;
        let suggested = found(&app, &reader).await;
        assert_eq!(suggested.len(), 2, "{suggested:?}");
        assert!(suggested.iter().all(|s| s.2 == "Dune"));

        // The rating of the other criteria counts as well.
        for criterion in ["writing", "content"] {
            let path = format!("/books/{}/appreciation", liked[0]);
            let body = json!({ "criterion": criterion, "rating": 1 });
            app.put_json(&reader, &path, body).await;
        }
        let answer = app.get_json(&reader, "/recommendations").await;
        assert_eq!(answer["liked"], 0, "average of 5, 5, 1 and 1");
    }

    #[sqlx::test]
    async fn names_are_enough_and_all_libraries_count(pool: PgPool) {
        let app = TestApp::new(pool);
        let (one, two) = (app.library().await, app.library().await);
        let reader = app.member(one, "read", false).await;
        let join = "INSERT INTO library_members (user_id, library_id, role) \
             SELECT user_id, $2, 'read' FROM library_members WHERE library_id = $1 AND role = 'read'";
        sqlx::query(join)
            .bind(one)
            .bind(two)
            .execute(&app.pool)
            .await
            .unwrap();
        let volume = |n: i32| {
            json!({ "title": format!("Saga {n}"), "authors": ["Ann Lee"], "series": "Saga",
                    "series_index": n })
        };
        let first = book(&app, one, volume(1)).await;
        for n in [4, 3, 2] {
            book(&app, one, volume(n)).await;
        }
        let other = json!({ "title": "Alone", "authors": ["Lee, Ann"] });
        let other = book(&app, two, other).await;
        // The same book in another library.
        book(&app, two, volume(1)).await;
        let bad = json!({ "title": "Bad", "authors": ["Bob Ray"], "tags": ["Rare"] });
        let bad = book(&app, one, bad).await;
        let worse = json!({ "title": "Worse", "authors": ["Bob Ray"], "tags": ["Rare", "Sea"] });
        book(&app, two, worse).await;
        let sea = json!({ "title": "Waves", "authors": ["Cy Fox"], "tags": ["Sea"] });
        let sea = book(&app, one, sea).await;
        let tides = json!({ "title": "Tides", "authors": ["Di Orr"], "tags": ["Sea"] });
        book(&app, two, tides).await;

        rate(&app, &reader, first, 5).await;
        rate(&app, &reader, bad, 1).await;
        rate(&app, &reader, sea, 4).await;
        let expected = [
            ("Saga 2", "series", "Saga 1"),
            ("Alone", "author", "Saga 1"),
            ("Tides", "tags", "Waves"),
        ];
        assert_eq!(found(&app, &reader).await, lines(&expected));
        let answer = app
            .get_json(&reader, &format!("/recommendations?library={two}"))
            .await;
        assert_eq!(answer["results"].as_array().unwrap().len(), 2);
        assert_eq!(answer["results"][0]["because"]["rating"], 5.0);

        // Read elsewhere: not news any more, and neither is the volume refused.
        let read = json!({ "status": "read" });
        app.put_json(&reader, &format!("/books/{other}/status"), read)
            .await;
        let answer = app.get_json(&reader, "/recommendations").await;
        let next = answer["results"][0]["id"].as_str().unwrap().to_string();
        let path = format!("/books/{next}/dismissal");
        app.put_json(&reader, &path, json!({})).await;
        let expected = [("Tides", "tags", "Waves")];
        assert_eq!(found(&app, &reader).await, lines(&expected));
        // Only for this reader, and they can change their mind.
        assert_eq!(app.delete(&reader, &path).await, StatusCode::OK);
        assert_eq!(found(&app, &reader).await.len(), 2);

        // A lost library gives neither books nor reasons.
        sqlx::query("DELETE FROM library_members WHERE library_id = $1 AND role = 'read'")
            .bind(one)
            .execute(&app.pool)
            .await
            .unwrap();
        assert_eq!(found(&app, &reader).await, []);
        let status = app.put_json(&reader, &path, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
}
