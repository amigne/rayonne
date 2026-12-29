use std::collections::HashMap;

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use reqwest::Url;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::challenge;
use crate::config::Programs;
use crate::test_support::{TestApp, Token};

const ADDRESS: &str = "https://books.example.org";
const ASSISTANT: &str = "https://assistant.example/oauth/client.json";
const LOCAL: &str = "https://assistant.example/oauth/local.json";
const BACK: &str = "https://assistant.example/back?from=rayonne";
const VERIFIER: &str = "a-verifier-that-has-more-than-forty-three-characters";

fn app_at(pool: PgPool, address: Option<&str>) -> TestApp {
    let document = |id: &str, back: &str| {
        let document = json!({ "client_id": id, "client_name": "Helper", "redirect_uris": [back] });
        (id.to_string(), document.to_string())
    };
    let assistants = HashMap::from([
        document(ASSISTANT, BACK),
        document(LOCAL, "http://localhost/callback"),
    ]);
    let programs = Programs {
        address: address.map(str::to_string),
        assistants,
        ..Programs::default()
    };
    TestApp::with_programs(pool, programs)
}

fn app(pool: PgPool) -> TestApp {
    app_at(pool, Some(ADDRESS))
}

fn nobody() -> Token {
    Token(String::new())
}

/// What an assistant writes in the address of the page.
fn asked() -> Value {
    json!({
        "client_id": ASSISTANT,
        "redirect_uri": BACK,
        "response_type": "code",
        "code_challenge": challenge(VERIFIER),
        "code_challenge_method": "S256",
        "resource": format!("{ADDRESS}/api/mcp"),
        "scope": "catalogue trash unknown",
        "state": "a&b=c",
    })
}

fn asked_with(name: &str, value: Value) -> Value {
    let mut asked = asked();
    asked[name] = value;
    asked
}

fn reading() -> Value {
    json!({ "rights": ["catalogue", "read_online"] })
}

/// The values of the address that takes an answer to the assistant.
fn values(answer: &Value) -> HashMap<String, String> {
    let url = Url::parse(answer["redirect"].as_str().unwrap()).unwrap();
    assert!(url.as_str().starts_with(BACK), "{url}");
    url.query_pairs().into_owned().collect()
}

async fn code(app: &TestApp, who: &Token, given: Value) -> String {
    let decision = json!({ "request": asked(), "given": given });
    let answer = app.post_json(who, "/oauth/decision", decision).await;
    let values = values(&answer);
    assert_eq!(values["state"], "a&b=c");
    assert_eq!(values["iss"], ADDRESS);
    assert_eq!(values["from"], "rayonne");
    values["code"].clone()
}

async fn ask(app: &TestApp, form: &[(&str, &str)]) -> (StatusCode, HeaderMap, Value) {
    let mut url = Url::parse("https://unused.example").unwrap();
    url.query_pairs_mut().extend_pairs(form);
    let request = Request::post("/api/oauth/token")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    let body = Body::from(url.query().unwrap().to_string());
    let (status, headers, body) = app.exchange(&nobody(), request, body).await;
    (status, headers, serde_json::from_slice(&body).unwrap())
}

fn with_code(code: &str) -> Vec<(&str, &str)> {
    vec![
        ("grant_type", "authorization_code"),
        ("client_id", ASSISTANT),
        ("code", code),
        ("redirect_uri", BACK),
        ("code_verifier", VERIFIER),
        ("resource", "https://books.example.org/api/mcp"),
    ]
}

fn with_refresh(token: &str) -> Vec<(&str, &str)> {
    vec![
        ("grant_type", "refresh_token"),
        ("client_id", ASSISTANT),
        ("refresh_token", token),
    ]
}

/// An access token and a refresh token.
async fn given(app: &TestApp, form: &[(&str, &str)]) -> (Token, String) {
    let (status, headers, body) = ask(app, form).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(body["token_type"], "Bearer");
    let text = |name: &str| body[name].as_str().unwrap().to_string();
    (Token(text("access_token")), text("refresh_token"))
}

async fn refused(app: &TestApp, form: &[(&str, &str)], error: &str) {
    let (status, _, body) = ask(app, form).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], error, "{body}");
}

async fn connect(app: &TestApp, who: &Token, limits: Value) -> (Token, String) {
    let code = code(app, who, limits).await;
    given(app, &with_code(&code)).await
}

/// Calls a tool as an assistant.
async fn call(
    app: &TestApp,
    who: &Token,
    tool: &str,
    arguments: Value,
) -> (StatusCode, HeaderMap, Value) {
    let params = json!({ "name": tool, "arguments": arguments });
    mcp(app, who, "tools/call", params).await
}

async fn mcp(
    app: &TestApp,
    who: &Token,
    method: &str,
    params: Value,
) -> (StatusCode, HeaderMap, Value) {
    let request = Request::post("/api/mcp")
        .header(header::HOST, "books.example.org")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("mcp-protocol-version", "2025-11-25");
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let (status, headers, body) = app
        .exchange(who, request, Body::from(body.to_string()))
        .await;
    (
        status,
        headers,
        serde_json::from_slice(&body).unwrap_or_default(),
    )
}

async fn works(app: &TestApp, who: &Token) -> bool {
    let (status, _, _) = call(app, who, "list_libraries", json!({})).await;
    status == StatusCode::OK
}

/// Makes the time pass for the secrets.
async fn later(app: &TestApp, seconds: i32) {
    let sql = "UPDATE oauth_secrets SET used_at = used_at - make_interval(secs => $1), \
               expires_at = expires_at - make_interval(secs => $1)";
    let done = sqlx::query(sql).bind(f64::from(seconds));
    done.execute(&app.pool).await.unwrap();
}

async fn actions(app: &TestApp) -> Vec<(String, String, Option<String>)> {
    let sql = "SELECT action, outcome, target FROM audit_log \
               WHERE action LIKE 'assistant.%' ORDER BY id";
    sqlx::query_as(sql).fetch_all(&app.pool).await.unwrap()
}

#[sqlx::test]
async fn an_assistant_finds_how_to_connect(pool: PgPool) {
    let app = app(pool);
    let root = |path: &'static str| {
        let request = Request::get(path).header(header::HOST, "evil.example");
        app.exchange(&NOBODY, request, Body::empty())
    };
    static NOBODY: Token = Token(String::new());
    let (status, headers, _) = mcp(&app, &nobody(), "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let metadata = "/.well-known/oauth-protected-resource/api/mcp";
    let ask = headers[header::WWW_AUTHENTICATE].to_str().unwrap();
    assert_eq!(
        ask,
        format!(
            "Bearer resource_metadata=\"{ADDRESS}{metadata}\", scope=\"catalogue read_online\""
        )
    );
    for path in [metadata, "/.well-known/oauth-protected-resource"] {
        let (status, headers, body) = root(path).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["resource"], format!("{ADDRESS}/api/mcp"));
        assert_eq!(body["authorization_servers"], json!([ADDRESS]));
    }
    let (_, _, body) = root("/.well-known/oauth-authorization-server").await;
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["issuer"], ADDRESS);
    assert_eq!(
        body["authorization_endpoint"],
        format!("{ADDRESS}/oauth/authorize")
    );
    assert_eq!(body["token_endpoint"], format!("{ADDRESS}/api/oauth/token"));
    assert_eq!(body["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(body["client_id_metadata_document_supported"], true);
    // The interface does not answer to programs.
    let (status, ..) = root("/.well-known/openid-configuration").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn it_is_off_without_a_safe_address(pool: PgPool) {
    for (address, status) in [
        (None, "no_address"),
        (Some("http://books.example.org"), "no_address"),
        (Some("http://localhost:8080"), "on"),
        (Some(ADDRESS), "on"),
    ] {
        let app = app_at(pool.clone(), address);
        let who = app.user().await;
        let list = app.get_json(&who, "/tokens").await;
        assert_eq!(list["sign_in"], status, "{address:?}");
        let request = Request::get("/.well-known/oauth-authorization-server");
        let (found, ..) = app.exchange(&nobody(), request, Body::empty()).await;
        assert_eq!(found == StatusCode::OK, status == "on", "{address:?}");
        if status != "on" {
            let (_, headers, _) = mcp(&app, &nobody(), "tools/list", json!({})).await;
            assert_eq!(
                headers[header::WWW_AUTHENTICATE],
                "Bearer realm=\"Rayonne\""
            );
            let (_, body) = app.post_any(&who, "/oauth/request", asked()).await;
            assert_eq!(body["code"], "sign_in_off");
        }
    }
}

#[sqlx::test]
async fn an_assistant_connects_and_searches(pool: PgPool) {
    let app = app(pool);
    let (one, other) = (app.library().await, app.library().await);
    let who = app.member(one, "admin", true).await;
    app.join(other, &who, "admin", true).await;
    let book = app.book(one, "CBZ", b"content").await;

    let told = app.post_json(&who, "/oauth/request", asked()).await;
    assert_eq!(told["name"], "Helper");
    assert_eq!(told["domain"], "assistant.example");
    assert_eq!(told["destination"], "assistant.example");
    assert_eq!(told["asked"], json!(["catalogue", "trash"]));
    assert!(told["refused"].is_null());

    let limits = json!({ "rights": ["catalogue", "read_online"], "libraries": [one] });
    let code = code(&app, &who, limits).await;
    // Not before the assistant has its tokens.
    assert_eq!(app.get_json(&who, "/tokens").await["tokens"], json!([]));
    let (status, _, body) = ask(&app, &with_code(&code)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["scope"], "catalogue read_online");
    assert_eq!(body["expires_in"], 3600);
    let access = Token(body["access_token"].as_str().unwrap().to_string());

    let (status, _, body) = call(&app, &access, "list_libraries", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let libraries = &body["result"]["structuredContent"]["libraries"];
    assert_eq!(libraries.as_array().unwrap().len(), 1);
    assert_eq!(libraries[0]["id"], json!(one));

    // This token is only for assistants.
    for path in ["/me", "/libraries", "/v1/libraries", "/opds", "/tokens"] {
        let (status, _) = app.get(&access, path).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
    }
    let path = format!("/books/{book}");
    let (status, _) = app.get(&access, &path).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let list = app.get_json(&who, "/tokens").await;
    let connection = &list["tokens"][0];
    assert_eq!(connection["name"], "Helper");
    assert_eq!(connection["assistant"], "assistant.example");
    assert_eq!(connection["rights"], json!(["catalogue", "read_online"]));
    assert_eq!(connection["libraries"], json!([one]));
    assert!(connection["last_used_at"].is_string());

    // Reduced, then disconnected: at the next call.
    let path = format!("/tokens/{}", connection["id"].as_str().unwrap());
    let kept = json!({ "rights": ["catalogue"] });
    assert_eq!(app.patch(&who, &path, kept).await, StatusCode::OK);
    let arguments = json!({ "document": book });
    let (status, headers, _) = call(&app, &access, "read_text", arguments).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let ask = headers[header::WWW_AUTHENTICATE].to_str().unwrap();
    assert!(ask.contains("scope=\"catalogue read_online\""), "{ask}");
    assert!(works(&app, &access).await);
    assert_eq!(app.delete(&who, &path).await, StatusCode::OK);
    assert!(!works(&app, &access).await);

    let done: Vec<String> = actions(&app).await.into_iter().map(|a| a.0).collect();
    assert_eq!(
        done,
        [
            "assistant.connect",
            "assistant.change",
            "assistant.disconnect"
        ]
    );
}

#[sqlx::test]
async fn an_assistant_asks_for_the_right_that_is_missing(pool: PgPool) {
    let app = app(pool);
    let library = app.library().await;
    let who = app.member(library, "admin", true).await;
    let book = app.book(library, "CBZ", b"content").await;
    let (access, _) = connect(&app, &who, reading()).await;
    // It cannot ask for a tool that it does not see.
    let (_, _, tools) = mcp(&app, &access, "tools/list", json!({})).await;
    let tools = tools["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "trash_document"));

    let arguments = json!({ "document": book });
    let (status, headers, body) = call(&app, &access, "trash_document", arguments.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["result"]["isError"], true);
    let ask = headers[header::WWW_AUTHENTICATE].to_str().unwrap();
    assert!(ask.starts_with("Bearer error=\"insufficient_scope\", resource_metadata="));
    assert!(
        ask.contains("scope=\"catalogue read_online trash\""),
        "{ask}"
    );

    // Asking is not getting: the person chooses again.
    let (access, _) = connect(&app, &who, json!({ "rights": ["catalogue", "trash"] })).await;
    let (status, _, body) = call(&app, &access, "trash_document", arguments).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["result"]["isError"], false, "{body}");

    // A token that was copied cannot ask for anything.
    let token = app.program(&who, Some(&["catalogue"]), None).await;
    let arguments = json!({ "document": book });
    let (status, headers, _) = call(&app, &token, "trash_document", arguments).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!headers.contains_key(header::WWW_AUTHENTICATE));
}

#[sqlx::test]
async fn a_request_that_is_wrong_gives_nothing(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    // Nothing goes to an address that is not that of the assistant.
    for (name, value, code) in [
        (
            "client_id",
            json!("https://127.0.0.1/a.json"),
            "assistant_unknown",
        ),
        (
            "client_id",
            json!("https://localhost/a.json"),
            "assistant_unknown",
        ),
        ("client_id", Value::Null, "assistant_unknown"),
        (
            "redirect_uri",
            json!("https://evil.example/back"),
            "assistant_address",
        ),
        (
            "redirect_uri",
            json!("https://assistant.example/back"),
            "assistant_address",
        ),
        ("redirect_uri", Value::Null, "assistant_address"),
    ] {
        let request = asked_with(name, value);
        let decision = json!({ "request": request, "given": reading() });
        for (path, body) in [("/oauth/request", request), ("/oauth/decision", decision)] {
            let (status, body) = app.post_any(&who, path, body).await;
            assert_eq!(
                (status, &body["code"]),
                (StatusCode::BAD_REQUEST, &json!(code))
            );
            assert!(body.get("redirect").is_none());
        }
    }
    for (name, value, error) in [
        ("response_type", json!("token"), "unsupported_response_type"),
        ("resource", Value::Null, "invalid_target"),
        (
            "resource",
            json!("https://other.example/api/mcp"),
            "invalid_target",
        ),
        ("resource", json!(ADDRESS), "invalid_target"),
        ("code_challenge", Value::Null, "invalid_request"),
        ("code_challenge", json!("short"), "invalid_request"),
        ("code_challenge_method", json!("plain"), "invalid_request"),
        ("code_challenge_method", Value::Null, "invalid_request"),
    ] {
        let request = asked_with(name, value);
        let told = app.post_json(&who, "/oauth/request", request.clone()).await;
        assert_eq!(values(&told["refused"])["error"], error);
        let decision = json!({ "request": request, "given": reading() });
        let status = app.post(&who, "/oauth/decision", decision).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}");
    }
    // Neither what no assistant can have, nor the library of someone else.
    let other = app.library().await;
    // Someone else, for whom the limit of requests starts again.
    let who = app.user().await;
    for (given, status) in [
        (json!({ "rights": ["delete"] }), StatusCode::BAD_REQUEST),
        (json!({ "rights": ["personal"] }), StatusCode::BAD_REQUEST),
        (json!({ "rights": [] }), StatusCode::BAD_REQUEST),
        (
            json!({ "rights": ["catalogue"], "libraries": [other] }),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let decision = json!({ "request": asked(), "given": given });
        let found = app.post(&who, "/oauth/decision", decision).await;
        assert_eq!(found, status);
    }
    let made: i64 = sqlx::query_scalar("SELECT count(*) FROM api_tokens")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(made, 0);
}

#[sqlx::test]
async fn only_someone_who_signed_in_can_accept(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    let token = app.program(&who, None, None).await;
    let (access, _) = connect(&app, &who, reading()).await;
    let decision = json!({ "request": asked(), "given": reading() });
    for (who, status) in [
        (&nobody(), StatusCode::UNAUTHORIZED),
        (&access, StatusCode::UNAUTHORIZED),
        (&token, StatusCode::FORBIDDEN),
    ] {
        for (path, body) in [
            ("/oauth/request", asked()),
            ("/oauth/decision", decision.clone()),
        ] {
            assert_eq!(app.post(who, path, body).await, status, "{path}");
        }
    }
}

#[sqlx::test]
async fn refusing_tells_the_assistant(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    let decision = json!({ "request": asked(), "given": null });
    let answer = app.post_json(&who, "/oauth/decision", decision).await;
    let values = values(&answer);
    assert_eq!(values["error"], "access_denied");
    assert_eq!(values["state"], "a&b=c");
    assert_eq!(values["iss"], ADDRESS);
    assert!(!values.contains_key("code"));
    let refusal = ("assistant.refuse", "success", Some("Helper"));
    let done = actions(&app).await;
    let done: Vec<_> = done
        .iter()
        .map(|(a, o, t)| (a.as_str(), o.as_str(), t.as_deref()))
        .collect();
    assert_eq!(done, [refusal]);
}

#[sqlx::test]
async fn a_code_needs_its_proof_and_works_once(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    let first = code(&app, &who, reading()).await;
    let other = "another-verifier-that-has-more-than-43-characters";
    for (name, value) in [
        ("code_verifier", other),
        ("code_verifier", ""),
        ("redirect_uri", "https://assistant.example/other"),
        ("client_id", LOCAL),
        ("code", "unknown"),
    ] {
        let mut form = with_code(&first);
        form.iter_mut().find(|f| f.0 == name).unwrap().1 = value;
        refused(&app, &form, "invalid_grant").await;
        // As when it is missing.
        form.retain(|f| f.0 != name);
        let (status, ..) = ask(&app, &form).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}");
    }
    let mut form = with_code(&first);
    form[5].1 = "https://other.example/api/mcp";
    refused(&app, &form, "invalid_target").await;
    form[5].1 = "https://BOOKS.example.org/api/mcp";
    form[0].1 = "password";
    refused(&app, &form, "unsupported_grant_type").await;
    // As a refresh token, it is not one.
    refused(&app, &with_refresh(&first), "invalid_grant").await;
    form[0].1 = "authorization_code";
    let (access, refresh) = given(&app, &form).await;
    assert!(works(&app, &access).await);

    // Twice: someone else has it.
    refused(&app, &with_code(&first), "invalid_grant").await;
    assert!(!works(&app, &access).await);
    refused(&app, &with_refresh(&refresh), "invalid_grant").await;
    assert_eq!(actions(&app).await.last().unwrap().0, "assistant.stop");

    let late = code(&app, &who, reading()).await;
    later(&app, 61).await;
    refused(&app, &with_code(&late), "invalid_grant").await;
}

#[sqlx::test]
async fn a_connection_lasts_with_tokens_that_change(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    let (first, refresh) = connect(&app, &who, reading()).await;
    later(&app, 3601).await;
    let (status, headers, _) = mcp(&app, &first, "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(headers.contains_key(header::WWW_AUTHENTICATE));
    // The next day.
    later(&app, 24 * 3600).await;
    let mut other = with_refresh(&refresh);
    other[1].1 = LOCAL;
    refused(&app, &other, "invalid_grant").await;
    let (access, second) = given(&app, &with_refresh(&refresh)).await;
    assert!(works(&app, &access).await);
    // An access token does not refresh, and a refresh token does not give access.
    refused(&app, &with_refresh(&access.0), "invalid_grant").await;
    assert!(!works(&app, &Token(second.clone())).await);

    // The answer was lost: asking again works, and only one of the two goes on.
    let (_, third) = given(&app, &with_refresh(&refresh)).await;
    let (access, fourth) = given(&app, &with_refresh(&third)).await;
    assert!(works(&app, &access).await);

    // The first one again, once the next was used: it was stolen.
    refused(&app, &with_refresh(&refresh), "invalid_grant").await;
    assert!(!works(&app, &access).await);
    refused(&app, &with_refresh(&fourth), "invalid_grant").await;
}

#[sqlx::test]
async fn an_old_refresh_token_ends_the_connection(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    let (_, refresh) = connect(&app, &who, reading()).await;
    let (access, _) = given(&app, &with_refresh(&refresh)).await;
    later(&app, 61).await;
    refused(&app, &with_refresh(&refresh), "invalid_grant").await;
    assert!(!works(&app, &access).await);

    // Not used for too long.
    let (_, refresh) = connect(&app, &who, reading()).await;
    later(&app, 90 * 24 * 3600 + 1).await;
    refused(&app, &with_refresh(&refresh), "invalid_grant").await;
}

#[sqlx::test]
async fn a_connection_follows_the_account_and_the_settings(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    let (access, refresh) = connect(&app, &who, reading()).await;
    let set = |key: &'static str, value: &'static str| {
        let sql = "INSERT INTO app_settings (key, value) VALUES ($1, $2) \
                   ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value";
        sqlx::query(sql).bind(key).bind(value).execute(&app.pool)
    };
    for key in ["mcp", "mcp_sign_in"] {
        set(key, "false").await.unwrap();
        assert!(!works(&app, &access).await);
        let (status, _, body) = ask(&app, &with_refresh(&refresh)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"], "temporarily_unavailable");
        set(key, "true").await.unwrap();
        // Nothing was lost.
        assert!(works(&app, &access).await);
    }
    // A token that was copied works without this sign-in.
    let token = app.program(&who, Some(&["catalogue"]), None).await;
    set("mcp_sign_in", "false").await.unwrap();
    assert!(works(&app, &token).await);
    set("mcp_sign_in", "true").await.unwrap();

    let off = "UPDATE users SET deactivated_at = now()";
    sqlx::query(off).execute(&app.pool).await.unwrap();
    assert!(!works(&app, &access).await);
    refused(&app, &with_refresh(&refresh), "invalid_grant").await;
}

#[sqlx::test]
async fn tokens_do_not_go_beyond_the_end_that_was_chosen(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    let end: String = sqlx::query_scalar("SELECT (now() + interval '10 minutes')::text")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    let limits = json!({ "rights": ["catalogue"], "expires_at": end });
    let code = code(&app, &who, limits).await;
    let (_, _, body) = ask(&app, &with_code(&code)).await;
    let seconds = body["expires_in"].as_i64().unwrap();
    assert!((500..=600).contains(&seconds), "{seconds}");
}

#[sqlx::test]
async fn an_application_of_the_computer_has_any_port(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    let mut request = asked_with("client_id", json!(LOCAL));
    request["redirect_uri"] = json!("http://localhost:49152/callback");
    let told = app.post_json(&who, "/oauth/request", request.clone()).await;
    assert!(told["destination"].is_null());
    let decision = json!({ "request": request, "given": reading() });
    let answer = app.post_json(&who, "/oauth/decision", decision).await;
    let redirect = answer["redirect"].as_str().unwrap();
    assert!(redirect.starts_with("http://localhost:49152/callback?code="));
}

#[sqlx::test]
async fn only_hashes_are_kept_and_nothing_is_logged(pool: PgPool) {
    let (log, _guard) = crate::test_support::Log::start();
    let app = app(pool);
    let who = app.user().await;
    let code = code(&app, &who, reading()).await;
    let (access, refresh) = given(&app, &with_code(&code)).await;
    given(&app, &with_refresh(&refresh)).await;
    refused(&app, &with_code(&code), "invalid_grant").await;
    let kept: Vec<String> = sqlx::query_scalar(
        "SELECT s::text FROM oauth_secrets s UNION ALL SELECT t::text FROM api_tokens t \
         UNION ALL SELECT a::text FROM audit_log a",
    )
    .fetch_all(&app.pool)
    .await
    .unwrap();
    let kept = kept.join("\n") + &log.text();
    assert!(kept.contains("assistant.example"));
    for secret in [&code, &access.0, &refresh] {
        let secret = secret.rsplit('_').next().unwrap();
        assert!(!kept.contains(secret));
    }
}

#[sqlx::test]
async fn requests_are_limited(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    let (_, refresh) = connect(&app, &who, reading()).await;
    for _ in 0..super::REQUESTS_EACH_MINUTE {
        ask(&app, &with_refresh("unknown")).await;
    }
    let (status, headers, _) = ask(&app, &with_refresh("other")).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.contains_key(header::RETRY_AFTER));
    // Those who have a connection do not wait.
    given(&app, &with_refresh(&refresh)).await;

    let mut last = StatusCode::OK;
    for _ in 0..super::REQUESTS_EACH_MINUTE {
        last = app.post(&who, "/oauth/request", asked()).await;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test]
async fn what_nobody_used_is_forgotten(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    code(&app, &who, reading()).await;
    let (access, _) = connect(&app, &who, reading()).await;
    let old = "UPDATE api_tokens SET created_at = now() - interval '2 days'";
    sqlx::query(old).execute(&app.pool).await.unwrap();
    later(&app, 3 * 24 * 3600).await;
    assert_eq!(super::secrets::forget(&app.pool).await.unwrap(), 1);
    let left: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM api_tokens")
        .fetch_all(&app.pool)
        .await
        .unwrap();
    assert_eq!(left.len(), 1);
    assert!(!works(&app, &access).await);
}

#[sqlx::test]
async fn the_consent_is_that_of_the_account_that_was_shown(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    let me = app.get_json(&who, "/me").await["id"].clone();
    for (user, expected) in [
        (json!(uuid::Uuid::new_v4()), StatusCode::FORBIDDEN),
        (me, StatusCode::OK),
    ] {
        let decision = json!({ "user": user, "request": asked(), "given": reading() });
        let status = app.post(&who, "/oauth/decision", decision).await;
        assert_eq!(status, expected);
    }
}

#[sqlx::test]
async fn what_can_no_longer_be_renewed_is_not_shown(pool: PgPool) {
    let app = app(pool);
    let who = app.user().await;
    connect(&app, &who, reading()).await;
    let shown = |list: Value| list["tokens"].as_array().unwrap().len();
    assert_eq!(shown(app.get_json(&who, "/tokens").await), 1);
    sqlx::query("UPDATE oauth_secrets SET expires_at = now() - interval '1 second'")
        .execute(&app.pool)
        .await
        .unwrap();
    assert_eq!(shown(app.get_json(&who, "/tokens").await), 0);
}

#[sqlx::test]
async fn a_failure_is_not_an_absence(pool: PgPool) {
    let app = app(pool);
    app.pool.close().await;
    let path = "/.well-known/oauth-authorization-server";
    let (status, _, _) = app
        .exchange(&nobody(), Request::get(path), Body::empty())
        .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}
