//! These tests need Tesseract, with French and German, `poppler-utils`, and the models of
//! PP-OCR in the folder of `RAYONNE_PPOCR_DIR` (`.github/get-models.sh`).

use axum::http::StatusCode;
use serde_json::{json, Value};
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

use super::job::Reader;
use super::tesseract::{self, Engine, Reading};
use super::{copies, judge, paddle, straight};
use crate::clean::job::Cleaner;
use crate::indexer::Indexer;
use crate::test_support::{mixed_pdf, zip, Sheet, TestApp, Token};

const FRENCH: &[u8] = include_bytes!("../../testdata/scan-french.png");
const GERMAN: &[u8] = include_bytes!("../../testdata/scan-german.png");
const BENT: &[u8] = include_bytes!("../../testdata/scan-bent.png");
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

#[test]
fn the_system_stops_these_processes_before_the_server() {
    for limits in [tesseract::LIMITS, copies::LIMITS, paddle::LIMITS] {
        let ask = ["-c", limits, "sh", "cat", "/proc/self/oom_score_adj"];
        let output = std::process::Command::new("sh").args(ask).output();
        assert_eq!(output.unwrap().stdout, b"1000\n", "{limits}");
    }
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
        "read": 2, "failed": 0, "poor": 0, "again": 0, "can_again": true, "copy": null, "has_text": true, "languages": ["fra"] });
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
    // Nor taken back for nothing, but once its language is there.
    let state = || async {
        let state = sqlx::query_scalar::<_, String>("SELECT state FROM scans WHERE book_id = $1");
        state.bind(other).fetch_one(&app.pool).await.unwrap()
    };
    reader(&app).await;
    assert_eq!(state().await, "language");
    sqlx::query("UPDATE scans SET missing = 'fra' WHERE book_id = $1")
        .bind(other)
        .execute(&app.pool)
        .await
        .unwrap();
    reader(&app).await;
    assert_eq!(state().await, "waiting");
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

/// The file is replaced while its pages are being read.
#[sqlx::test]
async fn the_pages_of_a_former_file_are_forgotten(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let file = mixed_pdf(&[Sheet::Scan(FRENCH)]);
    let book = app.book(library, "PDF", &file).await;
    languages(&app, &admin, book, &["fra"]).await;
    index(&app).await;
    // The new one was looked at too before the end of the reading.
    let replaced = "CREATE FUNCTION replaced() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
           UPDATE book_formats SET object_key = object_key || '-new', \
             scan_key = object_key || '-new'; \
           RETURN NEW; \
         END $$; \
         CREATE TRIGGER replaced AFTER UPDATE OF tries ON scan_pages FOR EACH STATEMENT \
         WHEN (pg_trigger_depth() = 0) EXECUTE FUNCTION replaced()";
    sqlx::raw_sql(replaced).execute(&app.pool).await.unwrap();
    // The file itself is the former one.
    let key: String = sqlx::query_scalar("SELECT object_key FROM book_formats")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert!(reader(&app).await.next().await.unwrap());
    let now: String = sqlx::query_scalar("SELECT object_key FROM book_formats")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert!(now.starts_with(&format!("{key}-new")), "{now}");
    let read: i64 = sqlx::query_scalar("SELECT count(*) FROM scan_pages WHERE state <> 'waiting'")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(read, 0);
}

#[sqlx::test]
async fn a_file_is_fetched_once_for_all_its_pages(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let mut keys = Vec::new();
    for text in [TEXT, "Another one"] {
        let book = app
            .book(library, "PDF", &mixed_pdf(&[Sheet::Text(text)]))
            .await;
        let key = sqlx::query_scalar("SELECT object_key FROM book_formats WHERE book_id = $1");
        let key: String = key.bind(book).fetch_one(&app.pool).await.unwrap();
        keys.push(key);
    }
    let mut reader = Reader::new(app.pool.clone(), app.store.clone());
    assert!(reader.file(&keys[0]).await.unwrap().is_ok());
    app.store.delete(&keys[0]).unwrap();
    assert!(reader.file(&keys[0]).await.unwrap().is_ok());
    // Only one is kept.
    assert!(reader.file(&keys[1]).await.unwrap().is_ok());
    assert!(reader.file(&keys[0]).await.unwrap().is_err());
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
    app.patch(&admin, &path, json!({ "type": "manga" })).await;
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
        data: Default::default(),
    };
    assert!(engine.has("fra") && !engine.has("osd") && !engine.has("deu"));
}

/// Engine of each page, and whether it waits for a second reading.
async fn engines(app: &TestApp, book: Uuid) -> Vec<(i32, String, bool)> {
    let query = format!(
        "SELECT page, engine, {} FROM scan_pages p WHERE book_id = $1 ORDER BY page",
        super::second::AWAITED
    );
    let query = sqlx::query_as(sqlx::AssertSqlSafe(query)).bind(book);
    query.fetch_all(&app.pool).await.unwrap()
}

#[sqlx::test]
async fn a_bent_page_is_read_again(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let sheets = [Sheet::Scan(BENT), Sheet::Scan(RIGHTS), Sheet::Scan(FRENCH)];
    let book = app.book(library, "PDF", &mixed_pdf(&sheets)).await;
    languages(&app, &admin, book, &["fra"]).await;
    read_all(&app).await;
    // The first text is there at once, and only the bent page waits.
    let page = |page, engine: &str, waits| (page, engine.to_string(), waits);
    let tesseract = |n, waits| page(n, "tesseract", waits);
    let expected = [tesseract(1, true), tesseract(2, false), tesseract(3, false)];
    assert_eq!(engines(&app, book).await, expected);
    assert_eq!(found(&app, &admin, library, "phare").await, [book]);
    let before = passages(&app, book).await;
    let (path, scans) = (
        format!("/books/{book}"),
        format!("/libraries/{library}/scans"),
    );
    let scan = app.get_json(&admin, &path).await["scan"].clone();
    assert_eq!(
        (&scan["state"], &scan["again"]),
        (&json!("done"), &json!(1))
    );
    let progress = app.get_json(&admin, &scans).await;
    assert_eq!(progress["second"]["pages"], 1);

    // A new book goes first.
    let new = app
        .book(library, "PDF", &mixed_pdf(&[Sheet::Scan(GERMAN)]))
        .await;
    index(&app).await;
    let mut reader = reader(&app).await;
    assert!(reader.next().await.unwrap());
    while reader.next().await.unwrap() {}
    assert_eq!(app.get_json(&admin, &scans).await["waiting"], 0);
    app.delete(&admin, &format!("/books/{new}")).await;

    let answered: Option<String> =
        sqlx::query_scalar("SELECT state FROM completions WHERE book_id = $1")
            .bind(book)
            .fetch_optional(&app.pool)
            .await
            .unwrap();
    assert!(reader.next_second().await.unwrap());
    assert!(!reader.next_second().await.unwrap());
    index(&app).await;
    let after = passages(&app, book).await;
    for words in [
        "l'extrémité du bourg",
        "histoire fidèle",
        "des œufs, du pain",
    ] {
        let has = |text: &[(Value, String, bool)]| text[0].1.replace('’', "'").contains(words);
        assert!(has(&after), "{words}: {}", after[0].1);
    }
    assert_ne!(before[0].1, after[0].1);
    assert_eq!(before[1..], after[1..]);
    let pages: Vec<(i32, String, bool)> = engines(&app, book).await;
    assert_eq!(pages[0], page(1, "pp-ocr", false));
    let scan = app.get_json(&admin, &path).await["scan"].clone();
    assert_eq!((&scan["again"], &scan["poor"]), (&json!(0), &json!(0)));
    // The positions are those of the image, as for the other engine.
    let words: Vec<Json<Reading>> =
        sqlx::query_scalar("SELECT words FROM scan_pages WHERE book_id = $1 ORDER BY page")
            .bind(book)
            .fetch_all(&app.pool)
            .await
            .unwrap();
    let place = |reading: &Reading| {
        let words = reading.lines.iter().flat_map(|line| &line.1);
        let word = words.into_iter().find(|word| word.5 == "registre").unwrap();
        (word.0, word.1, word.2, word.3)
    };
    let (bent, straight) = (place(&words[0]), place(&words[2]));
    for (one, other, margin) in [
        (bent.0, straight.0, 40),
        (bent.1, straight.1, 90),
        (bent.2, straight.2, 40),
        (bent.3, straight.3, 40),
    ] {
        assert!((one - other).abs() < margin, "{bent:?} {straight:?}");
    }
    // The sources are not asked again.
    let state: Option<String> =
        sqlx::query_scalar("SELECT state FROM completions WHERE book_id = $1")
            .bind(book)
            .fetch_optional(&app.pool)
            .await
            .unwrap();
    assert_eq!(state, answered);

    // Nor after a restart, but once for a new version of the engine.
    reader.look_for_engine().await.unwrap();
    assert!(!reader.next_second().await.unwrap());
    sqlx::query("UPDATE ocr_engines SET version = '9' WHERE name = 'pp-ocr'")
        .execute(&app.pool)
        .await
        .unwrap();
    assert!(engines(&app, book).await[0].2);
}

#[sqlx::test]
async fn a_second_reading_can_be_asked_for(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let writer = app.member(library, "read_write", false).await;
    let sheets = [Sheet::Scan(RIGHTS)];
    let book = app.book(library, "PDF", &mixed_pdf(&sheets)).await;
    languages(&app, &admin, book, &["fra"]).await;
    let path = format!("/libraries/{library}/scans");
    let ask = json!({ "books": [book], "second": true });
    let answer = app.post_any(&admin, &path, ask.clone()).await;
    assert_eq!(answer.1["code"], "scans_unavailable");
    read_all(&app).await;
    let mut reader = reader(&app).await;
    assert!(!reader.next_second().await.unwrap());

    let status = app.post(&writer, &path, ask.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(app.post_any(&admin, &path, ask.clone()).await.1["books"], 1);
    assert!(engines(&app, book).await[0].2);
    // It can be stopped.
    let stop = format!("{path}/stop");
    assert_eq!(app.post_any(&admin, &stop, json!({})).await.1["books"], 1);
    assert!(!reader.next_second().await.unwrap());

    // The first text was as good: it stays.
    let before = passages(&app, book).await;
    app.post_any(&admin, &path, ask.clone()).await;
    assert!(reader.next_second().await.unwrap());
    index(&app).await;
    assert_eq!(
        engines(&app, book).await,
        [(1, "tesseract".to_string(), false)]
    );
    assert_eq!(passages(&app, book).await, before);

    // What was read again when it is stopped goes to the search.
    app.post_any(&admin, &path, ask.clone()).await;
    for sql in [
        "UPDATE scans SET is_behind = true",
        "UPDATE scan_pages SET words = replace(words::text, 'phare', 'fanal')::jsonb",
    ] {
        sqlx::query(sql).execute(&app.pool).await.unwrap();
    }
    assert_eq!(app.post_any(&admin, &stop, json!({})).await.1["books"], 1);
    let is_behind: bool = sqlx::query_scalar("SELECT is_behind FROM scans")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert!(!is_behind);

    // Without the engine, nothing waits and nothing is wrong.
    sqlx::query("UPDATE scan_pages SET is_doubtful = true, is_poor = true, second_version = NULL")
        .execute(&app.pool)
        .await
        .unwrap();
    assert!(engines(&app, book).await[0].2);
    super::second::tell(&app.pool, None).await.unwrap();
    assert!(!engines(&app, book).await[0].2);
    let progress = app.get_json(&admin, &path).await;
    assert_eq!(progress["second"], Value::Null);
    assert_eq!(progress["waiting"], 0);
    assert_eq!(progress["problems"][0]["poor"], 1);
    let answer = app.post_any(&admin, &path, ask).await;
    assert_eq!(answer.1["code"], "scans_unavailable");
    let scan = app.get_json(&admin, &format!("/books/{book}")).await["scan"].clone();
    assert_eq!((&scan["again"], &scan["poor"]), (&json!(0), &json!(1)));
}

/// Reads the pages of a folder in all ways, for the measures of `docs/search.md`: for each
/// `fr-name.png` or `.img`, writes what was read in `fr-name.json`.
#[tokio::test]
#[ignore = "a measure, with RAYONNE_TEST_PAGES"]
async fn measure_pages() {
    let engine = tesseract::installed().await.unwrap();
    let paddle = paddle::Paddle::installed().unwrap();
    let mut pages: Vec<_> = std::fs::read_dir(std::env::var("RAYONNE_TEST_PAGES").unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "png" || e == "img"))
        .collect();
    pages.sort();
    for path in pages {
        let name = path.file_stem().unwrap().to_str().unwrap();
        let language = match &name[..2] {
            "fr" => "fra",
            "en" => "eng",
            "de" => "deu",
            _ => "spa",
        };
        let image = image::load_from_memory(&std::fs::read(&path).unwrap()).unwrap();
        let image = image
            .resize(3508, 3508, image::imageops::FilterType::Triangle)
            .into_luma8();
        let page = straight::Grey {
            width: image.width() as usize,
            height: image.height() as usize,
            pixels: image.into_raw(),
        };
        if std::env::var("ONLY_ANGLE").is_ok() {
            println!("{name} {}", straight::correct(&page).1);
            continue;
        }
        let clock = std::time::Instant::now();
        let raw = engine.read(&page.to_pnm(), language).await.unwrap();
        let first = clock.elapsed().as_secs_f32();
        let (corrected, angle) = straight::correct(&page);
        let second = clock.elapsed().as_secs_f32();
        let straightened = engine.read(&corrected.to_pnm(), language).await.unwrap();
        let doubt = straight::is_doubtful(&straightened, &straight::letters(&corrected));
        let third = clock.elapsed().as_secs_f32();
        let other = paddle.read(&corrected.to_pnm()).await.unwrap();
        let fourth = clock.elapsed().as_secs_f32();
        let words = judge::Words::load(&engine.data, language).await.unwrap();
        let answer = serde_json::json!({
            "angle": angle, "doubt": doubt, "prefers": words.prefers(&straightened, &other),
            "raw": raw.text(), "straight": straightened.text(), "paddle": other.text(),
            "poor": words.share(&straightened).is_poor(),
            "seconds": [first, second - first, fourth - third],
            "confidence": [raw.confidence(), straightened.confidence(), other.confidence()],
        });
        std::fs::write(path.with_extension("json"), answer.to_string()).unwrap();
        println!("{name} {angle} {doubt}");
    }
}

#[sqlx::test]
async fn a_language_that_was_removed_is_waited_for(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let sheets = [Sheet::Scan(FRENCH), Sheet::Scan(RIGHTS)];
    let book = app.book(library, "PDF", &mixed_pdf(&sheets)).await;
    index(&app).await;
    // It was found in the first pages.
    sqlx::query("UPDATE scans SET language = 'xyz'")
        .execute(&app.pool)
        .await
        .unwrap();
    assert!(reader(&app).await.next().await.unwrap());
    let scan: (String, Option<String>) = sqlx::query_as("SELECT state, missing FROM scans")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(scan, ("language".to_string(), Some("xyz".to_string())));
    let states: Vec<String> = pages(&app, book).await.into_iter().map(|p| p.1).collect();
    assert_eq!(states, ["waiting", "waiting"]);
}
