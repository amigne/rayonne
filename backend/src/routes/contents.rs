//! What is inside a document: its chapters, or the articles of an issue.

use axum::extract::{Path, State};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::books::book_library;
use super::edit::{lock_book, writable_book};
use super::AppState;
use crate::articles::{self, Article};
use crate::audit;
use crate::auth::{self, AuthUser};
use crate::error::AppError;
use crate::kind::Kind;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/books/:id/contents", get(contents))
        .route("/books/:id/articles", put(replace_articles))
}

async fn contents(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let inside = of(&state, &user, book_id).await?;
    let chapters: Value = inside
        .chapters
        .into_iter()
        .map(|(format, entries)| json!({ "format": format, "entries": entries }))
        .collect();
    Ok(Json(
        json!({ "chapters": chapters, "articles": inside.articles }),
    ))
}

pub struct Inside {
    /// By format.
    pub chapters: Vec<(String, sqlx::types::Json<Value>)>,
    pub articles: Vec<Article>,
}

/// What is inside a document that this person can see.
pub async fn of(state: &AppState, user: &AuthUser, book_id: Uuid) -> Result<Inside, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::library_access(&state.pool, user, library_id).await?;
    // Not those of a file that was replaced since.
    let chapters = sqlx::query_as(
        "SELECT format, contents FROM book_formats \
         WHERE book_id = $1 AND contents IS NOT NULL AND contents_key = object_key \
         ORDER BY format",
    )
    .bind(book_id)
    .fetch_all(&state.pool)
    .await?;
    let articles = articles_of(&state.pool, book_id).await?;
    Ok(Inside { chapters, articles })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Articles {
    articles: Vec<Article>,
    /// Those that the person saw. If they have changed since, nothing is lost.
    #[serde(default)]
    known: Option<Vec<Article>>,
}

/// The articles of an issue, in their order. None for other documents.
async fn articles_of(
    db: impl sqlx::PgExecutor<'_>,
    book_id: Uuid,
) -> Result<Vec<Article>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.title, a.authors, a.section, a.page FROM articles a \
         JOIN books b ON b.id = a.book_id \
         WHERE a.book_id = $1 AND b.kind IN ('newspaper', 'magazine') ORDER BY a.position",
    )
    .bind(book_id)
    .fetch_all(db)
    .await
}

/// Replaces all the articles of an issue, in their order.
async fn replace_articles(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(edit): Json<Articles>,
) -> Result<Json<Value>, AppError> {
    audit::detail("fields", vec!["articles"]);
    let library = writable_book(&state, &user, book_id).await?;
    let articles = articles::check(edit.articles)?;
    let mut tx = state.pool.begin().await?;
    // Two edits cannot interleave.
    lock_book(&mut tx, library, book_id).await?;
    let kind: Kind =
        sqlx::query_scalar("UPDATE books SET last_modified = now() WHERE id = $1 RETURNING kind")
            .bind(book_id)
            .fetch_one(&mut *tx)
            .await?;
    if !kind.is_periodical() {
        let why = "only newspapers and magazines have articles";
        return Err(AppError::rejected("articles_unsuitable", why));
    }
    if let Some(known) = edit.known {
        if articles_of(&mut *tx, book_id).await? != known {
            let why = "the articles have changed since they were shown";
            return Err(AppError::rejected("record_changed", why));
        }
    }
    articles::store(&mut tx, book_id, &articles).await?;
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::calibre::CalibreLibrary;
    use crate::test_support::{index, pdf, zip, TestApp, Token};

    /// An EPUB with this navigation document and one page.
    fn epub(nav: &str) -> Vec<u8> {
        zip(&[
            (
                "META-INF/container.xml",
                b"<container><rootfile full-path='p.opf'/></container>",
            ),
            (
                "p.opf",
                b"<package><manifest><item id='n' href='n.xhtml' properties='nav'/>\
                  <item id='a' href='a.xhtml'/></manifest>\
                  <spine><itemref idref='a'/></spine></package>",
            ),
            ("n.xhtml", nav.as_bytes()),
            ("a.xhtml", b"<html><body><p>Text</p></body></html>"),
        ])
    }

    const NAV: &str = "<html xmlns:e='http://www.idpf.org/2007/ops'><nav e:type='toc'><ol>\
        <li><a href='a.xhtml#one'>One</a></li></ol></nav></html>";

    /// A PDF with an outline to its second page.
    fn outlined() -> Vec<u8> {
        let plain = String::from_utf8(pdf(&["First", "Second"])).unwrap();
        plain
            .replace("/Type/Catalog", "/Type/Catalog/Outlines 5 0 R")
            .replace(
                "trailer",
                "5 0 obj<</First 6 0 R/Last 6 0 R/Count 1>>endobj\n\
                 6 0 obj<</Title(Two)/Parent 5 0 R/Dest[12 0 R/Fit]>>endobj\ntrailer",
            )
            .into_bytes()
    }

    async fn chapters(app: &TestApp, who: &Token, book: Uuid) -> Value {
        let found = app.get_json(who, &format!("/books/{book}/contents")).await;
        found["chapters"].clone()
    }

    #[sqlx::test]
    async fn chapters_come_from_the_files(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let reader = app.member(library, "read", false).await;
        let book = app.book(library, "EPUB", &epub(NAV)).await;
        let paper = app.book(library, "PDF", &outlined()).await;
        let plain = app.book(library, "PDF", &pdf(&["Nothing"])).await;
        let damaged = app.book(library, "EPUB", &epub("<html><nav")).await;
        assert_eq!(chapters(&app, &reader, book).await, json!([]));
        index(&app).await.unwrap();
        let one = json!({ "title": "One", "level": 0,
            "location": { "spine": 0, "href": "a.xhtml", "anchor": "one" } });
        assert_eq!(
            chapters(&app, &reader, book).await,
            json!([{ "format": "EPUB", "entries": [one] }])
        );
        let two = json!({ "title": "Two", "level": 0, "location": { "page": 2 } });
        assert_eq!(
            chapters(&app, &reader, paper).await,
            json!([{ "format": "PDF", "entries": [two] }])
        );
        for book in [plain, damaged] {
            assert_eq!(chapters(&app, &reader, book).await, json!([]));
        }
        // The text of a book with a damaged table is still searched.
        let found = app
            .get_json(&reader, &format!("/libraries/{library}/books?q=text"))
            .await;
        assert_eq!(found["total"], 2);

        // Another file has other chapters, once it has been read.
        let other = app.store.store(&epub(&NAV.replace("One", "New"))).unwrap();
        sqlx::query("UPDATE book_formats SET object_key = $2 WHERE book_id = $1")
            .bind(book)
            .bind(&other)
            .execute(&app.pool)
            .await
            .unwrap();
        assert_eq!(chapters(&app, &reader, book).await, json!([]));
        index(&app).await.unwrap();
        let now = chapters(&app, &reader, book).await;
        assert_eq!(now[0]["entries"][0]["title"], "New");

        let stranger = app.user().await;
        let path = format!("/books/{book}/contents");
        assert_eq!(app.get(&stranger, &path).await.0, StatusCode::FORBIDDEN);
    }

    fn articles() -> Value {
        json!([
            { "title": "Budget vote", "authors": ["Zoé Dupont", "Ada, B"], "section": "Politics",
              "page": 3 },
            { "title": "Cup final", "authors": [], "section": "Sport", "page": null },
            { "title": "Another vote", "authors": ["Zoé Dupont"], "section": "Politics",
              "page": 1 },
        ])
    }

    async fn issue(app: &TestApp, who: &Token, library: Uuid) -> (Uuid, String) {
        let book = app.book(library, "PDF", &pdf(&["Page"])).await;
        let edit = json!({ "type": "magazine", "series": "Science", "title": "" });
        app.patch(who, &format!("/books/{book}"), edit).await;
        (book, format!("/books/{book}/articles"))
    }

    #[sqlx::test]
    async fn articles_are_listed_by_writers_and_found(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let reader = app.member(library, "read", true).await;
        let (book, path) = issue(&app, &writer, library).await;
        let list = json!({ "articles": articles() });
        let refused = app.put_json(&reader, &path, list.clone()).await;
        assert_eq!(refused, StatusCode::FORBIDDEN);
        assert_eq!(app.put_json(&writer, &path, list).await, StatusCode::OK);
        let contents = format!("/books/{book}/contents");
        assert_eq!(
            app.get_json(&reader, &contents).await["articles"],
            articles()
        );
        // They are not authors of the issue, nor of the library.
        let record = app.get_json(&reader, &format!("/books/{book}")).await;
        assert_eq!(record["authors"], json!([]));
        let names: i64 = sqlx::query_scalar("SELECT count(*) FROM authors")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(names, 0);

        for (query, titles) in [
            ("dupont", vec!["Budget vote", "Another vote"]),
            ("zoe+dupond", vec!["Budget vote", "Another vote"]),
            ("cup+finals", vec!["Cup final"]),
            ("science", vec![]),
        ] {
            let path = format!("/libraries/{library}/search?q={query}");
            let found = app.get_json(&reader, &path).await;
            assert_eq!(found["results"][0]["id"], json!(book), "{query}");
            let articles = found["results"][0]["articles"].as_array().unwrap().iter();
            let found: Vec<&str> = articles.map(|a| a["title"].as_str().unwrap()).collect();
            assert_eq!(found, titles, "{query}");
        }
        let found = app
            .get_json(&reader, &format!("/libraries/{library}/search?q=budget"))
            .await;
        let expected = json!([{ "title": "Budget vote", "authors": ["Zoé Dupont", "Ada, B"],
            "section": "Politics", "page": 3, "format": "PDF" }]);
        assert_eq!(found["results"][0]["articles"], expected);

        // Nothing is lost when someone else changed them.
        let old = json!({ "articles": [], "known": [] });
        let (status, answer) = app.any(&writer, "PUT", &path, old).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(answer["code"], "record_changed");
        let many: Vec<Value> = (0..9)
            .map(|n| json!({ "title": format!("Vote {n}"), "authors": [], "section": null, "page": n + 1 }))
            .collect();
        let new = json!({ "articles": many, "known": articles() });
        assert_eq!(app.put_json(&writer, &path, new).await, StatusCode::OK);
        // A few of them are enough.
        let search = format!("/libraries/{library}/search?q=vote");
        let found = app.get_json(&reader, &search).await;
        assert_eq!(found["results"][0]["articles"].as_array().unwrap().len(), 3);
        let back = json!({ "articles": articles() });
        assert_eq!(app.put_json(&writer, &path, back).await, StatusCode::OK);

        // A book has none, but they are there again if it was a mistake.
        let record = format!("/books/{book}");
        app.patch(&writer, &record, json!({ "type": "book" })).await;
        assert_eq!(
            app.get_json(&reader, &contents).await["articles"],
            json!([])
        );
        let search = format!("/libraries/{library}/books?q=dupont");
        assert_eq!(app.get_json(&reader, &search).await["total"], 0);
        let none = json!({ "articles": [] });
        assert_eq!(
            app.put_json(&writer, &path, none.clone()).await,
            StatusCode::BAD_REQUEST
        );
        app.patch(&writer, &record, json!({ "type": "newspaper" }))
            .await;
        assert_eq!(app.get_json(&reader, &search).await["total"], 1);
        assert_eq!(app.put_json(&writer, &path, none).await, StatusCode::OK);
        assert_eq!(app.get_json(&reader, &search).await["total"], 0);
        let untitled = json!({ "articles": [{ "title": " " }] });
        assert_eq!(
            app.put_json(&writer, &path, untitled).await,
            StatusCode::BAD_REQUEST
        );
    }

    #[sqlx::test]
    async fn articles_survive_calibre(pool: PgPool) {
        let app = TestApp::new(pool);
        let (library, back) = (app.library().await, app.library().await);
        let writer = app.member(library, "read_write", false).await;
        let reader = app.member(back, "read", false).await;
        let (_, path) = issue(&app, &writer, library).await;
        app.put_json(&writer, &path, json!({ "articles": articles() }))
            .await;
        let folder = std::env::temp_dir().join(format!("rayonne-articles-{}", Uuid::new_v4()));
        crate::export::export(&app.pool, &app.store, library, &folder)
            .await
            .unwrap();
        let exported = CalibreLibrary::open(&folder).unwrap();
        assert!(exported.custom_columns.is_empty());
        crate::import::import(&app.pool, &app.store, back, &exported)
            .await
            .unwrap();
        std::fs::remove_dir_all(&folder).ok();
        let books = app
            .get_json(&reader, &format!("/libraries/{back}/books"))
            .await;
        let book = books["books"][0]["id"].as_str().unwrap();
        let found = app
            .get_json(&reader, &format!("/books/{book}/contents"))
            .await;
        assert_eq!(found["articles"], articles());
    }
}
