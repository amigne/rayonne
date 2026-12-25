//! Squelette OpenAPI 3.1 : spécification servie à `/api/openapi.json`
//! et documentation interactive (Redoc) à `/api/docs`.

use axum::response::Html;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use super::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/openapi.json", get(openapi_json))
        .route("/docs", get(openapi_docs))
}

async fn openapi_docs() -> Html<&'static str> {
    Html(
        r#"<!doctype html>
<html lang="fr">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>API Rayonne — documentation</title>
  </head>
  <body>
    <redoc spec-url="/api/openapi.json"></redoc>
    <script src="https://cdn.redoc.ly/redoc/latest/bundles/redoc.standalone.js"></script>
  </body>
</html>"#,
    )
}

async fn openapi_json() -> Json<Value> {
    Json(with_errors(spec()))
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

fn obj(description: &str) -> Value {
    json!({ "description": description })
}

/// What to ask about many books. The parameters choose among those of the library.
fn batch() -> Value {
    json!({
        "type": "object", "required": ["sources", "language"],
        "properties": {
            "sources": { "type": "array", "items": { "type": "string", "enum": ["open_library", "ai"] } },
            "language": { "type": "string", "description": "Of the summary and tags that the AI writes, as an ISO 639 code" },
            "lacking": { "type": "string", "enum": ["authors", "comments", "cover", "isbn", "languages", "pubdate", "publisher", "tags"], "description": "Only books without it" },
            "books": { "type": "array", "items": { "type": "string", "format": "uuid" }, "description": "Only these books" }
        }
    })
}

/// Adds the parameters that choose books.
fn filtered(mut parameters: Value) -> Value {
    let list = |values: Value| json!({ "type": "array", "items": values });
    let text = || list(json!({ "type": "string" }));
    let moment = || json!({ "type": "string", "format": "date-time" });
    for (name, schema, description) in [
        ("author", text(), "Books by one of these authors"),
        ("series", text(), "Books of one of these series"),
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
    ] {
        parameters.as_array_mut().unwrap().push(json!({
            "name": name, "in": "query", "schema": schema, "description": description
        }));
    }
    parameters
}

/// The parameter that chooses libraries.
fn libraries() -> Value {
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
            "columns": { "type": "array", "description": "Of the list, next to the title", "items": { "type": "string", "enum": ["author", "series", "tags", "publisher", "published", "language", "format", "pages", "rating", "status", "added", "library"] } },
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
                        "description": "Lists: author, series, tag, publisher, language, format, status. Texts: rating, and the days from and to"
                    }
                }
            }
        }
    })
}

/// Référence un schéma de sécurité Bearer sur une opération.
fn secured() -> Value {
    json!([{ "bearerAuth": [] }])
}

pub fn spec() -> Value {
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "API Rayonne",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Gestionnaire de bibliothèques d'ebooks multi-utilisateur, chiffré. \
                            Authentification par jeton Bearer (session ou jeton personnel)."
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
                    "summary": "Connexion (mot de passe, puis TOTP si activé)",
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
                        "200": obj("Jeton de session, ou { totp_required: true }"),
                        "401": obj("Identifiants invalides"),
                        "429": obj("Trop de tentatives")
                    }
                }
            },
            "/auth/register": {
                "post": {
                    "summary": "Inscription libre (si le mode est ouvert ; verrouillé par défaut)",
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "required": ["email", "password"],
                        "properties": {
                            "email": { "type": "string", "format": "email" },
                            "name": { "type": "string" },
                            "password": { "type": "string", "description": "8 caractères minimum" },
                            "captcha_token": { "type": "string", "description": "Requis si le captcha est activé" }
                        }
                    }}}},
                    "responses": {
                        "200": obj("Compte créé (non-admin, sans bibliothèque)"),
                        "400": obj("E-mail invalide/déjà utilisé, mot de passe trop court, ou captcha invalide"),
                        "403": obj("Inscription libre fermée"),
                        "429": obj("Trop de tentatives")
                    }
                }
            },
            "/auth/registration": {
                "get": {
                    "summary": "État public d'inscription (mode ouvert, captcha, clé publique)",
                    "responses": { "200": obj("{ open, captcha_enabled, captcha_site_key }") }
                }
            },
            "/auth/invitations/{token}": {
                "get": {
                    "summary": "Valider un jeton d'invitation (public)",
                    "parameters": [ { "name": "token", "in": "path", "required": true, "schema": { "type": "string" } } ],
                    "responses": { "200": obj("{ valid, email? }") }
                }
            },
            "/auth/accept-invitation": {
                "post": {
                    "summary": "Finaliser un compte depuis une invitation (public)",
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "required": ["token", "name", "password"],
                        "properties": {
                            "token": { "type": "string" },
                            "name": { "type": "string" },
                            "password": { "type": "string", "description": "8 caractères minimum" }
                        }
                    }}}},
                    "responses": {
                        "200": obj("Compte créé ; l'utilisateur peut se connecter"),
                        "400": obj("Invitation invalide/expirée, e-mail déjà utilisé, ou données invalides")
                    }
                }
            },
            "/auth/logout": {
                "post": { "summary": "Révoque la session courante", "security": secured(),
                    "responses": { "200": obj("Session révoquée") } }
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
                "get": { "summary": "Utilisateur courant", "security": secured(),
                    "responses": { "200": obj("Profil"), "401": obj("Non authentifié") } },
                "patch": { "summary": "Change the name shown to other members", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object",
                        "required": ["name"], "properties": { "name": { "type": "string", "maxLength": 100 } } } } } },
                    "responses": { "200": obj("Profile"), "400": obj("Name too long") } }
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
                "get": { "summary": "Bibliothèques accessibles", "security": secured(),
                    "responses": { "200": obj("Liste des bibliothèques") } },
                "post": { "summary": "Créer une bibliothèque (le créateur en devient l'admin)", "security": secured(),
                    "responses": { "200": obj("Bibliothèque créée") } }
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
                    "responses": { "200": obj("{ total, limit, offset, books: [{id,library_id,title,series,series_index,has_cover,authors,formats,status,rating}] }"), "403": obj("Accès refusé") }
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
                            "format": { "type": "string", "description": "EPUB, PDF, CBZ or CBR; taken from the file name if missing. The content must match" }
                        }
                    }}}},
                    "responses": {
                        "200": obj("{ status: added|duplicate|restored, book_id, format, title }"),
                        "400": obj("Refused: { error, code }, with code: unsupported_format, wrong_content, damaged, archive_limits, no_images or volumes"),
                        "403": obj("Write access required")
                    }
                }
            },
            "/books/{id}": {
                "get": { "summary": "Détail d'un livre", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Métadonnées complètes"), "403": obj("Accès refusé") } },
                "delete": { "summary": "Permanently delete a trashed book and its files (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Deleted"), "400": obj("Not in the trash"), "403": obj("Library admin required") } },
                "patch": { "summary": "Edit metadata (write access); absent fields are kept, empty ones cleared", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "title": { "type": "string" },
                            "authors": { "type": "array", "items": { "type": "string" } },
                            "series": { "type": "string" },
                            "series_index": { "type": "number" },
                            "publisher": { "type": "string" },
                            "pubdate": { "type": "string", "format": "date" },
                            "languages": { "type": "array", "items": { "type": "string" } },
                            "tags": { "type": "array", "items": { "type": "string" } },
                            "identifiers": { "type": "array", "items": { "type": "object",
                                "properties": { "type": { "type": "string" }, "val": { "type": "string" } } } },
                            "comments": { "type": "string" },
                            "custom": { "type": "object", "description": "Values by custom column label",
                                "additionalProperties": { "type": "array", "items": { "type": "string" } } }
                        }
                    }}}},
                    "responses": { "200": obj("Saved"), "400": obj("Invalid value"), "403": obj("Write access required") } }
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
                    "responses": { "200": obj("{ books }: number of books changed"), "403": obj("Write access required") } }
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
                    "responses": { "200": obj("{ ready, sources: [{id, name, server}], batches: [{id, started_by, created_at, sources, model, books, waiting, ready, failed, nothing, stopped, problem, tokens, dollars}] }"), "403": obj("Write access required") } },
                "post": { "summary": "Ask sources about many books in the background, without changing them (write access)", "security": secured(),
                    "parameters": filtered(json!([ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ])),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": batch() } } },
                    "responses": { "200": obj("{ id, books }"), "400": obj("Code batch_empty, batch_too_big or source_not_configured"), "403": obj("Write access required") } }
            },
            "/libraries/{id}/batches/estimate": {
                "post": { "summary": "What a batch would do, and roughly cost (write access)", "security": secured(),
                    "parameters": filtered(json!([ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ])),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": batch() } } },
                    "responses": { "200": obj("{ books, queued, max, cost: {model, tokens, dollars, measured} or null }"), "400": obj("Code source_not_configured"), "403": obj("Write access required") } }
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
                "get": { "summary": "Trashed books (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ books }"), "403": obj("Write access required") } }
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
            "/suggestions": {
                "get": { "summary": "Values already used in several libraries, or in all the user's", "security": secured(),
                    "parameters": [
                        libraries(),
                        { "name": "field", "in": "query", "required": true, "schema": { "type": "string", "enum": ["authors", "series", "tags", "publishers", "languages", "formats"] } },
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
            "/libraries/{id}/suggestions": {
                "get": { "summary": "Values already used in a library", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "field", "in": "query", "required": true, "schema": { "type": "string", "enum": ["authors", "series", "tags", "publishers", "languages", "formats"] } },
                        { "name": "q", "in": "query", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("{ values }") } }
            },
            "/books/{id}/cover": {
                "get": { "summary": "Couverture (image déchiffrée)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("image/jpeg"), "404": obj("Pas de couverture") } },
                "put": { "summary": "Replace the cover with a JPEG image (write access)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "image/jpeg": {} } },
                    "responses": { "200": obj("Saved"), "403": obj("Write access required") } }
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
                    "responses": { "200": obj("{ settings: { double_page, rtl } }") } },
                "put": { "summary": "Save the user's reading mode for this book", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object",
                        "required": ["double_page", "rtl"],
                        "properties": { "double_page": { "type": "boolean" }, "rtl": { "type": "boolean" } } } } } },
                    "responses": { "200": obj("Saved") } }
            },
            "/books/{id}/formats/{format}": {
                "get": { "summary": "Télécharger un format (déchiffré)", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "format", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("Flux du fichier"), "403": obj("Téléchargement non autorisé") } }
            },
            "/books/{id}/formats/{format}/read": {
                "get": { "summary": "Read a format online (no download right needed)", "security": secured(),
                    "description": "Accepts `Range: bytes=first-last`. Files encrypted in one piece, stored without a recovery key, are always sent whole with status 200. `If-Match` with the `ETag` of a former answer makes sure that the file is still the same.",
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "format", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("File content"), "206": obj("Part of the content"), "403": obj("No access to the library"), "412": obj("The file was replaced"), "416": obj("After the end of the file") } }
            },
            "/books/{id}/position": {
                "get": { "summary": "Position de lecture", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "format", "in": "query", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("{ position }") } },
                "put": { "summary": "Enregistrer la position de lecture", "security": secured(),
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
                    "responses": { "200": obj("Enregistré") } }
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
                "get": { "summary": "Jetons personnels", "security": secured(),
                    "responses": { "200": obj("Liste (sans la valeur en clair)") } },
                "post": { "summary": "Créer un jeton personnel", "security": secured(),
                    "responses": { "200": obj("Jeton en clair, renvoyé une seule fois") } }
            },
            "/tokens/{id}": {
                "delete": { "summary": "Révoquer un jeton", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Révoqué") } }
            },
            "/opds": {
                "get": { "summary": "Catalogue OPDS 1.2 (navigation)", "security": secured(),
                    "responses": { "200": obj("Flux Atom OPDS"), "401": obj("WWW-Authenticate: Basic") } }
            },
            "/opds/libraries/{id}": {
                "get": { "summary": "Flux OPDS d'acquisition d'une bibliothèque", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Flux Atom OPDS") } }
            },
            "/admin/users": {
                "post": { "summary": "Créer un utilisateur (admin global)", "security": secured(),
                    "responses": { "200": obj("Utilisateur créé"), "403": obj("Réservé à l'admin global") } }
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
            "/admin/users/{id}/deletion": {
                "get": {
                    "summary": "What deleting an account would delete, and who would lose access",
                    "security": secured(), "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ libraries: [{ id, name, books, people }], confirmation }") }
                }
            },
            "/admin/invitations": {
                "post": {
                    "summary": "Créer une invitation et envoyer le lien par e-mail (admin global)",
                    "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "required": ["email", "base_url"],
                        "properties": {
                            "email": { "type": "string", "format": "email" },
                            "is_global_admin": { "type": "boolean" },
                            "library_id": { "type": "string", "format": "uuid" },
                            "role": { "type": "string", "enum": ["read", "read_write", "admin"] },
                            "can_download": { "type": "boolean" },
                            "base_url": { "type": "string", "description": "Origine publique pour le lien d'acceptation" }
                        }
                    }}}},
                    "responses": { "200": obj("{ id, email, expires_at, accept_url }"), "403": obj("Réservé à l'admin global") }
                }
            },
            "/admin/settings/smtp": {
                "get": { "summary": "Configuration SMTP (admin global ; mot de passe jamais renvoyé)", "security": secured(),
                    "responses": { "200": obj("{ smtp_host, smtp_port, smtp_username, smtp_from, smtp_password_set }"), "403": obj("Réservé à l'admin global") } },
                "put": {
                    "summary": "Définir la configuration SMTP (admin global)",
                    "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "smtp_host": { "type": "string", "description": "Vide pour effacer ; absent pour laisser inchangé" },
                            "smtp_port": { "type": "string" },
                            "smtp_username": { "type": "string" },
                            "smtp_from": { "type": "string" },
                            "smtp_password": { "type": "string", "description": "Vide pour effacer ; chiffré au repos" }
                        }
                    }}}},
                    "responses": { "200": obj("Configuration mise à jour (mot de passe jamais renvoyé)"), "403": obj("Réservé à l'admin global") }
                }
            },
            "/admin/settings": {
                "get": { "summary": "Réglages d'inscription (admin global)", "security": secured(),
                    "responses": { "200": obj("{ registration_mode, captcha_enabled, captcha_site_key, captcha_verify_url, captcha_secret_set }"), "403": obj("Réservé à l'admin global") } }
            },
            "/admin/settings/registration": {
                "put": {
                    "summary": "Configurer le mode d'inscription et le captcha (admin global)",
                    "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "mode": { "type": "string", "enum": ["locked", "open"] },
                            "captcha_enabled": { "type": "boolean" },
                            "captcha_site_key": { "type": "string" },
                            "captcha_verify_url": { "type": "string" },
                            "captcha_secret": { "type": "string", "description": "Vide pour effacer ; chiffré au repos" }
                        }
                    }}}},
                    "responses": { "200": obj("Réglages mis à jour"), "403": obj("Réservé à l'admin global") }
                }
            },
            "/admin/settings/sources": {
                "get": { "summary": "Public sources of metadata (global admin)", "security": secured(),
                    "responses": { "200": obj("{ open_library, google_books, google_books_key_set }"), "403": obj("Global admin only") } },
                "put": { "summary": "Choose the public sources of metadata (global admin)", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "open_library": { "type": "boolean" },
                            "google_books_key": { "type": "string", "description": "Empty to delete it, absent to leave it" }
                        }
                    }}}},
                    "responses": { "200": obj("{ open_library, google_books, google_books_key_set }"), "403": obj("Global admin only") } }
            },
            "/admin/settings/ai": {
                "get": { "summary": "État des crédentials IA (admin global ; clés jamais renvoyées)", "security": secured(),
                    "responses": { "200": obj("{ embeddings, provider, ready, anthropic_key_set, anthropic_model, openai_url, openai_key_set, openai_model, price, voyage_key_set, voyage_model }"), "403": obj("Réservé à l'admin global") } },
                "put": {
                    "summary": "Définir/faire tourner les crédentials IA (admin global)",
                    "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "voyage_api_key": { "type": "string", "description": "Vide pour effacer ; absent pour laisser inchangé" },
                            "voyage_model": { "type": "string" },
                            "anthropic_api_key": { "type": "string", "description": "Vide pour effacer ; absent pour laisser inchangé" },
                            "anthropic_model": { "type": "string" },
                            "provider": { "type": "string", "enum": ["anthropic", "openai"], "description": "`openai` is any server with the chat completions of OpenAI" },
                            "openai_url": { "type": "string", "description": "https://api.openai.com/v1 if empty" },
                            "openai_api_key": { "type": "string", "description": "Empty to delete it, absent to leave it" },
                            "openai_model": { "type": "string" },
                            "price": { "type": "object", "description": "Of the model in use, in US dollars for a million tokens", "properties": { "input": { "type": "number" }, "output": { "type": "number" } } }
                        }
                    }}}},
                    "responses": { "200": obj("État mis à jour (clés jamais renvoyées en clair)"), "403": obj("Réservé à l'admin global") }
                }
            },
            "/libraries/{id}/members": {
                "get": { "summary": "Membres d'une bibliothèque (admin de la bibliothèque)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ members }"), "403": obj("Réservé à l'admin de la bibliothèque") } },
                "post": { "summary": "Partager / mettre à jour l'accès d'un membre (read|read_write|admin)", "security": secured(),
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
                    "responses": { "200": obj("Membre enregistré"), "400": obj("Unknown account, already a member, or last administrator"), "403": obj("Réservé à l'admin de la bibliothèque") } }
            },
            "/libraries/{id}/members/{user_id}": {
                "delete": { "summary": "Retirer l'accès d'un membre (admin de la bibliothèque)", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "user_id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } }
                    ],
                    "responses": { "200": obj("Accès retiré"), "403": obj("Réservé à l'admin de la bibliothèque") } }
            },
            "/libraries/{id}/import": {
                "post": { "summary": "Import a Calibre library from WebDAV, or from RAYONNE_CALIBRE_DIR if enabled (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("Rapport (dry-run) ou bilan d'import") } }
            },
            "/libraries/{id}/export": {
                "post": { "summary": "Prepare the download of the library, as a ZIP archive with a Calibre library (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ ticket, url, books, bytes }. The link works once, for five minutes"), "400": obj("Too many exports: code too_many_exports"), "403": obj("Not an admin") } }
            },
            "/libraries/{id}/export/{ticket}": {
                "get": { "summary": "Progress of an export (library admin)", "security": secured(),
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } },
                        { "name": "ticket", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": obj("{ state: ready|running|done|failed, books, total, bytes, missing_count, missing }") } }
            },
            "/exports/{ticket}": {
                "get": { "summary": "Download an export. The ticket is enough, without a session",
                    "parameters": [ { "name": "ticket", "in": "path", "required": true, "schema": { "type": "string" } } ],
                    "responses": { "200": { "description": "ZIP archive", "content": { "application/zip": { "schema": { "type": "string", "format": "binary" } } } }, "400": obj("Unknown, expired or used link") } }
            },
            "/libraries/{id}/index": {
                "get": { "summary": "Progress and failures of the search index (library admin)", "security": secured(),
                    "parameters": [ { "name": "id", "in": "path", "required": true, "schema": { "type": "string", "format": "uuid" } } ],
                    "responses": { "200": obj("{ model, dimensions, passages, error, books: {done,total}, texts: {done,total}, vectors: {done,total}, failure_count, failures: [{id,title,format,error}] }") } },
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
                    "responses": { "200": obj("{ results: [{id,library_id,title,authors,has_cover,passages: [{format,location,length,text: [{text,found}],cut_start,cut_end}]}], meaning: 'on' | 'off' | 'failed' }") } }
            },
            "/admin/settings/absent": {
                "get": { "summary": "Recommendations of books that no library has: most of them, as a percentage, and where to find them (global admin)", "security": secured(),
                    "responses": { "200": obj("{ share, shops: [{name,url,enabled}], source }"), "403": obj("Global admin only") } },
                "put": { "summary": "Choose how many absent books are recommended, and the shops (global admin)", "security": secured(),
                    "requestBody": { "required": true, "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "share": { "type": "integer", "minimum": 0, "maximum": 100, "description": "0 for none: sources are then not asked" },
                            "shops": { "type": "array", "items": { "type": "object", "properties": {
                                "name": { "type": "string" },
                                "url": { "type": "string", "description": "Address of a search, with {query}, {title}, {author} or {isbn}" },
                                "enabled": { "type": "boolean" } } } }
                        }
                    }}}},
                    "responses": { "200": obj("{ share, shops, source }"), "403": obj("Global admin only") } }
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
                    "responses": { "200": obj("{ results: [{id,library_id,title,authors,has_cover, reason: {kind: 'series' | 'author', name} | {kind: 'tags', names} | {kind: 'similar'}, because: {id,title,rating}}], absent: [{source,source_id,title,authors,series,cover,isbn,url,offers: [{name,url}],reason,because}], incomplete, rated, liked }") } }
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
                "get": { "summary": "Livres similaires (plus proches voisins)", "security": secured(),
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
                            "source": { "type": "string", "enum": ["open_library", "google_books", "ai"], "description": "One of the `sources` of the book" },
                            "language": { "type": "string", "description": "Of the summary and tags that the AI writes, as an ISO 639 code" }
                        }
                    }}}},
                    "responses": { "200": obj("{ matched: {by_isbn,title,authors,url} or null, cover, proposals: {authors,comments,tags,series,series_index,publisher,pubdate,languages,isbn} }, with only the fields that have a proposal"), "400": obj("Code source_not_configured, source_key, source_busy, source_failed, ai_key, ai_busy, ai_refused or ai_failed"), "403": obj("Write access required") } }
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
                        "properties": { "note": { "type": "string" }, "color": { "type": "string" }, "shared": { "type": "boolean" } } } } } },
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
                "get": { "summary": "État du service et de la base", "responses": { "200": obj("ok") } }
            }
        }
    })
}
