use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::job::Completer;
use crate::clean::job::Cleaner;
use crate::settings::{self, Settings};
use crate::sources::grand_comics::tests::Fake;
use crate::sources::Pace;
use crate::test_support::{index, zip, TestApp, Token, MASTER_KEY};

const ISBN: &str = "9782070360024";
const OTHER: &str = "9782072376429";

/// What a library has.
#[derive(Clone)]
struct Entry {
    library: &'static str,
    isbn: &'static str,
    title: &'static str,
    /// Last name.
    author: &'static str,
    publisher: &'static str,
    year: &'static str,
}

const STRANGER: Entry = Entry {
    library: "bnf",
    isbn: ISBN,
    title: "L'étranger",
    author: "Camus",
    publisher: "Gallimard",
    year: "1971",
};

#[derive(Clone, Default)]
struct Shelves {
    entries: Arc<Mutex<Vec<Entry>>>,
    asked: Arc<Mutex<Vec<String>>>,
    busy: Arc<Mutex<bool>>,
    /// It refuses what it is asked, and would always do so.
    broken: Arc<Mutex<bool>>,
}

/// Stands in for the BnF, which speaks UNIMARC, and for the DNB, which speaks MARC 21.
/// The other sources are off.
async fn shelves(app: &TestApp, entries: &[Entry]) -> Shelves {
    async fn answer(
        State(shelves): State<Shelves>,
        Path(library): Path<String>,
        Query(query): Query<std::collections::HashMap<String, String>>,
    ) -> Response {
        let query = &query["query"];
        shelves
            .asked
            .lock()
            .unwrap()
            .push(format!("{library} {query}"));
        if library == "bnf" && *shelves.busy.lock().unwrap() {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        if library == "bnf" && *shelves.broken.lock().unwrap() {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let mut found = String::new();
        for e in shelves.entries.lock().unwrap().iter() {
            let named = query.contains(e.isbn) || query.contains(e.title) && !query.contains("978");
            if e.library != library || !named {
                continue;
            }
            let field = |tag: &str, parts: &[(&str, &str)]| {
                let parts = parts
                    .iter()
                    .map(|(code, text)| format!("<subfield code='{code}'>{text}</subfield>"));
                let parts: String = parts.collect();
                format!("<datafield tag='{tag}' ind1='1' ind2='1'>{parts}</datafield>")
            };
            let fields = match library.as_str() {
                "bnf" => [
                    field("010", &[("a", e.isbn)]),
                    field("100", &[("a", &format!("20000101d{}    ", e.year))]),
                    field("101", &[("a", "fre")]),
                    field("200", &[("a", e.title)]),
                    field("210", &[("c", e.publisher)]),
                    field("700", &[("a", e.author), ("b", "Albert"), ("4", "070")]),
                ],
                _ => [
                    field("020", &[("a", e.isbn)]),
                    field("041", &[("a", "fre")]),
                    field("245", &[("a", e.title)]),
                    field("264", &[("b", e.publisher), ("c", e.year)]),
                    field(
                        "100",
                        &[("a", &format!("{}, Albert", e.author)), ("4", "aut")],
                    ),
                    String::new(),
                ],
            };
            found += &format!(
                "<record><leader>00000cam a2200000</leader>{}</record>",
                fields.concat()
            );
        }
        format!("<searchRetrieveResponse><records>{found}</records></searchRetrieveResponse>")
            .into_response()
    }
    let shelves = Shelves::default();
    *shelves.entries.lock().unwrap() = entries.to_vec();
    let router = Router::new()
        .route("/:library", get(answer))
        .with_state(shelves.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let s = Settings::new(app.pool.clone(), MASTER_KEY);
    for library in ["bnf", "dnb"] {
        let address = format!("{url}/{library}");
        s.set_text(&format!("{library}_url"), Some(&address))
            .await
            .unwrap();
    }
    for off in [
        settings::OPEN_LIBRARY,
        settings::BNE,
        settings::GRAND_COMICS,
        settings::ZDB,
        settings::WIKIDATA,
    ] {
        s.set_bool(off, false).await.unwrap();
    }
    shelves
}

/// Does all the work that waits in the background.
pub(crate) async fn work(app: &TestApp) {
    let mut cleaner = Cleaner::new(app.pool.clone(), app.store.clone());
    while cleaner.next().await.unwrap() {}
    index(app).await.unwrap();
    let settings = Arc::new(Settings::new(app.pool.clone(), MASTER_KEY));
    let completer = Completer::new(
        app.pool.clone(),
        app.store.clone(),
        settings,
        Arc::new(Pace::default()),
    );
    while completer.next().await.unwrap() {}
}

/// An EPUB that says this of itself.
fn epub(title: &str, more: &str) -> Vec<u8> {
    let package = format!(
        "<package xmlns='http://www.idpf.org/2007/opf' \
         xmlns:dc='http://purl.org/dc/elements/1.1/'><metadata>\
         <dc:title>{title}</dc:title>{more}</metadata><manifest/><spine/></package>"
    );
    let container = b"<container><rootfile full-path='p.opf'/></container>";
    zip(&[
        ("META-INF/container.xml", container),
        ("p.opf", package.as_bytes()),
    ])
}

const CAMUS: &str = "<dc:creator>Albert Camus</dc:creator>";

fn with_isbn() -> String {
    format!("{CAMUS}<dc:identifier>urn:isbn:{ISBN}</dc:identifier>")
}

async fn add(app: &TestApp, who: &Token, library: Uuid, file: &[u8]) -> String {
    let path = format!("/libraries/{library}/books");
    let (status, answer) = app.send_file(who, &path, "a.epub", file).await;
    assert_eq!(status, StatusCode::OK);
    format!("/books/{}", answer["book_id"].as_str().unwrap())
}

/// The fields to check of a book, with the reasons.
async fn to_check(app: &TestApp, who: &Token, path: &str) -> Vec<(String, String)> {
    let book = app.get_json(who, path).await;
    let doubts = book["completion"]["doubts"].as_array().unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_string();
    doubts
        .iter()
        .map(|d| (text(&d["field"]), text(&d["reason"])))
        .collect()
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

/// What a book says, one value a line. Its file is cleaned in the meantime.
async fn record(app: &TestApp, who: &Token, path: &str) -> Vec<String> {
    let mut book = app.get_json(who, path).await;
    book["completion"]["state"].take();
    book["formats"].take();
    let values = book.as_object().unwrap().iter();
    values
        .map(|(name, value)| format!("{name}: {value}"))
        .collect()
}

#[sqlx::test]
async fn a_date_that_nobody_knows_stays_unknown(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    shelves(&app, &[STRANGER]).await;
    let path = add(&app, &writer, library, &epub("etranger", &with_isbn())).await;
    // It had none already.
    assert_eq!(app.get_json(&writer, &path).await["pubdate"], Value::Null);
    app.patch(&writer, &path, json!({ "pubdate": "" })).await;
    work(&app).await;
    let book = app.get_json(&writer, &path).await;
    assert_eq!(book["publisher"], "Gallimard");
    assert_eq!(book["pubdate"], Value::Null);
}

/// What the update from 0.0.2 makes of dates completed with a first of January.
#[sqlx::test]
async fn years_completed_by_the_former_versions_are_years_again(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let choices = json!([{ "value": "1971-01-01", "sources": ["bnf"] },
        { "value": "1972-03-01", "sources": ["dnb"] }]);
    let cases = [
        // From Calibre: nobody knows.
        ("book", "1971-01-01", None, false, "1971"),
        ("comic", "1971-01-01", Some("file"), false, "1971"),
        ("book", "1971-01-01", Some("source"), false, "1971"),
        ("book", "1971-01-01", Some("person"), false, "1971-01-01"),
        ("book", "1971-01-01", Some("source"), true, "1971-01-01"),
        ("book", "1971-03-01", Some("source"), false, "1971-03-01"),
        ("magazine", "1971-01-01", Some("file"), false, "1971-01-01"),
    ];
    let mut ids = Vec::new();
    for (i, (kind, date, origin, confirmed, _)) in cases.iter().enumerate() {
        let id = app.book(library, "PDF", &[i as u8]).await;
        ids.push(id);
        sqlx::query(
            "UPDATE books SET kind = $2, date_precision = NULL, \
             pubdate = $3::timestamp AT TIME ZONE 'UTC' WHERE id = $1",
        )
        .bind(id)
        .bind(kind)
        .bind(date)
        .execute(&app.pool)
        .await
        .unwrap();
        if let Some(origin) = origin {
            sqlx::query(
                "INSERT INTO book_origins (book_id, field, origin, confirmed, among) \
                 VALUES ($1, 'pubdate', $2, $3, $4)",
            )
            .bind(id)
            .bind(origin)
            .bind(confirmed)
            .bind(&choices)
            .execute(&app.pool)
            .await
            .unwrap();
        }
    }
    let first = ids[2];
    sqlx::query("DELETE FROM completions")
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO completions (book_id, answers, before, verdict) VALUES ($1, $2, $3, $4)",
    )
    .bind(first)
    .bind(r#"{"bnf":{"published":"1971-01-01","title":"1971-01-01"}}"#)
    .bind(json!({ "values": { "pubdate": "1970-01-01" }, "origins": { "pubdate": null } }))
    .bind(json!({ "picks": [{ "field": "pubdate", "among": choices }] }))
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO book_doubts (book_id, field, reason, choices) \
         VALUES ($1, 'pubdate', 'disagree', $2)",
    )
    .bind(first)
    .bind(&choices)
    .execute(&app.pool)
    .await
    .unwrap();

    sqlx::query(
        "WITH b AS (INSERT INTO batches (library_id, sources, language, books) \
           SELECT library_id, '{}', 'fra', 1 FROM books WHERE id = $1 RETURNING id) \
         INSERT INTO batch_books (book_id, batch_id, position, answers) \
         SELECT $1, id, 1, $2 FROM b",
    )
    .bind(first)
    .bind(r#"{"bnf":{"published":"1971-01-01","title":"1971-01-01"}}"#)
    .execute(&app.pool)
    .await
    .unwrap();

    let migration = include_str!("../../migrations/0004_version_0_1_0.sql");
    let dates = migration.split_once("-- Books and comics can have a month");
    sqlx::raw_sql(dates.unwrap().1.split_once('\n').unwrap().1)
        .execute(&app.pool)
        .await
        .unwrap();
    for (id, case) in ids.iter().zip(&cases) {
        let (date, day): (String, String) = sqlx::query_as(
            "SELECT issue_date(pubdate, date_precision), issue_date(pubdate, NULL) \
             FROM books WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&app.pool)
        .await
        .unwrap();
        assert_eq!((&*date, &*day), (case.4, case.1), "{case:?}");
    }
    let mut years = choices.clone();
    years[0]["value"] = json!("1971");
    let (among, doubt): (Value, Value) = sqlx::query_as(
        "SELECT o.among, d.choices FROM book_origins o JOIN book_doubts d USING (book_id)",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!((&among, &doubt), (&years, &years));
    let (answers, before, verdict): (String, Value, Value) =
        sqlx::query_as("SELECT answers, before, verdict FROM completions")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(
        answers,
        r#"{"bnf":{"published":"1971","title":"1971-01-01"}}"#
    );
    let batch: String = sqlx::query_scalar("SELECT answers FROM batch_books")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(batch, answers);
    assert_eq!(before["values"]["pubdate"], "1970");
    assert_eq!(verdict["picks"][0]["among"], years);
}

#[sqlx::test]
async fn a_january_1_that_came_from_calibre_becomes_a_year(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    // The type, whether it came from Calibre, the date, who gave it, and what is then shown.
    let cases = [
        ("book", true, "1971-01-01", None, "1971"),
        ("comic", true, "1971-01-01", None, "1971"),
        ("book", true, "1971-01-02", None, "1971-01-02"),
        ("magazine", true, "1971-01-01", None, "1971-01-01"),
        ("book", false, "1971-01-01", None, "1971-01-01"),
        ("book", true, "1971-01-01", Some("person"), "1971-01-01"),
        ("book", true, "1971-01-01", Some("file"), "1971-01-01"),
        ("book", true, "1971-01-01", Some("sources"), "1971-01-01"),
    ];
    let mut ids = Vec::new();
    for (i, (kind, from_calibre, date, origin, _)) in cases.iter().enumerate() {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO books (library_id, title, kind, pubdate, calibre_id) \
             VALUES ($1, 'A', $2, $3::timestamp AT TIME ZONE 'UTC', $4) RETURNING id",
        )
        .bind(library)
        .bind(kind)
        .bind(date)
        .bind(from_calibre.then_some(i as i32 + 1))
        .fetch_one(&app.pool)
        .await
        .unwrap();
        if let Some(origin) = origin {
            sqlx::query(
                "INSERT INTO book_origins (book_id, field, origin) VALUES ($1, 'pubdate', $2)",
            )
            .bind(id)
            .bind(origin)
            .execute(&app.pool)
            .await
            .unwrap();
        }
        ids.push(id);
    }
    sqlx::raw_sql(include_str!("../../migrations/0006_calibre_years.sql"))
        .execute(&app.pool)
        .await
        .unwrap();
    for (id, case) in ids.iter().zip(&cases) {
        let date = "SELECT issue_date(pubdate, date_precision) FROM books WHERE id = $1";
        let date: String = sqlx::query_scalar(date)
            .bind(id)
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(date, case.4, "{case:?}");
    }
}

#[sqlx::test]
async fn a_new_book_is_completed_and_can_be_put_back(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    let reader = app.member(library, "read", false).await;
    shelves(&app, &[STRANGER]).await;
    let path = add(&app, &writer, library, &epub("etranger", &with_isbn())).await;
    let before = record(&app, &writer, &path).await;
    let book = app.get_json(&writer, &path).await;
    assert_eq!(book["completion"]["origins"]["title"]["origin"], "file");
    work(&app).await;

    let book = app.get_json(&writer, &path).await;
    assert_eq!(book["title"], "L'Étranger");
    assert_eq!(book["title_sort"], "Étranger, L'");
    assert_eq!(book["publisher"], "Gallimard");
    assert_eq!(book["languages"], json!(["fra"]));
    assert_eq!(book["pubdate"], "1971");
    let completion = &book["completion"];
    assert_eq!(completion["state"], "done");
    assert_eq!(completion["doubts"], json!([]));
    assert_eq!(
        completion["origins"]["publisher"]["sources"],
        json!(["bnf"])
    );
    // It said the same as the file.
    assert_eq!(completion["origins"]["authors"]["origin"], "file");
    let entry: (Option<String>, String, Value) = sqlx::query_as(
        "SELECT actor, target, details FROM audit_log WHERE action = 'book.complete'",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!((entry.0, &*entry.1), (None, "etranger"));
    assert_eq!(
        entry.2["fields"],
        json!(["title", "publisher", "pubdate", "languages"])
    );

    let undo = format!("{path}/completion/undo");
    assert_eq!(
        app.post(&reader, &undo, json!({})).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(app.post(&writer, &undo, json!({})).await, StatusCode::OK);
    assert_eq!(record(&app, &writer, &path).await, before);
    let (status, error) = app.post_any(&writer, &undo, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["code"], "undo_empty");
    // It does not come back by itself.
    work(&app).await;
    assert_eq!(record(&app, &writer, &path).await, before);
}

#[sqlx::test]
async fn doubtful_books_are_marked_until_someone_confirms(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let writer = app.member(library, "read_write", false).await;
    let reader = app.member(library, "read", false).await;
    let folio = Entry {
        library: "dnb",
        publisher: "Folio",
        ..STRANGER
    };
    shelves(&app, &[STRANGER, folio]).await;
    let disputed = add(&app, &writer, library, &epub("L'étranger", &with_isbn())).await;
    let edition = add(&app, &writer, library, &epub("L'étranger", CAMUS)).await;
    let unknown = add(&app, &writer, library, &epub("Notes", "")).await;
    let certain = add(&app, &writer, library, &epub("etranger", &with_isbn())).await;
    let mine = json!({ "publisher": "Me", "title": "Mine" });
    app.patch(&writer, &certain, mine).await;
    work(&app).await;

    let own = pairs(&[("publisher", "disagree")]);
    assert_eq!(to_check(&app, &writer, &disputed).await, own);
    let book = app.get_json(&writer, &disputed).await;
    assert_eq!(book["publisher"], "Gallimard");
    assert_eq!(
        book["completion"]["doubts"][0]["choices"],
        json!([{ "value": "Gallimard", "sources": ["bnf"] },
            { "value": "Folio", "sources": ["dnb"] }])
    );
    let own = [
        ("publisher", "disagree"),
        ("pubdate", "edition"),
        ("isbn", "edition"),
    ];
    assert_eq!(to_check(&app, &writer, &edition).await, pairs(&own));
    assert_eq!(app.get_json(&writer, &edition).await["isbn"], Value::Null);
    let own = pairs(&[("record", "not_found")]);
    assert_eq!(to_check(&app, &writer, &unknown).await, own);
    // What someone wrote is neither replaced nor questioned.
    let book = app.get_json(&writer, &certain).await;
    assert_eq!(
        (&book["publisher"], &book["title"]),
        (&json!("Me"), &json!("Mine"))
    );
    assert_eq!(to_check(&app, &writer, &certain).await, []);

    let list = app.get_json(&writer, "/books?to_check=true").await;
    assert_eq!((&list["total"], &list["to_check"]), (&json!(3), &json!(3)));
    let list = app.get_json(&writer, "/books?author=Albert%20Camus").await;
    assert_eq!((&list["total"], &list["to_check"]), (&json!(3), &json!(2)));
    let marks = list["books"].as_array().unwrap();
    assert_eq!(marks.iter().filter(|b| b["to_check"] == true).count(), 2);

    // Corrected and confirmed at once.
    let confirm = format!("{disputed}/confirm");
    // What came since the page was opened is not.
    let body = json!({ "fields": ["title"] });
    assert_eq!(app.post(&writer, &confirm, body).await, StatusCode::OK);
    let own = pairs(&[("publisher", "disagree")]);
    assert_eq!(to_check(&app, &writer, &disputed).await, own);
    let body = json!({ "changes": { "publisher": "Folio" } });
    let refused = app.post(&reader, &confirm, body.clone()).await;
    assert_eq!(refused, StatusCode::FORBIDDEN);
    assert_eq!(app.post(&writer, &confirm, body).await, StatusCode::OK);
    let book = app.get_json(&writer, &disputed).await;
    assert_eq!(book["publisher"], "Folio");
    assert_eq!(
        book["completion"]["origins"]["publisher"]["origin"],
        "person"
    );
    // Several at once.
    let all = format!("/libraries/{library}/books/confirm");
    let refused = app.post(&reader, &all, json!({})).await;
    assert_eq!(refused, StatusCode::FORBIDDEN);
    let answer = app.post_json(&writer, &all, json!({})).await;
    assert_eq!(answer["books"], 2);
    let list = app.get_json(&writer, "/books?to_check=true").await;
    assert_eq!(list["total"], 0);
    let book = app.get_json(&writer, &edition).await;
    let origin = &book["completion"]["origins"]["publisher"];
    assert_eq!(
        (&origin["origin"], &origin["confirmed"]),
        (&json!("source"), &json!(true))
    );

    // What someone confirmed stays.
    let undo = format!("{edition}/completion/undo");
    assert_eq!(app.post(&writer, &undo, json!({})).await, StatusCode::OK);
    let book = app.get_json(&writer, &edition).await;
    assert_eq!(book["publisher"], "Gallimard");

    // They are not marked again for the same reasons.
    let start = format!("/libraries/{library}/completion");
    let refused = app.post(&writer, &start, json!({})).await;
    assert_eq!(refused, StatusCode::FORBIDDEN);
    assert_eq!(app.post_json(&admin, &start, json!({})).await["books"], 4);
    let (status, error) = app.post_any(&admin, &start, json!({})).await;
    assert_eq!(
        (status, &error["code"]),
        (StatusCode::BAD_REQUEST, &json!("completion_empty"))
    );
    work(&app).await;
    let list = app.get_json(&writer, "/books?to_check=true").await;
    assert_eq!(list["total"], 0);
}

#[sqlx::test]
async fn nothing_is_asked_when_it_is_turned_off(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let writer = app.member(library, "read_write", false).await;
    let shelves = shelves(&app, &[STRANGER]).await;
    let path = format!("/libraries/{library}/completion");
    let off = json!({ "enabled": false });
    assert_eq!(
        app.put_json(&writer, &path, off.clone()).await,
        StatusCode::FORBIDDEN
    );
    // One already waits.
    add(&app, &writer, library, &epub("One", &with_isbn())).await;
    assert_eq!(app.get_json(&admin, &path).await["waiting"], 1);
    assert_eq!(app.put_json(&admin, &path, off).await, StatusCode::OK);
    add(&app, &writer, library, &epub("Two", &with_isbn())).await;
    work(&app).await;
    assert!(shelves.asked.lock().unwrap().is_empty());
    let progress = app.get_json(&admin, &path).await;
    assert_eq!(
        (&progress["enabled"], &progress["waiting"]),
        (&json!(false), &json!(0))
    );
    assert_eq!(progress["sources"].as_array().unwrap().len(), 2);
}

#[sqlx::test]
async fn a_source_out_of_order_is_asked_again(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    let shelves = shelves(&app, &[STRANGER]).await;
    *shelves.busy.lock().unwrap() = true;
    let path = add(&app, &writer, library, &epub("etranger", &with_isbn())).await;
    work(&app).await;
    let book = app.get_json(&writer, &path).await;
    assert_eq!(book["completion"]["state"], "waiting");
    assert_eq!(book["completion"]["doubts"], json!([]));

    let again = || async {
        sqlx::query("UPDATE completions SET resume_at = now()")
            .execute(&app.pool)
            .await
            .unwrap();
        work(&app).await;
    };
    *shelves.busy.lock().unwrap() = false;
    again().await;
    assert_eq!(app.get_json(&writer, &path).await["title"], "L'Étranger");
    // The one that had answered was not asked again.
    let asked = shelves.asked.lock().unwrap().clone();
    let count = |library: &str| asked.iter().filter(|a| a.starts_with(library)).count();
    assert!(count("dnb") <= 2, "{asked:?}");

    // In the end, this is not taken for a book that nobody knows.
    *shelves.busy.lock().unwrap() = true;
    let path = add(&app, &writer, library, &epub("Other", "")).await;
    for _ in 0..8 {
        again().await;
    }
    let own = pairs(&[("record", "unanswered")]);
    assert_eq!(to_check(&app, &writer, &path).await, own);
}

#[sqlx::test]
async fn others_are_asked_when_a_source_fails_for_good(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    let german = Entry {
        library: "dnb",
        ..STRANGER
    };
    let shelves = shelves(&app, &[german]).await;
    *shelves.broken.lock().unwrap() = true;
    let french = format!("{}<dc:language>fr</dc:language>", with_isbn());
    let path = add(&app, &writer, library, &epub("etranger", &french)).await;
    work(&app).await;
    let book = app.get_json(&writer, &path).await;
    assert_eq!(book["completion"]["state"], "done");
    assert_eq!(book["publisher"], "Gallimard", "{book}");
}

/// The AI was told of a series that is no longer that of the book.
#[sqlx::test]
async fn another_series_is_another_question_for_the_ai(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    let shelves = shelves(&app, &[FOLIO]).await;
    *shelves.busy.lock().unwrap() = true;
    let path = add(&app, &writer, library, &epub("L'étranger", "")).await;
    work(&app).await;
    sqlx::query("UPDATE completions SET verdict = '{\"tags\": [\"Novel\"]}'")
        .execute(&app.pool)
        .await
        .unwrap();
    let known = || async {
        let known = "SELECT verdict IS NOT NULL, answers <> '{}' FROM completions";
        let known: (bool, bool) = sqlx::query_as(known).fetch_one(&app.pool).await.unwrap();
        known
    };
    let other = json!({ "comments": "Mine" });
    assert_eq!(app.patch(&writer, &path, other).await, StatusCode::OK);
    assert_eq!(known().await, (true, true));
    let series = json!({ "series": "Cycle" });
    assert_eq!(app.patch(&writer, &path, series).await, StatusCode::OK);
    // What the sources said is still about this book.
    assert_eq!(known().await, (false, true));
}

#[sqlx::test]
async fn a_completion_that_starts_again_does_not_wait_for_a_former_limit(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    shelves(&app, &[STRANGER]).await;
    add(&app, &admin, library, &epub("etranger", &with_isbn())).await;
    work(&app).await;
    let limit = "UPDATE completions SET limited = true";
    sqlx::query(limit).execute(&app.pool).await.unwrap();
    let start = format!("/libraries/{library}/completion");
    assert_eq!(app.post_json(&admin, &start, json!({})).await["books"], 1);
    let limited: bool = sqlx::query_scalar("SELECT limited FROM completions")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert!(!limited);
}

#[sqlx::test]
async fn books_brought_together_only_get_what_they_lack(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    shelves(
        &app,
        &[
            STRANGER,
            Entry {
                isbn: OTHER,
                title: "La peste",
                ..STRANGER
            },
        ],
    )
    .await;
    // As an import leaves them: nobody knows where the values come from.
    let mut paths = Vec::new();
    for (n, isbn) in [ISBN, OTHER].into_iter().enumerate() {
        let path = add(&app, &admin, library, &epub(&format!("Book {n}"), CAMUS)).await;
        let edit = json!({ "publisher": if n == 0 { "Calibre" } else { "" },
            "identifiers": [{ "type": "isbn", "val": isbn }] });
        app.patch(&admin, &path, edit).await;
        paths.push(path);
    }
    let magazine = add(&app, &admin, library, &epub("Issue", &with_isbn())).await;
    app.patch(&admin, &magazine, json!({ "type": "magazine" }))
        .await;
    for query in [
        "DELETE FROM book_origins",
        "DELETE FROM completions",
        "UPDATE books SET title_sort = 'as in Calibre'",
    ] {
        sqlx::query(query).execute(&app.pool).await.unwrap();
    }
    let mut before = Vec::new();
    for path in &paths {
        before.push(record(&app, &admin, path).await);
    }
    let start = format!("/libraries/{library}/completion");
    assert_eq!(app.post_json(&admin, &start, json!({})).await["books"], 3);
    work(&app).await;
    let first = app.get_json(&admin, &paths[0]).await;
    assert_eq!(
        (&first["title"], &first["publisher"]),
        (&json!("Book 0"), &json!("Calibre"))
    );
    assert_eq!(first["languages"], json!(["fra"]));
    let second = app.get_json(&admin, &paths[1]).await;
    assert_eq!(second["publisher"], "Gallimard");

    // Someone changes one value before all is put back.
    app.patch(&admin, &paths[1], json!({ "publisher": "Mine" }))
        .await;
    let progress = app.get_json(&admin, &start).await;
    let run = &progress["runs"][0];
    assert_eq!(
        (&run["kind"], &run["undoable"]),
        (&json!("books"), &json!(3))
    );
    let undo = format!("{start}/undo");
    let elsewhere = app.member(app.library().await, "admin", false).await;
    let body = json!({ "run": run["id"] });
    let refused = app.post(&elsewhere, &undo, body.clone()).await;
    assert_ne!(refused, StatusCode::OK);
    assert_eq!(app.post_json(&admin, &undo, body).await["books"], 3);
    work(&app).await;
    assert_eq!(record(&app, &admin, &paths[0]).await, before[0]);
    let second = app.get_json(&admin, &paths[1]).await;
    assert_eq!(
        (&second["publisher"], &second["pubdate"]),
        (&json!("Mine"), &Value::Null)
    );
    assert_eq!(app.get_json(&admin, &start).await["runs"][0]["undoable"], 0);
}

#[sqlx::test]
async fn what_was_said_of_the_former_isbn_is_forgotten(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    let right = Entry {
        isbn: OTHER,
        publisher: "Denoël",
        year: "2012",
        ..FOLIO
    };
    let shelves = shelves(&app, &[FOLIO, right]).await;
    // One library answers, and the book waits for the other.
    *shelves.busy.lock().unwrap() = true;
    let path = add(&app, &writer, library, &epub("L'étranger", &with_isbn())).await;
    work(&app).await;
    let known = "SELECT answers LIKE '%Folio%' FROM completions WHERE state = 'waiting'";
    let known: bool = sqlx::query_scalar(known)
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert!(known);

    let isbn = json!({ "identifiers": [{ "type": "isbn", "val": OTHER }] });
    assert_eq!(app.patch(&writer, &path, isbn).await, StatusCode::OK);
    *shelves.busy.lock().unwrap() = false;
    // At once: the delay was that of the former question.
    work(&app).await;
    let book = app.get_json(&writer, &path).await;
    assert_eq!(book["completion"]["state"], "done");
    assert_eq!(book["publisher"], "Denoël");
    assert!(book["pubdate"].as_str().unwrap().starts_with("2012"));
    let asked = shelves.asked.lock().unwrap().join("\n");
    assert!(asked.contains(OTHER), "{asked}");
}

#[sqlx::test]
async fn what_was_said_of_the_former_title_is_forgotten(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    let shelves = shelves(&app, &[FOLIO]).await;
    *shelves.busy.lock().unwrap() = true;
    let path = add(&app, &writer, library, &epub("L'étranger", "")).await;
    work(&app).await;
    let waiting = "SELECT answers = '{}' FROM completions WHERE state = 'waiting'";
    let empty = || async {
        sqlx::query_scalar::<_, bool>(waiting)
            .fetch_one(&app.pool)
            .await
            .unwrap()
    };
    assert!(!empty().await);
    // Nothing that names the book changed.
    let other = json!({ "comments": "Mine" });
    assert_eq!(app.patch(&writer, &path, other).await, StatusCode::OK);
    assert!(!empty().await);
    let title = json!({ "title": "Something else" });
    assert_eq!(app.patch(&writer, &path, title).await, StatusCode::OK);
    assert!(empty().await);
    *shelves.busy.lock().unwrap() = false;
    work(&app).await;
    let book = app.get_json(&writer, &path).await;
    assert_eq!(book["title"], "Something else");
    assert!(book["publisher"].is_null(), "{book}");
}

#[sqlx::test]
async fn an_isbn_only_among_the_identifiers_is_that_of_the_book(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    let shelves = shelves(&app, &[STRANGER]).await;
    *shelves.busy.lock().unwrap() = true;
    let path = add(&app, &writer, library, &epub("L'étranger", &with_isbn())).await;
    work(&app).await;
    // As the first imports from Calibre left it.
    sqlx::query("UPDATE books SET isbn = ''")
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE completions SET resume_at = NULL")
        .execute(&app.pool)
        .await
        .unwrap();
    *shelves.busy.lock().unwrap() = false;
    let done = tokio::time::timeout(std::time::Duration::from_secs(60), work(&app)).await;
    assert!(done.is_ok(), "completed again without end");
    let book = app.get_json(&writer, &path).await;
    assert_eq!(book["completion"]["state"], "done");
    assert_eq!(book["publisher"], "Gallimard");
}

#[sqlx::test]
async fn a_new_type_asks_again(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    let shelves = shelves(&app, &[FOLIO]).await;
    *shelves.busy.lock().unwrap() = true;
    let path = add(&app, &writer, library, &epub("L'étranger", &with_isbn())).await;
    work(&app).await;
    let waits = "SELECT tries, answers <> '{}' FROM completions WHERE state = 'waiting'";
    let waits = || sqlx::query_as::<_, (i32, bool)>(waits).fetch_one(&app.pool);
    assert_eq!(waits().await.unwrap(), (1, true));
    let comic = json!({ "type": "comic" });
    assert_eq!(app.patch(&writer, &path, comic).await, StatusCode::OK);
    assert_eq!(waits().await.unwrap(), (0, false));
}

#[sqlx::test]
async fn a_harmonised_name_stays(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    shelves(&app, &[STRANGER]).await;
    let path = add(&app, &admin, library, &epub("L'étranger", &with_isbn())).await;
    work(&app).await;
    assert_eq!(app.get_json(&admin, &path).await["publisher"], "Gallimard");

    let merge = format!("/libraries/{library}/names/merge");
    for (field, name, into) in [
        ("publishers", "Gallimard", "NRF"),
        ("authors", "Albert Camus", "A. Camus"),
    ] {
        let names = json!({ "field": field, "names": [name], "into": into });
        assert_eq!(app.post_json(&admin, &merge, names).await["books"], 1);
    }
    let start = format!("/libraries/{library}/completion");
    app.post_json(&admin, &start, json!({})).await;
    work(&app).await;
    let stays = async || {
        let book = app.get_json(&admin, &path).await;
        assert_eq!(book["publisher"], "NRF");
        assert_eq!(book["authors"], json!(["A. Camus"]));
        book
    };
    let book = stays().await;
    assert_eq!(
        book["completion"]["origins"]["publisher"]["origin"],
        "person"
    );
    // Undoing only takes back what the completion wrote.
    let undo = format!("{path}/completion/undo");
    assert_eq!(app.post(&admin, &undo, json!({})).await, StatusCode::OK);
    assert_eq!(stays().await["pubdate"], Value::Null);
}

/// Stands in for a model, which gives this answer. Returns the questions that it gets.
async fn model(app: &TestApp, answer: Value) -> Arc<Mutex<Vec<Value>>> {
    type Asked = Arc<Mutex<Vec<Value>>>;
    let asked = Asked::default();
    let kept = asked.clone();
    let reply = move |axum::Json(body): axum::Json<Value>| async move {
        let question = body["messages"][1]["content"].as_str().unwrap();
        kept.lock()
            .unwrap()
            .push(serde_json::from_str(question).unwrap());
        axum::Json(json!({
            "choices": [{ "finish_reason": "stop",
                "message": { "content": answer.to_string() } }],
            "usage": { "prompt_tokens": 1000, "completion_tokens": 100 },
        }))
    };
    let router = Router::new().route("/chat/completions", axum::routing::post(reply));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let s = Settings::new(app.pool.clone(), MASTER_KEY);
    for (key, value) in [
        (settings::AI_PROVIDER, "openai"),
        (settings::OPENAI_URL, &url),
        (settings::OPENAI_MODEL, "small"),
    ] {
        s.set_text(key, Some(value)).await.unwrap();
    }
    asked
}

const FOLIO: Entry = Entry {
    library: "dnb",
    publisher: "Folio",
    ..STRANGER
};

#[sqlx::test]
async fn the_ai_chooses_between_sources_and_writes_no_fact(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    shelves(&app, &[STRANGER, FOLIO]).await;
    let answer = json!({ "publisher": { "choice": 2, "sure": true, "value": "Invented" },
        "title": { "choice": 1, "sure": true }, "summary": "About a man.",
        "tags": ["Novel", "Novel ", "Absurd", ""] });
    let asked = model(&app, answer).await;
    let path = add(&app, &admin, library, &epub("L'étranger", &with_isbn())).await;
    work(&app).await;
    let book = app.get_json(&admin, &path).await;
    assert_eq!(book["publisher"], "Folio");
    // It was not asked about this one.
    assert_eq!(book["title"], "L'étranger");
    assert_eq!(book["comments"], "About a man.");
    assert_eq!(book["tags"], json!(["Absurd", "Novel"]));
    assert_eq!(to_check(&app, &admin, &path).await, []);
    let origins = &book["completion"]["origins"];
    assert_eq!(origins["publisher"]["origin"], "source");
    assert_eq!(origins["publisher"]["sources"], json!(["dnb"]));
    let among = &origins["publisher"]["among"];
    assert_eq!(among[0]["value"], "Gallimard");
    assert_eq!(among[1]["value"], "Folio");
    assert_eq!(origins["comments"]["origin"], "ai");
    assert_eq!(origins["tags"]["origin"], "ai");
    assert_eq!(origins["pubdate"]["among"], Value::Null);
    {
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        let choices = &asked[0]["choices"];
        assert_eq!(choices.as_object().unwrap().len(), 1, "{choices}");
        assert_eq!(choices["publisher"][1]["number"], 2);
        assert_eq!(
            choices["publisher"][1]["given_by"],
            json!([{ "source": "dnb", "found_by": "isbn" }])
        );
    }
    let used: i64 =
        sqlx::query_scalar("SELECT sum(tokens)::bigint FROM ai_usage WHERE user_id IS NULL")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(used, 1100);

    // Undone, then done again: the answer is known.
    let undo = format!("{path}/completion/undo");
    assert_eq!(app.post(&admin, &undo, json!({})).await, StatusCode::OK);
    let book = app.get_json(&admin, &path).await;
    assert_eq!(book["publisher"], Value::Null);
    assert_eq!(book["comments"], Value::Null);
    let start = format!("/libraries/{library}/completion");
    app.post_json(&admin, &start, json!({})).await;
    work(&app).await;
    assert_eq!(app.get_json(&admin, &path).await["publisher"], "Folio");
    assert_eq!(asked.lock().unwrap().len(), 1);
}

/// Adds a book about which two sources disagree, and tells its publisher, what is to
/// check and how many questions the AI got.
async fn disputed(
    app: &TestApp,
    admin: &Token,
    library: Uuid,
    number: usize,
    publisher: &Value,
) -> (Value, Vec<(String, String)>, usize) {
    let answer = json!({ "publisher": publisher, "summary": null, "tags": [] });
    let asked = model(app, answer).await;
    let more = format!("{}<dc:source>{number}</dc:source>", with_isbn());
    let path = add(app, admin, library, &epub("L'étranger", &more)).await;
    work(app).await;
    let book = app.get_json(admin, &path).await;
    let count = asked.lock().unwrap().len();
    let doubts = to_check(app, admin, &path).await;
    (book["publisher"].clone(), doubts, count)
}

#[sqlx::test]
async fn without_a_sure_answer_the_book_is_to_check(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    shelves(&app, &[STRANGER, FOLIO]).await;
    let doubt = pairs(&[("publisher", "disagree")]);
    // A choice that is not sure is followed, but marked.
    let unsure = json!({ "choice": 2, "sure": false });
    let answer = disputed(&app, &admin, library, 0, &unsure).await;
    assert_eq!(answer, (json!("Folio"), doubt.clone(), 1));
    // It cannot tell, or chooses nothing that exists.
    let rules = |asked: usize| (json!("Gallimard"), doubt.clone(), asked);
    let wrong = [json!(null), json!(3), json!(0), json!(-1), json!("Folio")];
    for (i, choice) in wrong.into_iter().enumerate() {
        let answer = json!({ "choice": choice, "sure": true });
        let answer = disputed(&app, &admin, library, i + 1, &answer).await;
        assert_eq!(answer, rules(1), "{choice}");
    }
    // The limit is reached: the book does not wait.
    let sure = json!({ "choice": 2, "sure": true });
    let s = Settings::new(app.pool.clone(), MASTER_KEY);
    let limits = json!({ "user": null, "server": 10 }).to_string();
    s.set_text(settings::AI_LIMITS, Some(&limits))
        .await
        .unwrap();
    assert_eq!(disputed(&app, &admin, library, 10, &sure).await, rules(0));
    s.set_text(settings::AI_LIMITS, None).await.unwrap();
    // The library does without it.
    let path = format!("/libraries/{library}/completion");
    assert_eq!(app.get_json(&admin, &path).await["ai"]["enabled"], true);
    app.put_json(&admin, &path, json!({ "ai": false })).await;
    let state = app.get_json(&admin, &path).await;
    assert_eq!(state["enabled"], true);
    assert_eq!(state["ai"]["enabled"], false);
    assert_eq!(disputed(&app, &admin, library, 11, &sure).await, rules(0));
}

#[sqlx::test]
async fn the_ai_settles_nothing_about_another_edition(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    shelves(&app, &[STRANGER, FOLIO]).await;
    let all = json!({ "choice": 2, "sure": true });
    let answer =
        json!({ "publisher": all, "pubdate": all, "isbn": all, "summary": "S", "tags": [] });
    let asked = model(&app, answer).await;
    // Found by its title.
    let path = add(&app, &admin, library, &epub("L'étranger", CAMUS)).await;
    let nobody = add(&app, &admin, library, &epub("Notes", "")).await;
    work(&app).await;
    let own = [
        ("publisher", "disagree"),
        ("pubdate", "edition"),
        ("isbn", "edition"),
    ];
    assert_eq!(to_check(&app, &admin, &path).await, pairs(&own));
    let book = app.get_json(&admin, &path).await;
    assert_eq!(book["publisher"], "Gallimard");
    assert_eq!(book["isbn"], Value::Null);
    // Nothing is written about a book that nobody knows.
    let nobody = app.get_json(&admin, &nobody).await;
    assert_eq!(nobody["comments"], Value::Null);
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["choices"], json!({}));
}

/// What the page of a book says of its description: the text, and where it comes from.
async fn summary(app: &TestApp, who: &Token, path: &str) -> (Value, Value) {
    let book = app.get_json(who, path).await;
    let origin = book["completion"]["origins"]["comments"]["origin"].clone();
    (book["comments"].clone(), origin)
}

#[sqlx::test]
async fn the_ai_describes_what_no_source_knows_only_if_asked_to(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let reader = app.member(library, "read_write", false).await;
    let shelves = shelves(&app, &[]).await;
    let settings = format!("/libraries/{library}/completion");
    let answer = json!({ "known": true, "summary": "About a man.", "tags": ["Novel"],
        "title": "Invented" });
    let asked = model(&app, answer).await;
    let count = || asked.lock().unwrap().len();

    // Off at first.
    let path = add(&app, &admin, library, &epub("L'étranger", CAMUS)).await;
    work(&app).await;
    assert_eq!(
        summary(&app, &admin, &path).await,
        (Value::Null, Value::Null)
    );
    assert_eq!(count(), 0);
    let state = app.get_json(&admin, &settings).await;
    assert_eq!(state["ai"]["unknown"], false);
    let on = json!({ "unknown": true });
    let refused = app.put_json(&reader, &settings, on.clone()).await;
    assert_eq!(refused, StatusCode::FORBIDDEN);
    app.put_json(&admin, &settings, on).await;
    let state = app.get_json(&admin, &settings).await;
    assert_eq!(state["ai"]["unknown"], true);
    assert_eq!(state["ai"]["enabled"], true);

    // It was inside another book: this is not a subject.
    let id: Uuid = path.rsplit('/').next().unwrap().parse().unwrap();
    let mut db = app.pool.acquire().await.unwrap();
    let tag = ["SYSTEM:Embedded".to_string()];
    let added = crate::import::add_tags(&mut db, library, id, &tag);
    added.await.unwrap();
    app.post_json(&admin, &settings, json!({})).await;
    work(&app).await;
    let written = (json!("About a man."), json!("ai_alone"));
    assert_eq!(summary(&app, &admin, &path).await, written);
    let doubts = [
        ("record", "not_found"),
        ("comments", "ai_alone"),
        ("tags", "ai_alone"),
    ];
    let mut found = to_check(&app, &admin, &path).await;
    found.sort();
    let mut expected = pairs(&doubts);
    expected.sort();
    assert_eq!(found, expected);
    let book = app.get_json(&admin, &path).await;
    assert_eq!(book["title"], "L'étranger");
    assert_eq!(book["tags"], json!(["Novel", "SYSTEM:Embedded"]));
    {
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0]["record"]["title"], "L'étranger");
        assert_eq!(asked[0]["choices"], json!({}));
    }

    // Once for each book. It is still to check.
    app.post_json(&admin, &settings, json!({})).await;
    work(&app).await;
    assert_eq!(count(), 1);
    assert_eq!(to_check(&app, &admin, &path).await.len(), 3);

    // Undone, it goes away.
    let undo = format!("{path}/completion/undo");
    assert_eq!(app.post(&admin, &undo, json!({})).await, StatusCode::OK);
    let book = app.get_json(&admin, &path).await;
    assert_eq!(
        (&book["comments"], &book["tags"]),
        (&Value::Null, &json!(["SYSTEM:Embedded"]))
    );

    // Confirmed, it is still marked as written by the AI.
    app.post_json(&admin, &settings, json!({})).await;
    work(&app).await;
    let confirm = format!("{path}/confirm");
    app.post_json(&admin, &confirm, json!({})).await;
    assert_eq!(to_check(&app, &admin, &path).await, []);
    assert_eq!(summary(&app, &admin, &path).await, written);

    // What a source says later takes the place of what nobody confirmed.
    let other = add(&app, &admin, library, &epub("La peste", CAMUS)).await;
    work(&app).await;
    assert_eq!(summary(&app, &admin, &other).await, written);
    shelves.entries.lock().unwrap().push(Entry {
        title: "La peste",
        ..STRANGER
    });
    // Its answer was kept: it is asked again once that is over.
    sqlx::query("DELETE FROM source_answers")
        .execute(&app.pool)
        .await
        .unwrap();
    app.post_json(&admin, &settings, json!({})).await;
    work(&app).await;
    let doubts = to_check(&app, &admin, &other).await;
    assert!(
        doubts.iter().all(|(_, why)| why != "ai_alone"),
        "{doubts:?}"
    );
}

#[sqlx::test]
async fn the_ai_is_not_asked_to_guess(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let shelves = shelves(&app, &[]).await;
    let settings = format!("/libraries/{library}/completion");
    app.put_json(&admin, &settings, json!({ "unknown": true }))
        .await;
    let known = json!({ "known": true, "summary": "S", "tags": ["T"] });
    let asked = model(&app, known.clone()).await;
    let nothing = (Value::Null, Value::Null);

    // Without an author, or with the name of the file for a title.
    let nobody = add(&app, &admin, library, &epub("Notes", "")).await;
    let unnamed = add(&app, &admin, library, &epub("", CAMUS)).await;
    work(&app).await;
    assert_eq!(app.get_json(&admin, &unnamed).await["title"], "a");
    // As those that were added before: the name of the file tells.
    sqlx::query("UPDATE books SET title_is_file_name = NULL")
        .execute(&app.pool)
        .await
        .unwrap();
    app.post_json(&admin, &settings, json!({})).await;
    work(&app).await;
    // No source answered: one of them may know it.
    *shelves.busy.lock().unwrap() = true;
    let late = add(&app, &admin, library, &epub("La chute", CAMUS)).await;
    for _ in 0..12 {
        work(&app).await;
        sqlx::query("UPDATE completions SET resume_at = NULL")
            .execute(&app.pool)
            .await
            .unwrap();
    }
    assert!(to_check(&app, &admin, &late)
        .await
        .contains(&("record".to_string(), "unanswered".to_string())));
    *shelves.busy.lock().unwrap() = false;
    for path in [&nobody, &unnamed, &late] {
        assert_eq!(summary(&app, &admin, path).await, nothing, "{path}");
    }
    assert_eq!(asked.lock().unwrap().len(), 0);

    // It is not sure: what it says all the same is left out, and it is not asked again.
    let unsure = json!({ "known": false, "summary": "S", "tags": ["T"] });
    let asked = model(&app, unsure).await;
    let path = add(&app, &admin, library, &epub("Le livre inventé", CAMUS)).await;
    work(&app).await;
    app.post_json(&admin, &settings, json!({})).await;
    work(&app).await;
    assert_eq!(summary(&app, &admin, &path).await, nothing);
    let own = pairs(&[("record", "not_found")]);
    assert_eq!(to_check(&app, &admin, &path).await, own);
    // Also about the one that got no answer before.
    assert_eq!(asked.lock().unwrap().len(), 2);

    // The limit is reached: the book does not wait.
    let asked = model(&app, known).await;
    let s = Settings::new(app.pool.clone(), MASTER_KEY);
    let limits = json!({ "user": null, "server": 10 }).to_string();
    s.set_text(settings::AI_LIMITS, Some(&limits))
        .await
        .unwrap();
    let path = add(&app, &admin, library, &epub("Noces", CAMUS)).await;
    work(&app).await;
    assert_eq!(summary(&app, &admin, &path).await, nothing);
    assert_eq!(to_check(&app, &admin, &path).await, own);
    assert_eq!(asked.lock().unwrap().len(), 0);
}

/// A comic that says this of itself.
fn comic(title: &str, series: &str, number: u32, more: &str) -> Vec<u8> {
    let info = format!(
        "<ComicInfo><Title>{title}</Title><Series>{series}</Series>\
         <Number>{number}</Number>{more}</ComicInfo>"
    );
    let page = picture(400, 600, false);
    zip(&[("1.jpg", &page), ("ComicInfo.xml", info.as_bytes())])
}

async fn add_comic(app: &TestApp, who: &Token, library: Uuid, file: &[u8]) -> String {
    let path = format!("/libraries/{library}/books");
    let (status, answer) = app.send_file(who, &path, "a.cbz", file).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    format!("/books/{}", answer["book_id"].as_str().unwrap())
}

async fn grand_comics(app: &TestApp) -> Fake {
    let (fake, url) = Fake::start().await;
    let s = Settings::new(app.pool.clone(), MASTER_KEY);
    s.set_bool(settings::GRAND_COMICS, true).await.unwrap();
    s.set_text(settings::GRAND_COMICS_URL, Some(&url))
        .await
        .unwrap();
    fake
}

const FRENCH: &str = "<LanguageISO>fr</LanguageISO>";

#[sqlx::test]
async fn comics_are_looked_for_in_their_own_database(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    shelves(&app, &[STRANGER]).await;
    let fake = grand_comics(&app).await;
    let blacksad = comic("Quelque part entre les ombres", "Blacksad", 1, FRENCH);
    let path = add_comic(&app, &writer, library, &blacksad).await;
    let book = add(&app, &writer, library, &epub("etranger", &with_isbn())).await;
    let issue = comic("Astérix gladiateur", "Astérix", 4, FRENCH);
    let issue = add_comic(&app, &writer, library, &issue).await;
    app.patch(&writer, &issue, json!({ "type": "magazine" }))
        .await;
    work(&app).await;

    let known = app.get_json(&writer, &path).await;
    assert_eq!(known["roles"]["writer"], json!(["Juan Díaz Canales"]));
    assert_eq!(known["roles"]["artist"], json!(["Juanjo Guarnido"]));
    assert_eq!(known["roles"]["colorist"], json!(["Juanjo Guarnido"]));
    assert_eq!(known["publisher"], "Dargaud");
    let completion = &known["completion"];
    let from = &completion["origins"]["roles"]["sources"];
    assert_eq!(*from, json!(["grand_comics"]));
    let page = "https://www.comics.org/issue/767946/";
    assert_eq!(completion["pages"]["grand_comics"], page);
    // Neither books nor magazines are.
    let asked = fake.asked();
    assert!(!asked.is_empty());
    assert!(asked
        .iter()
        .all(|a| !a.contains("tranger") && !a.contains("16576")));
    let book = app.get_json(&writer, &book).await;
    assert_eq!(book["completion"]["pages"].get("grand_comics"), None);
}

#[sqlx::test]
async fn comics_wait_for_the_limit_of_their_database(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    // The library only knows an author.
    let gladiator = Entry {
        isbn: OTHER,
        title: "Astérix gladiateur",
        author: "Uderzo",
        publisher: "Another",
        year: "1999",
        ..STRANGER
    };
    shelves(&app, &[gladiator]).await;
    let fake = grand_comics(&app).await;
    let spend = |requests: i32| {
        sqlx::query(
            "INSERT INTO source_requests (access) \
             SELECT 'grand_comics' FROM generate_series(1, $1)",
        )
        .bind(requests)
        .execute(&app.pool)
    };
    // What automatic work can use is spent.
    spend(20).await.unwrap();
    let file = comic("Astérix gladiateur", "Astérix", 4, FRENCH);
    let path = add_comic(&app, &writer, library, &file).await;
    let unknown = comic("Rien de tel", "Personne", 1, FRENCH);
    let unknown = add_comic(&app, &writer, library, &unknown).await;
    work(&app).await;

    assert!(fake.asked().is_empty());
    let book = app.get_json(&writer, &path).await;
    assert_eq!(book["completion"]["state"], "waiting");
    assert_eq!(book["publisher"], "Another");
    // Nobody can tell yet whether it is known.
    assert_eq!(to_check(&app, &writer, &unknown).await, []);
    // They wait without being asked about again and again.
    let tries: Vec<i32> = sqlx::query_scalar("SELECT tries FROM completions WHERE limited")
        .fetch_all(&app.pool)
        .await
        .unwrap();
    assert_eq!(tries, [0, 0]);

    // Someone who asks about one comic does not have to wait.
    let ask = json!({ "source": "grand_comics", "language": "fr" });
    let proposals = format!("{path}/proposals");
    let answer = app.post_json(&writer, &proposals, ask).await;
    assert_eq!(
        answer["proposals"]["roles"]["writer"],
        json!(["René Goscinny"])
    );
    assert!(!fake.asked().is_empty());

    sqlx::query("UPDATE source_requests SET at = at - interval '2 hours'")
        .execute(&app.pool)
        .await
        .unwrap();
    work(&app).await;
    let book = app.get_json(&writer, &path).await;
    assert_eq!(book["completion"]["state"], "done");
    assert_eq!(book["roles"]["writer"], json!(["René Goscinny"]));
    assert_eq!(book["authors"], json!(["René Goscinny", "Albert Uderzo"]));
    // As if both had answered at once: they disagree, and the file says nothing.
    let doubts = to_check(&app, &writer, &path).await;
    assert!(doubts.contains(&("publisher".to_string(), "disagree".to_string())));
    let doubt = book["completion"]["doubts"].as_array().unwrap();
    let publisher = doubt.iter().find(|d| d["field"] == "publisher").unwrap();
    let from = publisher["choices"].as_array().unwrap().iter();
    let from: Vec<&Value> = from.map(|choice| &choice["sources"]).collect();
    assert_eq!(from, [&json!(["bnf"]), &json!(["grand_comics"])]);
    let own = pairs(&[("record", "not_found")]);
    assert_eq!(to_check(&app, &writer, &unknown).await, own);

    // All of it can be undone.
    let undo = format!("{path}/completion/undo");
    assert_eq!(app.post(&writer, &undo, json!({})).await, StatusCode::OK);
    let book = app.get_json(&writer, &path).await;
    assert_eq!(
        (&book["publisher"], &book["authors"]),
        (&Value::Null, &json!([]))
    );
    // No number stays without its series.
    let index = "SELECT b.series_index FROM books b JOIN completions c ON c.book_id = b.id \
        WHERE c.state = 'undone' AND b.series_id IS NULL";
    let index: Option<f64> = sqlx::query_scalar(index)
        .fetch_optional(&app.pool)
        .await
        .unwrap();
    assert!(index.is_none_or(|index| index == 1.0), "{index:?}");
}

#[sqlx::test]
async fn values_that_someone_takes_keep_the_name_of_their_source(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    let path = format!("/books/{}", app.book(library, "PDF", b"1").await);
    let page = "https://www.comics.org/issue/1/";
    let edit = |source: &str, url: &str| {
        json!({ "publisher": "Dargaud", "series": "Blacksad", "series_index": 1,
            "taken": [{ "source": source, "url": url, "fields": ["publisher", "tags"] }] })
    };
    let status = app.patch(&writer, &path, edit("nobody", page)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    app.patch(&writer, &path, edit("grand_comics", page)).await;
    let completion = &app.get_json(&writer, &path).await["completion"];
    let publisher = &completion["origins"]["publisher"];
    assert_eq!(publisher["origin"], "person");
    assert_eq!(publisher["sources"], json!(["grand_comics"]));
    assert_eq!(completion["origins"]["series"]["sources"], json!([]));
    assert_eq!(completion["origins"].get("tags"), None);
    assert_eq!(completion["pages"], json!({ "grand_comics": page }));
    // Written by hand, it is from nobody else. A link is an address of the web.
    let edit = json!({ "publisher": "Me" });
    app.patch(&writer, &path, edit).await;
    let edit = json!({ "title": "New", "taken": [
        { "source": "bnf", "url": "javascript:alert(1)", "fields": ["title"] }] });
    app.patch(&writer, &path, edit).await;
    let completion = &app.get_json(&writer, &path).await["completion"];
    assert_eq!(completion["origins"]["publisher"]["sources"], json!([]));
    assert_eq!(completion["origins"]["title"]["sources"], json!(["bnf"]));
    assert_eq!(completion["pages"], json!({ "grand_comics": page }));
}

#[sqlx::test]
async fn what_cannot_be_undone_does_not_hold_the_rest_back(pool: PgPool) {
    let app = TestApp::new(pool);
    shelves(&app, &[]).await;
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let mut books = Vec::new();
    for (content, title_built) in [(b"1", false), (b"2", true)] {
        let book = app.book(library, "PDF", content).await;
        // Nothing gives a title to what is not an issue.
        let before = json!({ "values": { "title": "", "publisher": "Before" }, "origins": {},
            "title_sort": null, "author_sort": null, "title_built": title_built });
        sqlx::query(
            "INSERT INTO completions (book_id, state, before) VALUES ($1, 'undoing', $2) \
             ON CONFLICT (book_id) DO UPDATE SET state = 'undoing', before = $2",
        )
        .bind(book)
        .bind(before)
        .execute(&app.pool)
        .await
        .unwrap();
        for field in ["title", "publisher"] {
            sqlx::query(
                "INSERT INTO book_origins (book_id, field, origin) VALUES ($1, $2, 'source') \
                 ON CONFLICT (book_id, field) DO UPDATE SET origin = 'source'",
            )
            .bind(book)
            .bind(field)
            .execute(&app.pool)
            .await
            .unwrap();
        }
        books.push(book);
    }
    let waiting = app.book(library, "PDF", b"3").await;
    let path = format!("/books/{waiting}");
    app.post(&admin, &format!("{path}/completion"), json!({}))
        .await;
    work(&app).await;

    let mut found = Vec::new();
    for book in books {
        let book = app.get_json(&admin, &format!("/books/{book}")).await;
        assert_eq!(book["title"], "Test book");
        found.push((
            book["completion"]["state"].clone(),
            book["publisher"].clone(),
        ));
    }
    let expected = [
        (json!("failed"), Value::Null),
        (json!("undone"), json!("Before")),
    ];
    assert_eq!(found, expected);
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM completions WHERE state IN ('waiting', 'undoing')",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
}

/// Tells how often the values are right for known books, with the real sources, and
/// with the AI of `RAYONNE_AI_PROVIDER` and the variables that go with it, if any.
///
/// `cargo test measure_with_real_sources -- --ignored --nocapture`
#[sqlx::test]
#[ignore = "asks the real sources, and the AI if there is one"]
async fn measure_with_real_sources(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let known: Vec<Value> = serde_json::from_str(include_str!("known_books.json")).unwrap();
    let mut paths = Vec::new();
    for book in &known {
        let text = |name: &str| book[name].as_str().unwrap();
        let more = format!(
            "<dc:creator>{}</dc:creator><dc:identifier>urn:isbn:{}</dc:identifier>",
            text("author"),
            text("isbn")
        );
        let path = add(&app, &admin, library, &epub(text("title"), &more)).await;
        if book["comic"] == true {
            app.patch(&admin, &path, json!({ "type": "comic" })).await;
        }
        paths.push(path);
    }
    work(&app).await;
    // A source that is busy is asked again, as slowly as it may want.
    for _ in 0..8 {
        let waiting = "UPDATE completions SET resume_at = NULL WHERE state = 'waiting'";
        let waiting = sqlx::query(waiting).execute(&app.pool).await.unwrap();
        println!("books that wait for a source: {}", waiting.rows_affected());
        if waiting.rows_affected() == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        work(&app).await;
    }
    // For each field: right, wrong, right but marked, wrong but marked.
    let mut counts = std::collections::BTreeMap::<String, [usize; 4]>::new();
    for (book, path) in known.iter().zip(&paths) {
        let found = app.get_json(&admin, path).await;
        let doubts = found["completion"]["doubts"].as_array().unwrap();
        println!("\n{} {}", book["isbn"], book["title"]);
        let facts = [
            "title",
            "authors",
            "roles",
            "series",
            "series_index",
            "publisher",
            "pubdate",
            "languages",
        ];
        for field in facts {
            println!("  {field}: {}", found[field]);
        }
        for doubt in doubts {
            println!("  to check: {doubt}");
        }
        for (field, origin) in found["completion"]["origins"].as_object().unwrap() {
            if !origin["among"].is_null() {
                println!(
                    "  chosen: {field} {} among {}",
                    found[field], origin["among"]
                );
            }
        }
        for (field, right) in book["right"].as_object().into_iter().flatten() {
            let is_right = right.as_array().unwrap().contains(&found[field]);
            let is_marked = doubts.iter().any(|d| d["field"] == **field);
            counts.entry(field.clone()).or_default()
                [usize::from(!is_right) + 2 * usize::from(is_marked)] += 1;
            if !is_right {
                println!("  WRONG {field}: {}, not {right}", found[field]);
            }
        }
    }
    let used: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE verdict IS NOT NULL), \
         COALESCE(sum(input_tokens), 0)::bigint, COALESCE(sum(output_tokens), 0)::bigint \
         FROM completions",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    println!("\nright, wrong, right but marked, wrong but marked: {counts:#?}");
    println!("books asked about, tokens in, tokens out: {used:?}");
}

/// Stands in for Open Library, which knows one book. Returns the covers it was asked.
async fn open_library(app: &TestApp, is_exact: bool, cover: Vec<u8>) -> Arc<Mutex<usize>> {
    let asked = Arc::new(Mutex::new(0));
    let count = asked.clone();
    let search = move |Query(query): Query<std::collections::HashMap<String, String>>| async move {
        let mut edition = json!({ "key": "/books/OL1M", "title": "L'étranger", "isbn": [ISBN],
            "language": ["fre"], "publisher": ["Gallimard"], "publish_date": ["1971"] });
        if is_exact {
            edition["cover_i"] = json!(12);
        }
        let known = match query.get("isbn") {
            Some(isbn) => isbn == ISBN,
            None => query["title"].contains("tranger"),
        };
        let work = json!({ "key": "/works/OL1W", "title": "L'étranger", "cover_i": 34,
            "author_name": ["Albert Camus"], "editions": { "docs": [edition] } });
        let docs = if known { vec![work] } else { Vec::new() };
        axum::Json(json!({ "numFound": docs.len(), "docs": docs }))
    };
    let image = move || async move {
        *count.lock().unwrap() += 1;
        cover
    };
    let router = Router::new()
        .route("/search.json", get(search))
        .route("/b/id/:image", get(image))
        .fallback(|| async { axum::Json(json!({})) });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let s = Settings::new(app.pool.clone(), MASTER_KEY);
    for off in [
        settings::BNF,
        settings::DNB,
        settings::BNE,
        settings::GRAND_COMICS,
        settings::ZDB,
        settings::WIKIDATA,
    ] {
        s.set_bool(off, false).await.unwrap();
    }
    s.set_bool(settings::OPEN_LIBRARY, true).await.unwrap();
    s.set_text(settings::OPEN_LIBRARY_URL, Some(&url))
        .await
        .unwrap();
    asked
}

/// A JPEG image of this size: a drawing, or a blank page.
fn picture(width: u32, height: u32, is_blank: bool) -> Vec<u8> {
    let image = image::RgbImage::from_fn(width, height, |x, y| match is_blank {
        true => image::Rgb([255; 3]),
        false => image::Rgb([(x / 5) as u8, (y / 7) as u8, 90]),
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

/// An EPUB with this cover.
fn covered(more: &str, cover: &[u8]) -> Vec<u8> {
    let package = format!(
        "<package xmlns='http://www.idpf.org/2007/opf' \
         xmlns:dc='http://purl.org/dc/elements/1.1/'><metadata>\
         <dc:title>L'étranger</dc:title>{more}</metadata><manifest><item id='c' \
         href='c.jpg' media-type='image/jpeg' properties='cover-image'/></manifest>\
         <spine/></package>"
    );
    let container = b"<container><rootfile full-path='p.opf'/></container>";
    zip(&[
        ("META-INF/container.xml", container),
        ("p.opf", package.as_bytes()),
        ("c.jpg", cover),
    ])
}

async fn cover_of(app: &TestApp, who: &Token, path: &str) -> Option<Vec<u8>> {
    let (status, image) = app.get(who, &format!("{path}/cover")).await;
    (status == StatusCode::OK).then_some(image)
}

#[sqlx::test]
async fn only_poor_covers_are_replaced(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    let reader = app.member(library, "read", false).await;
    let better = picture(900, 1300, false);
    let asked = open_library(&app, true, better.clone()).await;
    let good = picture(400, 600, false);
    let blank = picture(400, 600, true);

    let path = add(&app, &writer, library, &covered(&with_isbn(), &good)).await;
    work(&app).await;
    assert_eq!(cover_of(&app, &writer, &path).await.unwrap(), good);
    assert_eq!(*asked.lock().unwrap(), 0);
    let book = app.get_json(&writer, &path).await;
    assert_eq!(book["completion"]["origins"]["cover"]["origin"], "file");
    assert_eq!(book["previous_cover"], false);

    let path = add(&app, &writer, library, &covered(&with_isbn(), &blank)).await;
    let before = record(&app, &writer, &path).await;
    work(&app).await;
    assert_eq!(cover_of(&app, &writer, &path).await.unwrap(), better);
    let book = app.get_json(&writer, &path).await;
    let origin = &book["completion"]["origins"]["cover"];
    assert_eq!(origin["sources"], json!(["open_library"]));
    assert_eq!(to_check(&app, &writer, &path).await, []);

    // Also when the audit log cannot be written.
    let file = covered(&format!("{}<!--1-->", with_isbn()), &blank);
    let unlogged = add(&app, &writer, library, &file).await;
    for (from, to) in [("audit_log", "away"), ("away", "audit_log")] {
        let rename = format!("ALTER TABLE {from} RENAME TO {to}");
        sqlx::query(sqlx::AssertSqlSafe(rename))
            .execute(&app.pool)
            .await
            .unwrap();
        work(&app).await;
    }
    assert_eq!(cover_of(&app, &writer, &unlogged).await.unwrap(), better);

    // Back and forth.
    let back = format!("{path}/cover/previous");
    let refused = app.post(&reader, &back, json!({})).await;
    assert_eq!(refused, StatusCode::FORBIDDEN);
    assert_eq!(app.post(&writer, &back, json!({})).await, StatusCode::OK);
    assert_eq!(cover_of(&app, &writer, &path).await.unwrap(), blank);
    let book = app.get_json(&writer, &path).await;
    assert_eq!(book["completion"]["origins"]["cover"]["origin"], "person");
    assert_eq!(app.post(&writer, &back, json!({})).await, StatusCode::OK);
    assert_eq!(cover_of(&app, &writer, &path).await.unwrap(), better);

    let other = add(
        &app,
        &writer,
        library,
        &covered(&format!("{}<!-- -->", with_isbn()), &blank),
    )
    .await;
    work(&app).await;
    let undo = format!("{other}/completion/undo");
    assert_eq!(app.post(&writer, &undo, json!({})).await, StatusCode::OK);
    assert_eq!(cover_of(&app, &writer, &other).await.unwrap(), blank);
    let stays = |line: &String| !line.starts_with("id: ") && !line.starts_with("completion: ");
    let after = record(&app, &writer, &other).await;
    assert_eq!(
        after.into_iter().filter(stays).collect::<Vec<_>>(),
        before.into_iter().filter(stays).collect::<Vec<_>>()
    );
    let book = app.get_json(&writer, &other).await;
    assert_eq!(book["completion"]["origins"]["cover"]["origin"], "file");
    let (status, error) = app
        .post_any(&writer, &format!("{other}/cover/previous"), json!({}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["code"], "no_previous_cover");
}

#[sqlx::test]
async fn an_unsure_cover_is_to_check_and_a_poor_one_goes(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let found = picture(900, 1300, false);
    // It knows no cover of this very edition.
    open_library(&app, false, found.clone()).await;
    let blank = picture(400, 600, true);
    let file = covered(&with_isbn(), &blank);
    let path = add(&app, &admin, library, &file).await;
    work(&app).await;
    assert_eq!(cover_of(&app, &admin, &path).await.unwrap(), found);
    let own = pairs(&[("cover", "edition")]);
    assert_eq!(to_check(&app, &admin, &path).await, own);
    let start = format!("/libraries/{library}/completion");
    app.post_json(&admin, &start, json!({})).await;
    work(&app).await;
    assert_eq!(to_check(&app, &admin, &path).await, own);
    let confirm = format!("{path}/confirm");
    let answer = app.post(&admin, &confirm, json!({ "changes": {} })).await;
    assert_eq!(answer, StatusCode::OK);
    assert_eq!(to_check(&app, &admin, &path).await, []);

    // Nobody has one: the interface makes it, and nothing is lost.
    let path = add(&app, &admin, library, &covered("", &blank)).await;
    open_library(&app, true, blank.clone()).await;
    work(&app).await;
    let book = app.get_json(&admin, &path).await;
    assert_eq!(book["has_cover"], false);
    assert_eq!(book["previous_cover"], true);
    assert_eq!(book["completion"]["origins"]["cover"], Value::Null);

    // Once its ISBN is known, a real one is found.
    open_library(&app, true, found.clone()).await;
    let isbn = json!({ "identifiers": [{ "type": "isbn", "val": ISBN }] });
    assert_eq!(app.patch(&admin, &path, isbn).await, StatusCode::OK);
    work(&app).await;
    assert_eq!(cover_of(&app, &admin, &path).await.unwrap(), found);

    // Both files leave with the book.
    let keys: (String, String) = sqlx::query_as(
        "SELECT cover_object_key, previous_cover_key FROM books WHERE id = $1::uuid",
    )
    .bind(path.trim_start_matches("/books/"))
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert!(app.store.load(&keys.0).is_ok() && app.store.load(&keys.1).is_ok());
    app.post(&admin, &format!("{path}/trash"), json!({})).await;
    app.delete(&admin, &path).await;
    assert!(app.store.load(&keys.0).is_err() && app.store.load(&keys.1).is_err());
}

#[sqlx::test]
async fn another_series_does_not_get_the_number_of_the_former(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    let path = add(&app, &writer, library, &epub("Notes", "")).await;
    let series = json!({ "series": "Dune", "series_index": 7 });
    app.patch(&writer, &path, series).await;
    let confirm = format!("{path}/confirm");
    for (name, index, number) in [
        ("dune", None, 7.0),
        ("Fondation", None, 1.0),
        ("Fondation", Some(4), 4.0),
    ] {
        let mut changes = json!({ "series": name });
        if let Some(index) = index {
            changes["series_index"] = json!(index);
        }
        let body = json!({ "changes": changes });
        assert_eq!(app.post(&writer, &confirm, body).await, StatusCode::OK);
        let book = app.get_json(&writer, &path).await;
        assert_eq!(book["series_index"], number, "{name}");
    }
}

#[sqlx::test]
async fn a_cover_that_cannot_be_read_waits_a_little(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let writer = app.member(library, "read_write", false).await;
    shelves(&app, &[STRANGER]).await;
    let blank = picture(400, 600, true);
    let path = add(&app, &writer, library, &covered(&with_isbn(), &blank)).await;
    index(&app).await.unwrap();
    let key: String = sqlx::query_scalar("SELECT cover_object_key FROM books")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    app.store.delete(&key).unwrap();
    for tries in 1..=4 {
        work(&app).await;
        let state = &app.get_json(&writer, &path).await["completion"]["state"];
        let expected = if tries < 4 { "waiting" } else { "done" };
        assert_eq!(state, expected, "{tries}");
        sqlx::query("UPDATE completions SET resume_at = now()")
            .execute(&app.pool)
            .await
            .unwrap();
    }
    assert_eq!(app.get_json(&writer, &path).await["publisher"], "Gallimard");
}

#[sqlx::test]
async fn catalogues_of_periodicals_are_enough_to_start(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    // All the sources are off after this.
    shelves(&app, &[]).await;
    let s = Settings::new(app.pool.clone(), MASTER_KEY);
    for off in [settings::BNF, settings::DNB] {
        s.set_bool(off, false).await.unwrap();
    }
    add(&app, &admin, library, &epub("Notes", "")).await;
    sqlx::query("DELETE FROM completions")
        .execute(&app.pool)
        .await
        .unwrap();
    let start = format!("/libraries/{library}/completion");
    let (status, error) = app.post_any(&admin, &start, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["code"], "source_not_configured");
    s.set_bool(settings::ZDB, true).await.unwrap();
    assert_eq!(app.post_json(&admin, &start, json!({})).await["books"], 1);
}
