//! The images that someone can choose as the cover of a book. Nothing is saved here: the one
//! that is chosen comes back with `PUT /books/{id}/cover`.
//!
//! The covers of the sources have their routes in `proposals`.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::prelude::{Engine, BASE64_STANDARD};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::edit::{writable_book, MAX_COVER_BYTES};
use super::AppState;
use crate::apart;
use crate::auth::{share, AuthUser};
use crate::comic::blocking;
use crate::error::AppError;
use crate::inside;
use crate::outside::{Refused, Visitor};
use crate::ratelimit::TokenRate;
use crate::reading_copies;

/// Files that are looked at together, for everybody: each can be large.
static PLACES: Semaphore = Semaphore::const_new(2);
const PATIENCE: Duration = Duration::from_secs(120);
/// Addresses that a person can give in an hour. The server must not be a way to load others.
const ADDRESSES_EACH_HOUR: f64 = 60.0;

static VISITOR: LazyLock<Visitor> = LazyLock::new(Visitor::new);
static ADDRESSES: LazyLock<TokenRate> =
    LazyLock::new(|| TokenRate::of(ADDRESSES_EACH_HOUR, Duration::from_secs(3600)));

pub fn routes() -> Router<AppState> {
    Router::new().route("/books/:id/covers", get(inside)).route(
        "/books/:id/covers/address",
        post(at_address).layer(DefaultBodyLimit::max(super::MAX_SMALL_BODY)),
    )
}

/// The images in the files of a book, as JPEG. The same one is only there once.
async fn inside(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    writable_book(&state, &user, book_id).await?;
    // A file for Kindle is read from the EPUB made from it.
    let files: Vec<(String, String, bool)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT f.format, {}, r.object_key IS NOT NULL FROM book_formats f {} \
         WHERE f.book_id = $1 AND f.object_key IS NOT NULL \
         AND (f.format = ANY($2) OR r.object_key IS NOT NULL) \
         ORDER BY array_position($2, f.format), f.format",
        reading_copies::KEY,
        reading_copies::JOIN
    )))
    .bind(book_id)
    .bind(["EPUB", "PDF", "CBZ", "CBR"].as_slice())
    .fetch_all(&state.pool)
    .await?;

    let _reading = share::to_read(&user).await?;
    let place = tokio::time::timeout(PATIENCE, PLACES.acquire()).await;
    let _place = place
        .map_err(|_| AppError::TooFast(5))?
        .map_err(anyhow::Error::from)?;
    let mut images: Vec<(String, Vec<inside::Place>, Vec<u8>)> = Vec::new();
    for (format, key, is_copy) in files {
        let store = Arc::clone(&state.store);
        let file = blocking(move || Ok(store.whole(&key)?)).await?;
        for (places, image) in inside::find(if is_copy { "EPUB" } else { &format }, &file)
            .await?
            .0
        {
            if images.iter().all(|(_, _, known)| *known != image) {
                images.push((format.clone(), places, image));
            }
        }
    }
    let images = images.into_iter().map(|(format, places, image)| {
        json!({ "format": format, "places": places, "image": BASE64_STANDARD.encode(image) })
    });
    Ok(Json(json!({ "images": images.collect::<Vec<_>>() })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    address: String,
}

/// The image at an address of the web, as a JPEG that can replace the cover.
async fn at_address(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(asked): Json<Asked>,
) -> Result<Response, AppError> {
    writable_book(&state, &user, book_id).await?;
    let spent = ADDRESSES.spend(&user.id.to_string());
    spent.map_err(AppError::TooFast)?;
    let image = VISITOR
        .get(&asked.address, "image/*", MAX_COVER_BYTES)
        .await;
    let image = image.map_err(|refused| {
        let (code, message) = match refused {
            Refused::Address => ("image_address", "not the address of a public website"),
            Refused::Unreachable => ("image_unreachable", "nothing could be read there"),
            Refused::TooLarge => ("image_too_large", "the image is too large"),
        };
        AppError::rejected(code, message)
    })?;
    let _reading = share::to_read(&user).await?;
    let Some(image) = apart::cover(&image).await? else {
        return Err(AppError::rejected(
            "image_unreadable",
            "this is not an image that can be read",
        ));
    };
    let headers = [
        (header::CONTENT_TYPE, "image/jpeg"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    Ok((headers, image).into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use image::ImageFormat;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{image, zip, TestApp};

    fn comic(pages: &[&[u8]], info: &str) -> Vec<u8> {
        let names: Vec<String> = (0..pages.len()).map(|n| format!("{n}.png")).collect();
        let mut files: Vec<(&str, &[u8])> = names
            .iter()
            .map(String::as_str)
            .zip(pages.iter().copied())
            .collect();
        files.push(("ComicInfo.xml", info.as_bytes()));
        zip(&files)
    }

    #[sqlx::test]
    async fn the_images_of_the_files_can_be_chosen(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let pages = [
            image(ImageFormat::Png, 300, 400),
            image(ImageFormat::Png, 320, 400),
        ];
        let pages: Vec<&[u8]> = pages.iter().map(Vec::as_slice).collect();
        let info = "<ComicInfo><Pages><Page Image='0'/><Page Image='1' Type='FrontCover'/></Pages></ComicInfo>";
        let book = app.book(library, "CBZ", &comic(&pages, info)).await;
        let path = format!("/books/{book}/covers");
        let found = app.get_json(&writer, &path).await;
        let found = found["images"].as_array().unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0]["places"], json!(["named"]));
        assert_eq!(found[0]["format"], "CBZ");
        assert_eq!(found[1]["places"], json!(["first_image"]));

        // What was chosen is saved as any other cover.
        let chosen = BASE64_STANDARD
            .decode(found[0]["image"].as_str().unwrap())
            .unwrap();
        let cover = format!("/books/{book}/cover");
        assert!(!app.get(&writer, &cover).await.0.is_success());
        assert_eq!(
            app.put_bytes(&writer, &cover, &chosen).await,
            StatusCode::OK
        );
        assert_eq!(app.get(&writer, &cover).await.1, chosen);

        for (format, content) in [("EPUB", &b"damaged"[..]), ("TXT", b"text")] {
            let book = app.book(library, format, content).await;
            let found = app
                .get_json(&writer, &format!("/books/{book}/covers"))
                .await;
            assert_eq!(found, json!({ "images": [] }), "{format}");
        }
    }

    #[sqlx::test]
    async fn only_those_who_can_write_choose_a_cover(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"x").await;
        let reader = app.member(library, "read", true).await;
        let other = app.member(app.library().await, "admin", true).await;
        let writer = app.member(library, "read_write", true).await;
        let program = app.program(&writer, Some(&["catalogue"]), None).await;
        let path = format!("/books/{book}/covers");
        let address = json!({ "address": "https://books.example/cover.jpg" });
        for who in [&reader, &other, &program] {
            assert_eq!(app.get(who, &path).await.0, StatusCode::FORBIDDEN);
            let status = app
                .post(who, &format!("{path}/address"), address.clone())
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        let nobody = crate::test_support::Token(String::new());
        assert_eq!(app.get(&nobody, &path).await.0, StatusCode::UNAUTHORIZED);
        let status = app.post(&nobody, &format!("{path}/address"), address).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn addresses_that_lead_inside_are_refused(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"x").await;
        let writer = app.member(library, "read_write", true).await;
        let path = format!("/books/{book}/covers/address");
        for address in [
            "",
            "cover.jpg",
            "file:///etc/passwd",
            "http://127.0.0.1/a.jpg",
            "http://169.254.169.254/a",
            "http://[::1]/a",
            "http://localhost/a",
            "http://nas.local/a",
        ] {
            let (status, answer) = app
                .post_any(&writer, &path, json!({ "address": address }))
                .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{address}");
            assert_eq!(answer["code"], "image_address", "{address}");
        }
        // Nobody can have the server try addresses without end.
        let ask = || app.post(&writer, &path, json!({ "address": "x" }));
        let mut last = StatusCode::OK;
        for _ in 0..ADDRESSES_EACH_HOUR as usize {
            last = ask().await;
        }
        assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    }
}
