use std::collections::BTreeSet;
use std::future::IntoFuture;
use std::sync::Mutex;

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::spec::spec;
use crate::config::Programs;
use crate::test_support::{epub, image, pdf, TestApp, Token};

pub const ALL: [&str; 8] = [
    "catalogue",
    "download",
    "read_online",
    "add",
    "edit",
    "trash",
    "delete",
    "personal",
];

/// Where a value is not what a schema says, fields that it does not know included.
fn faults(spec: &Value, schema: &Value, value: &Value, at: &str, found: &mut Vec<String>) {
    if let Some(name) = schema["$ref"].as_str() {
        let name = name.rsplit('/').next().unwrap();
        let schema = &spec["components"]["schemas"][name];
        assert!(schema.is_object(), "{name}");
        return faults(spec, schema, value, at, found);
    }
    if let Some(any) = schema["anyOf"].as_array() {
        let suits = |schema: &Value| {
            let mut found = Vec::new();
            faults(spec, schema, value, at, &mut found);
            found
        };
        let all: Vec<_> = any.iter().map(suits).collect();
        if all.iter().all(|found| !found.is_empty()) {
            // Null suits nothing else: the first one tells more.
            found.extend(all.into_iter().next().unwrap());
        }
        return;
    }
    let types: Vec<&str> = match &schema["type"] {
        Value::Array(types) => types.iter().filter_map(Value::as_str).collect(),
        kind => kind.as_str().into_iter().collect(),
    };
    let is = |kind: &&str| match *kind {
        "null" => value.is_null(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => value.is_i64(),
        "number" => value.is_number(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        _ => panic!("{at}: type {kind}"),
    };
    if !types.iter().any(is) {
        found.push(format!("{at}: {value} is not of type {types:?}"));
        return;
    }
    if let Some(values) = schema["enum"].as_array() {
        if !values.contains(value) {
            found.push(format!("{at}: {value} is not in {values:?}"));
        }
    }
    let text = value.as_str().unwrap_or_default();
    let is_right = match schema["format"].as_str() {
        Some("uuid") => text.parse::<Uuid>().is_ok(),
        Some("date") => value.is_null() || crate::metadata::is_date(text),
        Some("date-time") => text.len() == 20 && text.ends_with('Z'),
        _ => true,
    };
    if !is_right {
        found.push(format!("{at}: {value} is not a {}", schema["format"]));
    }
    for (n, item) in value.as_array().into_iter().flatten().enumerate() {
        faults(spec, &schema["items"], item, &format!("{at}[{n}]"), found);
    }
    let Some(fields) = value.as_object() else {
        return;
    };
    for name in schema["required"].as_array().into_iter().flatten() {
        if !fields.contains_key(name.as_str().unwrap()) {
            found.push(format!("{at}: no {name}"));
        }
    }
    let is_free = schema["properties"].is_null() && schema["additionalProperties"].is_null();
    for (name, value) in fields {
        let known = &schema["properties"][name];
        let other = &schema["additionalProperties"];
        let at = format!("{at}.{name}");
        match (known.is_object(), other.is_object()) {
            (true, _) => faults(spec, known, value, &at, found),
            (_, true) => faults(spec, other, value, &at, found),
            _ if is_free => {}
            _ => found.push(format!("{at}: not described")),
        }
    }
}

pub fn assert_suits(spec: &Value, schema: &Value, value: &Value, at: &str) {
    let mut found = Vec::new();
    faults(spec, schema, value, at, &mut found);
    assert!(found.is_empty(), "{found:#?}");
}

/// Sends requests as a program, and compares each answer with its description.
struct Program<'a> {
    app: &'a TestApp,
    token: Token,
    spec: Value,
    /// What was tried, with its status.
    seen: Mutex<BTreeSet<(String, u16)>>,
}

impl<'a> Program<'a> {
    fn new(app: &'a TestApp, token: Token) -> Self {
        Self {
            app,
            token,
            spec: spec(),
            seen: Mutex::default(),
        }
    }

    /// The route of a path, as it is described.
    fn route(&self, method: &str, path: &str) -> String {
        let path = path.split('?').next().unwrap();
        let parts: Vec<&str> = path.split('/').collect();
        let same = |known: &&String| {
            let known: Vec<&str> = known.split('/').collect();
            let mut pairs = known.iter().zip(&parts);
            known.len() == parts.len() && pairs.all(|(k, p)| k.starts_with('{') || k == p)
        };
        let paths = self.spec["paths"].as_object().unwrap();
        // Those without a variable part go first.
        let mut found: Vec<_> = paths.keys().filter(same).collect();
        found.sort_by_key(|path| path.contains('{'));
        let found = found.first().unwrap_or_else(|| panic!("{path}"));
        assert!(paths[*found][method].is_object(), "{method} {path}");
        found.to_string()
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Body,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let route = self.route(method, path);
        let uri = format!("/api/v1{path}");
        let mut request = Request::builder()
            .method(method.to_uppercase().as_str())
            .uri(uri);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let (status, headers, body) = self.app.exchange(&self.token, request, body).await;
        let at = format!("{method} {route} {status}");
        let described = &self.spec["paths"][&route][method]["responses"][status.as_str()];
        assert!(
            described.is_object(),
            "{at}: {}",
            String::from_utf8_lossy(&body)
        );
        let json = &described["content"]["application/json"]["schema"];
        if json.is_object() {
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_suits(&self.spec, json, &body, &at);
            if let Some(code) = body["code"].as_str().filter(|_| !status.is_success()) {
                let codes = described["description"].as_str().unwrap();
                assert!(codes.contains(&format!("`{code}`")), "{at}: {code}");
            }
        }
        for (name, _) in described["headers"].as_object().into_iter().flatten() {
            assert!(headers.contains_key(name), "{at}: {name}");
        }
        let key = (format!("{method} {route}"), status.as_u16());
        self.seen.lock().unwrap().insert(key);
        (status, headers, body)
    }

    /// Sends JSON, unless it is null.
    async fn ask(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let body = match body {
            Value::Null => Body::empty(),
            body => Body::from(body.to_string()),
        };
        let json = [("content-type", "application/json")];
        let (status, _, body) = self.send(method, path, &json, body).await;
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    async fn done(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, answer) = self.ask(method, path, body).await;
        assert_eq!(status, StatusCode::OK, "{method} {path}: {answer}");
        answer
    }

    async fn get(&self, path: &str) -> Value {
        self.done("get", path, Value::Null).await
    }

    /// The code of what is refused, with the status that suits.
    async fn refused(&self, method: &str, path: &str, body: Value) -> (u16, String) {
        let (status, answer) = self.ask(method, path, body).await;
        (
            status.as_u16(),
            answer["code"]
                .as_str()
                .unwrap_or_else(|| panic!("{method} {path}: {answer}"))
                .to_string(),
        )
    }

    async fn form(
        &self,
        path: &str,
        (name, content): (&str, &[u8]),
        record: Option<&Value>,
        cover: Option<&[u8]>,
    ) -> (StatusCode, Value) {
        let mut body = Vec::new();
        let mut part = |head: &str, content: &[u8]| {
            let head = format!("--limit\r\nContent-Disposition: form-data; {head}\r\n\r\n");
            body.extend([head.as_bytes(), content, b"\r\n"].concat());
        };
        part(&format!("name=\"file\"; filename=\"{name}\""), content);
        if let Some(record) = record {
            part("name=\"record\"", record.to_string().as_bytes());
        }
        if let Some(cover) = cover {
            part("name=\"cover\"; filename=\"cover.jpg\"", cover);
        }
        body.extend(b"--limit--\r\n");
        let kind = [("content-type", "multipart/form-data; boundary=limit")];
        let (status, _, body) = self.send("post", path, &kind, Body::from(body)).await;
        (status, serde_json::from_slice(&body).unwrap())
    }
}

fn refusal(status: u16, code: &str) -> (u16, String) {
    (status, code.to_string())
}

#[sqlx::test]
async fn a_program_does_all_that_the_description_says(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let other = app.library().await;
    let owner = app.member(library, "admin", true).await;
    app.join(other, &owner, "admin", true).await;
    let token = app.program(&owner, Some(&ALL), None).await;
    let program = Program::new(&app, token);
    let nowhere = Uuid::new_v4();

    let libraries = program.get("/libraries").await;
    assert_eq!(libraries["libraries"].as_array().unwrap().len(), 2);

    // Adds.
    let record = json!({
        "title": "Le Comte", "authors": ["Alexandre Dumas"], "type": "book", "series": "Romans",
        "series_index": 3.0, "tags": ["Aventure"], "languages": ["français"], "publisher": "Pétion",
        "pubdate": "1845-01-01", "comments": "Un marin",
        "identifiers": [{ "type": "isbn", "val": "978-2-07-040537-4" }, { "type": "ark", "val": "12148/X" }],
        "roles": { "translator": ["Someone"] },
    });
    let books = format!("/libraries/{library}/books");
    let file = epub(&["Chapter"]);
    let cover = image(image::ImageFormat::Jpeg, 60, 90);
    let (status, added) = program
        .form(&books, ("a.epub", &file), Some(&record), Some(&cover))
        .await;
    assert_eq!(
        (status, &added["status"]),
        (StatusCode::OK, &json!("added"))
    );
    let book = &added["book"];
    for field in [
        "title",
        "authors",
        "type",
        "series",
        "tags",
        "publisher",
        "pubdate",
        "comments",
    ] {
        assert_eq!(book[field], record[field], "{field}");
    }
    assert_eq!(book["languages"], json!(["fra"]));
    assert_eq!(book["roles"]["translator"], json!(["Someone"]));
    assert_eq!(book["date_precision"], "day");
    assert_eq!(book["pending"], json!(["cleaning", "record", "text"]));
    let id = book["id"].as_str().unwrap().to_string();
    let path = format!("/books/{id}");

    let (_, headers, image_read) = program
        .send("get", &format!("{path}/cover"), &[], Body::empty())
        .await;
    assert_eq!(headers[header::CONTENT_TYPE], "image/jpeg");
    assert!(image_read == cover);

    // The same again.
    let objects = app.stored_objects();
    let again = program
        .form(
            &books,
            ("b.epub", &file),
            Some(&json!({ "title": "X" })),
            None,
        )
        .await
        .1;
    assert_eq!(
        (&again["status"], &again["book"]),
        (&json!("duplicate"), book)
    );
    // A record that is wrong leaves nothing.
    let new = pdf(&["New"]);
    for (wrong, code) in [
        (json!({ "pubdate": "yesterday" }), "date_invalid"),
        (json!({ "languages": ["blabla"] }), "book_language_unknown"),
        (json!({ "titel": "X" }), "bad_request"),
        (
            json!({ "taken": [{ "source": "bnf", "fields": [] }] }),
            "bad_request",
        ),
    ] {
        let sent = program
            .form(&books, ("n.pdf", &new), Some(&wrong), Some(&cover))
            .await;
        let (status, answer) = sent;
        assert_eq!(
            (status, &answer["code"]),
            (StatusCode::BAD_REQUEST, &json!(code))
        );
    }
    let sent = program
        .form(&books, ("n.pdf", &new), None, Some(b"PNG"))
        .await;
    assert_eq!(sent.1["code"], "cover_not_jpeg");
    // It is not the file that is too large.
    let long = "x".repeat(200);
    let part = "Content-Disposition: form-data; name=\"format\"";
    let body = format!("--limit\r\n{part}\r\n\r\n{long}\r\n--limit--\r\n");
    let kind = [("content-type", "multipart/form-data; boundary=limit")];
    let (_, _, sent) = program.send("post", &books, &kind, Body::from(body)).await;
    let sent: Value = serde_json::from_slice(&sent).unwrap();
    assert_eq!(sent["code"], "too_large");
    let sent = program.form(&books, ("n.txt", b"text"), None, None).await;
    assert_eq!(sent.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let large = vec![b'x'; 1024 * 1024 + 1];
    let sent = program.form(&books, ("n.pdf", &large), None, None).await;
    assert_eq!(sent.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(app.stored_objects(), objects);

    // Finds.
    let sum = book["files"][0]["sha256"].as_str().unwrap();
    for query in [
        "",
        "q=marin",
        "isbn=9782070405374",
        "isbn=2-07-040537-0&isbn=1",
        "identifier=ARK:12148/x",
        &format!("sha256={}", sum.to_uppercase()),
        &format!("library={library}&author=Alexandre%20Dumas&sort=added&order=desc"),
    ] {
        let found = program.get(&format!("/books?{query}")).await;
        assert_eq!(found["total"], 1, "{query}");
        assert_eq!(&found["books"][0], book, "{query}");
    }
    for query in [
        "isbn=9782070405375",
        "identifier=isbn:1",
        "sha256=00",
        "tag=X",
    ] {
        assert_eq!(program.get(&format!("/books?{query}")).await["total"], 0);
    }
    for query in [
        "isbm=9782070405374",
        "identifier=12148",
        "limit=many",
        "sort=size",
    ] {
        let refused = program
            .refused("get", &format!("/books?{query}"), Value::Null)
            .await;
        assert_eq!(refused, refusal(400, "bad_request"), "{query}");
    }

    // Reads and changes.
    assert_eq!(&program.get(&path).await, book);
    let changed = program.done("patch", &path, json!({ "tags": ["A", "B"], "series": "" }));
    let changed = changed.await;
    assert_eq!(
        (&changed["tags"], &changed["series"]),
        (&json!(["A", "B"]), &Value::Null)
    );
    assert_ne!(changed["version"], book["version"]);
    for (wrong, code) in [
        (json!({ "title": "" }), "title_needed"),
        (json!({ "titel": "" }), "bad_request"),
        (json!({ "title": 3 }), "bad_request"),
        (json!({ "custom": { "x": ["1"] } }), "column_not_found"),
    ] {
        let (status, found) = program.refused("patch", &path, wrong).await;
        assert_eq!(found, code);
        assert_eq!(status, if code == "column_not_found" { 404 } else { 400 });
    }
    let status = program
        .done(
            "put",
            &format!("{path}/status"),
            json!({ "status": "read" }),
        )
        .await;
    assert_eq!(status["status"], "read");
    let now = program.get(&path).await;
    assert_eq!(
        (&now["status"], &now["version"]),
        (&json!("read"), &changed["version"])
    );

    // The date stays a whole day, next to what is known of it.
    for (sent, day, precision) in [
        (json!({ "pubdate": "1845" }), "1845-01-01", "year"),
        // As a program that only knows whole days gives it back.
        (json!({ "pubdate": "1845-01-01" }), "1845-01-01", "year"),
        (json!({ "pubdate": "1845-03" }), "1845-03-01", "month"),
        (
            json!({ "pubdate": "1845-01-01", "date_precision": "day" }),
            "1845-01-01",
            "day",
        ),
    ] {
        let now = program.done("patch", &path, sent).await;
        assert_eq!(
            (&now["pubdate"], &now["date_precision"]),
            (&json!(day), &json!(precision))
        );
    }

    // Files.
    let formats = format!("{path}/formats");
    let put = program.form(&formats, ("a.pdf", &new), None, None).await.1;
    assert_eq!(put["status"], "added");
    assert_eq!(put["book"]["files"].as_array().unwrap().len(), 2);
    let put = program.form(&formats, ("a.pdf", &new), None, None).await.1;
    assert_eq!(put["status"], "unchanged");
    let newer = pdf(&["Newer"]);
    let (status, put) = program.form(&formats, ("a.pdf", &newer), None, None).await;
    assert_eq!(
        (status, &put["code"]),
        (StatusCode::CONFLICT, &json!("format_exists"))
    );
    let forced = format!("{formats}?replace=true");
    let put = program.form(&forced, ("a.pdf", &newer), None, None).await.1;
    assert_eq!(put["status"], "replaced");
    let second = program.form(&books, ("n.pdf", &new), None, None).await.1;
    let second = second["book"]["id"].as_str().unwrap().to_string();
    let (status, put) = program
        .form(
            &format!("/books/{second}/formats"),
            ("a.epub", &file),
            None,
            None,
        )
        .await;
    assert_eq!(
        (status, &put["code"]),
        (StatusCode::CONFLICT, &json!("file_elsewhere"))
    );

    let pdf_path = format!("{formats}/pdf");
    let (_, headers, whole) = program.send("get", &pdf_path, &[], Body::empty()).await;
    assert!(whole == newer);
    assert_eq!(headers[header::ACCEPT_RANGES], "bytes");
    let etag = headers[header::ETAG].to_str().unwrap();
    for (range, expected) in [("bytes=10-", &newer[10..]), ("bytes=2-5", &newer[2..6])] {
        let asked = [("range", range), ("if-range", etag)];
        let (status, _, part) = program.send("get", &pdf_path, &asked, Body::empty()).await;
        assert_eq!(status, StatusCode::PARTIAL_CONTENT);
        assert!(part == expected, "{range}");
    }
    // The file has changed since: a part of it is of no use.
    let asked = [("range", "bytes=10-"), ("if-range", "\"old\"")];
    let (status, _, part) = program.send("get", &pdf_path, &asked, Body::empty()).await;
    assert!(status == StatusCode::OK && part == newer);
    let listed = format!("/api/v1/books?library={library}");
    let request = axum::http::Request::head(listed);
    let answer = app.start(&owner, request, Body::empty()).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let beyond = [("range", "bytes=99999999-")];
    let (status, ..) = program.send("get", &pdf_path, &beyond, Body::empty()).await;
    assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);

    app.remove_replaced().await;
    let objects = app.stored_objects();
    let left = program.done("delete", &pdf_path, Value::Null).await;
    assert_eq!(left["files"].as_array().unwrap().len(), 1);
    assert_eq!(app.stored_objects(), objects - 1);
    let refused = program.refused("delete", &pdf_path, Value::Null).await;
    assert_eq!(refused, refusal(404, "format_not_found"));
    let refused = program
        .refused("delete", &format!("{formats}/EPUB"), Value::Null)
        .await;
    assert_eq!(refused, refusal(409, "last_file"));

    // Covers.
    let cover_path = format!("/books/{second}/cover");
    let bare = app.book(library, "EPUB", b"x").await;
    let refused = program
        .refused("get", &format!("/books/{bare}/cover"), Value::Null)
        .await;
    assert_eq!(refused, refusal(404, "no_cover"));
    sqlx::query("DELETE FROM books WHERE id = $1")
        .bind(bare)
        .execute(&app.pool)
        .await
        .unwrap();
    let sent = program
        .send("put", &cover_path, &[], Body::from(cover.clone()))
        .await;
    let (_, _, answer) = sent;
    let answer: Value = serde_json::from_slice(&answer).unwrap();
    assert_eq!(answer["has_cover"], true);
    let refused = program.refused("put", &cover_path, json!({})).await;
    assert_eq!(refused, refusal(400, "cover_not_jpeg"));

    // Moves, twice.
    let away = json!({ "library": other });
    for _ in 0..2 {
        let moved = program
            .done("post", &format!("{path}/move"), away.clone())
            .await;
        assert_eq!(moved["library_id"], json!(other));
    }
    let copy = program.form(&books, ("c.epub", &file), None, None).await.1;
    let copy = copy["book"]["id"].as_str().unwrap().to_string();
    let refused = program
        .refused("post", &format!("/books/{copy}/move"), away)
        .await;
    assert_eq!(refused, refusal(409, "move_duplicate"));

    // Deletes in two steps, each of which can be tried again.
    let refused = program.refused("delete", &path, Value::Null).await;
    assert_eq!(refused, refusal(409, "not_in_trash"));
    for _ in 0..2 {
        let trashed = program
            .done("post", &format!("{path}/trash"), Value::Null)
            .await;
        assert_eq!(trashed, json!({ "id": id }));
    }
    let trash = program
        .get(&format!("/libraries/{other}/trash?limit=1"))
        .await;
    assert_eq!(
        (&trash["total"], &trash["books"][0]["id"]),
        (&json!(1), &json!(id))
    );
    let refused = program.refused("get", &path, Value::Null).await;
    assert_eq!(refused, refusal(404, "book_not_found"));
    for _ in 0..2 {
        let back = program
            .done("post", &format!("{path}/restore"), Value::Null)
            .await;
        assert_eq!(back["id"], json!(id));
    }
    program
        .done("post", &format!("{path}/trash"), Value::Null)
        .await;
    program.done("delete", &path, Value::Null).await;
    let refused = program.refused("delete", &path, Value::Null).await;
    assert_eq!(refused, refusal(404, "book_not_found"));

    // Several at once.
    let changes = json!({ "changes": [
        { "id": second, "record": { "title": "Second" } },
        { "id": nowhere, "record": { "title": "Nowhere" } },
        { "id": copy, "version": "0", "record": { "title": "Copy" } },
    ] });
    let results = program.done("patch", "/books", changes).await["results"].clone();
    assert_eq!(results[0]["book"]["title"], "Second");
    assert_eq!(results[0]["error"], Value::Null);
    assert_eq!(results[1]["error"]["code"], "book_not_found");
    assert_eq!(results[2]["error"]["code"], "record_changed");
    assert_eq!(results[2]["book"], Value::Null);
    let chosen = json!({ "books": [second, nowhere, second] });
    let results = program.done("post", "/books/trash", chosen).await["results"].clone();
    assert_eq!(results[0], json!({ "id": second, "error": null }));
    assert_eq!(results[1]["error"]["code"], "book_not_found");
    assert_eq!(results[2]["error"], Value::Null);
    let many = json!({ "books": vec![nowhere; 101] });
    let refused = program.refused("post", "/books/trash", many).await;
    assert_eq!(refused, refusal(400, "too_many_chosen"));

    let changes = program.get("/changes?limit=1").await;
    assert_eq!(changes["more"], false);
    assert_eq!(changes["changes"][0]["id"], json!(copy));

    // Nothing happens to a book that is already in the trash.
    let entries = "SELECT count(*) FROM audit_log";
    let before: i64 = sqlx::query_scalar(entries)
        .fetch_one(&app.pool)
        .await
        .unwrap();
    let chosen = json!({ "books": [second] });
    program.done("post", "/books/trash", chosen).await;
    let after: i64 = sqlx::query_scalar(entries)
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(after, before);

    // Each book of the requests about several has an entry in the audit log.
    let entries: Vec<(String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT action, outcome, target_id FROM audit_log WHERE action IN ('book.edit', 'book.trash') \
         ORDER BY id DESC LIMIT 6",
    )
    .fetch_all(&app.pool)
    .await
    .unwrap();
    let second = second.parse().ok();
    let entry = |action: &str, outcome: &str, id| (action.to_string(), outcome.to_string(), id);
    assert_eq!(
        entries,
        [
            // That of the request about too many books.
            entry("book.trash", "failed", None),
            entry("book.trash", "failed", None),
            entry("book.trash", "success", second),
            entry("book.edit", "failed", copy.parse().ok()),
            entry("book.edit", "failed", None),
            entry("book.edit", "success", second),
        ]
    );

    let twice = json!({ "id": second, "record": { "title": "Second" } });
    let twice = json!({ "changes": [twice, twice] });
    let refused = program.refused("patch", "/books", twice).await;
    assert_eq!(refused, refusal(400, "bad_request"));
    let long = format!("/books?q={}", "a".repeat(1001));
    let refused = program.refused("get", &long, Value::Null).await;
    assert_eq!(refused, refusal(400, "search_too_long"));

    let seen = program.seen.lock().unwrap();
    for (path, operations) in program.spec["paths"].as_object().unwrap() {
        for method in operations.as_object().unwrap().keys() {
            let route = (format!("{method} {path}"), 200);
            assert!(seen.contains(&route), "{route:?} was not tried");
        }
    }
}

/// A request that suits each route.
fn sample(route: &str, book: Uuid, library: Uuid) -> (String, String, Value) {
    let (method, path) = route.split_once(' ').unwrap();
    let id = if path.starts_with("/libraries") {
        library
    } else {
        book
    };
    let path = path
        .replace("{id}", &id.to_string())
        .replace("{format}", "EPUB");
    let body = &spec()["paths"][route.split_once(' ').unwrap().1][method]["requestBody"]["content"]
        ["application/json"]["example"];
    let body = body
        .to_string()
        .replace("a1d4c7f0-2b3e-4c5d-8e6f-7a8b9c0d1e2f", &library.to_string());
    (
        method.to_string(),
        path,
        serde_json::from_str(&body).unwrap(),
    )
}

fn routes() -> Vec<String> {
    let spec = spec();
    let paths = spec["paths"].as_object().unwrap().iter();
    let all = paths.flat_map(|(path, operations)| {
        let methods = operations.as_object().unwrap().keys();
        methods.map(move |method| format!("{method} {path}"))
    });
    all.collect()
}

#[sqlx::test]
async fn each_route_refuses_those_without_the_right(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let book = app.book(library, "EPUB", &epub(&["One"])).await;
    let admin = app.member(library, "admin", true).await;
    let reader = app.member(library, "read", false).await;
    let stranger = app.user().await;
    let mut tried = 0;
    for route in routes() {
        let (method, path, body) = sample(&route, book, library);
        let right = &spec()["paths"][route.split_once(' ').unwrap().1][&method]["x-right"];
        let right = right.as_str().unwrap().to_string();

        // Nobody.
        let nobody = Program::new(&app, Token(String::new()));
        let refused = nobody.refused(&method, &path, body.clone()).await;
        // Applications for reading are asked for a password.
        assert_eq!(refused, refusal(401, "unauthorized"), "{route}");

        // A token of an administrator with all the other rights.
        let others: Vec<&str> = ALL.into_iter().filter(|r| *r != right).collect();
        let token = app.program(&admin, Some(&others), None).await;
        let program = Program::new(&app, token);
        let refused = program.refused(&method, &path, body.clone()).await;
        assert_eq!(refused, refusal(403, "token_right_missing"), "{route}");

        // Someone who has no access to the library.
        let program = Program::new(&app, app.program(&stranger, Some(&ALL), None).await);
        let of_a_book = path.contains(&book.to_string());
        let is_form = spec()["paths"][route.split_once(' ').unwrap().1][&method]["requestBody"]
            ["content"]["multipart/form-data"]
            .is_object();
        if is_form {
            for who in [&stranger, &reader] {
                let program = Program::new(&app, app.program(who, Some(&ALL), None).await);
                let (status, answer) = program.form(&path, ("a.pdf", b"%PDF"), None, None).await;
                assert_eq!(
                    (status, &answer["code"]),
                    (StatusCode::FORBIDDEN, &json!("forbidden"))
                );
            }
            tried += 1;
            continue;
        }
        if of_a_book || path.contains(&library.to_string()) {
            let refused = program.refused(&method, &path, body.clone()).await;
            let there = route != "delete /books/{id}";
            let expected = match there {
                true => refusal(403, "forbidden"),
                // It is not in the trash, which tells nothing else.
                false => refusal(409, "not_in_trash"),
            };
            assert_eq!(refused, expected, "{route}");
        }

        // Someone who only reads.
        let program = Program::new(&app, app.program(&reader, Some(&ALL), None).await);
        let changes = method != "get" && route != "put /books/{id}/status";
        if changes && of_a_book && route != "delete /books/{id}"
            || route == "get /libraries/{id}/trash"
        {
            let refused = program.refused(&method, &path, body).await;
            assert_eq!(refused, refusal(403, "forbidden"), "{route}");
        }
        tried += 1;
    }
    assert!(tried >= 19, "{tried}");

    let program = Program::new(&app, app.program(&reader, Some(&ALL), None).await);
    let file = format!("/books/{book}/formats/EPUB");
    let refused = program.refused("get", &file, Value::Null).await;
    assert_eq!(refused, refusal(403, "download_forbidden"));
    let record = program.get(&format!("/books/{book}")).await;
    assert_eq!(record["files"][0]["can_download"], false);
    assert_eq!(record["can_write"], false);
    for (method, path, body) in [
        (
            "patch",
            "/books",
            json!({ "changes": [{ "id": book, "record": { "title": "X" } }] }),
        ),
        ("post", "/books/trash", json!({ "books": [book] })),
    ] {
        let results = program.done(method, path, body).await;
        assert_eq!(
            results["results"][0]["error"]["code"], "forbidden",
            "{path}"
        );
    }
    // Deleting for good is for administrators.
    let writer = app.member(library, "read_write", true).await;
    let program = Program::new(&app, app.program(&writer, Some(&ALL), None).await);
    program
        .done("post", &format!("/books/{book}/trash"), Value::Null)
        .await;
    let refused = program
        .refused("delete", &format!("/books/{book}"), Value::Null)
        .await;
    assert_eq!(refused, refusal(403, "forbidden"));

    // A token without the right to personal data learns nothing of it.
    let second = app.book(library, "EPUB", b"x").await;
    let token = app.program(&writer, Some(&["catalogue"]), None).await;
    let program = Program::new(&app, token);
    let record = program.get(&format!("/books/{second}")).await;
    assert_eq!(record["status"], Value::Null);
    assert_eq!(record["files"][0]["can_download"], false);
}

#[sqlx::test]
async fn a_failure_of_the_database_is_not_an_absence(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let book = app.book(library, "EPUB", b"content").await;
    let owner = app.member(library, "admin", true).await;
    let program = app.program(&owner, Some(&["trash"]), None).await;
    sqlx::query("ALTER TABLE books RENAME COLUMN deleted_at TO other")
        .execute(&app.pool)
        .await
        .unwrap();
    let path = format!("/v1/books/{book}/restore");
    let (status, _) = app.any(&program, "POST", &path, Value::Null).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}

#[sqlx::test]
async fn two_programs_do_not_overwrite_each_other(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let owner = app.member(library, "read_write", true).await;
    let book = app.book(library, "EPUB", b"x").await;
    let path = format!("/books/{book}");
    let program = Program::new(&app, app.program(&owner, Some(&ALL), None).await);
    let change = |tag: &str| Body::from(json!({ "tags": [tag] }).to_string());
    let json = ("content-type", "application/json");

    let (_, headers, _) = program.send("get", &path, &[], Body::empty()).await;
    let read = headers[header::ETAG].to_str().unwrap().to_string();
    let first = program
        .send(
            "patch",
            &path,
            &[json, ("if-match", &read)],
            change("first"),
        )
        .await;
    let (status, headers, _) = first;
    assert_eq!(status, StatusCode::OK);
    let (status, _, body) = program
        .send(
            "patch",
            &path,
            &[json, ("if-match", &read)],
            change("second"),
        )
        .await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED);
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["code"], "record_changed");
    assert_eq!(program.get(&path).await["tags"], json!(["first"]));

    // The version of its own change is enough to go on.
    let new = headers[header::ETAG].to_str().unwrap();
    let both = format!("{read}, W/{new}");
    let (status, ..) = program
        .send(
            "patch",
            &path,
            &[json, ("if-match", &both)],
            change("third"),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, ..) = program
        .send("patch", &path, &[json, ("if-match", "*")], change("fourth"))
        .await;
    assert_eq!(status, StatusCode::OK);

    // At the same time.
    let version = program.get(&path).await["version"].clone();
    let etag = format!("\"{}\"", version.as_str().unwrap());
    let headers = [json, ("if-match", etag.as_str())];
    let (a, b) = tokio::join!(
        program.send("patch", &path, &headers, change("a")),
        program.send("patch", &path, &headers, change("b")),
    );
    let mut statuses = [a.0.as_u16(), b.0.as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 412]);
}

/// Changes are told once all the transactions of the database have ended, even that of PostgreSQL when
/// it cleans the tables by itself.
async fn is_busy(pool: &PgPool) -> bool {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM pg_stat_activity WHERE datname = current_database() \
         AND backend_xid IS NOT NULL)",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Reads all the changes until now, as [`follow_now`].
async fn follow(
    program: &Program<'_>,
    copy: &mut std::collections::BTreeMap<String, String>,
    next: &mut Option<String>,
) -> usize {
    for _ in 0..1000 {
        if !is_busy(&program.app.pool).await {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    follow_now(program, copy, next).await
}

/// Goes on until there is nothing more, and keeps a copy: titles by book.
async fn follow_now(
    program: &Program<'_>,
    copy: &mut std::collections::BTreeMap<String, String>,
    next: &mut Option<String>,
) -> usize {
    let mut told = 0;
    loop {
        let since = next.as_ref().map(|next| format!("&since={next}"));
        let path = format!("/changes?limit=2{}", since.unwrap_or_default());
        let answer = program.get(&path).await;
        for change in answer["changes"].as_array().unwrap() {
            told += 1;
            let id = change["id"].as_str().unwrap().to_string();
            match change["deleted"] == true {
                true => copy.remove(&id),
                false => {
                    let title = change["book"]["title"].as_str().unwrap();
                    copy.insert(id, title.to_string())
                }
            };
        }
        *next = Some(answer["next"].as_str().unwrap().to_string());
        if answer["more"] == false {
            return told;
        }
    }
}

#[sqlx::test]
async fn a_copy_stays_up_to_date(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let library = app.library().await;
    let other = app.library().await;
    let owner = app.member(library, "admin", true).await;
    app.join(other, &owner, "admin", true).await;
    let mut books = Vec::new();
    for n in 0..5 {
        let book = app.book(library, "EPUB", b"x").await;
        books.push(book);
        let record =
            json!({ "title": format!("Book {n}"), "authors": ["Ann Author"], "tags": ["T"] });
        app.patch(&owner, &format!("/books/{book}"), record).await;
    }
    app.post(&owner, &format!("/books/{}/trash", books[4]), json!({}))
        .await;
    let token = app
        .program(&owner, Some(&["catalogue"]), Some(&[library]))
        .await;
    let program = Program::new(&app, token);
    let (mut copy, mut next) = Default::default();
    // What was already in the trash is not worth telling.
    assert_eq!(follow(&program, &mut copy, &mut next).await, 4);
    assert_eq!(copy.len(), 4);
    assert_eq!(follow(&program, &mut copy, &mut next).await, 0);

    // What changes without being part of the record is not told.
    let run = |query: &'static str, book: Uuid| {
        let pool = pool.clone();
        async move { sqlx::query(query).bind(book).execute(&pool).await.unwrap() }
    };
    run(
        "UPDATE book_formats SET text_key = 'x', pages = 3 WHERE book_id = $1",
        books[0],
    )
    .await;
    run(
        "UPDATE books SET last_modified = now(), cover_color = '#000000' WHERE id = $1",
        books[0],
    )
    .await;
    assert_eq!(follow(&program, &mut copy, &mut next).await, 0);

    for (change, told) in [
        (json!({ "title": "New title" }), 1),
        (json!({ "tags": ["Other"] }), 1),
        (
            json!({ "identifiers": [{ "type": "isbn", "val": "1" }] }),
            1,
        ),
        (json!({ "languages": ["eng"] }), 1),
        (json!({ "roles": { "translator": ["Tim"] } }), 1),
        (json!({ "publisher": "P", "series": "S" }), 1),
    ] {
        app.patch(&owner, &format!("/books/{}", books[0]), change.clone())
            .await;
        assert_eq!(
            follow(&program, &mut copy, &mut next).await,
            told,
            "{change}"
        );
    }
    assert_eq!(copy[&books[0].to_string()], "New title");
    // A name of several books.
    sqlx::query("UPDATE authors SET name = 'Ann B. Author' WHERE name = 'Ann Author'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(follow(&program, &mut copy, &mut next).await, 4);

    // All the ways of leaving the library, and of coming back.
    for book in &books[1..3] {
        app.post(&owner, &format!("/books/{book}/trash"), json!({}))
            .await;
    }
    assert_eq!(
        app.delete(&owner, &format!("/books/{}", books[1])).await,
        StatusCode::OK
    );
    let away = json!({ "library": other, "confirm": true });
    app.post_json(&owner, &format!("/books/{}/move", books[3]), away)
        .await;
    follow(&program, &mut copy, &mut next).await;
    assert_eq!(copy.keys().collect::<Vec<_>>(), [&books[0].to_string()]);
    let back = json!({ "library": library, "confirm": true });
    app.post_json(&owner, &format!("/books/{}/move", books[3]), back)
        .await;
    app.post_json(&owner, &format!("/books/{}/restore", books[2]), json!({}))
        .await;
    follow(&program, &mut copy, &mut next).await;
    assert_eq!(copy.len(), 3);

    // Someone else reads the changes of the library where it went.
    let token = app
        .program(&owner, Some(&["catalogue"]), Some(&[other]))
        .await;
    let there = Program::new(&app, token);
    assert!(there.get("/changes").await["changes"]
        .as_array()
        .unwrap()
        .is_empty());
    let yesterday: String = sqlx::query_scalar("SELECT (now() - interval '1 day')::date::text")
        .fetch_one(&pool)
        .await
        .unwrap();
    let found = there.get(&format!("/changes?since={yesterday}")).await;
    assert_eq!(found["changes"][0]["deleted"], true);

    // Deleting a library does not fail because of the changes.
    sqlx::query("DELETE FROM libraries WHERE id = $1")
        .bind(library)
        .execute(&pool)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM book_changes WHERE library_id = $1")
        .bind(library)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test]
async fn long_records_are_read_a_few_at_a_time(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    for _ in 0..3 {
        app.book(library, "EPUB", b"x").await;
    }
    sqlx::query("UPDATE books SET comments = repeat('x', 20000000)")
        .execute(&pool)
        .await
        .unwrap();
    let token = app
        .program(&owner, Some(&["catalogue"]), Some(&[library]))
        .await;
    let program = Program::new(&app, token);
    let refused = program.refused("get", "/books", Value::Null).await;
    assert_eq!(refused, (413, "too_large".to_string()));
    let one = program.get("/books?limit=1").await;
    assert_eq!(one["books"].as_array().unwrap().len(), 1);
    let first = program.get("/changes").await;
    assert_eq!(first["changes"].as_array().unwrap().len(), 1);
    assert_eq!(first["more"], true);
    let (mut copy, mut next) = Default::default();
    assert_eq!(follow(&program, &mut copy, &mut next).await, 3);
}

#[sqlx::test]
async fn a_change_that_ends_late_is_not_missed(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let [slow, quick] = [
        app.book(library, "EPUB", b"x").await,
        app.book(library, "EPUB", b"y").await,
    ];
    let program = Program::new(&app, app.program(&owner, Some(&ALL), None).await);
    let (mut copy, mut next) = Default::default();
    follow(&program, &mut copy, &mut next).await;

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("UPDATE books SET title = 'Slow' WHERE id = $1")
        .bind(slow)
        .execute(&mut *tx)
        .await
        .unwrap();
    app.patch(
        &owner,
        &format!("/books/{quick}"),
        json!({ "title": "Quick" }),
    )
    .await;
    follow_now(&program, &mut copy, &mut next).await;
    tx.commit().await.unwrap();
    follow(&program, &mut copy, &mut next).await;
    assert_eq!(copy[&slow.to_string()], "Slow");
    assert_eq!(copy[&quick.to_string()], "Quick");
}

#[sqlx::test]
async fn deletions_are_told_for_a_limited_time(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let program = Program::new(&app, app.program(&owner, Some(&ALL), None).await);
    let mut books = Vec::new();
    for days in [10, 100, 100] {
        let book = app.book(library, "EPUB", b"x").await;
        app.post(&owner, &format!("/books/{book}/trash"), json!({}))
            .await;
        if books.len() < 2 {
            app.delete(&owner, &format!("/books/{book}")).await;
        }
        sqlx::query("UPDATE book_changes SET changed_at = now() - make_interval(days => $2) WHERE book_id = $1")
            .bind(book)
            .bind(days)
            .execute(&pool)
            .await
            .unwrap();
        books.push(book);
    }
    // The one in the trash can come back.
    assert_eq!(crate::changes::forget(&pool).await.unwrap(), 1);
    let ago = |days: i64| {
        let time =
            std::time::SystemTime::now() - std::time::Duration::from_secs(days as u64 * 86400);
        let time = time
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros();
        format!("/changes?since={time}.{time}.{}", Uuid::nil())
    };
    let found = program.get(&ago(80)).await;
    assert_eq!(found["changes"].as_array().unwrap().len(), 1);
    assert_eq!(found["changes"][0]["id"], json!(books[0]));
    let refused = program.refused("get", &ago(91), Value::Null).await;
    assert_eq!(refused, refusal(410, "changes_expired"));
    let nobody = Uuid::nil();
    let far = i64::MAX;
    for wrong in [
        "yesterday".to_string(),
        "1.2".into(),
        "x".into(),
        format!("{far}.{far}.{nobody}"),
        format!("-{far}.1.{nobody}"),
        "294000-01-01T00:00:00Z".into(),
    ] {
        let refused = program
            .refused("get", &format!("/changes?since={wrong}"), Value::Null)
            .await;
        assert_eq!(refused, refusal(400, "bad_request"), "{wrong}");
    }
}

#[sqlx::test]
async fn a_token_that_asks_too_often_has_to_wait(pool: PgPool) {
    let programs = Programs {
        per_minute: 5,
        ..Programs::default()
    };
    let app = TestApp::with_programs(pool, programs);
    let library = app.library().await;
    let owner = app.member(library, "read", true).await;
    let program = Program::new(&app, app.program(&owner, Some(&ALL), None).await);
    // Each request counts once, even if several parts of the server ask who sends it.
    for _ in 0..5 {
        program.get("/books").await;
    }
    let (status, headers, body) = program.send("get", "/books", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let wait: u64 = headers[header::RETRY_AFTER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=12).contains(&wait), "{wait}");
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["params"]["seconds"], wait);
    // The interface, and other tokens, go on.
    for _ in 0..10 {
        app.get_json(&owner, "/books").await;
    }
    let other = Program::new(&app, app.program(&owner, Some(&ALL), None).await);
    other.get("/books").await;
}

#[sqlx::test]
async fn only_the_websites_that_are_allowed_use_it(pool: PgPool) {
    let allowed = HeaderValue::from_static("https://tool.example.org");
    let programs = Programs {
        origins: vec![allowed.clone()],
        ..Programs::default()
    };
    let app = TestApp::with_programs(pool, programs);
    let asked = |method: &str, path: &str, origin: &str| {
        let request = Request::builder().method(method).uri(path);
        let request = request
            .header(header::ORIGIN, origin)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "PATCH")
            .header(
                header::ACCESS_CONTROL_REQUEST_HEADERS,
                "authorization, if-match",
            );
        let nobody = Token(String::new());
        let app = &app;
        async move { app.exchange(&nobody, request, Body::empty()).await }
    };
    let origin = header::ACCESS_CONTROL_ALLOW_ORIGIN;
    let (status, headers, _) = asked("OPTIONS", "/api/v1/books", "https://tool.example.org").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[&origin], allowed);
    let methods = headers[header::ACCESS_CONTROL_ALLOW_METHODS]
        .to_str()
        .unwrap();
    assert!(methods.contains("PATCH"), "{methods}");
    // Errors too, or the page could not read them.
    let (status, headers, _) = asked("GET", "/api/v1/books", "https://tool.example.org").await;
    assert_eq!(
        (status, &headers[&origin]),
        (StatusCode::UNAUTHORIZED, &allowed)
    );
    for (path, from) in [
        ("/api/v1/books", "https://other.example.org"),
        // The interface has an API of its own, for nobody else.
        ("/api/books", "https://tool.example.org"),
    ] {
        for method in ["GET", "OPTIONS"] {
            let (_, headers, _) = asked(method, path, from).await;
            assert!(!headers.contains_key(&origin), "{method} {path} {from}");
        }
    }
}

#[test]
fn examples_suit_the_description() {
    let spec = spec();
    let mut examples = 0;
    let mut names = BTreeSet::new();
    for (path, operations) in spec["paths"].as_object().unwrap() {
        for (method, operation) in operations.as_object().unwrap() {
            assert!(
                names.insert(operation["operationId"].to_string()),
                "{operation}"
            );
            let answers = operation["responses"].as_object().unwrap().values();
            let bodies = answers.chain([&operation["requestBody"]]);
            for (kind, content) in bodies.filter_map(|b| b["content"].as_object()).flatten() {
                if kind == "application/json" {
                    let at = format!("{method} {path}");
                    assert_suits(&spec, &content["schema"], &content["example"], &at);
                    examples += 1;
                }
            }
        }
    }
    assert!(examples > 50, "{examples}");
}

/// What programs that count on `old` could not do any more with `new`. What is sent can
/// only be asked for less, and what is answered can only say more.
fn breaks(old: &Value, new: &Value, is_sent: bool, at: &str, found: &mut Vec<String>) {
    let mut lost = |what: String| found.push(format!("{at}: {what}"));
    if old["$ref"] != new["$ref"] {
        return lost(format!("{} instead of {}", new["$ref"], old["$ref"]));
    }
    let types = |schema: &Value| -> BTreeSet<String> {
        match &schema["type"] {
            Value::Array(types) => types.iter().map(Value::to_string).collect(),
            Value::Null => BTreeSet::new(),
            kind => [kind.to_string()].into(),
        }
    };
    let (before, now) = (types(old), types(new));
    let suits = if is_sent {
        before.is_subset(&now)
    } else {
        now.is_subset(&before)
    };
    if !suits {
        lost(format!("type {now:?} instead of {before:?}"));
    }
    if old["format"] != new["format"] {
        lost(format!(
            "format {} instead of {}",
            new["format"], old["format"]
        ));
    }
    if is_sent {
        match (old["enum"].as_array(), new["enum"].as_array()) {
            (Some(old), Some(new)) => {
                for value in old.iter().filter(|value| !new.contains(value)) {
                    lost(format!("{value} is refused"));
                }
            }
            (None, Some(_)) => lost("only some values are taken".to_string()),
            _ => {}
        }
        if old["additionalProperties"] != false && new["additionalProperties"] == false {
            lost("unknown fields are refused".to_string());
        }
    }
    let required = |schema: &Value| -> BTreeSet<String> {
        let names = schema["required"].as_array().into_iter().flatten();
        names.map(Value::to_string).collect()
    };
    let (before, now) = (required(old), required(new));
    let missing = if is_sent {
        &now - &before
    } else {
        &before - &now
    };
    for name in missing {
        lost(match is_sent {
            true => format!("{name} is needed"),
            false => format!("{name} is not always there"),
        });
    }
    for (name, old) in old["properties"].as_object().into_iter().flatten() {
        match new["properties"].get(name) {
            Some(new) => breaks(old, new, is_sent, &format!("{at}.{name}"), found),
            None => found.push(format!("{at}.{name}: removed")),
        }
    }
    for part in ["items", "additionalProperties"] {
        if old[part].is_object() {
            breaks(&old[part], &new[part], is_sent, &format!("{at}[]"), found);
        }
    }
    let (before, now) = (old["anyOf"].as_array(), new["anyOf"].as_array());
    if let (Some(before), Some(now)) = (before, now) {
        for (n, old) in before.iter().enumerate() {
            let new = now.get(n).unwrap_or(&Value::Null);
            breaks(old, new, is_sent, at, found);
        }
    } else if before.is_some() != now.is_some() {
        found.push(format!("{at}: other choices"));
    }
}

/// The same for whole descriptions.
fn broken(old: &Value, new: &Value) -> Vec<String> {
    let mut found = Vec::new();
    for (path, operations) in old["paths"].as_object().unwrap() {
        for (method, before) in operations.as_object().unwrap() {
            let at = format!("{method} {path}");
            let now = &new["paths"][path][method];
            if now.is_null() {
                found.push(format!("{at}: removed"));
                continue;
            }
            if before["x-right"] != now["x-right"] {
                found.push(format!("{at}: needs the right {}", now["x-right"]));
            }
            let find = |operation: &Value, parameter: &Value| {
                let all = operation["parameters"].as_array().unwrap().clone();
                let same =
                    |p: &&Value| p["name"] == parameter["name"] && p["in"] == parameter["in"];
                all.iter().find(same).cloned()
            };
            for old in before["parameters"].as_array().unwrap() {
                let at = format!("{at} {}", old["name"]);
                match find(now, old) {
                    Some(new) => breaks(&old["schema"], &new["schema"], true, &at, &mut found),
                    None => found.push(format!("{at}: removed")),
                }
            }
            for new in now["parameters"].as_array().unwrap() {
                let was = find(before, new).is_some_and(|old| old["required"] == true);
                if new["required"] == true && !was {
                    found.push(format!("{at} {}: is needed", new["name"]));
                }
            }
            if before["requestBody"].is_null() && now["requestBody"]["required"] == true {
                found.push(format!("{at}: a body is needed"));
            }
            for (kind, old) in before["requestBody"]["content"]
                .as_object()
                .into_iter()
                .flatten()
            {
                let new = &now["requestBody"]["content"][kind]["schema"];
                breaks(
                    &old["schema"],
                    new,
                    true,
                    &format!("{at} {kind}"),
                    &mut found,
                );
            }
            for (status, old) in before["responses"].as_object().unwrap() {
                let new = &now["responses"][status];
                if new.is_null() {
                    // An error that does not happen any more bothers nobody.
                    if status.starts_with('2') {
                        found.push(format!("{at} {status}: removed"));
                    }
                    continue;
                }
                for (kind, old) in old["content"].as_object().into_iter().flatten() {
                    let new = &new["content"][kind]["schema"];
                    breaks(
                        &old["schema"],
                        new,
                        false,
                        &format!("{at} {status}"),
                        &mut found,
                    );
                }
                let codes = |answer: &Value| -> BTreeSet<String> {
                    let codes = answer["description"]
                        .as_str()
                        .unwrap_or_default()
                        .split('`');
                    codes.skip(1).step_by(2).map(str::to_string).collect()
                };
                if !status.starts_with('2') {
                    for (other, answer) in now["responses"].as_object().unwrap() {
                        for code in codes(old).intersection(&codes(answer)) {
                            if other != status && !other.starts_with('2') {
                                found.push(format!("{at}: {code} has the status {other}"));
                            }
                        }
                    }
                }
            }
        }
    }
    let sent = |name: &str| name == "Record";
    for (name, old) in old["components"]["schemas"].as_object().unwrap() {
        let new = &new["components"]["schemas"][name];
        breaks(old, new, sent(name), name, &mut found);
    }
    found
}

#[test]
fn the_contract_is_kept() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/api-v1.json");
    let now = spec();
    let text = serde_json::to_string_pretty(&now).unwrap() + "\n";
    let written = std::fs::read_to_string(path).unwrap_or_default();
    if !written.is_empty() {
        let old = serde_json::from_str(&written).unwrap();
        let broken = broken(&old, &now);
        assert!(
            broken.is_empty(),
            "programs count on what docs/api-v1.json says. Keep it, or make another version of \
             the API: {broken:#?}"
        );
    }
    if std::env::var_os("RAYONNE_WRITE_API").is_some() {
        return std::fs::write(path, text).unwrap();
    }
    assert!(
        written == text,
        "the description has changed, without harm to programs: run this test again with \
         RAYONNE_WRITE_API=1, and commit docs/api-v1.json"
    );
}

#[test]
fn what_would_break_a_program_is_noticed() {
    let old = spec();
    assert_eq!(broken(&old, &old), [""; 0]);
    let changed = |change: &dyn Fn(&mut Value)| {
        let mut new = spec();
        change(&mut new);
        broken(&old, &new).len()
    };
    let book = "/components/schemas/Book";
    let record = "/components/schemas/Record";
    let add = "/paths/~1libraries~1{id}~1books/post";
    fn at<'a>(spec: &'a mut Value, path: &str) -> &'a mut Value {
        spec.pointer_mut(path).unwrap()
    }
    let remove = |spec: &mut Value, path: &str, name: &str| {
        at(spec, path)
            .as_object_mut()
            .unwrap()
            .remove(name)
            .unwrap();
    };
    for (what, change) in [
        (
            "a route",
            &(|s: &mut Value| remove(s, "/paths", "/changes")) as &dyn Fn(&mut Value),
        ),
        ("a method", &|s| remove(s, "/paths/~1books", "patch")),
        ("a field answered", &|s| {
            remove(s, &format!("{book}/properties"), "title")
        }),
        ("a field sent", &|s| {
            remove(s, &format!("{record}/properties"), "title")
        }),
        ("a parameter", &|s| {
            *at(s, "/paths/~1books/get/parameters") = json!([])
        }),
        ("a type", &|s| {
            *at(s, &format!("{book}/properties/title/type")) = json!("number")
        }),
        ("null", &|s| {
            *at(s, &format!("{book}/properties/title/type")) = json!(["string", "null"])
        }),
        ("a needed field", &|s| {
            *at(s, &format!("{record}/required")) = json!(["title"])
        }),
        ("a field left out", &|s| {
            *at(s, &format!("{book}/required")) = json!([])
        }),
        ("a value", &|s| {
            *at(s, &format!("{record}/properties/type/enum")) = json!(["book"])
        }),
        ("another right", &|s| {
            *at(s, &format!("{add}/x-right")) = json!("delete")
        }),
        ("another status", &|s| {
            let codes = at(
                s,
                "/paths/~1books~1{id}~1formats~1{format}/delete/responses/409/description",
            )
            .take();
            *at(
                s,
                "/paths/~1books~1{id}~1formats~1{format}/delete/responses/400/description",
            ) = codes;
        }),
    ] {
        assert!(changed(change) > 0, "{what}");
    }
    for (what, change) in [
        (
            "a new field",
            &(|s: &mut Value| {
                at(s, &format!("{book}/properties"))["new"] = json!({ "type": "string" });
                at(s, &format!("{record}/properties"))["new"] = json!({ "type": "string" });
            }) as &dyn Fn(&mut Value),
        ),
        ("a new route", &|s| {
            at(s, "/paths")["/new"] = json!({ "get": {} })
        }),
        ("a new value", &|s| {
            at(s, &format!("{record}/properties/type/enum"))
                .as_array_mut()
                .unwrap()
                .push("map".into())
        }),
        ("another text", &|s| {
            at(s, book)["description"] = "Other".into()
        }),
    ] {
        assert_eq!(changed(change), 0, "{what}");
    }
}

/// Runs the examples of `docs/api.md`, in their order, as someone who follows it would.
#[sqlx::test]
async fn the_examples_of_the_guide_work(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let rights = ["catalogue", "download", "add", "edit", "trash"];
    let token = app.program(&owner, Some(&rights), None).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/api/v1", listener.local_addr().unwrap());
    let server = tokio::spawn(axum::serve(listener, app.router.clone()).into_future());

    let guide = include_str!("../../../../docs/api.md");
    let examples = |language: &str| -> String {
        let start = format!("\n```{language}\n");
        let blocks = guide.split(&start).skip(1);
        let blocks: Vec<&str> = blocks.map(|b| b.split("\n```").next().unwrap()).collect();
        assert!(blocks.len() > 4, "{language}");
        blocks.join("\n")
    };
    let folder = std::env::temp_dir().join(format!("rayonne-guide-{}", Uuid::new_v4()));
    std::fs::create_dir(&folder).unwrap();
    let file = epub(&["On February 24, 1815, the lookout signalled the three-master Pharaon."]);
    std::fs::write(folder.join("monte-cristo.epub"), &file).unwrap();
    let run = |program: &str, script: String| {
        let path = folder.join("example");
        std::fs::write(&path, script).unwrap();
        let mut command = tokio::process::Command::new(program);
        command.arg(&path).current_dir(&folder);
        command.env("RAYONNE", &address).env("TOKEN", &token.0);
        async move {
            let done = command.output().await.unwrap();
            let errors = String::from_utf8_lossy(&done.stderr);
            assert!(done.status.success(), "{errors}");
            String::from_utf8(done.stdout).unwrap()
        }
    };
    let script = format!("set -euo pipefail\n{}", examples("bash"));
    let said = run("bash", script).await;
    assert!(said.contains("\"status\": \"added\""), "{said}");
    assert!(said.contains("\"Classique\""), "{said}");
    for copy in ["copy.epub", "part.epub"] {
        assert!(std::fs::read(folder.join(copy)).unwrap() == file, "{copy}");
        std::fs::remove_file(folder.join(copy)).unwrap();
    }
    let trash = format!("/libraries/{library}/trash");
    assert_eq!(
        app.get_json(&owner, &trash).await["books"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // The file is brought back from the trash.
    let said = run("python3", examples("python")).await;
    let lines: Vec<&str> = said.lines().collect();
    assert!(lines[0].starts_with("restored "), "{said}");
    assert!(lines[1].ends_with(" in the trash"), "{said}");
    assert_eq!(lines[2..], ["0 books", "Le Comte de Monte-Cristo"]);
    assert!(std::fs::read(folder.join("copy.epub")).unwrap() == file);
    let books = app.get_json(&owner, "/books").await;
    assert_eq!(books["books"][0]["tags"], json!(["Aventure", "Classique"]));
    std::fs::remove_dir_all(&folder).unwrap();
    server.abort();
}
