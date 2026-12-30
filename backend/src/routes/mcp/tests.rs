use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::routes::v1::spec::spec;
use crate::routes::v1::tests::{assert_suits, ALL};
use crate::test_support::{epub, index, pdf, zip, TestApp, Token};

const LATEST: &str = "2026-07-28";
const FORMER: &str = "2025-11-25";
/// The ready choice of the interface.
const READING: [&str; 2] = ["catalogue", "read_online"];

/// An assistant that speaks a revision of the protocol.
struct Assistant<'a> {
    app: &'a TestApp,
    token: Token,
    revision: &'static str,
}

impl<'a> Assistant<'a> {
    fn new(app: &'a TestApp, token: Token) -> Self {
        Self {
            app,
            token,
            revision: LATEST,
        }
    }

    async fn send(
        &self,
        method: &str,
        mut params: Value,
        headers: &[(&str, &str)],
    ) -> (StatusCode, HeaderMap, Value) {
        let mut request = Request::post("/api/mcp")
            .header(header::HOST, "books.example.org")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream");
        if method != "initialize" {
            request = request.header("mcp-protocol-version", self.revision);
        }
        if self.revision == LATEST {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": LATEST,
                "io.modelcontextprotocol/clientInfo": { "name": "Test", "version": "1" },
                "io.modelcontextprotocol/clientCapabilities": {},
            });
            request = request.header("mcp-method", method);
            if let Some(name) = params["name"].as_str() {
                request = request.header("mcp-name", name);
            }
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let body = Body::from(body.to_string());
        let (status, headers, body) = self.app.exchange(&self.token, request, body).await;
        let text = String::from_utf8(body).unwrap();
        let body = serde_json::from_str(&text).unwrap_or(json!(text));
        (status, headers, body)
    }

    async fn ask(&self, method: &str, params: Value) -> Value {
        let (status, _, body) = self.send(method, params, &[]).await;
        assert_eq!(status, StatusCode::OK, "{method}: {body}");
        assert!(body["error"].is_null(), "{method}: {body}");
        body["result"].clone()
    }

    async fn tools(&self) -> Vec<Value> {
        let answer = self.ask("tools/list", json!({})).await;
        answer["tools"].as_array().unwrap().clone()
    }

    async fn names(&self) -> Vec<String> {
        let tools = self.tools().await;
        let names = tools.iter().map(|tool| tool["name"].as_str().unwrap());
        names.map(str::to_string).collect()
    }

    async fn result(&self, tool: &str, arguments: Value) -> Value {
        let params = json!({ "name": tool, "arguments": arguments });
        let result = self.ask("tools/call", params).await;
        // Assistants that do not know the structured answer get the same as text.
        let text = result["content"][0]["text"].as_str().unwrap();
        let text: Value = serde_json::from_str(text).unwrap();
        assert_eq!(text, result["structuredContent"]);
        result
    }

    /// Calls a tool, whose answer must be as it is described.
    async fn call(&self, tool: &str, arguments: Value) -> Value {
        let result = self.result(tool, arguments).await;
        assert_eq!(result["isError"], json!(false), "{tool}: {result}");
        let tools = self.tools().await;
        let described = tools.iter().find(|known| known["name"] == tool).unwrap();
        let answer = &result["structuredContent"];
        assert_suits(&spec(), &described["outputSchema"], answer, tool);
        answer.clone()
    }

    async fn refused(&self, tool: &str, arguments: Value) -> String {
        let result = self.result(tool, arguments).await;
        assert_eq!(result["isError"], json!(true), "{tool}: {result}");
        let error = &result["structuredContent"];
        assert!(error["what_to_do"].as_str().unwrap().len() > 10);
        error["code"].as_str().unwrap().to_string()
    }
}

/// The path of a link that a tool gave, below `/api`.
fn path(answer: &Value) -> String {
    let url = answer["url"].as_str().unwrap();
    let path = url.strip_prefix("http://books.example.org/api").unwrap();
    path.to_string()
}

fn nobody() -> Token {
    Token(String::new())
}

/// A book with a table of contents, whose second chapter is long.
fn novel() -> Vec<u8> {
    let long: String = (0..400)
        .map(|n| format!("<p>Sentence {n} of the voyage around the lighthouse and its tides.</p>"))
        .collect();
    let page = |body: &str| format!("<html><body>{body}</body></html>").into_bytes();
    let (one, two, three) = (
        page("<p>The keeper lights the lamp.</p>"),
        page(&long),
        page("<p>The lamp is out.</p>"),
    );
    zip(&[
        (
            "META-INF/container.xml",
            b"<container><rootfile full-path='p.opf'/></container>",
        ),
        (
            "p.opf",
            b"<package xmlns='http://www.idpf.org/2007/opf'><metadata \
              xmlns:dc='http://purl.org/dc/elements/1.1/'><dc:title>The Lighthouse</dc:title>\
              <dc:language>en</dc:language></metadata><manifest>\
              <item id='a' href='a.xhtml'/><item id='b' href='b.xhtml'/><item id='c' href='c.xhtml'/>\
              <item id='nav' href='nav.xhtml' properties='nav'/></manifest>\
              <spine><itemref idref='a'/><itemref idref='b'/><itemref idref='c'/></spine></package>",
        ),
        (
            "nav.xhtml",
            b"<html xmlns='http://www.w3.org/1999/xhtml' xmlns:epub='http://www.idpf.org/2007/ops'>\
              <body><nav epub:type='toc'><ol><li><a href='a.xhtml'>Evening</a></li>\
              <li><a href='b.xhtml'>Night</a></li><li><a href='c.xhtml'>Morning</a></li></ol></nav>\
              </body></html>",
        ),
        ("a.xhtml", &one),
        ("b.xhtml", &two),
        ("c.xhtml", &three),
    ])
}

async fn added(app: &TestApp, who: &Token, library: Uuid, name: &str, file: &[u8]) -> Uuid {
    let path = format!("/libraries/{library}/books");
    let (status, answer) = app.send_file(who, &path, name, file).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer["book_id"].as_str().unwrap().parse().unwrap()
}

#[sqlx::test]
async fn both_revisions_of_the_protocol_are_served(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let owner = app.member(library, "read", false).await;
    let token = app.program(&owner, Some(&READING), None).await;
    let mut assistant = Assistant::new(&app, token);

    let found = assistant.ask("server/discover", json!({})).await;
    let versions = found["supportedVersions"].as_array().unwrap();
    assert!(versions.contains(&json!(LATEST)) && versions.contains(&json!(FORMER)));
    assert!(found["capabilities"]["tools"].is_object());
    let answer = assistant.call("list_libraries", json!({})).await;
    assert_eq!(answer["libraries"][0]["name"], "Test");

    assistant.revision = FORMER;
    let hello = json!({
        "protocolVersion": FORMER, "capabilities": {},
        "clientInfo": { "name": "Test", "version": "1" },
    });
    let (status, headers, body) = assistant.send("initialize", hello, &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["protocolVersion"], FORMER);
    assert!(body["result"]["instructions"].is_string());
    // Each request is complete by itself.
    assert!(!headers.contains_key("mcp-session-id"));
    let answer = assistant.call("list_libraries", json!({})).await;
    assert_eq!(answer["libraries"].as_array().unwrap().len(), 1);
}

#[sqlx::test]
async fn only_tokens_are_accepted_from_known_places(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let token = app.program(&owner, Some(&READING), None).await;

    let (status, headers, _) = Assistant::new(&app, nobody())
        .send("tools/list", json!({}), &[])
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(headers[header::WWW_AUTHENTICATE]
        .to_str()
        .unwrap()
        .starts_with("Bearer"));
    // A token in the address is worth nothing.
    let request = Request::post(format!("/api/mcp?token={0}&access_token={0}", token.0));
    let (status, ..) = app.exchange(&nobody(), request, Body::from("{}")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // Someone who signed in uses the interface.
    let session = Assistant::new(&app, Token(owner.0.clone()));
    let (status, ..) = session.send("tools/list", json!({}), &[]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let assistant = Assistant::new(&app, token);
    for (origin, expected) in [
        ("https://elsewhere.example.com", StatusCode::FORBIDDEN),
        ("null", StatusCode::FORBIDDEN),
        ("http://books.example.org", StatusCode::OK),
    ] {
        let from = [("origin", origin)];
        let (status, ..) = assistant.send("tools/list", json!({}), &from).await;
        assert_eq!(status, expected, "{origin}");
    }
    for method in ["GET", "DELETE"] {
        let request = Request::builder().method(method).uri("/api/mcp");
        let (status, ..) = app.exchange(&assistant.token, request, Body::empty()).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
    }
}

#[sqlx::test]
async fn the_administrator_turns_it_off(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let token = app.program(&owner, Some(&ALL), None).await;
    let assistant = Assistant::new(&app, token);
    let book = app.book(library, "EPUB", b"x").await;
    let link = path(
        &assistant
            .call("download_file", json!({ "document": book }))
            .await,
    );

    let off = json!({ "enabled": false });
    assert_eq!(
        app.put_json(&owner, "/admin/settings/mcp", off.clone())
            .await,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE users SET is_global_admin = true")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        app.get_json(&owner, "/admin/settings/mcp").await["enabled"],
        true
    );
    assert_eq!(
        app.put_json(&owner, "/admin/settings/mcp", off).await,
        StatusCode::OK
    );
    let (status, _, body) = assistant.send("tools/list", json!({}), &[]).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::BAD_REQUEST, &json!("mcp_off"))
    );
    assert_eq!(app.get(&nobody(), &link).await.0, StatusCode::BAD_REQUEST);
    // The API does not depend on it.
    assert_eq!(
        app.get(&assistant.token, "/v1/books").await.0,
        StatusCode::OK
    );
}

#[sqlx::test]
async fn an_assistant_only_sees_what_its_token_can_do(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let book = app.book(library, "EPUB", b"x").await;

    let reader = Assistant::new(&app, app.program(&owner, Some(&READING), None).await);
    let known = [
        "list_libraries",
        "search",
        "get_document",
        "get_contents",
        "read_text",
    ];
    assert_eq!(reader.names().await, known);
    for tool in reader.tools().await {
        assert_eq!(
            tool["annotations"]["readOnlyHint"], true,
            "{}",
            tool["name"]
        );
    }
    let everything = Assistant::new(&app, app.program(&owner, Some(&ALL), None).await);
    let all = everything.tools().await;
    assert_eq!(all.len(), 12);
    assert_eq!(all.len(), super::tools::all().len());
    let mut refused = 0;
    for tool in &all {
        let name = tool["name"].as_str().unwrap();
        assert!(tool["description"].as_str().unwrap().len() > 30, "{name}");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{name}");
        assert_eq!(tool["outputSchema"]["type"], "object", "{name}");
        // Some assistants refuse a list of types.
        assert!(!tool.to_string().contains("\"type\":["), "{name}");
        if known.contains(&name) {
            continue;
        }
        // Calling it anyway changes nothing.
        let arguments = json!({ "document": book, "library": library, "record": {} });
        assert_eq!(
            reader.refused(name, arguments).await,
            "token_right_missing",
            "{name}"
        );
        refused += 1;
    }
    assert_eq!(refused, 7);
    let trash = all
        .iter()
        .find(|tool| tool["name"] == "trash_document")
        .unwrap();
    assert_eq!(trash["annotations"]["destructiveHint"], true);
    assert!(!everything
        .names()
        .await
        .iter()
        .any(|name| name.contains("delete")));

    let params = json!({ "name": "delete_document", "arguments": {} });
    let (_, _, body) = everything.send("tools/call", params, &[]).await;
    assert_eq!(body["error"]["code"], -32602, "{body}");
    let wrong = everything
        .refused("get_document", json!({ "document": book, "x": 1 }))
        .await;
    assert_eq!(wrong, "bad_request");
}

#[sqlx::test]
async fn a_passage_is_found_read_and_quoted(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let pages = [
        "The harbour sleeps.",
        "Tides follow the moon.",
        "The boats leave.",
    ];
    let tides = added(&app, &owner, library, "tides.pdf", &pdf(&pages)).await;
    let novel = added(&app, &owner, library, "novel.epub", &novel()).await;
    index(&app).await.unwrap();
    let assistant = Assistant::new(&app, app.program(&owner, Some(&READING), None).await);

    let found = assistant.call("search", json!({ "query": "moon" })).await;
    let document = &found["documents"][0];
    assert_eq!(document["id"], json!(tides));
    assert_eq!(
        document["link"],
        format!("http://books.example.org/?book={tides}")
    );
    let passage = &document["passages"][0];
    assert_eq!(
        (&passage["page"], &passage["format"]),
        (&json!(2), &json!("PDF"))
    );

    assert_eq!(found["advice"], Value::Null);
    let missed = assistant.call("search", json!({ "query": "mond" })).await;
    assert_eq!(missed["documents"], json!([]));
    assert!(missed["advice"].is_string());

    let around = json!({ "document": tides, "from": passage["position"].as_i64().unwrap() - 1 });
    let read = assistant.call("read_text", around).await;
    let texts: Vec<_> = read["parts"].as_array().unwrap().iter().collect();
    assert_eq!(texts.len(), 3);
    assert_eq!(
        (&texts[1]["page"], texts[1]["text"].as_str()),
        (&json!(2), Some(pages[1]))
    );
    assert_eq!(read["next"], Value::Null);
    let pages = json!({ "document": tides, "first_page": 2, "last_page": 3 });
    let read = assistant.call("read_text", pages).await;
    let numbers: Vec<_> = read["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| &p["page"])
        .collect();
    assert_eq!(numbers, [2, 3]);

    // The chapters, then one of them in parts.
    let contents = assistant
        .call("get_contents", json!({ "document": novel }))
        .await;
    let titles: Vec<_> = contents["chapters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["title"])
        .collect();
    assert_eq!(titles, ["Evening", "Night", "Morning"]);
    let mut text = String::new();
    let mut arguments = json!({ "document": novel, "chapter": 1, "max_chars": 5000 });
    let mut parts = 0;
    loop {
        let read = assistant.call("read_text", arguments.clone()).await;
        let mut length = 0;
        for part in read["parts"].as_array().unwrap() {
            assert_eq!(part["chapter"], "Night");
            let piece = part["text"].as_str().unwrap();
            length += piece.chars().count();
            text.push_str(piece);
        }
        assert!(length <= 5000, "{length}");
        parts += 1;
        if read["next"].is_null() {
            break;
        }
        arguments["from"] = read["next"].clone();
    }
    assert!(parts > 3, "{parts}");
    assert!((0..400).all(|n| text.contains(&format!("Sentence {n} of"))));
    assert!(!text.contains("lamp"));
    let missing = json!({ "document": novel, "chapter": 9 });
    assert_eq!(
        assistant.refused("read_text", missing).await,
        "chapter_not_found"
    );
}

#[sqlx::test]
async fn it_says_when_there_is_no_text(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let assistant = Assistant::new(&app, app.program(&owner, Some(&READING), None).await);
    let comic = app.book(library, "CBZ", b"x").await;
    let read = |book: Uuid| json!({ "document": book });
    assert_eq!(
        assistant.refused("read_text", read(comic)).await,
        "text_missing"
    );

    let book = added(&app, &owner, library, "a.epub", &epub(&["The first text."])).await;
    assert_eq!(
        assistant.refused("read_text", read(book)).await,
        "text_waiting"
    );
    index(&app).await.unwrap();
    let text = assistant.call("read_text", read(book)).await;
    assert_eq!(text["parts"][0]["text"], "The first text.");
    let other = json!({ "document": book, "format": "pdf" });
    assert_eq!(
        assistant.refused("read_text", other).await,
        "format_not_found"
    );
    // The text is that of the former file until the new one is read.
    let path = format!("/books/{book}/formats?replace=true");
    let (status, _) = app
        .send_file(&owner, &path, "a.epub", &epub(&["Another text."]))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        assistant.refused("read_text", read(book)).await,
        "text_waiting"
    );

    // Too much text in an hour.
    index(&app).await.unwrap();
    sqlx::query("UPDATE passages SET content = repeat('word ', 700000)")
        .execute(&pool)
        .await
        .unwrap();
    assistant.call("read_text", read(book)).await;
    assert_eq!(
        assistant.refused("read_text", read(book)).await,
        "too_many_requests"
    );
    // The passages of a search are text too, but not a list of documents.
    let words = json!({ "query": "word" });
    assert_eq!(
        assistant.refused("search", words).await,
        "too_many_requests"
    );
    assistant.call("search", json!({})).await;
}

#[sqlx::test]
async fn the_file_that_has_pages_or_chapters_is_read(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let book = added(&app, &owner, library, "a.epub", &novel()).await;
    let path = format!("/books/{book}/formats");
    let file = pdf(&["First page.", "Second page."]);
    let (status, answer) = app.send_file(&owner, &path, "a.pdf", &file).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    index(&app).await.unwrap();
    let assistant = Assistant::new(&app, app.program(&owner, Some(&READING), None).await);

    let page = json!({ "document": book, "first_page": 2, "last_page": 2 });
    let read = assistant.call("read_text", page).await;
    assert_eq!(read["format"], "PDF");
    assert_eq!(read["parts"][0]["text"], "Second page.");
    let contents = json!({ "document": book });
    let contents = assistant.call("get_contents", contents).await;
    assert_eq!(contents["format"], "EPUB");
    let chapter = json!({ "document": book, "chapter": 0 });
    let read = assistant.call("read_text", chapter).await;
    assert_eq!(read["format"], "EPUB");
    let none = json!({ "document": book, "format": "epub", "first_page": 1 });
    assert_eq!(assistant.refused("read_text", none).await, "page_not_found");
}

#[sqlx::test]
async fn it_adds_changes_and_trashes_with_traces(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let rights = ["catalogue", "add", "edit", "trash"];
    let assistant = Assistant::new(&app, app.program(&owner, Some(&rights), None).await);

    let record = json!({ "title": "Tides", "authors": ["Ada"], "tags": ["Sea"] });
    let place = json!({ "library": library, "record": record });
    let upload = assistant.call("add_document", place).await;
    assert!(upload["how"]
        .as_str()
        .unwrap()
        .contains(upload["url"].as_str().unwrap()));
    let link = path(&upload);
    let file = pdf(&["Low tide"]);
    let (status, answer) = app.send_file(&nobody(), &link, "scan.pdf", &file).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let document = &answer["document"];
    assert_eq!(
        (&answer["status"], &document["title"]),
        (&json!("added"), &json!("Tides"))
    );
    let id: Uuid = document["id"].as_str().unwrap().parse().unwrap();
    // Works once.
    let (_, answer) = app
        .send_file(&nobody(), &link, "other.pdf", &pdf(&["Other"]))
        .await;
    assert_eq!(answer["code"], "link_over");
    let wrong = json!({ "library": library, "record": { "titre": "x" } });
    assert_eq!(
        assistant.refused("add_document", wrong).await,
        "bad_request"
    );

    let link = path(&assistant.call("add_file", json!({ "document": id })).await);
    let (_, answer) = app
        .send_file(&nobody(), &link, "a.epub", &epub(&["Low tide"]))
        .await;
    assert_eq!(
        answer["document"]["files"].as_array().unwrap().len(),
        2,
        "{answer}"
    );

    let change = json!({ "document": id, "record": { "authors": ["Grace"] }, "version": "0" });
    assert_eq!(
        assistant.refused("edit_document", change.clone()).await,
        "record_changed"
    );
    let mut change = change;
    change.as_object_mut().unwrap().remove("version");
    let changed = assistant.call("edit_document", change).await;
    assert_eq!(changed["document"]["authors"], json!(["Grace"]));
    assert_eq!(changed["document"]["tags"], json!(["Sea"]));

    let one = json!({ "document": id });
    assistant.call("trash_document", one.clone()).await;
    assert_eq!(
        assistant.refused("get_document", one.clone()).await,
        "book_not_found"
    );
    assistant.call("restore_document", one).await;
    let there = app.library().await;
    app.join(there, &owner, "admin", true).await;
    let moved = json!({ "document": id, "library": there });
    let moved = assistant.call("move_document", moved).await;
    assert_eq!(moved["document"]["library_id"], json!(there));

    let traces: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT action, outcome, target, details->>'api_token' FROM audit_log \
         WHERE action LIKE 'book.%' ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let script = Some("Script".to_string());
    assert!(
        traces.iter().all(|(.., token)| *token == script),
        "{traces:?}"
    );
    let traces: Vec<_> = traces
        .iter()
        .map(|t| (t.0.as_str(), t.1.as_str(), t.2.as_deref()))
        .collect();
    let tides = Some("Tides");
    let expected = [
        ("book.add", "success", tides),
        ("book.format", "success", tides),
        ("book.edit", "failed", tides),
        ("book.edit", "success", tides),
        ("book.trash", "success", tides),
        ("book.restore", "success", tides),
        ("book.move", "success", tides),
        ("book.move", "success", tides),
    ];
    assert_eq!(traces, expected);
}

#[sqlx::test]
async fn links_to_files_end_with_the_token_or_the_right(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let book = app.book(library, "EPUB", b"content").await;
    let one = json!({ "document": book });
    let rights = ["catalogue", "download", "add"];
    let assistant = Assistant::new(&app, app.program(&owner, Some(&rights), None).await);

    let answer = assistant.call("download_file", one.clone()).await;
    let link = path(&answer);
    let nothing = [("range", "bytes=100-")];
    let (status, _, _) = app.get_with(&nobody(), &link, &nothing).await;
    assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);
    // Whatever part comes first, it has an entry in the log.
    let last = [("range", "bytes=-7")];
    let (status, _, content) = app.get_with(&nobody(), &link, &last).await;
    assert!(status.is_success());
    assert_eq!(&content[..], b"content");
    // A download goes on after a cut.
    let (status, _, content) = app
        .get_with(&nobody(), &link, &[("range", "bytes=3-")])
        .await;
    assert_eq!(
        (status, &content[..]),
        (StatusCode::PARTIAL_CONTENT, &b"tent"[..])
    );
    let traces: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'book.download' AND outcome = 'success'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(traces, 1);
    let kept: Vec<String> = sqlx::query_scalar("SELECT ticket_hash FROM file_links")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(!link.contains(&kept[0]), "only the hash is kept");

    let over = |answer: (StatusCode, Vec<u8>)| {
        let body: Value = serde_json::from_slice(&answer.1).unwrap();
        body["code"].as_str().unwrap().to_string()
    };
    assert_eq!(
        over(app.get(&nobody(), "/links/unknown").await),
        "link_over"
    );
    let (_, answer) = app
        .send_file(&nobody(), &link, "a.epub", &epub(&["x"]))
        .await;
    assert_eq!(answer["code"], "link_over", "this link does not add files");

    // The owner loses the download right.
    app.join(library, &owner, "admin", false).await;
    assert_eq!(over(app.get(&nobody(), &link).await), "download_forbidden");
    assert_eq!(
        assistant.refused("download_file", one.clone()).await,
        "download_forbidden"
    );
    app.join(library, &owner, "admin", true).await;
    assert_eq!(app.get(&nobody(), &link).await.0, StatusCode::OK);
    sqlx::query("UPDATE file_links SET expires_at = now()")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(over(app.get(&nobody(), &link).await), "link_over");

    let link = path(&assistant.call("download_file", one).await);
    let place = json!({ "library": library });
    let upload = path(&assistant.call("add_document", place).await);
    let tokens = app.get_json(&owner, "/tokens").await;
    let token = tokens["tokens"][0]["id"].as_str().unwrap();
    assert_eq!(
        app.delete(&owner, &format!("/tokens/{token}")).await,
        StatusCode::OK
    );
    assert_eq!(over(app.get(&nobody(), &link).await), "link_over");
    let (_, answer) = app
        .send_file(&nobody(), &upload, "a.epub", &epub(&["x"]))
        .await;
    assert_eq!(answer["code"], "link_over");
    let (status, ..) = assistant.send("tools/list", json!({}), &[]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test]
async fn a_library_out_of_reach_appears_nowhere(pool: PgPool) {
    let app = TestApp::new(pool);
    let (here, there) = (app.library().await, app.library().await);
    let owner = app.member(here, "admin", true).await;
    app.join(there, &owner, "admin", true).await;
    let shown = added(&app, &owner, here, "a.pdf", &pdf(&["A shared secret"])).await;
    let hidden = added(&app, &owner, there, "b.pdf", &pdf(&["Another secret"])).await;
    let trashed = added(&app, &owner, there, "c.pdf", &pdf(&["Old secret"])).await;
    app.post(&owner, &format!("/books/{trashed}/trash"), json!({}))
        .await;
    index(&app).await.unwrap();
    let token = app.program(&owner, Some(&ALL), Some(&[here])).await;
    let assistant = Assistant::new(&app, token);

    let libraries = assistant.call("list_libraries", json!({})).await;
    assert_eq!(libraries["libraries"].as_array().unwrap().len(), 1);
    for query in ["secret", ""] {
        for libraries in [json!([]), json!([here, there]), json!([there])] {
            let is_out = libraries == json!([there]);
            let asked = json!({ "query": query, "libraries": libraries });
            let found = assistant.call("search", asked).await;
            let ids: Vec<_> = found["documents"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| &d["id"])
                .collect();
            let expected = if is_out { vec![] } else { vec![json!(shown)] };
            assert_eq!(ids, expected.iter().collect::<Vec<_>>());
            assert_eq!(found["next_offset"], Value::Null);
        }
    }
    // Nothing tells such a document from one that does not exist.
    let mut tried = 0;
    for tool in assistant.names().await {
        let mut arguments = match tool.as_str() {
            "list_libraries" | "search" | "add_document" => continue,
            "edit_document" => json!({ "record": { "title": "x" } }),
            "move_document" => json!({ "library": here }),
            _ => json!({}),
        };
        for book in [hidden, trashed, Uuid::new_v4()] {
            arguments["document"] = json!(book);
            let code = assistant.refused(&tool, arguments.clone()).await;
            assert_eq!(code, "book_not_found", "{tool}");
        }
        tried += 1;
    }
    assert_eq!(tried, 9);
    let place = json!({ "library": there });
    assert_eq!(assistant.refused("add_document", place).await, "forbidden");
}

#[sqlx::test]
async fn results_come_in_pages(pool: PgPool) {
    let app = TestApp::new(pool);
    let library = app.library().await;
    let owner = app.member(library, "read", true).await;
    for _ in 0..5 {
        app.book(library, "EPUB", b"x").await;
    }
    let assistant = Assistant::new(&app, app.program(&owner, Some(&READING), None).await);
    for query in ["", "test"] {
        let mut seen = std::collections::HashSet::new();
        let mut offset = json!(0);
        while !offset.is_null() {
            let page = json!({ "query": query, "limit": 2, "offset": offset });
            let found = assistant.call("search", page).await;
            let documents = found["documents"].as_array().unwrap();
            assert!((1..=2).contains(&documents.len()));
            seen.extend(documents.iter().map(|d| d["id"].to_string()));
            offset = found["next_offset"].clone();
        }
        assert_eq!(seen.len(), 5, "{query}");
    }
}

#[sqlx::test]
async fn links_follow_the_sign_in_and_add_one_file(pool: PgPool) {
    let app = TestApp::new(pool.clone());
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let rights = ["catalogue", "add"];
    let assistant = Assistant::new(&app, app.program(&owner, Some(&rights), None).await);
    let place = json!({ "library": library });
    let link = path(&assistant.call("add_document", place.clone()).await);

    // The same link, several times at once.
    let files: Vec<Vec<u8>> = ["a", "b", "c", "d"].map(|text| epub(&[text])).into();
    let sent = files
        .iter()
        .map(|file| async { app.send_file(&nobody(), &link, "a.epub", file).await.0 });
    let sent = futures_util::future::join_all(sent).await;
    let added = sent.iter().filter(|status| **status == StatusCode::OK);
    assert_eq!(added.count(), 1, "{sent:?}");
    let books: i64 = sqlx::query_scalar("SELECT count(*) FROM books")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(books, 1);

    // That of an assistant that signed in, when this is off.
    let link = path(&assistant.call("add_document", place).await);
    for sql in [
        "UPDATE api_tokens SET client_id = 'https://assistant.example/me', token_hash = NULL",
        "INSERT INTO app_settings (key, value) VALUES ('mcp_sign_in', 'false')",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    let (_, answer) = app.send_file(&nobody(), &link, "a.epub", &files[0]).await;
    assert_eq!(answer["code"], "link_over");
}

#[sqlx::test]
async fn links_count_with_the_requests_of_their_token(pool: PgPool) {
    let programs = crate::config::Programs {
        per_minute: 3,
        ..Default::default()
    };
    let app = TestApp::with_programs(pool.clone(), programs);
    let library = app.library().await;
    let owner = app.member(library, "admin", true).await;
    let book = app.book(library, "PDF", b"text").await;
    let program = app.program(&owner, Some(&ALL), None).await;
    sqlx::query(
        "INSERT INTO file_links (ticket_hash, token_id, book_id, format, replaces, expires_at) \
         SELECT $1, id, $2, 'PDF', false, now() + interval '1 hour' FROM api_tokens",
    )
    .bind(crate::auth::token_hash("ticket"))
    .bind(book)
    .execute(&pool)
    .await
    .unwrap();
    let anyone = nobody();
    let link = || app.get(&anyone, "/links/ticket");
    assert_eq!(link().await.0, StatusCode::OK);
    for _ in 0..2 {
        app.get_json(&program, "/books").await;
    }
    assert_eq!(link().await.0, StatusCode::TOO_MANY_REQUESTS);
}
