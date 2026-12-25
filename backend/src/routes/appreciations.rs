//! Ratings from 1 to 5, each with an optional review, by criterion. All criteria
//! are about the book, except the quality of the ebook, which is about one file.

use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use super::books::book_library;
use super::AppState;
use crate::auth::{self, AuthUser};
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/books/:id/appreciation",
            get(my_appreciations)
                .put(set_appreciation)
                .delete(delete_appreciation),
        )
        .route("/books/:id/appreciations", get(book_appreciations))
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Criterion {
    #[default]
    Overall,
    Writing,
    Content,
    Ebook,
}

impl Criterion {
    fn name(self) -> &'static str {
        match self {
            Criterion::Overall => "overall",
            Criterion::Writing => "writing",
            Criterion::Content => "content",
            Criterion::Ebook => "ebook",
        }
    }
}

/// What a rating is about.
#[derive(Deserialize)]
struct Target {
    #[serde(default)]
    criterion: Criterion,
    /// The file rated, for the quality of the ebook only.
    format: Option<String>,
}

impl Target {
    fn format(&self) -> Result<Option<String>, AppError> {
        match (&self.format, self.criterion) {
            (Some(format), Criterion::Ebook) => Ok(Some(format.to_uppercase())),
            (None, Criterion::Ebook) => Err(AppError::rejected(
                "rating_needs_format",
                "this criterion needs a format",
            )),
            (None, _) => Ok(None),
            (Some(_), _) => Err(AppError::rejected(
                "rating_without_format",
                "this criterion is about the book, not a format",
            )),
        }
    }
}

async fn ensure_access(state: &AppState, user: &AuthUser, book_id: Uuid) -> Result<(), AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, user, library_id).await?;
    Ok(())
}

#[derive(Serialize, sqlx::FromRow)]
struct Mine {
    criterion: String,
    format: Option<String>,
    rating: i16,
    review: Option<String>,
    shared: bool,
    updated_at: String,
}

async fn my_appreciations(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    ensure_access(&state, &user, book_id).await?;
    let mine: Vec<Mine> = sqlx::query_as(
        "SELECT criterion, format, rating, review, shared, updated_at::text FROM appreciations \
         WHERE user_id = $1 AND book_id = $2 ORDER BY criterion, format",
    )
    .bind(user.id)
    .bind(book_id)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!({ "appreciations": mine })))
}

#[derive(Deserialize)]
struct SetAppreciation {
    #[serde(flatten)]
    target: Target,
    rating: i16,
    review: Option<String>,
    /// Unchanged when missing; a new rating is private.
    shared: Option<bool>,
}

async fn set_appreciation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(body): Json<SetAppreciation>,
) -> Result<Json<Value>, AppError> {
    ensure_access(&state, &user, book_id).await?;
    if !(1..=5).contains(&body.rating) {
        return Err(AppError::rejected(
            "rating_invalid",
            "a rating goes from 1 to 5",
        ));
    }
    let format = body.target.format()?;
    if let Some(format) = &format {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM book_formats WHERE book_id = $1 AND format = $2)",
        )
        .bind(book_id)
        .bind(format)
        .fetch_one(&state.pool)
        .await?;
        if !exists {
            return Err(AppError::rejected(
                "format_not_found",
                "the book does not have this format",
            ));
        }
    }
    sqlx::query(
        "INSERT INTO appreciations (user_id, book_id, criterion, format, rating, review, shared) \
         VALUES ($1, $2, $3, $4, $5, NULLIF(trim($6), ''), COALESCE($7, false)) \
         ON CONFLICT (user_id, book_id, criterion, format) \
         DO UPDATE SET rating = EXCLUDED.rating, review = EXCLUDED.review, \
         shared = COALESCE($7, appreciations.shared), updated_at = now()",
    )
    .bind(user.id)
    .bind(book_id)
    .bind(body.target.criterion.name())
    .bind(format)
    .bind(body.rating)
    .bind(body.review)
    .bind(body.shared)
    .execute(&state.pool)
    .await?;
    Ok(Json(json!({ "status": "saved" })))
}

async fn delete_appreciation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Query(target): Query<Target>,
) -> Result<Json<Value>, AppError> {
    sqlx::query(
        "DELETE FROM appreciations WHERE user_id = $1 AND book_id = $2 AND criterion = $3 \
         AND format IS NOT DISTINCT FROM $4",
    )
    .bind(user.id)
    .bind(book_id)
    .bind(target.criterion.name())
    .bind(target.format()?)
    .execute(&state.pool)
    .await?;
    Ok(Json(json!({ "status": "deleted" })))
}

#[derive(Serialize, sqlx::FromRow)]
struct Average {
    criterion: String,
    format: Option<String>,
    count: i64,
    average: f64,
}

#[derive(Serialize, sqlx::FromRow)]
struct Review {
    user: Option<String>,
    criterion: String,
    format: Option<String>,
    rating: i16,
    review: Option<String>,
    updated_at: String,
}

/// The ratings shared with the library, and their averages by criterion.
/// Private ratings count nowhere: an average of one or two would reveal them.
async fn book_appreciations(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    ensure_access(&state, &user, book_id).await?;
    let averages: Vec<Average> = sqlx::query_as(
        "SELECT criterion, format, count(*), avg(rating)::float8 AS average FROM appreciations \
         WHERE book_id = $1 AND shared GROUP BY criterion, format ORDER BY criterion, format",
    )
    .bind(book_id)
    .fetch_all(&state.pool)
    .await?;
    let reviews: Vec<Review> = sqlx::query_as(
        "SELECT u.name AS user, a.criterion, a.format, a.rating, a.review, \
         a.updated_at::text FROM appreciations a \
         JOIN users u ON u.id = a.user_id WHERE a.book_id = $1 AND a.shared \
         ORDER BY a.updated_at DESC",
    )
    .bind(book_id)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!({ "averages": averages, "reviews": reviews })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::TestApp;

    #[sqlx::test]
    async fn criteria_and_formats_are_rated_independently(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"x").await;
        sqlx::query(
            "INSERT INTO book_formats (book_id, format, original_name) VALUES ($1, 'PDF', 'x')",
        )
        .bind(book)
        .execute(&app.pool)
        .await
        .unwrap();
        let one = app.member(library, "read", false).await;
        let two = app.member(library, "read", false).await;
        let path = format!("/books/{book}/appreciation");
        let rate = |criterion: &str, format: Option<&str>, rating: i16, review: &str| {
            json!({ "criterion": criterion, "format": format, "rating": rating,
                "review": review, "shared": true })
        };
        for body in [
            rate("overall", None, 1, "first thought"),
            rate("overall", None, 5, "Great"),
            rate("writing", None, 4, " "),
            rate("ebook", Some("epub"), 1, "Broken"),
            rate("ebook", Some("PDF"), 5, "Clean"),
        ] {
            assert_eq!(app.put_json(&one, &path, body).await, StatusCode::OK);
        }
        app.put_json(&two, &path, rate("overall", None, 2, ""))
            .await;

        let mine = app.get_json(&one, &path).await;
        let summary: Vec<Value> = mine["appreciations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| json!([a["criterion"], a["format"], a["rating"], a["review"]]))
            .collect();
        assert_eq!(
            json!(summary),
            json!([
                ["ebook", "EPUB", 1, "Broken"],
                ["ebook", "PDF", 5, "Clean"],
                ["overall", null, 5, "Great"],
                ["writing", null, 4, null]
            ])
        );
        let all = app.get_json(&two, &format!("{path}s")).await;
        assert_eq!(
            all["averages"][2],
            json!({ "criterion": "overall", "format": null, "count": 2, "average": 3.5 })
        );
        assert_eq!(all["averages"][0]["average"], 1.0);
        assert_eq!(all["reviews"].as_array().unwrap().len(), 5);

        for bad in [
            rate("ebook", None, 3, ""),
            rate("ebook", Some("CBZ"), 3, ""),
            rate("writing", Some("EPUB"), 3, ""),
            rate("overall", None, 6, ""),
        ] {
            let status = app.put_json(&one, &path, bad.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        }

        let query = "criterion=ebook&format=EPUB";
        app.delete(&one, &format!("{path}?{query}")).await;
        let left = app.get_json(&one, &path).await;
        assert_eq!(left["appreciations"].as_array().unwrap().len(), 3);
        assert_eq!(left["appreciations"][0]["format"], "PDF");
    }

    #[sqlx::test]
    async fn ratings_are_private_until_shared(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"x").await;
        let author = app.member(library, "read", false).await;
        let reader = app.member(library, "read", false).await;
        let path = format!("/books/{book}/appreciation");
        let all = format!("{path}s");
        let nothing = json!({ "averages": [], "reviews": [] });

        let private = json!({ "rating": 2, "review": "Secret" });
        app.put_json(&author, &path, private.clone()).await;
        assert_eq!(app.get_json(&reader, &all).await, nothing);
        let mine = app.get_json(&author, &path).await;
        assert_eq!(mine["appreciations"][0]["shared"], false);

        let share = json!({ "rating": 2, "review": "Public", "shared": true });
        app.put_json(&author, &path, share).await;
        app.put_json(&reader, &path, json!({ "rating": 5 })).await;
        let seen = app.get_json(&reader, &all).await;
        assert_eq!(seen["averages"][0]["count"], 1);
        assert_eq!(seen["averages"][0]["average"], 2.0);
        assert_eq!(seen["reviews"][0]["review"], "Public");
        assert_eq!(seen["reviews"][0]["user"], Value::Null);
        assert!(!seen.to_string().contains("@example.org"), "{seen}");

        let undo = json!({ "rating": 2, "review": "Public", "shared": false });
        app.put_json(&author, &path, undo).await;
        assert_eq!(app.get_json(&reader, &all).await, nothing);
    }

    #[sqlx::test]
    async fn ebook_quality_does_not_affect_recommendations(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let liked = app.book(library, "EPUB", b"1").await;
        let other = app.book(library, "EPUB", b"2").await;
        let admin = app.member(library, "admin", false).await;
        let _server = crate::test_support::embeddings_server(&app).await;
        crate::test_support::index(&app).await.unwrap();
        let found = || async {
            app.get_json(&admin, "/recommendations").await["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["id"].clone())
                .collect::<Vec<_>>()
        };
        let quality = json!({ "criterion": "ebook", "format": "EPUB", "rating": 5 });
        for book in [liked, other] {
            let path = format!("/books/{book}/appreciation");
            app.put_json(&admin, &path, quality.clone()).await;
        }
        assert!(found().await.is_empty());
        let path = format!("/books/{liked}/appreciation");
        app.put_json(&admin, &path, json!({ "rating": 5 })).await;
        assert_eq!(found().await, [json!(other)]);
    }

    #[sqlx::test(migrations = false)]
    async fn existing_ratings_become_overall_ratings(pool: PgPool) {
        let migrations = sqlx::migrate!("./migrations");
        let apply = |from: i64, to: i64| {
            let sql: Vec<_> = migrations
                .iter()
                .filter(|m| (from..=to).contains(&m.version))
                .map(|m| m.sql.clone())
                .collect();
            let pool = pool.clone();
            async move {
                for sql in sql {
                    sqlx::raw_sql(sql).execute(&pool).await.unwrap();
                }
            }
        };
        apply(1, 13).await;
        sqlx::raw_sql(
            "INSERT INTO users (email, password_hash) VALUES ('a@example.org', ''), \
             ('b@example.org', ''); \
             INSERT INTO libraries (name) VALUES ('L'); \
             INSERT INTO books (library_id, title) SELECT id, 'B' FROM libraries; \
             INSERT INTO appreciations (user_id, book_id, rating, review) \
             SELECT u.id, b.id, CASE WHEN u.email = 'a@example.org' THEN 5 ELSE 2 END, \
             CASE WHEN u.email = 'a@example.org' THEN 'Kept' END FROM users u, books b",
        )
        .execute(&pool)
        .await
        .unwrap();
        apply(14, 14).await;
        let rows: Vec<(String, Option<String>, i16, Option<String>)> = sqlx::query_as(
            "SELECT criterion, format, rating, review FROM appreciations ORDER BY rating",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            rows,
            [
                ("overall".to_string(), None, 2, None),
                ("overall".to_string(), None, 5, Some("Kept".to_string())),
            ]
        );
    }
}
