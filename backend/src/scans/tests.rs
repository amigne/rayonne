//! These tests need Tesseract, with French and German, and `poppler-utils`.

use axum::http::StatusCode;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::job::Reader;
use super::tesseract::Engine;
use crate::clean::job::Cleaner;
use crate::indexer::Indexer;
use crate::test_support::{mixed_pdf, zip, Sheet, TestApp, Token};

const FRENCH: &[u8] = include_bytes!("../../testdata/scan-french.png");
const GERMAN: &[u8] = include_bytes!("../../testdata/scan-german.png");
const RIGHTS: &[u8] = include_bytes!("../../testdata/scan-rights.png");
const TEXT: &str = "The weary horses were running along the river when the summer ended, and\n\
    nobody could remember the name of that forgotten little town, where the old\n\
    station had been closed for so many years that the rails were lost in the grass.";

/// Everything that comes before the reading of the pages.
async fn index(app: &TestApp) {
    let mut cleaner = Cleaner::new(app.pool.clone(), app.store.clone());
    while cleaner.next().await.unwrap() {}
    let mut indexer = Indexer::new(app.pool.clone(), app.store.clone());
    while indexer.next().await.unwrap() {}
}

async fn reader(app: &TestApp) -> Reader {
    let mut reader = Reader::new(app.pool.clone(), app.store.clone());
    reader.look_for_engine().await.unwrap();
    reader
}

async fn read_all(app: &TestApp) {
    index(app).await;
    let mut reader = reader(app).await;
    while reader.next().await.unwrap() {
        index(app).await;
    }
}

async fn found(app: &TestApp, who: &Token, library: Uuid, words: &str) -> Vec<Uuid> {
    let query: String = words.bytes().map(|b| format!("%{b:02x}")).collect();
    let path = format!("/libraries/{library}/books?q={query}");
    let list = app.get_json(who, &path).await;
    let books = list["books"].as_array().unwrap().iter();
    books
        .map(|b| b["id"].as_str().unwrap().parse().unwrap())
        .collect()
}

/// Location and text of the passages.
async fn passages(app: &TestApp, book: Uuid) -> Vec<(Value, String, bool)> {
    let rows: Vec<(sqlx::types::Json<Value>, String, bool)> = sqlx::query_as(
        "SELECT location, content, recognised FROM passages WHERE book_id = $1 ORDER BY position",
    )
    .bind(book)
    .fetch_all(&app.pool)
    .await
    .unwrap();
    let rows = rows.into_iter();
    rows.map(|(location, text, recognised)| (location.0, text, recognised))
        .collect()
}

async fn pages(app: &TestApp, book: Uuid) -> Vec<(i32, String)> {
    sqlx::query_as("SELECT page, state FROM scan_pages WHERE book_id = $1 ORDER BY page")
        .bind(book)
        .fetch_all(&app.pool)
        .await
        .unwrap()
}

async fn languages(app: &TestApp, who: &Token, book: Uuid, codes: &[&str]) {
    let path = format!("/books/{book}");
    let status = app.patch(who, &path, json!({ "languages": codes })).await;
    assert_eq!(status, StatusCode::OK);
}

#[sqlx::test]
async fn only_the_scans_of_a_pdf_are_read(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let sheets = [
        Sheet::Scan(FRENCH),
        Sheet::Text(TEXT),
        Sheet::Text(""),
        Sheet::Scan(RIGHTS),
    ];
    let file = mixed_pdf(&sheets);
    let book = app.book(library, "PDF", &file).await;
    languages(&app, &admin, book, &["fra"]).await;
    index(&app).await;
    let waiting = |page| (page, "waiting".to_string());
    assert_eq!(pages(&app, book).await, [waiting(1), waiting(4)]);
    // Without the program that reads them, nothing waits for them.
    let isbn_key = "SELECT isbn_key IS NOT NULL FROM book_formats WHERE book_id = $1";
    let was_looked_for = || async {
        let query = sqlx::query_scalar::<_, bool>(isbn_key).bind(book);
        query.fetch_one(&app.pool).await.unwrap()
    };
    assert!(was_looked_for().await);
    let path = format!("/books/{book}");
    let scan = app.get_json(&admin, &path).await["scan"].clone();
    assert_eq!(scan["state"], "unavailable");

    read_all(&app).await;
    for (words, count) in [
        ("extrémité", 1),
        ("\"œuvre d'un naïf artisan\"", 1),
        ("grêle", 1),
        ("déjeuner", 1),
        ("horses", 1),
        ("château", 0),
    ] {
        let books = found(&app, &admin, library, words).await;
        assert_eq!(books.len(), count, "{words}");
    }
    let text = passages(&app, book).await;
    let places: Vec<(&Value, bool)> = text.iter().map(|p| (&p.0["page"], p.2)).collect();
    let places: Vec<(i64, bool)> = places
        .iter()
        .map(|p| (p.0.as_i64().unwrap(), p.1))
        .collect();
    assert_eq!(places, [(1, true), (2, false), (4, true)]);
    // Words cut at the end of a line are whole, and quotes are there.
    for words in [
        "« Ça ne s",
        "éteindra jamais », répétait-il à sa sœur",
        "histoire fidèle",
    ] {
        assert!(text[0].1.contains(words), "{words}: {}", text[0].1);
    }
    let scan = app.get_json(&admin, &path).await["scan"].clone();
    let expected = json!({ "format": "PDF", "state": "done", "missing": null, "pages": 2,
        "read": 2, "failed": 0, "has_text": true, "languages": ["fra"] });
    assert_eq!(scan, expected);
    // Its number is right, but one digit can be taken for another.
    let isbns: sqlx::types::Json<Value> =
        sqlx::query_scalar("SELECT isbns FROM book_formats WHERE book_id = $1")
            .bind(book)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(isbns.0["sure"], Value::Null);
    assert_eq!(isbns.0["candidates"][0]["isbn"], "9782070612758");
    // The words are where they are on the page.
    let (words, engine): (sqlx::types::Json<Value>, String) = sqlx::query_as(
        "SELECT words, engine || ' ' || engine_version FROM scan_pages WHERE page = 4",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert!(engine.starts_with("tesseract "), "{engine}");
    assert_eq!(words.0["height"], 3508);
    let first = &words.0["lines"][0][1][0];
    assert_eq!(first[5], "©");
    assert!((250..600).contains(&first[0].as_i64().unwrap()), "{first}");
    // The file is the same.
    let key: String = sqlx::query_scalar("SELECT object_key FROM book_formats")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert!(app.store.load(&key).unwrap() == file);
}

#[sqlx::test]
async fn the_language_is_found_from_the_first_pages(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let book = app
        .book(library, "PDF", &mixed_pdf(&[Sheet::Scan(GERMAN)]))
        .await;
    let other = app
        .book(library, "PDF", &mixed_pdf(&[Sheet::Scan(FRENCH)]))
        .await;
    languages(&app, &admin, other, &["mlt"]).await;
    read_all(&app).await;
    let text = &passages(&app, book).await[0].1;
    for word in [
        "Brücke",
        "größere Fische",
        "mußte",
        "„Schöne Grüße“",
        "Schlüssel",
    ] {
        assert!(text.contains(word), "{word}: {text}");
    }
    assert_eq!(found(&app, &admin, library, "brucke").await, [book]);

    // Nothing is read in a wrong language.
    let scan = app.get_json(&admin, &format!("/books/{other}")).await["scan"].clone();
    assert_eq!(
        (&scan["state"], &scan["missing"]),
        (&json!("language"), &json!("mlt"))
    );
    assert!(passages(&app, other).await.is_empty());
    let path = format!("/libraries/{library}/scans");
    let progress = app.get_json(&admin, &path).await;
    assert_eq!(progress["problems"][0]["missing"], "mlt");
    // Until it changes.
    languages(&app, &admin, other, &["mlt", "fra"]).await;
    read_all(&app).await;
    assert_eq!(
        found(&app, &admin, library, "gardien du phare").await,
        [other]
    );
    let progress = app.get_json(&admin, &path).await;
    assert_eq!(progress["problems"], json!([]));
}

#[sqlx::test]
async fn an_epub_made_of_pictures_is_read(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let package = "<package xmlns='http://www.idpf.org/2007/opf'><manifest>\
        <item id='a' href='text/1.xhtml'/><item id='b' href='text/2.xhtml'/>\
        <item id='c' href='text/3.xhtml'/></manifest><spine><itemref idref='a'/>\
        <itemref idref='b'/><itemref idref='c'/></spine></package>";
    let logo = crate::test_support::image(image::ImageFormat::Png, 120, 80);
    let epub = zip(&[
        ("mimetype", b"application/epub+zip"),
        (
            "META-INF/container.xml",
            b"<container><rootfiles><rootfile full-path='OPS/p.opf'/></rootfiles></container>",
        ),
        ("OPS/p.opf", package.as_bytes()),
        (
            "OPS/text/1.xhtml",
            b"<html><body><img src='../logo.png'/></body></html>",
        ),
        (
            "OPS/text/2.xhtml",
            b"<html><body><p>2</p><img src='../a.png'/></body></html>",
        ),
        (
            "OPS/text/3.xhtml",
            b"<html><body><svg><image xlink:href='../b.png'/></svg></body></html>",
        ),
        ("OPS/logo.png", &logo),
        ("OPS/a.png", FRENCH),
        ("OPS/b.png", GERMAN),
    ]);
    let book = app.book(library, "EPUB", &epub).await;
    languages(&app, &admin, book, &["fra", "deu"]).await;
    read_all(&app).await;
    let text = passages(&app, book).await;
    let recognised: Vec<&Value> = text.iter().filter(|p| p.2).map(|p| &p.0).collect();
    assert_eq!(
        recognised,
        [
            &json!({ "spine": 1, "href": "text/2.xhtml", "offset": 0 }),
            &json!({ "spine": 2, "href": "text/3.xhtml", "offset": 0 })
        ]
    );
    assert_eq!(found(&app, &admin, library, "Müller").await, [book]);
    assert_eq!(found(&app, &admin, library, "vagues").await, [book]);
}

#[sqlx::test]
async fn pages_are_only_read_once(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let sheets: Vec<Sheet> = (0..20)
        .map(|i| Sheet::Scan(if i == 17 { RIGHTS } else { FRENCH }))
        .collect();
    let long = app.book(library, "PDF", &mixed_pdf(&sheets)).await;
    languages(&app, &admin, long, &["fra"]).await;
    index(&app).await;
    let mut first = reader(&app).await;
    for _ in 0..4 {
        assert!(first.next().await.unwrap());
    }
    // The first and the last ones: what the book is can be told.
    let waiting = |pages: Vec<(i32, String)>| -> Vec<i32> {
        let waiting = pages.into_iter().filter(|p| p.1 == "waiting");
        waiting.map(|p| p.0).collect()
    };
    assert_eq!(waiting(pages(&app, long).await), [13, 14, 15, 16]);
    index(&app).await;
    let isbn: Option<String> =
        sqlx::query_scalar("SELECT isbns->'candidates'->0->>'isbn' FROM book_formats")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(isbn.as_deref(), Some("9782070612758"));
    assert_eq!(found(&app, &admin, library, "phare").await, [long]);

    // A new book goes first, and one with text does not wait at all.
    let short = app
        .book(library, "PDF", &mixed_pdf(&[Sheet::Scan(GERMAN)]))
        .await;
    let text = app
        .book(library, "PDF", &mixed_pdf(&[Sheet::Text(TEXT)]))
        .await;
    languages(&app, &admin, short, &["deu"]).await;
    index(&app).await;
    assert_eq!(found(&app, &admin, library, "horses").await, [text]);
    assert_eq!(pages(&app, text).await, []);
    first.next().await.unwrap();
    assert_eq!(waiting(pages(&app, short).await), [0; 0]);
    assert_eq!(waiting(pages(&app, long).await).len(), 4);

    // The server starts again: only the others are read.
    drop(first);
    sqlx::query("UPDATE scan_pages SET engine = 'before' WHERE state = 'read'")
        .execute(&app.pool)
        .await
        .unwrap();
    read_all(&app).await;
    let before = "SELECT count(*) FROM scan_pages WHERE engine = 'before'";
    let before = || sqlx::query_scalar::<_, i64>(before).fetch_one(&app.pool);
    assert_eq!(before().await.unwrap(), 17);
    assert_eq!(passages(&app, long).await.len(), 20);

    // Nor when the search starts from scratch.
    let path = format!("/libraries/{library}/index");
    app.post(&admin, &path, json!({ "all": true })).await;
    index(&app).await;
    assert_eq!(passages(&app, long).await.len(), 20);
    assert_eq!(before().await.unwrap(), 17);

    // Unless someone asks for it.
    let path = format!("/libraries/{library}/scans");
    let again = json!({ "books": [long], "again": true });
    let (status, answer) = app.post_any(&admin, &path, again).await;
    assert_eq!((status, answer), (StatusCode::OK, json!({ "books": 1 })));
    assert_eq!(found(&app, &admin, library, "phare").await, [long]);
    read_all(&app).await;
    assert_eq!(before().await.unwrap(), 1);
}

#[sqlx::test]
async fn comics_and_illustrations_are_not_read(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let comic = app
        .book(library, "PDF", &mixed_pdf(&[Sheet::Scan(FRENCH)]))
        .await;
    let path = format!("/books/{comic}");
    app.patch(&admin, &path, json!({ "type": "comic" })).await;
    let photograph = crate::test_support::image(image::ImageFormat::Png, 1240, 1754);
    let sheets = [
        Sheet::Text(TEXT),
        Sheet::Scan(&photograph),
        Sheet::Text(TEXT),
        Sheet::Text(TEXT),
    ];
    let book = app.book(library, "PDF", &mixed_pdf(&sheets)).await;
    read_all(&app).await;
    assert_eq!(pages(&app, comic).await, [(1, "waiting".to_string())]);
    assert_eq!(app.get_json(&admin, &path).await["scan"], Value::Null);
    let progress = format!("/libraries/{library}/scans");
    assert_eq!(app.get_json(&admin, &progress).await["waiting"], 0);
    assert_eq!(pages(&app, book).await, [(2, "picture".to_string())]);
    let scan = app.get_json(&admin, &format!("/books/{book}")).await["scan"].clone();
    assert_eq!(scan, Value::Null);
    // It was a book after all.
    let change = json!({ "type": "book", "languages": ["fra"] });
    app.patch(&admin, &path, change).await;
    read_all(&app).await;
    assert_eq!(found(&app, &admin, library, "gardien").await, [comic]);
}

#[sqlx::test]
async fn administrators_of_the_library_decide(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let other = app.library().await;
    let admin = app.member(library, "admin", false).await;
    // There before the server could read scans.
    let file = mixed_pdf(&[Sheet::Scan(FRENCH)]);
    let old = app.book(library, "PDF", &file).await;
    sqlx::query("UPDATE book_formats SET scan_new = false")
        .execute(&app.pool)
        .await
        .unwrap();
    languages(&app, &admin, old, &["fra"]).await;
    let path = format!("/libraries/{library}/scans");
    let (status, answer) = app.post_any(&admin, &path, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["code"], "scans_unavailable");
    read_all(&app).await;
    let progress = app.get_json(&admin, &path).await;
    assert_eq!(
        (&progress["files"], &progress["left"]),
        (&json!(1), &json!(1))
    );
    assert!(progress["engine"]["languages"]
        .as_array()
        .unwrap()
        .contains(&json!("fra")));

    for who in [
        app.member(library, "read_write", true).await,
        app.member(other, "admin", true).await,
        app.user().await,
    ] {
        assert_eq!(app.get(&who, &path).await.0, StatusCode::FORBIDDEN);
        let stop = format!("{path}/stop");
        for path in [&path, &stop] {
            let status = app.post(&who, path, json!({})).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        let status = app.put_json(&who, &path, json!({ "enabled": false })).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    let start = |body: Value| app.post_any(&admin, &path, body);
    assert_eq!(start(json!({})).await.1, json!({ "books": 1 }));
    assert_eq!(start(json!({})).await.1["code"], "scans_empty");
    let progress = app.get_json(&admin, &path).await;
    assert_eq!(progress["waiting"], 1);
    assert_eq!(progress["pages"], json!({ "done": 0, "total": 1 }));
    let stop = format!("{path}/stop");
    assert_eq!(app.post_any(&admin, &stop, json!({})).await.1["books"], 1);
    read_all(&app).await;
    assert!(passages(&app, old).await.is_empty());

    // Turned off: new books are left too.
    let off = json!({ "enabled": false });
    assert_eq!(app.put_json(&admin, &path, off).await, StatusCode::OK);
    app.book(library, "PDF", &file).await;
    read_all(&app).await;
    let progress = app.get_json(&admin, &path).await;
    assert_eq!(
        (&progress["enabled"], &progress["left"]),
        (&json!(false), &json!(2))
    );
    // One can still be asked for.
    start(json!({ "books": [old] })).await;
    read_all(&app).await;
    assert_eq!(found(&app, &admin, library, "gardien").await, [old]);
}

#[sqlx::test]
async fn a_page_that_cannot_be_read_does_not_stop_the_book(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let sheets = [Sheet::Scan(FRENCH), Sheet::Scan(RIGHTS)];
    let book = app.book(library, "PDF", &mixed_pdf(&sheets)).await;
    languages(&app, &admin, book, &["fra"]).await;
    index(&app).await;
    // The process stopped twice while it was reading the first page.
    sqlx::query("UPDATE scan_pages SET tries = 3, side = -1 WHERE page = 1")
        .execute(&app.pool)
        .await
        .unwrap();
    read_all(&app).await;
    let states: Vec<String> = pages(&app, book).await.into_iter().map(|p| p.1).collect();
    assert_eq!(states, ["failed", "read"]);
    let path = format!("/libraries/{library}/scans");
    let progress = app.get_json(&admin, &path).await;
    assert_eq!(
        (&progress["problems"][0]["failed"], &progress["waiting"]),
        (&json!(1), &json!(0))
    );
    // Asking again only reads that one.
    sqlx::query("UPDATE scan_pages SET side = 3508")
        .execute(&app.pool)
        .await
        .unwrap();
    assert_eq!(app.post_any(&admin, &path, json!({})).await.1["books"], 1);
    read_all(&app).await;
    assert_eq!(found(&app, &admin, library, "gardien").await, [book]);
}

#[test]
fn the_direction_of_the_text_is_not_a_language() {
    let engine = Engine {
        version: "5.5.0".into(),
        languages: ["eng", "fra", "osd"].map(String::from).to_vec(),
    };
    assert!(engine.has("fra") && !engine.has("osd") && !engine.has("deu"));
}
