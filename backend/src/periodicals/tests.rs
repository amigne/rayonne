//! Issues of newspapers and magazines, with stand-ins for the catalogues.

use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::complete::tests::work;
use crate::settings::{self, Settings};
use crate::test_support::{pdf, TestApp, Token, MASTER_KEY};

/// The ISSN of "Que sais-je ?", which is made of books.
const COLLECTION: &str = "0768-0066";

/// The queries that the catalogues got.
type Asked = Arc<Mutex<Vec<String>>>;

/// Answers with what was recorded from the real ones, whatever the query is. The sources
/// about books are off.
async fn catalogues(app: &TestApp) -> Asked {
    async fn answer(
        State(asked): State<Asked>,
        Path(id): Path<String>,
        Query(query): Query<std::collections::HashMap<String, String>>,
    ) -> Response {
        let query = query.get("query").cloned().unwrap_or_default();
        asked.lock().unwrap().push(format!("{id} {query}"));
        match &*id {
            "zdb" if query.contains(COLLECTION) => {
                "<searchRetrieveResponse><records><record><leader>00000cas a2200000</leader>\
                 <controlfield tag='008'>991119c19419999fr u||m|  ||| 0||||1fre c</controlfield>\
                 <datafield tag='022' ind1=' ' ind2=' '><subfield code='a'>0768-0066</subfield>\
                 </datafield><datafield tag='245' ind1='0' ind2='0'><subfield code='a'>Que \
                 sais-je?</subfield></datafield></record></records></searchRetrieveResponse>"
                    .into_response()
            }
            "bnf" => include_str!("../sources/samples/periodicals_bnf.xml").into_response(),
            "zdb" => include_str!("../sources/samples/periodicals_zdb.xml").into_response(),
            _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    }
    let asked = Asked::default();
    let router = Router::new()
        .route("/:id", get(answer))
        .with_state(asked.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let s = Settings::new(app.pool.clone(), MASTER_KEY);
    for id in ["bnf", "zdb"] {
        let address = format!("{url}/{id}");
        s.set_text(&format!("{id}_url"), Some(&address))
            .await
            .unwrap();
    }
    for off in [
        settings::OPEN_LIBRARY,
        settings::DNB,
        settings::BNE,
        settings::GRAND_COMICS,
        settings::WIKIDATA,
    ] {
        s.set_bool(off, false).await.unwrap();
    }
    asked
}

/// A PDF whose first page has these lines, before a second one.
fn page(lines: &[&str]) -> Vec<u8> {
    let first = lines.join(") Tj 0 -20 Td (");
    pdf(&[&first, "Un article"])
}

async fn add(app: &TestApp, who: &Token, library: Uuid, name: &str, file: &[u8]) -> String {
    let path = format!("/libraries/{library}/books");
    let (status, answer) = app.send_file(who, &path, name, file).await;
    assert_eq!(status, StatusCode::OK, "{name}: {answer}");
    format!("/books/{}", answer["book_id"].as_str().unwrap())
}

/// The fields to check of a document, with the reasons.
fn to_check(book: &Value) -> Vec<String> {
    let doubts = book["completion"]["doubts"].as_array().unwrap();
    let text = |doubt: &Value| {
        let (field, reason) = (doubt["field"].as_str(), doubt["reason"].as_str());
        format!("{} {}", field.unwrap(), reason.unwrap())
    };
    doubts.iter().map(text).collect()
}

const NOTHING: [&str; 0] = [];

#[sqlx::test]
async fn issues_of_a_weekly_come_under_one_publication(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let asked = catalogues(&app).await;
    let mut paths = Vec::new();
    for week in 0..10 {
        let (number, day) = (3800 + week, 1 + week * 7 % 28);
        let month = ["janvier", "fevrier", "mars"][week / 4];
        let name = format!("L'Express n° {number} - {day} {month} 2026.pdf");
        // The date of an article does not count.
        let lines = [
            "Le proces s'est ouvert le lundi 3 mars 2025 devant la cour",
            "ISSN 0014-5270",
            &format!("texte {week}"),
        ];
        paths.push(add(&app, &admin, library, &name, &page(&lines)).await);
    }
    work(&app).await;

    // One request to the first catalogue that knows it, for all of them.
    let asked_of: Vec<String> = asked.lock().unwrap().clone();
    let by_issn = asked_of.iter().filter(|query| query.contains("0014-5270"));
    assert!(by_issn.count() <= 2, "{asked_of:?}");
    // The text stays here.
    assert!(!asked_of.iter().any(|query| query.contains("proces")));
    let publications = app
        .get_json(&admin, &format!("/libraries/{library}/publications"))
        .await;
    assert_eq!(
        publications["publications"],
        json!([{ "name": "L'Express", "frequency": "weekly", "issn": "0014-5270", "issues": 10 }])
    );
    let mut doubts = Vec::new();
    for (week, path) in paths.iter().enumerate() {
        let book = app.get_json(&admin, path).await;
        assert_eq!(book["type"], "magazine", "{book}");
        assert_eq!(book["issue"]["number"], format!("{}", 3800 + week));
        let (month, day) = (1 + week / 4, 1 + week * 7 % 28);
        assert_eq!(book["issue"]["date"], format!("2026-{month:02}-{day:02}"));
        assert_eq!(book["issue"]["issn"], "0014-5270");
        assert_eq!(book["authors"], json!([]));
        assert_eq!(book["languages"], json!(["fra"]));
        doubts.extend(to_check(&book));
    }

    // Only the first one brought something new.
    assert_eq!(doubts, ["type periodical"]);

    // It is a book after all.
    let undo = format!("{}/completion/undo", paths[1]);
    assert_eq!(app.post(&admin, &undo, json!({})).await, StatusCode::OK);
    let book = app.get_json(&admin, &paths[1]).await;
    assert_eq!(
        (&book["type"], &book["issue"]["number"]),
        (&json!("book"), &Value::Null)
    );
    assert!(book["title"].as_str().unwrap().contains("3801"), "{book}");
}

/// What an issue told of its publication goes with its completion, unless others rely on it.
#[sqlx::test]
async fn what_an_issue_told_of_its_publication_is_undone(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let asked = catalogues(&app).await;
    // The first catalogue does not answer, and the next one knows this ISSN.
    let s = Settings::new(app.pool.clone(), MASTER_KEY);
    let url = s.get_text("zdb_url").await.unwrap().unwrap();
    let down = url.replace("/zdb", "/down");
    s.set_text("zdb_url", Some(&down)).await.unwrap();
    let mut paths = Vec::new();
    for day in ["1 janvier", "8 janvier"] {
        let name = format!("L'Express n° 380{} - {day} 2026.pdf", paths.len());
        let lines = ["ISSN 0014-5270", day];
        paths.push(add(&app, &admin, library, &name, &page(&lines)).await);
    }
    work(&app).await;
    assert!(asked
        .lock()
        .unwrap()
        .iter()
        .any(|query| query.starts_with("down")));
    let told = || async {
        let told = "SELECT count(issn), count(frequency) FROM series";
        let told: (i64, i64) = sqlx::query_as(told).fetch_one(&app.pool).await.unwrap();
        told
    };
    for (path, left) in paths.iter().zip([(1, 1), (0, 0)]) {
        let book = app.get_json(&admin, path).await;
        assert_eq!(book["completion"]["state"], "done", "{book}");
        assert_eq!(book["issue"]["issn"], "0014-5270");
        let undo = format!("{path}/completion/undo");
        assert_eq!(app.post(&admin, &undo, json!({})).await, StatusCode::OK);
        assert_eq!(told().await, left);
    }
}

#[sqlx::test]
async fn known_publications_need_no_request(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    let asked = catalogues(&app).await;
    let first = add(&app, &admin, library, "a.pdf", &page(&["Un"])).await;
    let edit = json!({ "type": "newspaper", "series": "24 heures", "publisher": "Tamedia",
        "languages": ["fra"], "issue": { "number": "100", "date": "2026-05-01",
        "edition": "Lausanne", "frequency": "daily", "issn": "1424-4039" } });
    let (status, answer) = app.patch_any(&admin, &first, edit).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let wrong = json!({ "issue": { "issn": "1424-4030" } });
    let (_, answer) = app.patch_any(&admin, &first, wrong).await;
    assert_eq!(answer["code"], "issn_invalid");

    let named = "24 heures Lausanne 2026-05-02.pdf";
    let named = add(&app, &admin, library, named, &page(&["Deux"])).await;
    let printed = page(&["24 heures", "Lundi 4 mai 2026 - No 102 - CHF 3.90", "Trois"]);
    let printed = add(&app, &admin, library, "scan.pdf", &printed).await;
    // Before the others, with a number after theirs.
    let wrong = "24 heures n° 900 2026-04-30.pdf";
    let wrong = add(&app, &admin, library, wrong, &page(&["Quatre"])).await;
    let again = "24_heures_2026-05-04_n°102.pdf";
    let again = add(&app, &admin, library, again, &page(&["Cinq"])).await;
    work(&app).await;
    assert_eq!(*asked.lock().unwrap(), Vec::<String>::new());

    let book = app.get_json(&admin, &named).await;
    assert_eq!(
        (&book["type"], &book["publisher"], &book["title"]),
        (
            &json!("newspaper"),
            &json!("Tamedia"),
            &json!("24 heures, 2026-05-02, Lausanne")
        )
    );
    assert_eq!(to_check(&book), NOTHING);
    let book = app.get_json(&admin, &printed).await;
    assert_eq!(
        (
            &book["type"],
            &book["issue"]["date"],
            &book["issue"]["number"]
        ),
        (&json!("newspaper"), &json!("2026-05-04"), &json!("102"))
    );
    assert_eq!(to_check(&book), NOTHING);
    let book = app.get_json(&admin, &again).await;
    assert_eq!(to_check(&book), ["record duplicate"]);
    let book = app.get_json(&admin, &wrong).await;
    assert_eq!(book["issue"]["number"], "900");
    assert_eq!(to_check(&book), ["number order", "pubdate order"]);
}

#[sqlx::test]
async fn books_and_comics_keep_their_type(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    catalogues(&app).await;
    // The library knows this magazine.
    let known = add(&app, &admin, library, "a.pdf", &page(&["Un"])).await;
    let edit = json!({ "type": "magazine", "series": "Science" });
    assert_eq!(app.patch(&admin, &known, edit).await, StatusCode::OK);
    for (name, lines) in [
        ("Emma.pdf", &["Emma", "Jane Austen"][..]),
        ("Le Cycle de Fondation 3.pdf", &["Fondation", "Tome 3"]),
        ("Histoire du journal Le Monde.pdf", &["Paris, 2004"]),
        // The collection has an ISSN, and the book an ISBN.
        (
            "Que sais-je 2026.pdf",
            &["ISSN 0768-0066", "ISBN 978-2-07-036002-4", "Mai 2026"],
        ),
        // An old one has no ISBN: the catalogue tells that this is a collection.
        (
            "La grammaire n° 788.pdf",
            &["ISSN 0768-0066", "Presses universitaires"],
        ),
        // One article, and not the issue.
        (
            "Science 2026-05-02.pdf",
            &["Science", "doi:10.1126/science.1"],
        ),
    ] {
        let path = add(&app, &admin, library, name, &page(lines)).await;
        work(&app).await;
        let book = app.get_json(&admin, &path).await;
        assert_eq!(book["type"], "book", "{name}");
        let of_type = to_check(&book)
            .into_iter()
            .find(|doubt| doubt.starts_with("type "));
        assert_eq!(of_type, None, "{name}");
    }
    // One sign alone.
    for (name, lines) in [
        ("Compte rendu 2026-05-02.pdf", &["Reunion"][..]),
        ("Revue.pdf", &["ISSN 0768-0066"]),
        ("Science.pdf", &["Rien"]),
    ] {
        let path = add(&app, &admin, library, name, &page(lines)).await;
        work(&app).await;
        let book = app.get_json(&admin, &path).await;
        assert_eq!(book["type"], "book", "{name}");
        assert!(
            to_check(&book).contains(&"type periodical".to_string()),
            "{name}"
        );
        // Someone says that it is a book: it is not asked again.
        let edit = json!({ "type": "book" });
        assert_eq!(app.patch(&admin, &path, edit).await, StatusCode::OK);
        let start = format!("/libraries/{library}/completion");
        app.post_json(&admin, &start, json!({})).await;
        work(&app).await;
        let book = app.get_json(&admin, &path).await;
        let of_type = to_check(&book)
            .into_iter()
            .find(|doubt| doubt.starts_with("type "));
        assert_eq!(of_type, None, "{name}");
    }
}

#[sqlx::test]
async fn nothing_is_guessed(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let admin = app.member(library, "admin", false).await;
    catalogues(&app).await;
    // Without a date. The file says when it was made.
    let file = page(&["Der Spiegel", "ISSN 0038-7452", "Eine Seite"]);
    let undated = add(&app, &admin, library, "Der Spiegel Nr. 12.pdf", &file).await;
    work(&app).await;
    let book = app.get_json(&admin, &undated).await;
    assert_eq!(book["issue"]["publication"], "Der Spiegel");
    assert_eq!(book["issue"]["date"], Value::Null);
    assert_eq!(to_check(&book), ["type periodical", "pubdate missing"]);

    // Pictures only: the name of the file is enough once the publication is known.
    let scan = "Der Spiegel 13-2026.pdf";
    let scan = add(&app, &admin, library, scan, &pdf(&["", ""])).await;
    work(&app).await;
    let book = app.get_json(&admin, &scan).await;
    assert_eq!(book["type"], "magazine");
    assert_eq!(book["issue"]["number"], "2026/13");
    assert_eq!(to_check(&book), ["pubdate missing"]);

    // What someone wrote stays.
    let edit = json!({ "issue": { "number": "14", "date": "2026-03-28" } });
    assert_eq!(app.patch(&admin, &scan, edit).await, StatusCode::OK);
    let start = format!("/libraries/{library}/completion");
    app.post_json(&admin, &start, json!({})).await;
    work(&app).await;
    let book = app.get_json(&admin, &scan).await;
    assert_eq!(
        (&book["issue"]["number"], &book["issue"]["date"]),
        (&json!("14"), &json!("2026-03-28"))
    );
}
