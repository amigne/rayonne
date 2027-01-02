//! What the online reader needs besides the files: comic pages and settings.

use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use super::books::{book_library, open_format};
use super::AppState;
use crate::auth::{self, AuthUser};
use crate::error::AppError;
use crate::kind::Kind;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/books/:id/formats/:format/pages", get(comic_pages))
        .route("/books/:id/formats/:format/pages/:page", get(comic_page))
        .route(
            "/books/:id/reader-settings",
            get(get_settings).put(put_settings),
        )
}

/// The object of a comic to read. As with the other formats, library access is enough.
async fn comic_key(
    state: &AppState,
    user: &AuthUser,
    book_id: Uuid,
    format: &str,
) -> Result<String, AppError> {
    let file = open_format(state, user, book_id, format).await?;
    if !matches!(file.format.as_str(), "CBZ" | "CBR") {
        return Err(AppError::rejected(
            "not_a_comic",
            "this format is not a comic",
        ));
    }
    file.stored_key()
}

async fn comic_pages(
    State(state): State<AppState>,
    user: AuthUser,
    Path((book_id, format)): Path<(Uuid, String)>,
) -> Result<Json<Value>, AppError> {
    let key = comic_key(&state, &user, book_id, &format).await?;
    let comic = state.comics.get(user.who(), &state.store, &key).await?;
    Ok(Json(json!({ "pages": comic.page_count() })))
}

async fn comic_page(
    State(state): State<AppState>,
    user: AuthUser,
    Path((book_id, format, page)): Path<(Uuid, String, usize)>,
) -> Result<Response, AppError> {
    let key = comic_key(&state, &user, book_id, &format).await?;
    let comic = state.comics.get(user.who(), &state.store, &key);
    let (content_type, content) = state.comics.page(user.who(), comic, page).await?;
    let headers = [
        (header::CONTENT_TYPE, content_type.to_string()),
        (header::CONTENT_LENGTH, content.len().to_string()),
    ];
    Ok((headers, content.body()).into_response())
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
struct ReaderSettings {
    double_page: bool,
    /// Pages go from right to left. None for the direction of the type.
    rtl: Option<bool>,
}

async fn get_settings(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, &user, library_id).await?;
    let settings: Option<ReaderSettings> = sqlx::query_as(
        "SELECT double_page, rtl FROM reader_settings WHERE user_id = $1 AND book_id = $2",
    )
    .bind(user.id)
    .bind(book_id)
    .fetch_optional(&state.pool)
    .await?;
    let kind: Option<Kind> = sqlx::query_scalar("SELECT kind FROM books WHERE id = $1")
        .bind(book_id)
        .fetch_optional(&state.pool)
        .await?;
    Ok(Json(json!({ "settings": settings, "type": kind })))
}

async fn put_settings(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(settings): Json<ReaderSettings>,
) -> Result<Json<Value>, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, &user, library_id).await?;
    sqlx::query(
        "INSERT INTO reader_settings (user_id, book_id, double_page, rtl) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (user_id, book_id) \
         DO UPDATE SET double_page = EXCLUDED.double_page, rtl = EXCLUDED.rtl",
    )
    .bind(user.id)
    .bind(book_id)
    .bind(settings.double_page)
    .bind(settings.rtl)
    .execute(&state.pool)
    .await?;
    Ok(Json(json!({ "settings": settings })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{rar, zip, TestApp};

    #[sqlx::test]
    async fn comics_are_read_page_by_page(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", false).await;
        let outsider = app.user().await;
        let files: &[(&str, &[u8])] = &[("p10.jpg", b"last"), ("p2.jpg", b"first")];
        // The extension does not always match the content.
        for (format, data) in [
            ("CBR", rar(files)),
            ("CBZ", zip(files)),
            ("CBR", zip(files)),
        ] {
            let book = app.book(library, format, &data).await;
            let base = format!("/books/{book}/formats/{format}/pages");
            assert_eq!(app.get_json(&reader, &base).await["pages"], 2);
            let ok = |content: &[u8]| (StatusCode::OK, content.to_vec());
            assert_eq!(app.get(&reader, &format!("{base}/0")).await, ok(b"first"));
            assert_eq!(app.get(&reader, &format!("{base}/1")).await, ok(b"last"));
            let (status, _) = app.get(&reader, &format!("{base}/2")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            for path in [base.clone(), format!("{base}/0")] {
                let (status, _) = app.get(&outsider, &path).await;
                assert_eq!(status, StatusCode::FORBIDDEN);
            }
        }
        let broken = app.book(library, "CBR", b"Rar!\x1a\x07\x01\x00???").await;
        let path = format!("/books/{broken}/formats/CBR/pages");
        let (status, body) = app.get(&reader, &path).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(answer["code"], "damaged");
    }

    #[sqlx::test]
    async fn settings_are_kept_per_user_and_book(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "CBZ", b"").await;
        let other_book = app.book(library, "CBZ", b"").await;
        let one = app.member(library, "read", false).await;
        let two = app.member(library, "read", false).await;
        let path = format!("/books/{book}/reader-settings");
        let manga = json!({ "double_page": true, "rtl": true });
        app.put_json(&one, &path, json!({ "double_page": true, "rtl": false }))
            .await;
        app.put_json(&one, &path, manga.clone()).await;
        assert_eq!(app.get_json(&one, &path).await["settings"], manga);
        assert_eq!(app.get_json(&two, &path).await["settings"], Value::Null);
        let other = format!("/books/{other_book}/reader-settings");
        assert_eq!(app.get_json(&one, &other).await["settings"], Value::Null);

        // Who only chose the double page follows the type of the document.
        let change = json!({ "type": "manga" });
        let writer = app.member(library, "read_write", false).await;
        app.patch(&writer, &format!("/books/{book}"), change).await;
        let found = app.get_json(&two, &path).await;
        assert_eq!(found, json!({ "settings": null, "type": "manga" }));
        app.put_json(&two, &path, json!({ "double_page": true }))
            .await;
        let kept = json!({ "double_page": true, "rtl": null });
        assert_eq!(app.get_json(&two, &path).await["settings"], kept);

        let outsider = app.user().await;
        let status = app.put_json(&outsider, &path, manga).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
}
