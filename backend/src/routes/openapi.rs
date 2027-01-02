//! OpenAPI 3.1 description of the internal API, at `/api/openapi.json`, and the page that
//! shows that of the API for programs (Redoc), at `/api/docs`.

use std::sync::LazyLock;

use axum::body::Bytes;
use axum::http::header;
use axum::response::{Html, IntoResponse};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};

use super::AppState;
use crate::auth::rights::Right;
use crate::issues::Frequency;
use crate::kind::Kind;
use crate::roles::Role;
use crate::web;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/openapi.json", get(openapi_json))
        .route("/docs", get(openapi_docs))
}

/// Shows the description of the API for programs. The program that does so comes from another site, so it
/// must be exactly this version, and the page is kept apart from the interface: in
/// its own origin, it cannot read the session.
async fn openapi_docs() -> impl IntoResponse {
    const PAGE: &str = r#"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>API of Rayonne</title>
  </head>
  <body>
    <div id="docs"></div>
    <script id="spec" type="application/json">SPEC</script>
    <script
      src="https://cdn.redoc.ly/redoc/v2.5.2/bundles/redoc.standalone.js"
      integrity="sha384-70P5pmIdaQdVbxvjhrcTDv1uKcKqalZ3OHi7S2J+uzDl0PW8dO6L+pHOpm9EEjGJ"
      crossorigin="anonymous"
    ></script>
    <script>Redoc.init(JSON.parse(document.getElementById('spec').textContent), {}, document.getElementById('docs'));</script>
  </body>
</html>"#;
    static POLICY: LazyLock<String> = LazyLock::new(|| {
        format!(
            "sandbox allow-scripts allow-popups; default-src 'none'; \
         script-src https://cdn.redoc.ly/redoc/v2.5.2/{}; worker-src blob:; \
         style-src 'unsafe-inline'; img-src data: https://cdn.redoc.ly; \
         base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
            web::script_hashes(PAGE)
        )
    });
    static WHOLE: LazyLock<Bytes> = LazyLock::new(|| {
        // The description must not be able to close its element.
        let spec = super::v1::spec::spec().to_string().replace('<', "\\u003c");
        PAGE.replace("SPEC", &spec).into()
    });
    let headers = [(header::CONTENT_SECURITY_POLICY, POLICY.as_str())];
    (headers, Html(Bytes::clone(&WHOLE)))
}

async fn openapi_json() -> impl IntoResponse {
    static SPEC: LazyLock<Bytes> = LazyLock::new(|| with_errors(spec()).to_string().into());
    json_once(&SPEC)
}

/// Descriptions are the same for everybody, who can ask without an account: they are made once.
pub fn json_once(content: &'static LazyLock<Bytes>) -> impl IntoResponse {
    let json = [(header::CONTENT_TYPE, "application/json")];
    (json, Bytes::clone(content))
}

/// Describes the errors, which all operations share.
fn with_errors(mut spec: Value) -> Value {
    spec["components"]["schemas"]["Error"] = json!({
        "type": "object",
        "required": ["error", "code"],
        "properties": {
            "error": { "type": "string", "description": "In English, for programs and logs. It can change" },
            "code": { "type": "string", "enum": crate::error::CODES, "description": "Does not change. New ones may come" },
            "params": { "type": "object", "description": "Values for a text about the code, such as a limit" }
        }
    });
    let error = json!({
        "description": "An error",
        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Error" } } }
    });
    let paths = spec["paths"].as_object_mut().into_iter().flatten();
    for (_, operations) in paths {
        for (_, operation) in operations.as_object_mut().into_iter().flatten() {
            if let Some(responses) = operation["responses"].as_object_mut() {
                responses.insert("default".to_string(), error.clone());
            }
        }
    }
    spec
}

/// Type of a document.
pub fn kind() -> Value {
    json!({ "type": "string", "enum": Kind::ALL })
}

fn frequencies() -> Value {
    json!(Frequency::ALL.map(Frequency::name))
}

/// What tells an issue of a newspaper or a magazine from the others.
pub fn issue() -> Value {
    json!({
        "type": "object", "additionalProperties": false,
        "description": "For newspapers and magazines, whose name is `series`. With an empty title, theirs is made from all this",
        "properties": {
            "number": { "type": "string" },
            "date": { "type": "string", "description": "YYYY-MM-DD, YYYY-Www, YYYY-MM or YYYY, as the frequency allows" },
            "edition": { "type": "string" },
            "frequency": { "type": "string", "enum": ["", "daily", "weekly", "monthly", "other"], "description": "Applies to all the issues of the publication" },
            "issn": { "type": "string", "description": "Of the publication, as 1234-567X. Empty to delete it" }
        }
    })
}

pub fn roles() -> Value {
    let names = json!({ "type": "array", "items": { "type": "string" } });
    let roles = Role::ALL.map(|role| (role.name().to_string(), names.clone()));
    Value::Object(roles.into_iter().collect())
}

fn obj(description: &str) -> Value {
    json!({ "description": description })
}

/// What to ask about many books. The parameters choose among those of the library.
fn batch() -> Value {
    json!({
        "type": "object", "required": ["sources", "language"],
        "properties": {
            "sources": { "type": "array", "items": { "type": "string" }, "description": "Among `sources` of the library: open_library, bnf, dnb, bne, grand_comics, ai, or that of a source module" },
            "language": { "type": "string", "description": "Of the summary and tags that the AI writes, as an ISO 639 code" },
            "lacking": { "type": "string", "enum": ["authors", "comments", "cover", "isbn", "languages", "pubdate", "publisher", "tags"], "description": "Only books without it" },
            "books": { "type": "array", "items": { "type": "string", "format": "uuid" }, "description": "Only these books" }
        }
    })
}

/// Adds the parameters that choose books.
pub fn filtered(mut parameters: Value) -> Value {
    let list = |values: Value| json!({ "type": "array", "items": values });
    let text = || list(json!({ "type": "string" }));
    let day = || json!({ "type": "string", "format": "date" });
    let moment = || json!({ "type": "string", "format": "date-time" });
    for (name, schema, description) in [
        ("type", list(kind()), "Documents of one of these types"),
        ("author", text(), "Books by one of these authors"),
        ("series", text(), "Books of one of these series"),
        (
            "publication",
            text(),
            "Issues of one of these newspapers or magazines",
        ),
        (
            "frequency",
            list(json!({ "type": "string", "enum": frequencies() })),
            "Issues of newspapers and magazines that come out this often",
        ),
        ("tag", text(), "Books with one of these tags"),
        ("language", text(), "Books in one of these languages"),
        ("publisher", text(), "Books of one of these publishers"),
        ("format", text(), "Books that have one of these formats"),
        (
            "status",
            list(json!({ "type": "string", "enum": ["unread", "reading", "read"] })),
            "Books with one of these reading statuses of the user",
        ),
        (
            "rating",
            json!({ "type": "number" }),
            "Lowest rating, up to 5: the user's own, else the average of the shared ones, else Calibre's",
        ),
        ("added_from", moment(), "Books added from this moment on"),
        ("added_before", moment(), "Books added before this moment"),
        ("published_from", day(), "Published from this day on. A week, a month or a year counts from its first day"),
        ("published_before", day(), "Published before this day"),
        ("to_check", json!({ "type": "boolean" }), "Only books and comics with doubtful values"),
        ("isbn", text(), "Books with one of these ISBNs, of 10 or 13 digits, with or without hyphens"),
        ("identifier", text(), "Books with one of these identifiers, as type:value"),
        ("sha256", text(), "Books that have one of these files, as they are or as they were before the server cleaned them"),
    ] {
        parameters.as_array_mut().unwrap().push(json!({
            "name": name, "in": "query", "schema": schema, "description": description
        }));
    }
    parameters
}

/// The parameter that chooses libraries.
pub fn libraries() -> Value {
    json!({
        "name": "library", "in": "query",
        "schema": { "type": "array", "items": { "type": "string", "format": "uuid" } },
        "description": "Only these libraries, without those that the user cannot access. All by default"
    })
}

fn catalogue() -> Value {
    json!({ "required": true, "content": { "application/json": { "schema": {
        "type": "object",
        "required": ["name", "libraries"],
        "properties": {
            "name": { "type": "string", "maxLength": 100 },
            "libraries": { "type": "array", "items": { "type": "string", "format": "uuid" } }
        }
    }}}})
}

fn display() -> Value {
    json!({
        "type": "object",
        "required": ["mode", "sort", "columns", "cover_size"],
        "properties": {
            "mode": { "type": "string", "enum": ["list", "grid", "shelves", "carousel"] },
            "sort": { "type": "string", "enum": ["title", "author", "series", "publisher", "published", "added", "pages", "rating", "status"] },
            "order": { "type": "string", "enum": ["asc", "desc"] },
            "columns": { "type": "array", "description": "Of the list, next to the title", "items": { "type": "string", "enum": ["type", "author", "series", "tags", "publisher", "published", "language", "format", "pages", "rating", "status", "added", "library"] } },
            "cover_size": { "type": "integer", "minimum": 80, "maximum": 300, "description": "Width of the covers in the grid, in pixels" },
            "inertia": { "type": "integer", "minimum": 0, "maximum": 100, "default": 50, "description": "How long the carousel goes on when it is thrown with the mouse, 0 for not at all" }
        }
    })
}

fn view() -> Value {
    json!({
        "type": "object",
        "required": ["name", "settings"],
        "properties": {
            "name": { "type": "string", "maxLength": 100 },
            "settings": {
                "type": "object",
                "required": ["mode", "sort"],
                "properties": {
                    "mode": { "type": "string", "enum": ["list", "grid", "shelves", "carousel"] },
                    "sort": { "type": "string", "enum": ["title", "author", "series", "publisher", "published", "added", "pages", "rating", "status"] },
                    "order": { "type": "string", "enum": ["asc", "desc"] },
                    "filters": {
                        "type": "object",
                        "description": "Lists: type, author, series, tag, publisher, language, format, status. Texts: rating, and the days from and to"
                    }
                }
            }
        }
    })
}

/// What an assistant writes in the address of the page that asks the person.
fn assistant_request() -> Value {
    let names = [
        "client_id",
        "redirect_uri",
        "response_type",
        "code_challenge",
        "code_challenge_method",
        "resource",
        "scope",
        "state",
    ];
    let text = |name: &str| (name.to_string(), json!({ "type": "string" }));
    let values: serde_json::Map<String, Value> = names.into_iter().map(text).collect();
    json!({ "type": "object", "properties": values })
}

/// Marks an operation that needs a session or a token.
/// What a token can be allowed to do.
fn rights() -> Value {
    json!(Right::ALL)
}

fn secured() -> Value {
    json!([{ "bearerAuth": [] }])
}

pub fn spec() -> Value {
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Internal API of Rayonne",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "That of the web interface, which can change at any time. Programs have \
                            another one, which does not: /api/v1/openapi.json. \
                            Send a session or personal API token as `Authorization: Bearer`."
        },
        "servers": [{ "url": "/api" }],
        "components": {
            "securitySchemes": {
                "bearerAuth": { "type": "http", "scheme": "bearer" }
            }
        },
        "paths": {
            "/auth/login": {
                "post": {
                    "summary": "Sign in (password, then the second factor if it is on)",
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "required": ["email", "password"],
                        "properties": {
                            "email": { "type": "string", "format": "email" },
                            "password": { "type": "string" },
                            "totp_code": { "type": "string", "description": "Needed the second time if a second factor is on: a code of the app, or a recovery code" }
                        }
                    }}}},
                    "responses": {
                        "200": obj("A session token, or { totp_required: true }"),
                        "401": obj("Wrong address or password"),
                        "429": obj("Too many attempts")
                    }
                }
            },
            "/auth/register": {
                "post": {
                    "summary": "Register (only when registration is open)",
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "required": ["email", "password"],
                        "properties": {
                            "email": { "type": "string", "format": "email" },
                            "name": { "type": "string" },
                            "password": { "type": "string", "description": "At least 8 characters" },
                            "captcha_token": { "type": "string", "description": "Needed when the captcha is on" }
                        }
                    }}}},
                    "responses": {
                        "200": obj("Account created, without rights nor libraries"),
                        "400": obj("Code email_invalid, email_taken, password_too_short, captcha_needed or captcha_refused"),
                        "403": obj("Registration is not open"),
                        "429": obj("Too many attempts")
                    }
                }
            },
            "/auth/registration": {
                "get": {
                    "summary": "Whether registration is open, and its captcha (public)",
                    "responses": { "200": obj("{ open, captcha_enabled, captcha_site_key }") }
                }
            },
            "/auth/invitations/{token}": {
                "get": {
                    "summary": "Check the token of an invitation (public)",
                    "parameters": [ { "name": "token", "in": "path", "required": true, "schema": { "type": "string" } } ],
                    "responses": { "200": obj("{ valid, email? }") }
                }
            },
            "/auth/password-links/{token}": {
                "get": {
                    "summary": "Check the token of a link that lets someone choose a password (public)",
                    "parameters": [ { "name": "token", "in": "path", "required": true, "schema": { "type": "string" } } ],
                    "responses": { "200": obj("{ valid, email? }") }
                }
            },
            "/auth/password": {
                "post": {
                    "summary": "Choose a password with such a link, once (public). Ends all the sessions of the account; the second factor stays",
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["token", "password"],
                        "properties": { "token": { "type": "string" }, "password": { "type": "string", "description": "At least 8 characters" } }
                    }}}},
                    "responses": { "200": obj("{ email }"), "400": obj("Code link_over or password_too_short") }
                }
            },
            "/auth/accept-invitation": {
                "post": {
                    "summary": "Create the account of an invitation (public)",
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "required": ["token", "name", "password"],
                        "properties": {
                            "token": { "type": "string" },
                            "name": { "type": "string" },
                            "password": { "type": "string", "description": "At least 8 characters" }
                        }
                    }}}},
                    "responses": {
                        "200": obj("Account created: the person can sign in"),
                        "400": obj("Code invitation_invalid, email_taken, name_needed or password_too_short")
                    }
                }
            },
            "/auth/logout": {
                "post": { "summary": "Close the current session", "security": secured(),
                    "responses": { "200": obj("Session closed") } }
            },
            "/auth/totp": {
                "get": { "summary": "State of the second factor (not with an API token)", "security": secured(),
                    "responses": { "200": obj("{ enabled, recovery_codes }: how many codes are left"), "403": obj("With an API token") } }
            },
            "/auth/totp/setup": {
                "post": { "summary": "Start setting up a second factor", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object",
                        "required": ["password"], "properties": { "password": { "type": "string" } } } } } },
                    "responses": { "200": obj("{ secret, otpauth_url, qr_svg }"), "400": obj("Codes wrong_password, already_on"), "403": obj("With an API token") } }
            },
            "/auth/totp/verify": {
                "post": { "summary": "Turn the second factor on with a first code", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object",
                        "required": ["code"], "properties": { "code": { "type": "string" } } } } } },
                    "responses": { "200": obj("{ recovery_codes }, given only once"), "400": obj("Code wrong_code"), "403": obj("With an API token") } }
            },
            "/auth/totp/disable": {
                "post": { "summary": "Turn the second factor off", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object",
                        "required": ["password"], "properties": { "password": { "type": "string" } } } } } },
                    "responses": { "200": obj("Off"), "400": obj("Code wrong_password"), "403": obj("With an API token") } }
            },
            "/auth/totp/recovery-codes": {
                "post": { "summary": "Replace the recovery codes", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object",
                        "required": ["password"], "properties": { "password": { "type": "string" } } } } } },
                    "responses": { "200": obj("{ recovery_codes }, given only once"), "400": obj("Code wrong_password"), "403": obj("With an API token") } }
            },
            "/admin/audit": {
                "get": { "summary": "Audit log, newest first (global admin)", "security": secured(),
                    "parameters": [
                        { "name": "before", "in": "query", "description": "Only entries older than this id", "schema": { "type": "integer" } },
                        { "name": "action", "in": "query", "description": "An action such as `book.edit`, or a family such as `book`", "schema": { "type": "string" } },
                        { "name": "outcome", "in": "query", "schema": { "type": "string", "enum": ["success", "refused", "failed"] } },
                        { "name": "q", "in": "query", "description": "Part of the name of who acted, or of what was acted upon", "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("{ entries: [{ id, at, actor, action, outcome, library, target_kind, target, details }], more, retention_days }"), "403": obj("Not an admin") } }
            },
            "/libraries/{id}/audit": {
                "get": { "summary": "Audit log of a library, newest first (library admin)", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "before", "in": "query", "description": "Only entries older than this id", "schema": { "type": "integer" } },
                        { "name": "action", "in": "query", "description": "An action such as `book.edit`, or a family such as `book`", "schema": { "type": "string" } },
                        { "name": "outcome", "in": "query", "schema": { "type": "string", "enum": ["success", "refused", "failed"] } },
                        { "name": "q", "in": "query", "description": "Part of the name of who acted, or of what was acted upon", "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("{ entries: [{ id, at, actor, action, outcome, library, target_kind, target, details }], more, retention_days }"), "403": obj("Not an admin") } }
            },
            "/me": {
                "get": { "summary": "Current user", "security": secured(),
                    "responses": { "200": obj("The profile"), "401": obj("Not signed in") } },
                "patch": { "summary": "Change the name shown to other members", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object",
                        "required": ["name"], "properties": { "name": { "type": "string", "maxLength": 100 } } } } } },
                    "responses": { "200": obj("Profile"), "400": obj("Name too long") } }
            },
            "/me/password": {
                "post": { "summary": "Change the password, after giving the current one. Ends the other sessions of the account", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object",
                        "required": ["password", "new_password"], "properties": { "password": { "type": "string" }, "new_password": { "type": "string", "description": "At least 8 characters" } } } } } },
                    "responses": { "200": obj("{ sessions_ended }"), "400": obj("Code wrong_password or password_too_short"), "403": obj("Not with an API token"), "429": obj("Too many attempts") } }
            },
            "/me/hidden": {
                "get": { "summary": "The hidden libraries of the account, for this session. While they are hidden, no answer names them", "security": secured(),
                    "responses": { "200": obj("{ minutes, seconds_left, libraries: [id] }. seconds_left is null when they are hidden, and libraries are those that are shown now. The same for those who hide nothing"), "403": obj("Not with an API token") } },
                "put": { "summary": "Choose how long they stay shown, from the next time", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["minutes"], "properties": { "minutes": { "type": "integer", "minimum": 1, "maximum": 240 } } } } } },
                    "responses": { "200": obj("As GET"), "400": obj("Code hidden_minutes"), "403": obj("Not with an API token") } }
            },
            "/me/hidden/show": {
                "post": { "summary": "Show them in this session, after giving the password of the account", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["password"], "properties": { "password": { "type": "string" } } } } } },
                    "responses": { "200": obj("As GET"), "400": obj("Code wrong_password"), "403": obj("Not with an API token"), "429": obj("Too many attempts") } }
            },
            "/me/hidden/hide": {
                "post": { "summary": "Hide them at once in this session, whatever its pages have open", "security": secured(),
                    "responses": { "200": obj("As GET"), "403": obj("Not with an API token") } }
            },
            "/me/hidden/open": {
                "post": { "summary": "Tell what a page has open, every half minute: a library that is shown stays so until the page leaves it", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["page"], "properties": { "page": { "type": "string", "format": "uuid", "description": "Made by the page when it loads" }, "library": { "type": ["string", "null"], "format": "uuid" }, "book": { "type": ["string", "null"], "format": "uuid", "description": "Instead of its library" } } } } } },
                    "responses": { "200": obj("As GET, with here: whether what is open is hidden otherwise"), "403": obj("Not with an API token") } }
            },
            "/libraries/{id}/hidden": {
                "put": { "summary": "Hide a library, for one's own account only", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("As GET /me/hidden"), "403": obj("No access, or not with an API token") } },
                "delete": { "summary": "Stop hiding a library, while it is shown", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("As GET /me/hidden"), "403": obj("No access, or not with an API token") } }
            },
            "/me/sessions/end": {
                "post": { "summary": "End the other sessions of the account", "security": secured(),
                    "responses": { "200": obj("{ sessions_ended }"), "403": obj("Not with an API token") } }
            },
            "/me/export": {
                "get": { "summary": "Export the user's own annotations, ratings and reviews", "security": secured(),
                    "description": "Covers every book the user wrote about, even in the trash or in a library they have left. Pages are counted from 1, and dates are in UTC.",
                    "parameters": [
                        { "name": "format", "in": "query", "schema": { "type": "string", "enum": ["json", "markdown"], "default": "json" } },
                        { "name": "lang", "in": "query", "description": "Language of the headings in Markdown", "schema": { "type": "string", "enum": ["en", "fr"], "default": "en" } },
                        { "name": "book", "in": "query", "description": "Only this book", "schema": { "type": "string", "format": "uuid" } }
                    ],
                    "responses": { "200": obj("{ application, version, exported_at, books: [{ title, authors, series, series_index, publisher, identifiers, ratings, annotations }] }") } }
            },
            "/libraries": {
                "get": { "summary": "Libraries that the user has access to", "security": secured(),
                    "responses": { "200": obj("The libraries") } },
                "post": { "summary": "Create a library, whose creator becomes the administrator", "security": secured(),
                    "responses": { "200": obj("Library created") } }
            },
            "/libraries/{id}/books": {
                "get": {
                    "summary": "Books of a library, filtered and sorted",
                    "security": secured(),
                    "parameters": filtered(json!([
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "q", "in": "query", "schema": { "type": "string" }, "description": "Words of the title, authors, series, tags, description or content. Without `sort`, the best matches come first" },
                        { "name": "sort", "in": "query", "schema": { "type": "string", "enum": ["title", "author", "series", "publisher", "published", "added", "pages", "rating", "status"] } },
                        { "name": "order", "in": "query", "schema": { "type": "string", "enum": ["asc", "desc"] } },
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "maximum": 200 } },
                        { "name": "offset", "in": "query", "schema": { "type": "integer" } }
                    ])),
                    "responses": { "200": obj("{ total, limit, offset, to_check, books: [{id,library_id,type,title,issue,series,series_index,has_cover,authors,formats,status,rating,to_check}] }. The first to_check is the number of those that have doubtful values"), "403": obj("No access") }
                },
                "post": {
                    "summary": "Upload a file as a new book (write access)",
                    "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "multipart/form-data": { "schema": {
                        "type": "object",
                        "required": ["file"],
                        "properties": {
                            "file": { "type": "string", "format": "binary" },
                            "format": { "type": "string", "description": "EPUB, PDF, CBZ, CBR, AZW3, AZW, MOBI or PRC; taken from the file name if missing. The content must match" }
                        }
                    }}}},
                    "responses": {
                        "200": obj("{ status: added|duplicate|restored, book_id, format, title }"),
                        "400": obj("Refused: { error, code }, with code: unsupported_format, wrong_content, damaged, archive_limits, no_images or volumes"),
                        "403": obj("Write access required")
                    }
                }
            },
            "/libraries/{id}/books/type": {
                "put": { "summary": "Change the type of several documents, among those of the filters (write access)", "security": secured(),
                    "parameters": filtered(json!([
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } }
                    ])),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["type"],
                        "properties": {
                            "type": kind(),
                            "books": { "type": "array", "maxItems": super::batches::MAX_CHOSEN, "items": { "type": "string", "format": "uuid" }, "description": "Only these ones" }
                        }
                    }}}},
                    "responses": { "200": obj("{ changed }: how many had another type"), "400": obj("Code too_many_chosen"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/books/ids": {
                "get": { "summary": "Identifiers of the books of the filters, in their order", "security": secured(),
                    "parameters": filtered(json!([
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "sort", "in": "query", "schema": { "type": "string" }, "description": "As for the list of books, like order" },
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "maximum": super::batches::MAX_CHOSEN } },
                        { "name": "offset", "in": "query", "schema": { "type": "integer" } }
                    ])),
                    "responses": { "200": obj("{ books: [id], total }"), "403": obj("No access") } },
                "post": { "summary": "Those of these books that the filters keep, in the order of sort and order", "security": secured(),
                    "parameters": filtered(json!([ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ])),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["books"], "properties": { "books": { "type": "array", "maxItems": super::batches::MAX_CHOSEN, "items": { "type": "string", "format": "uuid" } } } } } } },
                    "responses": { "200": obj("{ books: [id] }"), "400": obj("Code too_many_chosen"), "403": obj("No access") } }
            },
            "/libraries/{id}/books/trash": {
                "post": { "summary": "Move many books to the trash (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["books"], "properties": { "books": { "type": "array", "maxItems": super::batches::MAX_CHOSEN, "items": { "type": "string", "format": "uuid" } } } } } } },
                    "responses": { "200": obj("{ books: [id] }: those that were moved. The others were not in this library"), "400": obj("Code too_many_chosen"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/books/restore": {
                "post": { "summary": "Take many books out of the trash (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["books"], "properties": { "books": { "type": "array", "maxItems": super::batches::MAX_CHOSEN, "items": { "type": "string", "format": "uuid" } } } } } } },
                    "responses": { "200": obj("{ books: [id] }: those that were restored"), "400": obj("Code too_many_chosen"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/books/move": {
                "post": { "summary": "Start to move many books to another library (write access to both; a token needs the rights to edit and to add)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["books", "library"], "properties": { "books": { "type": "array", "maxItems": super::batches::MAX_CHOSEN, "items": { "type": "string", "format": "uuid" } }, "library": { "type": "string", "format": "uuid" }, "confirm": { "type": "boolean", "description": "Move them even if people would no longer see them" } } } } } },
                    "responses": { "200": obj("{ id, total }: see /moves/{id}"), "400": obj("As for one book, or code too_many_chosen"), "403": obj("Write access to both libraries required"), "429": obj("Several moves go on already") } }
            },
            "/libraries/{id}/books/shared": {
                "post": { "summary": "What several books have in common (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["books"], "properties": { "books": { "type": "array", "maxItems": super::batches::MAX_CHOSEN, "items": { "type": "string", "format": "uuid" } } } } } } },
                    "responses": { "200": obj("{ total, names: {field: [{name,books}]}, values: {field: {value} or {several: true}} }. names has the lists, by role too, with the number of books that have each name; columns are named #label, and columns describes them"), "400": obj("Code too_many_chosen"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/books/edit": {
                "post": { "summary": "Start to give the same values to many books, all of them or none (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["books", "change"], "properties": {
                        "books": { "type": "array", "maxItems": super::batches::MAX_CHOSEN, "items": { "type": "string", "format": "uuid" } },
                        "change": { "type": "object", "description": "Only what changes: type, series, number_from (of the first book, in the order of books), publisher, pubdate; authors, languages, tags, roles by role and custom by label, each one with add, remove or replace; empty: the names of what loses its value, a role, or a column as #label" }
                    } } } } },
                    "responses": { "200": obj("{ id, total }: see /edits/{id}"), "400": obj("Code value_needed, nothing_to_change or too_many_chosen"), "403": obj("Write access required"), "429": obj("Several changes go on already") } }
            },
            "/edits/{id}": {
                "get": { "summary": "How far a change of many books is, for the one who started it", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ total, done, changed, over, interrupted, error, error_book }. error tells why no book changed, and error_book the title of the one that prevented it"), "400": obj("Code edit_not_found") } }
            },
            "/edits/{id}/undo": {
                "post": { "summary": "Start to give the books their former values back, except those changed since (within a day)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ id, total }: see /edits/{id}"), "400": obj("Code edit_not_found"), "403": obj("Write access required") } }
            },
            "/moves/{id}": {
                "get": { "summary": "How far a move of many books is, for the one who started it", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ total, done, over, interrupted, moved: [id], stayed: [{id,title,why}], stayed_count, error }. moved is given once it is over; stayed has the first 100 books that could not be moved; error tells why the others were not tried"), "400": obj("Code move_not_found") } }
            },
            "/books/{id}": {
                "get": { "summary": "Details of a book", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("All its metadata. authors has the main people; roles has the names by role: writer, artist, inker, colorist, letterer, cover_artist, translator. issue tells an issue of a newspaper or a magazine: {publication,frequency,issn,number,date,edition,title_built}. completion: {state, can_undo, doubts: [{field,reason,choices}], origins, pages}, see docs/metadata.md. scan tells its pages that are only images, or null: {format,state,missing,pages,read,failed,has_text,languages}, where state is waiting, done, left, language or unavailable. last_format is the format that the user read last, or null: the book may no longer have it. offers are links to sites where it can be looked for: [{name,url}]"), "403": obj("No access") } },
                "delete": { "summary": "Permanently delete a trashed book and its files (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Deleted"), "400": obj("Not in the trash"), "403": obj("Library admin required") } },
                "patch": { "summary": "Edit metadata (write access); absent fields are kept, empty ones cleared", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "type": kind(),
                            "title": { "type": "string" },
                            "authors": { "type": "array", "items": { "type": "string" } },
                            "roles": { "type": "object", "description": "Names by role, in order. Replaces all roles. Writers and artists are added to the authors; other people without a role stay", "properties": roles(), "additionalProperties": false },
                            "series": { "type": "string" },
                            "issue": issue(),
                            "series_index": { "type": "number" },
                            "publisher": { "type": "string" },
                            "pubdate": { "type": "string", "description": "YYYY-MM-DD, YYYY-MM or YYYY: what is known. Empty when nobody knows it, which completion then respects" },
                            "date_precision": { "type": "string", "enum": ["day", "month", "year"], "description": "How much is known of a whole `pubdate`. Without it, the first day of the date that the book has changes nothing" },
                            "languages": { "type": "array", "description": "In order. Codes, as `fra`, `fr` and `fr-CA`, or names in English or in French, that are stored as ISO 639-3 codes. Others are refused, with the code book_language_unknown", "items": { "type": "string" } },
                            "tags": { "type": "array", "items": { "type": "string" } },
                            "identifiers": { "type": "array", "items": { "type": "object",
                                "properties": { "type": { "type": "string" }, "val": { "type": "string" } } } },
                            "comments": { "type": "string" },
                            "custom": { "type": "object", "description": "Values by custom column label",
                                "additionalProperties": { "type": "array", "items": { "type": "string" } } },
                            "taken": { "type": "array", "description": "The sources that gave these values, to name them", "items": { "type": "object", "required": ["source", "fields"],
                                "properties": { "source": { "type": "string" }, "url": { "type": "string" }, "fields": { "type": "array", "items": { "type": "string" } } } } }
                        }
                    }}}},
                    "responses": { "200": obj("Saved"), "400": obj("Invalid value"), "403": obj("Write access required") } }
            },
            "/books/{id}/move": {
                "post": { "summary": "Move a book to another library, with its files, its record and what its readers keep (write access to both; a token needs the rights to edit and to add)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["library"],
                        "properties": {
                            "library": { "type": "string", "format": "uuid" },
                            "confirm": { "type": "boolean", "default": false, "description": "Moves it even if other people lose access to it" }
                        } } } } },
                    "responses": {
                        "200": obj("{ id, library }"),
                        "400": obj("Nothing moved. `move_access_lost`: `params.count` people would lose access, ask again with `confirm`. `move_duplicate` or `move_in_trash`: the library has the book `params.id`. `move_column`: the custom column `params.column` has another type there. `move_columns_full`: the library would have more than `params.max` custom columns. `move_download`: you cannot download from the first library, but could from the other. `move_same_library`: it is already there"),
                        "403": obj("Write access to both libraries required") } }
            },
            "/books/{id}/trash": {
                "post": { "summary": "Move a book to the trash (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Moved"), "403": obj("Write access required") } }
            },
            "/books/{id}/restore": {
                "post": { "summary": "Take a book out of the trash (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Restored"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/names/duplicates": {
                "get": { "summary": "Names that seem to be the same, written in several ways (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("For each of authors, series, publishers and tags: { total, groups: [[{name, books}]] }"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/names/merge": {
                "post": { "summary": "Give all the books that have some names another one instead (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["field", "names", "into"],
                        "properties": {
                            "field": { "type": "string", "enum": ["authors", "series", "publishers", "tags"] },
                            "names": { "type": "array", "items": { "type": "string" } },
                            "into": { "type": "string", "description": "One of these names, or any other" }
                        }
                    }}}},
                    "responses": { "200": obj("{ books, unknown }: number of books changed, and names that the library does not have"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/names/distinct": {
                "post": { "summary": "Tell that names which look alike are not the same (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["field", "names"],
                        "properties": {
                            "field": { "type": "string", "enum": ["authors", "series", "publishers", "tags"] },
                            "names": { "type": "array", "items": { "type": "string" } }
                        }
                    }}}},
                    "responses": { "200": obj("They are no longer among the duplicates"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/batches": {
                "get": { "summary": "The latest batches, and their progress (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ ready, sources: [{id, name, server, language, languages, covers}], batches: [{id, started_by, created_at, sources, model, books, waiting, ready, failed, nothing, stopped, problem, tokens, dollars}] }"), "403": obj("Write access required") } },
                "post": { "summary": "Ask sources about many books in the background, without changing them (write access)", "security": secured(),
                    "parameters": filtered(json!([ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ])),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": batch() } } },
                    "responses": { "200": obj("{ id, books }"), "400": obj("Code batch_empty, batch_too_big or source_not_configured"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/batches/estimate": {
                "post": { "summary": "What a batch would do, and roughly cost (write access)", "security": secured(),
                    "parameters": filtered(json!([ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ])),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": batch() } } },
                    "responses": { "200": obj("{ books, queued, max, cost: {model, tokens, dollars, measured} or null, comics: {books, in_a_day} or null }"), "400": obj("Code source_not_configured"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/review": {
                "get": { "summary": "The first books that have proposals to review (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ books: [{id, title}] }"), "403": obj("Write access required") } }
            },
            "/batches/{id}": {
                "delete": { "summary": "Stop a batch, and forget what it found (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ books }"), "403": obj("Write access required") } }
            },
            "/batches/{id}/stop": {
                "post": { "summary": "Stop a batch. What it found can still be reviewed (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ books }: number of books given up"), "403": obj("Write access required") } }
            },
            "/batches/{id}/retry": {
                "post": { "summary": "Ask again about the books that failed (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ books }: number of books asked about again"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/trash": {
                "get": { "summary": "Trashed books, 200 at a time, the last ones first (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "after", "in": "query", "description": "The `next` of the former answer", "schema": { "type": "string" } } ],
                    "responses": { "200": obj("{ books, next }. `next`: where the others start, or null"), "403": obj("Write access required") } }
            },
            "/books": {
                "get": { "summary": "Books of several libraries, or of all the user's", "security": secured(),
                    "parameters": filtered(json!([
                        libraries(),
                        { "name": "q", "in": "query", "schema": { "type": "string" } },
                        { "name": "sort", "in": "query", "schema": { "type": "string", "enum": ["title", "author", "series", "publisher", "published", "added", "pages", "rating", "status"] } },
                        { "name": "order", "in": "query", "schema": { "type": "string", "enum": ["asc", "desc"] } },
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "maximum": 200 } },
                        { "name": "offset", "in": "query", "schema": { "type": "integer" } }
                    ])),
                    "responses": { "200": obj("Same as /libraries/{id}/books") } }
            },
            "/search": {
                "get": { "summary": "Search in several libraries, or in all the user's", "security": secured(),
                    "parameters": filtered(json!([
                        libraries(),
                        { "name": "q", "in": "query", "required": true, "schema": { "type": "string" } },
                        { "name": "limit", "in": "query", "schema": { "type": "integer" } }
                    ])),
                    "responses": { "200": obj("Same as /libraries/{id}/search") } }
            },
            "/books/{id}/contents": {
                "get": { "summary": "Chapters of the files of a book, and articles of an issue of a newspaper or a magazine", "security": secured(),
                    "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } }],
                    "responses": { "200": obj("{ chapters: [{format, entries: [{title,level,location}]}], articles: [{title,authors,section,page}] }. location is {page} in a PDF, {spine,href,anchor} in an EPUB, or null"), "403": obj("No access") } }
            },
            "/books/{id}/articles": {
                "put": { "summary": "Replace the articles of an issue, in their order", "security": secured(),
                    "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } }],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["articles"],
                        "properties": { "known": { "type": "array", "description": "The articles that were shown: nothing changes if others have taken their place (record_changed)" }, "articles": { "type": "array", "maxItems": 1000, "items": {
                            "type": "object", "required": ["title"], "additionalProperties": false,
                            "properties": {
                                "title": { "type": "string" },
                                "authors": { "type": "array", "items": { "type": "string" } },
                                "section": { "type": ["string", "null"] },
                                "page": { "type": ["integer", "null"], "minimum": 1, "description": "First page, in the file" }
                            }
                        } } }
                    } } } },
                    "responses": { "200": obj("{ ok }"), "400": obj("Not an issue, or an article without a title"), "403": obj("Read only") } }
            },
            "/publications": {
                "get": { "summary": "Newspapers and magazines of several libraries, or of all the user's, among the documents of the filters", "security": secured(),
                    "parameters": filtered(json!([libraries()])),
                    "responses": { "200": obj("{ publications: [{name,frequency,issn,issues}] }") } }
            },
            "/libraries/{id}/publications": {
                "get": { "summary": "Newspapers and magazines of a library, among the documents of the filters", "security": secured(),
                    "parameters": filtered(json!([{ "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } }])),
                    "responses": { "200": obj("{ publications: [{name,frequency,issn,issues}] }"), "403": obj("No access") } }
            },
            "/periods": {
                "get": { "summary": "Months when the documents of the filters were published, whatever their period. Several libraries, or all the user's", "security": secured(),
                    "parameters": filtered(json!([libraries()])),
                    "responses": { "200": obj("{ months: [{month: 'YYYY-MM', books}] }") } }
            },
            "/libraries/{id}/periods": {
                "get": { "summary": "Months when the documents of the filters were published, whatever their period", "security": secured(),
                    "parameters": filtered(json!([{ "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } }])),
                    "responses": { "200": obj("{ months: [{month: 'YYYY-MM', books}] }"), "403": obj("No access") } }
            },
            "/suggestions": {
                "get": { "summary": "Values already used in several libraries, or in all the user's", "security": secured(),
                    "parameters": [
                        libraries(),
                        { "name": "field", "in": "query", "required": true, "schema": { "type": "string", "enum": ["authors", "series", "tags", "publishers", "languages", "formats", "types", "publications"] } },
                        { "name": "q", "in": "query", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("{ values }") } }
            },
            "/catalogues": {
                "get": { "summary": "The user's catalogues: sets of libraries browsed together", "security": secured(),
                    "responses": { "200": obj("{ catalogues: [{id,name,libraries}] }, without the libraries that the user has lost access to") } },
                "post": { "summary": "Save a catalogue", "security": secured(),
                    "requestBody": catalogue(),
                    "responses": { "200": obj("{ id }"), "403": obj("No access to one of the libraries") } }
            },
            "/catalogues/{id}": {
                "put": { "summary": "Replace the name and libraries of a catalogue", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": catalogue(),
                    "responses": { "200": obj("{ id }"), "403": obj("No access to one of the libraries") } },
                "delete": { "summary": "Delete a catalogue. Its libraries stay", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ ok }") } }
            },
            "/me/display": {
                "get": { "summary": "How the user last displayed books", "security": secured(),
                    "responses": { "200": obj("{ display: {mode,sort,order,columns,cover_size,inertia} | null }") } },
                "put": { "summary": "Remember how the user displays books", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": display() }}},
                    "responses": { "200": obj("{ ok }"), "400": obj("Bad cover size") } }
            },
            "/views": {
                "get": { "summary": "The user's views: named modes, filters and sorting", "security": secured(),
                    "responses": { "200": obj("{ views: [{id,name,settings}] }") } },
                "post": { "summary": "Save a view, in place of the one with the same name", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": view() }}},
                    "responses": { "200": obj("{ id }") } }
            },
            "/views/{id}": {
                "delete": { "summary": "Delete a view", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ ok }") } }
            },
            "/languages": {
                "get": { "summary": "Languages that documents can have, with their names in English and in French, and their other codes and names", "security": secured(),
                    "responses": { "200": obj("{ languages: [{code,en,fr,also}] }") } }
            },
            "/libraries/{id}/suggestions": {
                "get": { "summary": "Values already used in a library", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "field", "in": "query", "required": true, "schema": { "type": "string", "enum": ["authors", "series", "tags", "publishers", "languages", "formats", "types", "publications"] } },
                        { "name": "q", "in": "query", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("{ values }") } }
            },
            "/books/{id}/cover": {
                "get": { "summary": "Cover", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("image/jpeg"), "404": obj("No cover") } },
                "put": { "summary": "Replace the cover with a JPEG image (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "image/jpeg": {} } },
                    "responses": { "200": obj("Saved"), "403": obj("Write access required") } }
            },
            "/books/{id}/cover/previous": {
                "post": { "summary": "Bring back the cover before this one, which can then be brought back too (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Done"), "400": obj("Code no_previous_cover"), "403": obj("Write access required") } }
            },
            "/books/{id}/covers": {
                "get": { "summary": "The images in the files of a book that can be its cover, as JPEG. Nothing is saved (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ images: [{format, places, image}] }. places has some of named (the cover that the file names), first_page (of a PDF) and first_image; image is in base64"), "403": obj("Write access required") } }
            },
            "/books/{id}/covers/address": {
                "post": { "summary": "The image at an address of a public website, as a JPEG that can replace the cover. Nothing is saved (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["address"], "properties": { "address": { "type": "string" } }
                    } } } },
                    "responses": { "200": { "description": "Image", "content": { "image/jpeg": {} } }, "400": obj("Code image_address, image_unreachable, image_too_large or image_unreadable"), "403": obj("Write access required"), "429": obj("Too many addresses") } }
            },
            "/books/{id}/formats": {
                "post": { "summary": "Add a file to a book, or replace the one it has in the same format (write access)", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "replace", "in": "query", "description": "Replace the file of the same format, which is lost", "schema": { "type": "boolean", "default": false } },
                        { "name": "elsewhere", "in": "query", "description": "Add the file even if another book of the library has it", "schema": { "type": "boolean", "default": false } }
                    ],
                    "requestBody": { "required": true, "content": { "multipart/form-data": { "schema": { "type": "object", "properties": { "file": { "type": "string", "format": "binary" } } } } } },
                    "responses": { "200": obj("{ status, format }, where status is added, replaced, or unchanged if the book has this very file"), "400": obj("Nothing changed. Code format_exists without `replace`, file_elsewhere without `elsewhere`, or what is wrong with the file"), "403": obj("Write access required"), "413": obj("File too large") } }
            },
            "/books/{id}/formats/{format}/pages": {
                "get": { "summary": "Number of pages of a comic", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "format", "in": "path", "required": true, "schema": { "type": "string", "enum": ["CBZ", "CBR"] } }
                    ],
                    "responses": { "200": obj("{ pages }"), "400": obj("Unreadable archive") } }
            },
            "/books/{id}/formats/{format}/pages/{page}": {
                "get": { "summary": "Image of a comic page, counted from 0", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "format", "in": "path", "required": true, "schema": { "type": "string", "enum": ["CBZ", "CBR"] } },
                        { "name": "page", "in": "path", "required": true, "schema": { "type": "integer", "minimum": 0 } }
                    ],
                    "responses": { "200": obj("Image"), "400": obj("Unreadable or missing page") } }
            },
            "/books/{id}/reader-settings": {
                "get": { "summary": "The user's reading mode for this book, or null", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ settings: { double_page, rtl }, type }. Without rtl, a manga is read from right to left, and the others from left to right") } },
                "put": { "summary": "Save the user's reading mode for this book", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object",
                        "required": ["double_page"],
                        "properties": { "double_page": { "type": "boolean" }, "rtl": { "type": ["boolean", "null"], "description": "From right to left. Null for the direction of the type" } } } } } },
                    "responses": { "200": obj("Saved") } }
            },
            "/books/{id}/formats/{format}": {
                "get": { "summary": "Download a format", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "format", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("The file"), "403": obj("Downloading is not allowed") } }
            },
            "/books/{id}/formats/{format}/text": {
                "get": { "summary": "Download the version of a scanned PDF whose recognised text can be selected", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "format", "in": "path", "required": true, "schema": { "type": "string", "enum": ["PDF"] } }
                    ],
                    "responses": { "200": obj("The file"), "400": obj("Code scan_copy_missing: ask for it first"), "403": obj("Downloading is not allowed") } },
                "post": { "summary": "Have this version made, in the background. `scan.copy` of the book tells when it is ready", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "format", "in": "path", "required": true, "schema": { "type": "string", "enum": ["PDF"] } }
                    ],
                    "responses": { "200": obj("{ state: waiting|ready|refused, reason: signed|protected|too_large|failed or null, size }"), "400": obj("Code scan_copy_missing: not a scan, or not read yet"), "403": obj("Downloading is not allowed") } }
            },
            "/books/{id}/formats/{format}/read": {
                "get": { "summary": "Read a format online (no download right needed)", "security": secured(),
                    "description": "Accepts `Range: bytes=first-last`. Files encrypted in one piece, stored without a recovery key before version 3 of the format, are always sent whole with status 200. `If-Match` with the `ETag` of a former answer makes sure that the file is still the same.",
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "format", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("File content"), "206": obj("Part of the content"), "403": obj("No access to the library"), "412": obj("The file was replaced"), "416": obj("After the end of the file") } }
            },
            "/books/{id}/position": {
                "get": { "summary": "Where the user stopped reading", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "format", "in": "query", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("{ position }") } },
                "put": { "summary": "Save where the user stopped reading", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "required": ["format", "position"],
                        "properties": {
                            "format": { "type": "string" },
                            "position": {},
                            "finished": { "type": "boolean", "description": "The end was reached: the book becomes read" }
                        }
                    }}}},
                    "responses": { "200": obj("Saved") } }
            },
            "/books/{id}/status": {
                "put": { "summary": "Change the user's own reading status of a book", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "required": ["status"],
                        "properties": { "status": { "type": "string", "enum": ["unread", "reading", "read"] } }
                    }}}},
                    "responses": { "200": obj("{ status }") } }
            },
            "/tokens": {
                "get": { "summary": "Personal API tokens", "security": secured(),
                    "responses": { "200": obj("{ tokens: [{id, name, assistant, created_at, last_used_at, revoked, rights, libraries, expires_at, ended, ends_soon}], sign_in }. assistant is the domain of an assistant that was connected by signing in, sign_in tells whether others can be. rights is null for full access, libraries for all of them") } },
                "post": { "summary": "Create a personal API token", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["name", "rights"], "properties": {
                            "name": { "type": "string", "maxLength": 100 },
                            "rights": { "type": "array", "minItems": 1, "items": { "type": "string", "enum": rights() } },
                            "libraries": { "type": ["array", "null"], "description": "Null for all those of the owner, later ones included", "items": { "type": "string", "format": "uuid" } },
                            "expires_at": { "type": ["string", "null"], "format": "date-time", "description": "Null for never" }
                        }
                    }}}},
                    "responses": { "200": obj("{ id, name, token }. The token is only given this once"), "400": obj("Code token_name, token_rights, token_ended or date_invalid"), "403": obj("Not a member of one of the libraries") } }
            },
            "/tokens/{id}": {
                "patch": { "summary": "Take rights or libraries away from a token, or have it end sooner", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "description": "What is missing does not change", "properties": {
                            "rights": { "type": "array", "description": "Those to keep", "items": { "type": "string", "enum": rights() } },
                            "libraries": { "type": "array", "description": "Those to keep", "items": { "type": "string", "format": "uuid" } },
                            "expires_at": { "type": "string", "format": "date-time" }
                        }
                    }}}},
                    "responses": { "200": obj("Changed"), "400": obj("Code token_limits if it would get more, token_rights, token_ended, date_invalid or token_not_found") } },
                "delete": { "summary": "Revoke a token", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Revoked") } }
            },
            "/opds": {
                "get": { "summary": "Catalogue OPDS 1.2 (navigation)", "security": secured(),
                    "responses": { "200": obj("Atom feed (OPDS)"), "401": obj("WWW-Authenticate: Basic") } }
            },
            "/opds/libraries/{id}": {
                "get": { "summary": "OPDS feed of the books of a library, 100 in a page", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "page", "in": "query", "description": "From 1. The links `next` and `previous` of the feed lead to the others", "schema": { "type": "integer" } } ],
                    "responses": { "200": obj("Atom feed (OPDS)") } }
            },
            "/admin/users": {
                "post": { "summary": "Create an account (global administrators)", "security": secured(),
                    "responses": { "200": obj("Account created"), "403": obj("Only for global administrators, and not with an API token") } }
            },
            "/admin/users/{id}": {
                "patch": {
                    "summary": "Change, deactivate or activate an account (global administrators, with a session)",
                    "security": secured(), "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "description": "What is absent does not change",
                        "properties": {
                            "name": { "type": "string" },
                            "email": { "type": "string", "format": "email" },
                            "is_global_admin": { "type": "boolean" },
                            "active": { "type": "boolean", "description": "false closes the sessions and refuses the API tokens, and deletes nothing" }
                        }
                    }}}},
                    "responses": { "200": obj("{ id }"), "400": obj("Code account_not_found, email_taken or last_global_admin") }
                },
                "delete": {
                    "summary": "Delete an account, its personal data and the libraries that nobody else administers",
                    "security": secured(), "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["confirmation"],
                        "properties": { "confirmation": { "type": "string", "description": "Given with the list of what will be deleted" } }
                    }}}},
                    "responses": { "200": obj("{ id, libraries }"), "400": obj("Code deletion_changed when the list is no longer the same, account_not_found or last_global_admin") }
                }
            },
            "/admin/users/{id}/password-link": {
                "post": {
                    "summary": "Give a link that lets someone choose a new password, and send it by email if there is an SMTP server (global administrators, with a session). It replaces the former one",
                    "security": secured(), "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["base_url"],
                        "properties": { "base_url": { "type": "string", "description": "Public address of the interface, for the link" } }
                    }}}},
                    "responses": { "200": obj("{ link, hours, email_sent }"), "400": obj("Code account_not_found or account_deactivated"), "403": obj("Not a global admin, or their own account") }
                }
            },
            "/admin/users/{id}/deletion": {
                "get": {
                    "summary": "What deleting an account would delete, and who would lose access",
                    "security": secured(), "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ libraries: [{ id, name, books, people }], unmanaged, confirmation }. `unmanaged` names the libraries that stay, but whose other administrators are all deactivated") }
                }
            },
            "/admin/invitations/{id}": {
                "delete": {
                    "summary": "Cancel an invitation: its link stops working at once (global admin)",
                    "security": secured(), "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ status }"), "400": obj("Code invitation_not_found"), "403": obj("Only for global administrators, and not with an API token") }
                }
            },
            "/admin/invitations": {
                "get": {
                    "summary": "Invitations that wait for an answer (global admin). `library` is null when the caller has no access to it. `works` is false when the author of the invitation could no longer make it",
                    "security": secured(),
                    "responses": { "200": obj("{ invitations: [{ id, email, is_global_admin, role, can_download, library, invited_by, expires_at, works }] }"), "403": obj("Only for global administrators") }
                },
                "post": {
                    "summary": "Create an invitation and, with an SMTP server, send its link by email (global admin). `email_sent` tells it",
                    "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "required": ["email", "base_url"],
                        "properties": {
                            "email": { "type": "string", "format": "email" },
                            "is_global_admin": { "type": "boolean" },
                            "library_id": { "type": "string", "format": "uuid", "description": "A library that the caller administers" },
                            "role": { "type": "string", "enum": ["read", "read_write", "admin"] },
                            "can_download": { "type": "boolean" },
                            "base_url": { "type": "string", "description": "Public address of the interface, for the link" }
                        }
                    }}}},
                    "responses": { "200": obj("{ id, email, expires_at, accept_url }"), "403": obj("Only for global administrators, who also administer the library if there is one, and not with an API token") }
                }
            },
            "/admin/settings/smtp": {
                "get": { "summary": "SMTP settings, without the password (global administrators)", "security": secured(),
                    "responses": { "200": obj("{ smtp_host, smtp_port, smtp_username, smtp_from, smtp_password_set }"), "403": obj("Only for global administrators") } },
                "put": {
                    "summary": "Change the SMTP settings (global administrators)",
                    "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "smtp_host": { "type": "string", "description": "Empty to remove it, absent to keep it" },
                            "smtp_port": { "type": "string" },
                            "smtp_username": { "type": "string" },
                            "smtp_from": { "type": "string" },
                            "smtp_password": { "type": "string", "description": "Empty to remove it. It is encrypted" }
                        }
                    }}}},
                    "responses": { "200": obj("The new settings, without the password"), "403": obj("Only for global administrators, and not with an API token") }
                }
            },
            "/admin/settings": {
                "get": { "summary": "Settings of registration (global administrators)", "security": secured(),
                    "responses": { "200": obj("{ registration_mode, captcha_enabled, captcha_site_key, captcha_verify_url, captcha_secret_set, recovery_key_set }. Without a recovery key, all the files are lost with the master key"), "403": obj("Only for global administrators") } }
            },
            "/admin/settings/registration": {
                "put": {
                    "summary": "Change the registration mode and the captcha (global administrators)",
                    "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "mode": { "type": "string", "enum": ["locked", "open"] },
                            "captcha_enabled": { "type": "boolean" },
                            "captcha_site_key": { "type": "string" },
                            "captcha_verify_url": { "type": "string" },
                            "captcha_secret": { "type": "string", "description": "Empty to remove it. It is encrypted" }
                        }
                    }}}},
                    "responses": { "200": obj("The new settings"), "403": obj("Only for global administrators, and not with an API token") }
                }
            },
            "/admin/settings/sources": {
                "get": { "summary": "Public sources of metadata (global admin)", "security": secured(),
                    "responses": { "200": obj("{ open_library, bnf, dnb, bne, grand_comics, grand_comics_token_set, grand_comics_quota: {most,hours,left} or null, zdb, wikidata, google_books, google_books_key_set }"), "403": obj("Global admin only") } },
                "put": { "summary": "Choose the public sources of metadata (global admin)", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "open_library": { "type": "boolean" },
                            "bnf": { "type": "boolean", "description": "National library of France" },
                            "dnb": { "type": "boolean", "description": "National library of Germany" },
                            "bne": { "type": "boolean", "description": "National library of Spain" },
                            "grand_comics": { "type": "boolean", "description": "Grand Comics Database, for comics" },
                            "grand_comics_token": { "type": "string", "description": "Of an account there, for more requests. Empty to delete it, absent to leave it" },
                            "zdb": { "type": "boolean", "description": "German union catalogue of periodicals (ZDB), for newspapers and magazines" },
                            "wikidata": { "type": "boolean", "description": "Wikidata, for how often newspapers and magazines come out" },
                            "google_books_key": { "type": "string", "description": "Empty to delete it, absent to leave it" }
                        }
                    }}}},
                    "responses": { "200": obj("{ open_library, bnf, dnb, bne, grand_comics, grand_comics_token_set, grand_comics_quota: {most,hours,left} or null, zdb, wikidata, google_books, google_books_key_set }"), "403": obj("Global admin only, and not with an API token") } }
            },
            "/source-modules": {
                "get": { "summary": "Names of the source modules, which are among the sources of values", "security": secured(),
                    "responses": { "200": obj("{ modules: [{id, name, attribution: {text, url} or null}] }") } }
            },
            "/admin/settings/modules": {
                "get": { "summary": "Source modules (global admin)", "security": secured(),
                    "responses": { "200": obj("{ modules: [{id, url, key_set, enabled, completes, description}] }"), "403": obj("Global admin only") } },
                "post": { "summary": "Add a source module, that is asked what it is first (global admin)", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["url"],
                        "properties": {
                            "url": { "type": "string", "description": "Its address, without /v1. It can be on a private network" },
                            "key": { "type": "string", "description": "Sent to it in Authorization, as a Bearer token" },
                            "enabled": { "type": "boolean" },
                            "completes": { "type": "boolean", "description": "Whether new books are completed with it, if its answers may be kept. false when missing" }
                        }
                    }}}},
                    "responses": { "200": obj("{ modules: [{id, url, key_set, enabled, completes, description}] }"), "400": obj("It does not answer as it should"), "403": obj("Global admin only, and not with an API token") } }
            },
            "/admin/settings/modules/test": {
                "post": { "summary": "Ask a source module what it is, without saving anything (global admin)", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["url"],
                        "properties": {
                            "url": { "type": "string" },
                            "key": { "type": "string", "description": "When missing, that of the module `id`" },
                            "id": { "type": "string", "format": "uuid", "description": "The module that is changed" }
                        }
                    }}}},
                    "responses": { "200": obj("{ id, name, types, languages, fields, may_be_kept, seconds_between_requests, attribution }"), "400": obj("It does not answer as it should"), "403": obj("Global admin only, and not with an API token") } }
            },
            "/admin/settings/modules/{id}": {
                "patch": { "summary": "Change a source module (global admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "url": { "type": "string", "description": "With another address, the key is needed again" },
                            "key": { "type": "string", "description": "Empty to delete it, absent to leave it" },
                            "enabled": { "type": "boolean" },
                            "completes": { "type": "boolean" }
                        }
                    }}}},
                    "responses": { "200": obj("{ modules: [{id, url, key_set, enabled, completes, description}] }"), "400": obj("It does not answer as it should"), "403": obj("Global admin only, and not with an API token") } },
                "delete": { "summary": "Remove a source module. What it gave to books stays (global admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ modules: [{id, url, key_set, enabled, completes, description}] }"), "403": obj("Global admin only, and not with an API token") } }
            },
            "/admin/settings/ai": {
                "get": { "summary": "Settings of the AI, without the keys (global administrators)", "security": secured(),
                    "responses": { "200": obj("{ embeddings, provider, ready, anthropic_key_set, anthropic_model, openai_url, openai_key_set, openai_model, price, limits, used, voyage_key_set, voyage_model }"), "403": obj("Only for global administrators") } },
                "put": {
                    "summary": "Change the keys and models of the AI (global administrators)",
                    "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "voyage_api_key": { "type": "string", "description": "Empty to remove it, absent to keep it" },
                            "voyage_model": { "type": "string" },
                            "anthropic_api_key": { "type": "string", "description": "Empty to remove it, absent to keep it" },
                            "anthropic_model": { "type": "string" },
                            "provider": { "type": "string", "enum": ["anthropic", "openai"], "description": "`openai` is any server with the chat completions of OpenAI" },
                            "openai_url": { "type": "string", "description": "https://api.openai.com/v1 if empty" },
                            "openai_api_key": { "type": "string", "description": "Empty to delete it, absent to leave it" },
                            "openai_model": { "type": "string" },
                            "price": { "type": ["object", "null"], "description": "Of the model in use, in US dollars for a million tokens. Null to remove it", "properties": { "input": { "type": "number" }, "output": { "type": "number" } } },
                            "limits": { "type": "object", "description": "In tokens for a calendar month (UTC). Null is no limit", "properties": { "user": { "type": ["integer", "null"] }, "server": { "type": ["integer", "null"] } } }
                        }
                    }}}},
                    "responses": { "200": obj("The new settings, without the keys"), "403": obj("Only for global administrators, and not with an API token") }
                }
            },
            "/libraries/{id}/members": {
                "get": { "summary": "Members of a library (its administrators)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ members: [{ id, email, role, can_download, active }] }"), "403": obj("Only for the administrators of the library") } },
                "post": { "summary": "Give someone access, or change it (read, read_write or admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "description": "Either `user_id`, or `email` to add an existing account that is not a member yet",
                        "required": ["role"],
                        "properties": {
                            "user_id": { "type": "string", "format": "uuid" },
                            "email": { "type": "string", "format": "email" },
                            "role": { "type": "string", "enum": ["read", "read_write", "admin"] },
                            "can_download": { "type": "boolean" }
                        }
                    }}}},
                    "responses": { "200": obj("Saved"), "400": obj("Unknown account, already a member, or last administrator"), "403": obj("Only for the administrators of the library, and not with an API token") } }
            },
            "/libraries/{id}/members/{user_id}": {
                "delete": { "summary": "Take away the access of a member (administrators of the library)", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "user_id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } }
                    ],
                    "responses": { "200": obj("Access removed"), "403": obj("Only for the administrators of the library, and not with an API token") } }
            },
            "/libraries/{id}/import": {
                "get": { "summary": "The last import of the library, in progress or over (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ import: {id,library_id,library,mine,by,source,address,folder,state,stopping,only_problems,problem,resume_at,title,books: {done,total},bytes: {done,total},left_seconds,outcome,problems,files,access,started_at,finished_at} or null }. state is running, needs_access, done, cancelled or failed. files are the first 500 that failed, once it is over"), "403": obj("Not an admin") } },
                "post": { "summary": "Import a Calibre library from Nextcloud, from WebDAV, or from RAYONNE_CALIBRE_DIR if enabled (library admin). Give { nextcloud: { ticket, remote_path } }, { webdav: { url, username, password, remote_path } } or { path }, and commit: true to start the import, which goes on in the background, rather than to get a report", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ report }, or { import } as GET gives it"), "400": obj("Codes import_running, webdav_address, webdav_unreachable, webdav_refused, webdav_no_library, webdav_too_large, webdav_busy, nextcloud_refused, nextcloud_over, folder_not_found, folder_no_library or import_failed") } }
            },
            "/libraries/{id}/import/resume": {
                "post": { "summary": "Try an import that waits again at once, give it a new access, or ask again for the files that a finished import could not have (library admin). Give {} for a folder of the server, { ticket } for Nextcloud or { username, password } for WebDAV. Only the one who started an import can give it a new access", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ import }"), "400": obj("Codes import_none, import_running, import_access_needed, import_other_source or nextcloud_over"), "403": obj("Not an admin, or not the one who started") } }
            },
            "/libraries/{id}/import/stop": {
                "post": { "summary": "Stop the import in progress (library admin). Books that are there stay", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ import }"), "400": obj("Nothing to stop: code import_none"), "403": obj("Not an admin") } }
            },
            "/imports": {
                "get": { "summary": "Imports in progress in the libraries that the user administers", "security": secured(),
                    "responses": { "200": obj("{ imports }, each as GET /libraries/{id}/import gives it") } }
            },
            "/libraries/{id}/import/nextcloud": {
                "post": { "summary": "Start the sign-in on a Nextcloud, to import from it (library admin). Give { url }", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ ticket, login }. The user agrees on the page `login`, within 20 minutes"), "400": obj("Codes webdav_address, webdav_unreachable or nextcloud_not_found"), "403": obj("Not an admin"), "429": obj("Too many sign-ins in progress") } }
            },
            "/libraries/{id}/import/nextcloud/{ticket}": {
                "get": { "summary": "Whether the user has agreed. Only for the one who started", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "ticket", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } }
                    ],
                    "responses": { "200": obj("{ granted }"), "400": obj("Codes nextcloud_refused, nextcloud_over or nextcloud_not_found") } },
                "delete": { "summary": "Give the access to Nextcloud up. An import does it by itself when it ends", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "ticket", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } }
                    ],
                    "responses": { "200": obj("{ deleted }. If false, the app password may still be in Nextcloud, for the user to delete"), "400": obj("An import is using it: code webdav_busy") } }
            },
            "/libraries/{id}/export": {
                "post": { "summary": "Prepare the download of the library, as a ZIP archive with a Calibre library (library admin)", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "with_text", "in": "query", "description": "Instead of scanned PDFs, their versions with text, if they were made", "schema": { "type": "boolean", "default": false } }
                    ],
                    "responses": { "200": obj("{ ticket, url, books, bytes }. The link works once, for five minutes"), "400": obj("Too many exports: code too_many_exports. Records too large together: code export_too_large"), "403": obj("Not an admin") } }
            },
            "/libraries/{id}/export/{ticket}": {
                "get": { "summary": "Progress of an export (library admin)", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "ticket", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("{ state: ready|running|done|failed, slow, books, total, bytes, missing_count, missing, unknown_languages }") } }
            },
            "/exports/{ticket}": {
                "get": { "summary": "Download an export. The ticket is enough, without a session",
                    "parameters": [ { "name": "ticket", "in": "path", "required": true, "schema": { "type": "string" } } ],
                    "responses": { "200": { "description": "ZIP archive", "content": { "application/zip": { "schema": { "type": "string", "format": "binary" } } } }, "400": obj("Unknown, expired or used link") } }
            },
            "/libraries/{id}/scans": {
                "get": { "summary": "Whether pages that are only images are read, and the progress (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ enabled, engine: {version,languages} or null, second: {version,pages} or null, copies: {files,size} of the PDFs with text, files, waiting, left, pages: {done,total} of the files that wait, problems: [{id,title,format,missing,failed,poor}] }. second is the slower engine that reads difficult pages again, with the number of those that wait for it; failed and poor are numbers of pages"), "403": obj("Library admin required") } },
                "put": { "summary": "Turn it on or off for new books. Off, those that wait are left as they are (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["enabled"], "properties": { "enabled": { "type": "boolean" } } } } } },
                    "responses": { "200": obj("{ enabled }"), "403": obj("Library admin required") } },
                "post": { "summary": "Read the scans among books that are already there: those of the filters, or only those of { books: [id] } (library admin)", "security": secured(),
                    "parameters": filtered(json!([ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ])),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "properties": {
                        "books": { "type": "array", "maxItems": super::batches::MAX_CHOSEN, "items": { "type": "string", "format": "uuid" } },
                        "again": { "type": "boolean", "description": "Also the pages that were already read" },
                        "second": { "type": "boolean", "description": "Only the pages that were already read, with the slower engine: the better text of each page is kept" }
                    } } } } },
                    "responses": { "200": obj("{ books }: how many files will be"), "400": obj("Code scans_empty, scans_unavailable or too_many_chosen"), "403": obj("Library admin required") } }
            },
            "/libraries/{id}/scans/stop": {
                "post": { "summary": "Leave the scans that wait. What was read stays (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ books }"), "403": obj("Library admin required") } }
            },
            "/libraries/{id}/completion": {
                "get": { "summary": "Whether new books are completed by themselves, and the progress (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ enabled, ai: {model,server,enabled,unknown,tokens,dollars,measured,left} or null, waiting, sources: [{id,name,server}], periodical_sources: [{id,name,server}], comics_in_a_day, runs: [{id,kind,started_at,books,waiting,changed,undoable,undoing}] }. The last 10 runs; kind is import or books. tokens and dollars are for a book, when the AI is asked about it"), "403": obj("Library admin required") } },
                "put": { "summary": "Turn it or its AI on or off. Off, books that wait are left as they are (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "properties": { "enabled": { "type": "boolean" }, "ai": { "type": "boolean", "description": "Whether the AI takes part" }, "unknown": { "type": "boolean", "description": "Whether it writes a summary and tags for the books that no source knows. Off at first" } } } } } },
                    "responses": { "200": obj("{ enabled, ai, unknown }"), "403": obj("Library admin required") } },
                "post": { "summary": "Complete books that are already there: those of the filters, or only those of { books: [id] } (library admin)", "security": secured(),
                    "parameters": filtered(json!([ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ])),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "properties": {
                        "books": { "type": "array", "maxItems": super::batches::MAX_CHOSEN, "items": { "type": "string", "format": "uuid" } }
                    } } } } },
                    "responses": { "200": obj("{ books }: how many will be"), "400": obj("Code completion_empty, source_not_configured or too_many_chosen"), "403": obj("Library admin required") } }
            },
            "/libraries/{id}/completion/stop": {
                "post": { "summary": "Give up the books that wait. What was done stays (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ books }"), "403": obj("Library admin required") } }
            },
            "/libraries/{id}/completion/undo": {
                "post": { "summary": "Bring back the values from before in all the books of a run, except what someone changed or confirmed since. In the background (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["run"], "properties": { "run": { "type": "string", "format": "uuid" } } } } } },
                    "responses": { "200": obj("{ books }"), "400": obj("Code undo_empty"), "403": obj("Library admin required") } }
            },
            "/libraries/{id}/books/confirm": {
                "post": { "summary": "Take the values of books to check for right: those of the filters, or only those of { books: [id] } (write access)", "security": secured(),
                    "parameters": filtered(json!([ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ])),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "properties": {
                        "books": { "type": "array", "maxItems": super::batches::MAX_CHOSEN, "items": { "type": "string", "format": "uuid" } }
                    } } } } },
                    "responses": { "200": obj("{ books }: how many were to check"), "400": obj("Code too_many_chosen"), "403": obj("Write access required") } }
            },
            "/books/{id}/confirm": {
                "post": { "summary": "Take the values of a book for right, once `changes` are made, as for PATCH /books/{id} (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "properties": { "changes": { "type": "object" }, "fields": { "type": "array", "items": { "type": "string" }, "description": "Only confirms these fields. All of them otherwise" } } } } } },
                    "responses": { "200": obj("Confirmed"), "400": obj("Invalid value"), "403": obj("Write access required") } }
            },
            "/books/{id}/completion/undo": {
                "post": { "summary": "Bring back the values from before the completion, except what someone changed or confirmed since (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Undone"), "400": obj("Code undo_empty"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/cleaning": {
                "get": { "summary": "The last cleaning of files that was started, and its progress (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ new, run: {started_by, started_at, ended_at, stopped, simulation, files, waiting, cleaned, unchanged, kept, failed, given_up, saved} or null }. `new` files wait without being asked for"), "403": obj("Library admin required") } },
                "post": { "summary": "Clean the files of the library, or only those of { books: [id] }, again if they were already (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "properties": {
                        "books": { "type": "array", "maxItems": super::batches::MAX_CHOSEN, "items": { "type": "string", "format": "uuid" } },
                        "simulation": { "type": "boolean", "default": false, "description": "Only says what would be done: the log tells it, and no file changes" }
                    } } } } },
                    "responses": { "200": obj("{ files }"), "400": obj("Code cleaning_running, cleaning_empty or too_many_chosen"), "403": obj("Library admin required") } }
            },
            "/libraries/{id}/cleaning/stop": {
                "post": { "summary": "Stop the cleaning. What was done stays (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ files }: number of files given up"), "403": obj("Library admin required") } }
            },
            "/libraries/{id}/cleaning/log": {
                "get": { "summary": "What was decided for each file the last time that it was looked at, 20 files at a time, the last ones first (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "kind", "in": "query", "schema": { "type": "string", "enum": ["kept", "removed", "merged", "images"] } },
                        { "name": "book", "in": "query", "schema": { "type": "string", "format": "uuid" } },
                        { "name": "before", "in": "query", "description": "A `number` of the log", "schema": { "type": "integer" } },
                        { "name": "after", "in": "query", "description": "The same, to follow the log: the oldest files come first", "schema": { "type": "integer" } },
                        { "name": "whole", "in": "query", "description": "All the decisions about each file, instead of the first 100", "schema": { "type": "boolean" } },
                        { "name": "simulation", "in": "query", "description": "What the last simulation says, instead of what was done", "schema": { "type": "boolean" } }
                    ],
                    "responses": { "200": obj("{ files: [{number, book_id, type, title, issue, format, at, result, detail: {difference, file}, decisions: [{code, file, to, before, after}], hidden, left_out}], more }. See docs/uploads.md"), "403": obj("Library admin required") } }
            },
            "/libraries/{id}/index": {
                "get": { "summary": "Progress and failures of the search index (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ model, dimensions, passages, error, books: {done,total}, texts: {done,total}, vectors: {done,total}, failure_count, failures: [{id,title,format,reason}] }. reason is text if it cannot be read, or meaning if the model refused a part of it") } },
                "post": { "summary": "Index again the files that failed, or everything with { all: true } (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ ok }") } }
            },
            "/libraries/{id}/search": {
                "get": { "summary": "Search by words and by meaning, with excerpts of the books. Quotes search for exact words only", "security": secured(),
                    "parameters": filtered(json!([
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "q", "in": "query", "required": true, "schema": { "type": "string" } },
                        { "name": "limit", "in": "query", "schema": { "type": "integer" } }
                    ])),
                    "responses": { "200": obj("{ results: [{id,library_id,type,title,issue,articles: [{title,authors,section,page,format}],authors,has_cover,passages: [{format,location,length,text: [{text,found}],cut_start,cut_end}]}], meaning: 'on' | 'off' | 'failed' }") } }
            },
            "/mcp": {
                "post": { "summary": "The server of AI assistants, with the Model Context Protocol: a JSON-RPC message in each request. See docs/mcp.md", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object" } } } },
                    "responses": { "200": obj("A JSON-RPC answer"), "400": obj("Code mcp_off"), "401": obj("An API token is needed"), "403": obj("Not an API token, or a page of another website"), "429": obj("Too many requests of this token") } }
            },
            "/links/{ticket}": {
                "get": { "summary": "Download the file of a link that an assistant got. The link is enough, for a few minutes",
                    "parameters": [ { "name": "ticket", "in": "path", "required": true, "schema": { "type": "string" } } ],
                    "responses": { "200": { "description": "The file", "content": { "application/octet-stream": { "schema": { "type": "string", "format": "binary" } } } }, "400": obj("Code link_over") } },
                "post": { "summary": "Send the file of a link that an assistant got. The link works once",
                    "parameters": [ { "name": "ticket", "in": "path", "required": true, "schema": { "type": "string" } } ],
                    "requestBody": { "required": true, "content": { "multipart/form-data": { "schema": { "type": "object", "required": ["file"], "properties": { "file": { "type": "string", "format": "binary" } } } } } },
                    "responses": { "200": obj("{ status, document }"), "400": obj("Code link_over") } }
            },
            "/oauth/request": {
                "post": { "summary": "Who an assistant is and what it asks for, from the values of the address that it opened. For the page that asks the person", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": assistant_request() } } },
                    "responses": { "200": obj("{ name, domain, destination, asked, rights, refused: {reason,redirect} | null }. The destination is null for an application on the computer of the person"), "400": obj("Code assistant_unknown, assistant_address or sign_in_off"), "403": obj("Not with an API token"), "429": obj("Too many requests") } }
            },
            "/oauth/decision": {
                "post": { "summary": "Connect an assistant, or refuse. Gives the address that takes the answer to it", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["request"], "properties": {
                        "request": assistant_request(),
                        "user": { "type": ["string", "null"], "format": "uuid", "description": "The account that the person saw. Refused if it is not that of the session" },
                        "given": { "type": ["object", "null"], "description": "Null to refuse", "required": ["rights"], "properties": {
                            "rights": { "type": "array", "minItems": 1, "items": { "type": "string", "enum": rights() } },
                            "libraries": { "type": ["array", "null"], "description": "Null for all those of the person, later ones included", "items": { "type": "string", "format": "uuid" } },
                            "expires_at": { "type": ["string", "null"], "format": "date-time", "description": "Null for never" }
                        } }
                    } } } } },
                    "responses": { "200": obj("{ redirect }"), "400": obj("As for the request, and code token_rights, token_ended or date_invalid"), "403": obj("Not with an API token, or not a member of one of the libraries"), "429": obj("Too many requests") } }
            },
            "/oauth/token": {
                "post": { "summary": "The token endpoint of OAuth 2.1, for assistants: a code with its PKCE proof, or a refresh token. See docs/mcp.md",
                    "requestBody": { "required": true, "content": { "application/x-www-form-urlencoded": { "schema": { "type": "object", "required": ["grant_type", "client_id"], "properties": {
                        "grant_type": { "type": "string", "enum": ["authorization_code", "refresh_token"] },
                        "client_id": { "type": "string" }, "code": { "type": "string" }, "redirect_uri": { "type": "string" },
                        "code_verifier": { "type": "string" }, "refresh_token": { "type": "string" }, "resource": { "type": "string" }
                    } } } } },
                    "responses": { "200": obj("{ access_token, token_type, expires_in, refresh_token, scope }"), "400": obj("{ error, error_description }"), "429": obj("Too many requests"), "503": obj("Assistants cannot connect at the moment") } }
            },
            "/admin/settings/mcp": {
                "get": { "summary": "Whether AI assistants can use the server (global admin)", "security": secured(),
                    "responses": { "200": obj("{ enabled, sign_in, sign_in_status: 'on' | 'off' | 'mcp_off' | 'no_address' }"), "403": obj("Global admin only") } },
                "put": { "summary": "Let AI assistants use the server, or not, and be connected by signing in (global admin)", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["enabled"], "properties": { "enabled": { "type": "boolean" }, "sign_in": { "type": "boolean", "description": "Unchanged when missing" } } } } } },
                    "responses": { "200": obj("As above"), "403": obj("Global admin only, and not with an API token") } }
            },
            "/admin/settings/absent": {
                "get": { "summary": "Recommendations of books that no library has: most of them, as a percentage; and the sites where any book can be looked for (global admin)", "security": secured(),
                    "responses": { "200": obj("{ share, shops: [{name,url,enabled,languages}], known: [the same, for sites that can be added], source }"), "403": obj("Global admin only") } },
                "put": { "summary": "Choose how many absent books are recommended, and the shops (global admin)", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "share": { "type": "integer", "minimum": 0, "maximum": 100, "description": "0 for none: sources are then not asked" },
                            "shops": { "type": "array", "items": { "type": "object", "properties": {
                                "name": { "type": "string" },
                                "url": { "type": "string", "description": "Address of a search, with {query}, {title}, {author} or {isbn}. {query} is the ISBN when it is known, or else the title and the author" },
                                "enabled": { "type": "boolean" },
                                "languages": { "type": "array", "items": { "type": "string" }, "description": "The site goes first for the books in these languages. When missing, those of a known site" } } } }
                        }
                    }}}},
                    "responses": { "200": obj("As above"), "403": obj("Global admin only, and not with an API token") } }
            },
            "/recommendations/absent": {
                "post": { "summary": "Ask public sources for books that the libraries of the user lack, for the next recommendations. Takes up to a minute", "security": secured(),
                    "responses": { "200": obj("Done"), "400": obj("A source gave no answer") } }
            },
            "/recommendations/absent/{source}/{id}/dismissal": {
                "put": { "summary": "Never recommend this absent book again to the user", "security": secured(),
                    "parameters": [ { "name": "source", "in": "path", "required": true, "schema": { "type": "string" } }, { "name": "id", "in": "path", "required": true, "schema": { "type": "string" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["title"],
                        "properties": {
                            "title": { "type": "string" },
                            "authors": { "type": "array", "items": { "type": "string" } },
                            "series": { "type": "string", "nullable": true }
                        }
                    }}}},
                    "responses": { "200": obj("Done") } },
                "delete": { "summary": "Allow this absent book to be recommended again", "security": secured(),
                    "parameters": [ { "name": "source", "in": "path", "required": true, "schema": { "type": "string" } }, { "name": "id", "in": "path", "required": true, "schema": { "type": "string" } } ],
                    "responses": { "200": obj("Done") } }
            },
            "/recommendations/covers/{source}/{cover}": {
                "get": { "summary": "Cover of an absent book", "security": secured(),
                    "parameters": [ { "name": "source", "in": "path", "required": true, "schema": { "type": "string" } }, { "name": "cover", "in": "path", "required": true, "schema": { "type": "string" } } ],
                    "responses": { "200": obj("JPEG image") } }
            },
            "/recommendations": {
                "get": { "summary": "Books that the user may like, among those that they do not know, with the reason: a book that they rated", "security": secured(),
                    "parameters": [
                        { "name": "library", "in": "query", "description": "Repeat for several libraries. All of the user's if missing", "schema": { "type": "string", "format": "uuid" } },
                        { "name": "limit", "in": "query", "schema": { "type": "integer" } }
                    ],
                    "responses": { "200": obj("{ results: [{id,library_id,type,title,authors,has_cover, reason: {kind: 'series' | 'author', name} | {kind: 'tags', names} | {kind: 'similar'}, because: {id,title,rating}}], absent: [{source,source_id,title,authors,series,cover,isbn,url,offers: [{name,url}],reason,because}], incomplete, rated, liked }") } }
            },
            "/books/{id}/dismissal": {
                "put": { "summary": "Never recommend this book again to the user", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Done") } },
                "delete": { "summary": "Allow this book to be recommended again", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Done") } }
            },
            "/books/{id}/similar": {
                "get": { "summary": "Similar books", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ results }") } }
            },
            "/books/{id}/proposals": {
                "get": { "summary": "What a batch found for this book, if it has to be reviewed (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ model, answers }: for each source, the same as the answer to POST, or {error}"), "403": obj("Write access required") } },
                "delete": { "summary": "Take this book out of those to review (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Done"), "403": obj("Write access required") } },
                "post": { "summary": "Ask a source for missing metadata, without saving anything (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object", "required": ["source", "language"],
                        "properties": {
                            "source": { "type": "string", "description": "One of the `sources` of the book: open_library, bnf, dnb, bne, grand_comics, google_books, ai, or that of a source module" },
                            "language": { "type": "string", "description": "Of the summary and tags that the AI writes, as an ISO 639 code" }
                        }
                    }}}},
                    "responses": { "200": obj("{ matched: {by_isbn,title,authors,url} or null, cover, proposals: {authors,roles,comments,tags,series,series_index,publisher,pubdate,languages,isbn} }, with only the fields that have a proposal"), "400": obj("Code source_not_configured, source_key, source_busy, source_limit, source_failed, ai_key, ai_busy, ai_refused or ai_failed"), "403": obj("Write access required") } }
            },
            "/books/{id}/proposals/covers/{source}/{cover}": {
                "get": { "summary": "A cover that a source proposed, as JPEG (write access)", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "source", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "cover", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": { "description": "Image", "content": { "image/jpeg": {} } }, "400": obj("Code source_failed or source_not_configured"), "403": obj("Write access required") } }
            },
            "/books/{id}/annotations": {
                "get": { "summary": "The user's annotations of this book, and those other members share", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ annotations, shared }") } },
                "post": { "summary": "Create an annotation (highlight or bookmark); private unless `shared` is true", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ id }") } }
            },
            "/books/{id}/appreciation": {
                "get": { "summary": "The user's ratings of this book, by criterion", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ appreciations: [{ criterion, format, rating, review, shared, updated_at }] }") } },
                "put": { "summary": "Rate one criterion, with an optional review", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object",
                        "required": ["rating"],
                        "properties": {
                            "criterion": { "type": "string", "enum": ["overall", "writing", "content", "ebook"], "default": "overall" },
                            "format": { "type": "string", "description": "The file rated; required for `ebook`, refused for the others" },
                            "rating": { "type": "integer", "minimum": 1, "maximum": 5 },
                            "review": { "type": "string" },
                            "shared": { "type": "boolean", "description": "Show it to the library; private by default, unchanged when missing" }
                        } } } } },
                    "responses": { "200": obj("Saved"), "400": obj("Invalid rating, criterion or format") } },
                "delete": { "summary": "Remove the user's rating of one criterion", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "criterion", "in": "query", "schema": { "type": "string", "default": "overall" } },
                        { "name": "format", "in": "query", "schema": { "type": "string" } } ],
                    "responses": { "200": obj("Removed") } }
            },
            "/annotations/{id}": {
                "put": { "summary": "Change one's own annotation", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object",
                        "properties": { "note": { "type": ["string", "null"] }, "color": { "type": "string" }, "shared": { "type": "boolean" } },
                        "description": "What is missing does not change. Null removes the note" } } } },
                    "responses": { "200": obj("Changed") } },
                "delete": { "summary": "Delete one's own annotation", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Deleted") } }
            },
            "/books/{id}/appreciations": {
                "get": { "summary": "Ratings shared with the library, and their averages by criterion", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ averages: [{ criterion, format, count, average }], reviews }") } }
            },
            "/health": {
                "get": { "summary": "State of the service and of its database", "responses": { "200": obj("ok") } }
            }
        }
    })
}
