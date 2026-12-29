//! Highlights, notes and bookmarks.

use axum::extract::{Path, Query, State};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{json, Value};
use sqlx::AssertSqlSafe;
use uuid::Uuid;

use super::books::{book_library, MAX_FORMAT_NAME_BYTES, MAX_POSITION_BYTES};
use super::AppState;
use crate::auth::{self, AuthUser};
use crate::error::AppError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/books/:id/annotations",
            get(list_annotations).post(create_annotation),
        )
        .route(
            "/annotations/:id",
            put(update_annotation).delete(delete_annotation),
        )
}

/// Requires access to the book, as a member of its library.
async fn ensure_access(state: &AppState, user: &AuthUser, book_id: Uuid) -> Result<Uuid, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, user, library_id).await?;
    Ok(library_id)
}

#[derive(Deserialize)]
struct FormatFilter {
    format: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Annotation {
    id: Uuid,
    mine: bool,
    user: Option<String>,
    format: String,
    location: String,
    excerpt: Option<String>,
    note: Option<String>,
    color: String,
    shared: bool,
    created_at: String,
    updated_at: String,
}

#[derive(Default, Serialize)]
struct Annotations {
    annotations: Vec<Item>,
    /// By others.
    shared: Vec<Item>,
}

#[derive(Serialize)]
struct Item {
    id: Uuid,
    format: String,
    /// As it is: once read, it can take a hundred times more memory.
    location: Box<RawValue>,
    excerpt: Option<String>,
    note: Option<String>,
    color: String,
    created_at: String,
    updated_at: String,
    /// Of one's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    shared: Option<bool>,
    /// Of those of others, who can have no name.
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<Option<String>>,
}

/// What `a`, an annotation or an appreciation, shares with the library where its book is
/// now. The book can have moved, or its author left: then nobody else sees it, since they
/// could no longer take it back.
pub const IS_SHARED: &str = "(a.shared AND EXISTS (SELECT FROM library_members m \
     JOIN books held ON held.library_id = m.library_id \
     WHERE held.id = a.book_id AND m.user_id = a.user_id))";

/// The user's own annotations, and apart from them the ones other members share.
async fn list_annotations(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Query(q): Query<FormatFilter>,
) -> Result<Json<Annotations>, AppError> {
    ensure_access(&state, &user, book_id).await?;
    let rows: Vec<Annotation> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT a.id, a.user_id = $1 AS mine, u.name AS user, a.format, \
         a.location::text, a.excerpt, a.note, a.color, a.shared, \
         a.created_at::text, a.updated_at::text \
         FROM annotations a JOIN users u ON u.id = a.user_id \
         WHERE a.book_id = $2 AND (a.user_id = $1 OR {IS_SHARED}) \
         AND ($3::text IS NULL OR a.format = $3) ORDER BY a.created_at",
    )))
    .bind(user.id)
    .bind(book_id)
    .bind(q.format.map(|s| s.to_uppercase()))
    .fetch_all(&state.pool)
    .await?;

    let mut all = Annotations::default();
    for a in rows {
        let item = Item {
            id: a.id,
            format: a.format,
            location: RawValue::from_string(a.location).map_err(anyhow::Error::from)?,
            excerpt: a.excerpt,
            note: a.note,
            color: a.color,
            created_at: a.created_at,
            updated_at: a.updated_at,
            shared: a.mine.then_some(a.shared),
            user: (!a.mine).then_some(a.user),
        };
        match a.mine {
            true => all.annotations.push(item),
            false => all.shared.push(item),
        }
    }
    Ok(Json(all))
}

/// Of a person in one book.
const MAX_ANNOTATIONS: i64 = 10_000;
/// Of all of them: the list has them whole.
const MAX_ANNOTATIONS_BYTES: i64 = 5 << 20;
/// Of a note, or of the text that it is about. Also of a review.
pub const MAX_NOTE_CHARS: usize = 50_000;

fn too_large() -> AppError {
    AppError::rejected(
        "too_large",
        "this annotation is too large, or there are too many",
    )
}

fn check_size(
    excerpt: &Option<String>,
    note: &Option<String>,
    color: &Option<String>,
) -> Result<(), AppError> {
    let texts = [
        (excerpt, MAX_NOTE_CHARS),
        (note, MAX_NOTE_CHARS),
        (color, 30),
    ];
    let is_long = |(text, most): (&Option<String>, usize)| {
        text.as_ref()
            .is_some_and(|text| text.chars().count() > most)
    };
    match texts.into_iter().any(is_long) {
        true => Err(too_large()),
        false => Ok(()),
    }
}

/// Whether readers can use it: a wrong one, once shared, would stop those of the others.
fn is_place(location: &Value) -> bool {
    let is_line = |line: &Value| {
        let sides = line.as_array();
        sides.is_some_and(|sides| sides.len() == 4 && sides.iter().all(Value::is_number))
    };
    let is_right = |(name, value): (&String, &Value)| match name.as_str() {
        "cfi" => value.is_string(),
        "page" | "top" => value.is_number(),
        "rects" => value
            .as_array()
            .is_some_and(|lines| lines.iter().all(is_line)),
        _ => false,
    };
    let fields = location.as_object();
    fields.is_some_and(|fields| fields.iter().all(is_right))
}

#[derive(Deserialize)]
struct NewAnnotation {
    format: String,
    location: Value,
    excerpt: Option<String>,
    note: Option<String>,
    color: Option<String>,
    #[serde(default)]
    shared: bool,
}

async fn create_annotation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(body): Json<NewAnnotation>,
) -> Result<Json<Value>, AppError> {
    ensure_access(&state, &user, book_id).await?;
    if !is_place(&body.location) {
        return Err(AppError::malformed("`location` is not a place of a book"));
    }
    let location = body.location.to_string();
    check_size(&body.excerpt, &body.note, &body.color)?;
    if body.format.len() > MAX_FORMAT_NAME_BYTES || location.len() > MAX_POSITION_BYTES {
        return Err(too_large());
    }
    let id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO annotations (user_id, book_id, format, location, excerpt, note, color, shared) \
         SELECT $1, $2, $3, $4::jsonb, $5, $6, COALESCE($7, 'yellow'), $8 \
         WHERE (SELECT count(*) < $9 AND COALESCE(sum(octet_length(concat(excerpt, note, location))), 0) \
             + octet_length(concat($5::text, $6::text, $4::text)) <= $10 \
           FROM annotations WHERE user_id = $1 AND book_id = $2) \
         RETURNING id",
    )
    .bind(user.id)
    .bind(book_id)
    .bind(body.format.to_uppercase())
    .bind(location)
    .bind(body.excerpt)
    .bind(body.note)
    .bind(body.color)
    .bind(body.shared)
    .bind(MAX_ANNOTATIONS)
    .bind(MAX_ANNOTATIONS_BYTES)
    .fetch_optional(&state.pool)
    .await?;
    let id = id.ok_or_else(too_large)?;
    Ok(Json(json!({ "id": id, "status": "created" })))
}

#[derive(Deserialize)]
struct EditAnnotation {
    /// Unchanged when missing. Null or an empty text removes it.
    #[serde(default, deserialize_with = "given")]
    note: Option<Option<String>>,
    color: Option<String>,
    /// Unchanged when missing.
    shared: Option<bool>,
}

/// Tells null from what is missing.
fn given<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Option<String>>, D::Error> {
    Deserialize::deserialize(from).map(Some)
}

async fn update_annotation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<EditAnnotation>,
) -> Result<Json<Value>, AppError> {
    let (keeps_note, note) = (body.note.is_none(), body.note.flatten());
    check_size(&None, &note, &body.color)?;
    let has_room: Option<bool> = sqlx::query_scalar(
        // What gets shorter is always accepted.
        "SELECT $5 OR COALESCE(sum(octet_length(concat(o.excerpt, o.location, \
             CASE WHEN o.id = a.id THEN $3 ELSE o.note END))), 0) <= $4 \
           OR COALESCE(octet_length($3::text), 0) \
             <= COALESCE(max(octet_length(a.note)), 0) FROM annotations a \
         JOIN annotations o ON o.user_id = a.user_id AND o.book_id = a.book_id \
         WHERE a.id = $1 AND a.user_id = $2",
    )
    .bind(id)
    .bind(user.id)
    .bind(&note)
    .bind(MAX_ANNOTATIONS_BYTES)
    .bind(keeps_note)
    .fetch_one(&state.pool)
    .await?;
    if has_room == Some(false) {
        return Err(too_large());
    }
    let affected = sqlx::query(
        "UPDATE annotations SET note = CASE WHEN $7 THEN note ELSE $3 END, color = COALESCE($4, color), \
         shared = COALESCE($5, shared), updated_at = now() \
         WHERE id = $1 AND user_id = $2 AND ($6::uuid[] IS NULL OR EXISTS ( \
           SELECT FROM books b WHERE b.id = book_id AND b.library_id = ANY($6)))",
    )
    .bind(id)
    .bind(user.id)
    .bind(note)
    .bind(body.color)
    .bind(body.shared)
    .bind(user.only_libraries())
    .bind(keeps_note)
    .execute(&state.pool)
    .await?
    .rows_affected();
    if affected == 0 {
        return Err(AppError::rejected(
            "annotation_not_found",
            "no such annotation",
        ));
    }
    Ok(Json(json!({ "status": "changed" })))
}

async fn delete_annotation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let affected = sqlx::query(
        "DELETE FROM annotations WHERE id = $1 AND user_id = $2 AND ($3::uuid[] IS NULL \
         OR EXISTS (SELECT FROM books b WHERE b.id = book_id AND b.library_id = ANY($3)))",
    )
    .bind(id)
    .bind(user.id)
    .bind(user.only_libraries())
    .execute(&state.pool)
    .await?
    .rows_affected();
    if affected == 0 {
        return Err(AppError::rejected(
            "annotation_not_found",
            "no such annotation",
        ));
    }
    Ok(Json(json!({ "status": "deleted" })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::TestApp;

    #[sqlx::test]
    async fn annotations_and_positions_have_limits(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"x").await;
        let reader = app.member(library, "read", false).await;
        let list = format!("/books/{book}/annotations");
        let new = |note: String, place: String| json!({ "format": "EPUB", "note": note, "location": { "cfi": place } });
        let long = "x".repeat(MAX_NOTE_CHARS + 1);
        for body in [new(long.clone(), "x".into()), new("x".into(), long.clone())] {
            let status = app.post(&reader, &list, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }
        // Each one is allowed, but not all of them.
        let most = "é".repeat(MAX_NOTE_CHARS);
        let mut last = Uuid::nil();
        let full = MAX_ANNOTATIONS_BYTES as usize / most.len();
        for n in 0..=full {
            let body = new(most.clone(), "x".into());
            let (status, answer) = app.post_any(&reader, &list, body).await;
            match n < full {
                true => last = answer["id"].as_str().unwrap().parse().unwrap(),
                false => assert_eq!(
                    (status, &answer["code"]),
                    (StatusCode::BAD_REQUEST, &json!("too_large"))
                ),
            }
        }
        let one = format!("/annotations/{last}");
        let note = |note: &str| json!({ "note": note });
        assert_eq!(app.put_json(&reader, &one, note("x")).await, StatusCode::OK);
        assert_eq!(
            app.put_json(&reader, &one, note(&most)).await,
            StatusCode::OK
        );
        sqlx::query("UPDATE annotations SET excerpt = repeat('x', 99999) WHERE id <> $1")
            .bind(last)
            .execute(&app.pool)
            .await
            .unwrap();
        // It has as many characters, then one more.
        assert_eq!(app.put_json(&reader, &one, note("x")).await, StatusCode::OK);
        let status = app.put_json(&reader, &one, note(&most)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // Places count too.
        sqlx::query("UPDATE annotations SET excerpt = NULL, note = NULL, location = to_jsonb(repeat('x', 110000))")
            .execute(&app.pool)
            .await
            .unwrap();
        let status = app.post(&reader, &list, new("x".into(), "x".into())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        sqlx::query("DELETE FROM annotations")
            .execute(&app.pool)
            .await
            .unwrap();

        sqlx::query(
            "INSERT INTO annotations (user_id, book_id, format, location) \
             SELECT id, $1, 'EPUB', '{}' FROM users, generate_series(1, $2) \
             WHERE id = (SELECT user_id FROM library_members WHERE role = 'read')",
        )
        .bind(book)
        .bind(MAX_ANNOTATIONS as i32 - 1)
        .execute(&app.pool)
        .await
        .unwrap();
        let short = || new("x".into(), "x".into());
        assert_eq!(app.post(&reader, &list, short()).await, StatusCode::OK);
        let full = app.post(&reader, &list, short()).await;
        assert_eq!(full, StatusCode::BAD_REQUEST);

        let place = format!("/books/{book}/position");
        for body in [
            json!({ "format": "x".repeat(30), "position": {} }),
            json!({ "format": "EPUB", "position": { "cfi": long } }),
        ] {
            let status = app.put_json(&reader, &place, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }
        // A wrong place would stop the readers of the others.
        for location in [
            Value::Null,
            json!([1]),
            json!({ "page": "1" }),
            json!({ "page": 1, "other": [[], []] }),
            json!({ "page": 1, "rects": 5 }),
            json!({ "page": 1, "rects": [[0, 0, 1]] }),
        ] {
            let body = json!({ "format": "PDF", "location": location, "color": "yellow" });
            let status = app.post(&reader, &list, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }
        let body = json!({ "format": "PDF", "location": { "page": 1 }, "note": "a\0b" });
        let status = app.post(&reader, &list, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // Whatever the names of the formats.
        for n in 0..50 {
            let body = json!({ "format": format!("F{n}"), "position": {} });
            assert_eq!(app.put_json(&reader, &place, body).await, StatusCode::OK);
        }
        for (format, expected) in [("EPUB", StatusCode::BAD_REQUEST), ("F1", StatusCode::OK)] {
            let body = json!({ "format": format, "position": {} });
            assert_eq!(app.put_json(&reader, &place, body).await, expected);
        }
    }

    #[sqlx::test]
    async fn a_note_stays_unless_it_is_removed(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "PDF", b"x").await;
        let reader = app.member(library, "read", false).await;
        let list = format!("/books/{book}/annotations");
        let body = json!({ "format": "PDF", "location": { "page": 1 }, "note": "Mine" });
        let (_, new) = app.post_any(&reader, &list, body).await;
        let one = format!("/annotations/{}", new["id"].as_str().unwrap());
        for (edit, note) in [
            (json!({ "color": "green" }), json!("Mine")),
            (json!({ "note": "Other" }), json!("Other")),
            (json!({ "note": null }), Value::Null),
        ] {
            assert_eq!(app.put_json(&reader, &one, edit).await, StatusCode::OK);
            let known = app.get_json(&reader, &list).await;
            assert_eq!(known["annotations"][0]["note"], note);
        }
    }

    #[sqlx::test]
    async fn annotations_are_private_until_shared(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"x").await;
        let author = app.member(library, "read", false).await;
        let reader = app.member(library, "read", false).await;
        let name = json!({ "name": " Ada " });
        assert_eq!(app.patch(&author, "/me", name).await, StatusCode::OK);
        let list = format!("/books/{book}/annotations");
        let new = json!({ "format": "EPUB", "location": { "cfi": "x" }, "note": "Mine" });
        app.post(&author, &list, new).await;

        let own = app.get_json(&author, &list).await;
        assert_eq!(own["annotations"][0]["shared"], false);
        assert_eq!(own["shared"], json!([]));
        let nothing = json!({ "annotations": [], "shared": [] });
        assert_eq!(app.get_json(&reader, &list).await, nothing);

        let one = format!(
            "/annotations/{}",
            own["annotations"][0]["id"].as_str().unwrap()
        );
        let share = json!({ "note": "Mine", "shared": true });
        let refused = app.put_json(&reader, &one, share.clone()).await;
        assert_eq!(refused, StatusCode::BAD_REQUEST);
        app.put_json(&author, &one, share).await;
        // Editing the note leaves the sharing as it is.
        app.put_json(&author, &one, json!({ "note": "Ours" })).await;
        let seen = app.get_json(&reader, &list).await;
        assert_eq!(seen["annotations"], json!([]));
        assert_eq!(seen["shared"][0]["note"], "Ours");
        assert_eq!(seen["shared"][0]["user"], "Ada");
        assert!(!seen.to_string().contains("@example.org"), "{seen}");

        let undo = json!({ "note": "Ours", "shared": false });
        app.put_json(&author, &one, undo).await;
        assert_eq!(app.get_json(&reader, &list).await, nothing);
    }

    #[sqlx::test]
    async fn leaving_a_library_ends_sharing(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"x").await;
        let author = app.member(library, "read", false).await;
        let admin = app.member(library, "admin", false).await;
        let list = format!("/books/{book}/annotations");
        let new = json!({ "format": "EPUB", "location": {}, "shared": true });
        app.post(&author, &list, new).await;
        let rating = json!({ "rating": 5, "shared": true });
        app.put_json(&author, &format!("/books/{book}/appreciation"), rating)
            .await;
        let shared = app.get_json(&admin, &list).await;
        assert_eq!(shared["shared"].as_array().unwrap().len(), 1);

        let me = app.get_json(&author, "/me").await;
        let member = format!(
            "/libraries/{library}/members/{}",
            me["id"].as_str().unwrap()
        );
        assert_eq!(app.delete(&admin, &member).await, StatusCode::OK);
        assert_eq!(app.get_json(&admin, &list).await["shared"], json!([]));
        let ratings = app
            .get_json(&admin, &format!("/books/{book}/appreciations"))
            .await;
        assert_eq!(ratings, json!({ "averages": [], "reviews": [] }));
    }
}
