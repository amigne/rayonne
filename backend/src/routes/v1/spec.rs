//! Describes the API for programs, at `/api/v1/openapi.json`. `docs/api-v1.json` is a copy
//! of it: tests compare them, and refuse a change that would break a program.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use axum::http::Method;
use serde_json::{json, Map, Value};

use super::status;
use crate::auth::rights::{access, below_api, Access, Right};
use crate::routes::openapi::{filtered, issue, kind, libraries, roles};

const BOOK: &str = "3f2b8c1e-6d0a-4a57-9a43-5f0c2d1b7e90";
const LIBRARY: &str = "a1d4c7f0-2b3e-4c5d-8e6f-7a8b9c0d1e2f";

/// Of all routes, besides those of each one.
const ERRORS: [&str; 6] = [
    "bad_request",
    "unauthorized",
    "forbidden",
    "token_right_missing",
    "too_many_requests",
    "internal",
];

static SPEC: LazyLock<Value> = LazyLock::new(build);

pub fn spec() -> Value {
    SPEC.clone()
}

/// The names of the parameters that a route takes in its address, after `?`.
pub fn parameters(method: &Method, path: &str) -> &'static BTreeSet<String> {
    type Known = BTreeMap<(String, String), BTreeSet<String>>;
    static KNOWN: LazyLock<Known> = LazyLock::new(|| {
        let mut known = Known::new();
        for (path, operations) in SPEC["paths"].as_object().unwrap() {
            for (method, operation) in operations.as_object().unwrap() {
                let given = operation["parameters"].as_array().into_iter().flatten();
                let given = given.filter(|parameter| parameter["in"] == "query");
                let names = given.filter_map(|p| p["name"].as_str().map(str::to_string));
                let path = path.replace('{', ":").replace('}', "");
                known.insert((method.to_uppercase(), path), names.collect());
            }
        }
        known
    });
    static NONE: BTreeSet<String> = BTreeSet::new();
    // As for its rights.
    let method = match *method {
        Method::HEAD => &Method::GET,
        _ => method,
    };
    let route = (method.to_string(), below_api(path).to_string());
    KNOWN.get(&route).unwrap_or(&NONE)
}

pub fn text(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

pub fn maybe(kind: &str, description: &str) -> Value {
    json!({ "type": [kind, "null"], "description": description })
}

pub fn list(items: Value, description: &str) -> Value {
    json!({ "type": "array", "items": items, "description": description })
}

pub fn id(description: &str) -> Value {
    json!({ "type": "string", "format": "uuid", "description": description })
}

pub fn reference(name: &str) -> Value {
    json!({ "$ref": format!("#/components/schemas/{name}") })
}

/// An object whose fields are all there.
pub fn object(properties: Value) -> Value {
    let names: Vec<&String> = properties.as_object().unwrap().keys().collect();
    json!({ "type": "object", "required": names, "properties": properties })
}

/// An object to send: unknown fields are refused.
pub fn input(required: &[&str], properties: Value) -> Value {
    json!({
        "type": "object", "required": required, "additionalProperties": false,
        "properties": properties,
    })
}

fn identifiers() -> Value {
    let one = json!({
        "type": "object", "required": ["type", "val"],
        "properties": { "type": text("Such as isbn, doi or asin"), "val": text("Its value") }
    });
    list(one, "One of each type")
}

fn schemas() -> Value {
    let names = || json!({ "type": "string" });
    let moment = |description: &str| json!({ "type": "string", "format": "date-time", "description": description });
    let status = || json!(["unread", "reading", "read"]);
    let mut issue_read = issue();
    issue_read
        .as_object_mut()
        .unwrap()
        .remove("additionalProperties");
    issue_read["type"] = json!(["object", "null"]);
    issue_read["description"] =
        "Of a newspaper or a magazine, whose name is `series`. Null for other documents".into();
    issue_read["required"] = json!(["number", "date", "edition", "frequency", "issn"]);
    for (name, property) in issue_read["properties"].as_object_mut().unwrap() {
        property["type"] = json!(["string", "null"]);
        if name == "frequency" {
            property["enum"] = json!([null, "daily", "weekly", "monthly", "other"]);
        }
    }
    let mut kind_changed = kind();
    kind_changed["description"] =
        "Type of the document. The values that do not suit it are kept".into();
    json!({
        "Error": {
            "type": "object", "required": ["error", "code"],
            "properties": {
                "error": text("In English, for people. It can change"),
                "code": text("Does not change. New ones may come"),
                "params": { "type": "object", "description": "Values that go with the code, such as a limit" },
            },
        },
        "Library": object(json!({
            "id": id("Of the library"),
            "name": text("As people see it"),
            "role": { "type": "string", "enum": ["read", "read_write", "admin"], "description": "Of the owner of the token. Changing books needs read_write, deleting them for good needs admin" },
            "can_download": { "type": "boolean", "description": "Whether this token gets the files of this library" },
        })),
        "File": object(json!({
            "format": text("Such as EPUB or PDF. A book has one file at most in each"),
            "name": text("Without its extension"),
            "size": { "type": "integer", "description": "In bytes" },
            "sha256": maybe("string", "Of the file as it is downloaded"),
            "original_sha256": maybe("string", "Of the file as it was added, if the server has cleaned it since"),
            "can_download": { "type": "boolean", "description": "Whether this token gets it" },
        })),
        "Book": object(json!({
            "id": id("Of the book. It never changes"),
            "library_id": id("The library that has it"),
            "version": text("Changes with the record and the files, not with `status` nor `pending`. The header `ETag` has it too"),
            "type": kind(),
            "title": text("Made from the rest for the issues that have none"),
            "title_sort": maybe("string", "The title without its article"),
            "authors": list(names(), "The main people"),
            "roles": {
                "type": "object", "properties": roles(),
                "additionalProperties": list(names(), "Names"),
                "description": "Names by role: writer, artist, inker, colorist, letterer, cover_artist, translator",
            },
            "series": maybe("string", "Or the name of the newspaper or magazine"),
            "series_index": { "type": "number", "description": "Place in the series. 1 without a series" },
            "issue": issue_read,
            "publisher": maybe("string", "Its name"),
            "pubdate": { "type": ["string", "null"], "format": "date", "description": "First day of what is known: a year counts from 1 January" },
            "date_precision": { "type": ["string", "null"], "enum": ["day", "week", "month", "year", null], "description": "How much of `pubdate` is known. The week is only for issues. Null without a date" },
            "languages": list(names(), "As ISO 639-3 codes, such as fra, the main one first"),
            "tags": list(names(), "In the order of the alphabet"),
            "identifiers": identifiers(),
            "comments": maybe("string", "The summary, in HTML"),
            "custom": {
                "type": "object", "additionalProperties": list(names(), "Values"),
                "description": "Values of the columns that came from Calibre, by label",
            },
            "has_cover": { "type": "boolean", "description": "Whether there is a cover to get" },
            "files": list(reference("File"), "One in each format"),
            "added_at": moment("When it was added to a library"),
            "changed_at": moment("When its version last changed"),
            "status": { "type": ["string", "null"], "enum": ["unread", "reading", "read", null], "description": "Of the owner of the token. Null without the right to personal data" },
            "pending": list(
                json!({ "type": "string", "enum": ["cleaning", "record", "scan", "text"] }),
                "What the server has still to do: clean the file, complete the record, recognise the text of scanned pages, or read the text for the search. Empty once all is done",
            ),
            "can_write": { "type": "boolean", "description": "Whether the owner of the token can change it" },
        })),
        "Record": input(&[], json!({
            "type": kind_changed,
            "title": text("Empty for an issue of a newspaper or a magazine: it is then made from the rest"),
            "authors": list(names(), "The main people, the first one first"),
            "roles": { "type": "object", "properties": roles(), "additionalProperties": false, "description": "Names by role. They replace those that the book has. Writers and artists are authors too" },
            "series": text("Or the name of the newspaper or magazine"),
            "series_index": { "type": "number", "description": "Place in the series" },
            "issue": issue(),
            "publisher": text("Its name"),
            "pubdate": text("YYYY-MM-DD, or only what is known: YYYY-MM or YYYY. Empty when nobody knows it: the server does not look for it any more. A whole day that is the first one of what the book has leaves its precision as it is, without `date_precision`"),
            "date_precision": { "type": "string", "enum": ["day", "month", "year"], "description": "How much is known of `pubdate`, given with it as a whole day" },
            "languages": list(names(), "As ISO 639 codes, or names in English or French. The main one first"),
            "tags": list(names(), "They replace those that the book has"),
            "identifiers": identifiers(),
            "comments": text("The summary, as text or simple HTML"),
            "custom": {
                "type": "object", "additionalProperties": list(names(), "Values"),
                "description": "Values by label, for the columns that the library has",
            },
        })),
        "Change": object(json!({
            "id": id("Of the book"),
            "library_id": id("The library where it changed"),
            "deleted": { "type": "boolean", "description": "It is not in this library any more: in the trash, deleted for good, or moved to another library" },
            "book": { "anyOf": [reference("Book"), { "type": "null" }], "description": "As it is now. Null if it is not there any more" },
        })),
        "TrashedBook": object(json!({
            "id": id("Of the book"),
            "type": kind(),
            "title": text("Its title"),
            "authors": list(names(), "The main people"),
            "deleted_at": moment("When it was moved to the trash"),
        })),
        "ReadingStatus": object(json!({ "status": { "type": "string", "enum": status(), "description": "Of the owner of the token" } })),
    })
}

fn book() -> Value {
    json!({
        "id": BOOK, "library_id": LIBRARY, "version": "64a7f2b81c3d0",
        "type": "book", "title": "Le Comte de Monte-Cristo", "title_sort": "Comte de Monte-Cristo, Le",
        "authors": ["Alexandre Dumas"], "roles": {}, "series": null, "series_index": 1.0, "issue": null,
        "publisher": "Pétion", "pubdate": "1845-01-01", "date_precision": "year", "languages": ["fra"], "tags": ["Aventure"],
        "identifiers": [{ "type": "isbn", "val": "9782070405374" }], "comments": null, "custom": {},
        "has_cover": true,
        "files": [{
            "format": "EPUB", "name": "monte-cristo", "size": 1482753,
            "sha256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
            "original_sha256": null, "can_download": true,
        }],
        "added_at": "2026-12-27T10:00:00Z", "changed_at": "2026-12-27T10:00:04Z",
        "status": "unread", "pending": [], "can_write": true,
    })
}

struct Route {
    method: &'static str,
    path: &'static str,
    summary: &'static str,
    /// What else there is to know.
    more: &'static str,
    parameters: Value,
    /// The media type, the schema and an example of what is sent.
    body: Option<(&'static str, Value, Value)>,
    answer: Reply,
    /// The codes that are its own.
    errors: &'static [&'static str],
}

enum Reply {
    Json(Value, Value),
    /// The same, with the version of the record.
    Book,
    /// A file, and whether a part of it can be asked.
    File(&'static str, bool),
}

fn page(name: &str, of: &str, example: Value) -> Reply {
    let schema = object(json!({
        "total": { "type": "integer", "description": "Books found in all" },
        "limit": { "type": "integer", "description": "Books in a page" },
        "offset": { "type": "integer", "description": "Books before this page" },
        name: list(reference(of), "Those of this page"),
    }));
    let example = json!({ "total": 1, "limit": 50, "offset": 0, name: [example] });
    Reply::Json(schema, example)
}

fn paging(most: u32, by_default: u32) -> Vec<Value> {
    let whole = |least: u32| json!({ "type": "integer", "minimum": least });
    let mut limit = whole(1);
    limit["default"] = by_default.into();
    vec![
        json!({ "name": "limit", "in": "query", "schema": limit, "description": format!("Books in a page, {most} at most") }),
        json!({ "name": "offset", "in": "query", "schema": whole(0), "description": "Books to leave out at the start" }),
    ]
}

fn json_body(schema: Value, example: Value) -> Option<(&'static str, Value, Value)> {
    Some(("application/json", schema, example))
}

fn routes() -> Vec<Route> {
    const READ: &[&str] = &["book_not_found"];
    const RECORD: &[&str] = &[
        "book_not_found",
        "too_large",
        "record_changed",
        "title_needed",
        "date_invalid",
        "book_language_unknown",
        "issue_date_invalid",
        "issue_date_unsuitable",
        "issn_invalid",
        "names_invalid",
        "name_too_long",
        "identifier_twice",
        "publication_needed",
        "frequency_unknown",
        "column_not_found",
        "column_single",
        "column_value",
    ];
    let mut choose = vec![
        json!({ "name": "q", "in": "query", "schema": { "type": "string" }, "description": "Words of the title, of the names, of the summary, of the tags, or of the text of the files" }),
        json!({ "name": "sort", "in": "query", "schema": { "type": "string", "enum": ["title", "author", "series", "publisher", "published", "added", "pages", "rating", "status"] }, "description": "By relevance when `q` is given, else by title. Books without a value come last" }),
        json!({ "name": "order", "in": "query", "schema": { "type": "string", "enum": ["asc", "desc"], "default": "asc" }, "description": "Direction of `sort`" }),
        libraries(),
    ];
    choose.extend(paging(200, 50));
    let result = |with_book: bool| {
        let mut fields = json!({
            "id": id("Of the book"),
            "error": { "anyOf": [reference("Error"), { "type": "null" }], "description": "Null if it was done" },
        });
        if with_book {
            fields["book"] = json!({ "anyOf": [reference("Book"), { "type": "null" }], "description": "As it is now. Null if there is an error" });
        }
        object(json!({ "results": list(object(fields), "In the order of the request") }))
    };
    let kept = json!({ "id": BOOK });
    let only_id = || object(json!({ "id": id("Of the book") }));
    let form = |more: Value| {
        let mut fields = json!({
            "file": { "type": "string", "contentMediaType": "application/octet-stream", "description": "With its name, whose extension tells the format" },
            "format": text("The format, if the name of the file does not tell it"),
        });
        fields
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().cloned().unwrap());
        json!({ "type": "object", "required": ["file"], "properties": fields })
    };
    vec![
        Route {
            method: "get",
            path: "/libraries",
            summary: "List the libraries",
            more: "Those that the token reaches.",
            parameters: json!([]),
            body: None,
            answer: Reply::Json(
                object(json!({ "libraries": list(reference("Library"), "By name") })),
                json!({ "libraries": [{ "id": LIBRARY, "name": "Romans", "role": "read_write", "can_download": true }] }),
            ),
            errors: &[],
        },
        Route {
            method: "post",
            path: "/libraries/{id}/books",
            summary: "Add a book",
            more: "What `record` says goes before what the file says. If the library has this file, nothing changes: the answer has the book that is there, brought back from the trash if needed. A request can then be sent again after a cut.",
            parameters: json!([]),
            body: Some((
                "multipart/form-data",
                form(json!({
                    "record": reference("Record"),
                    "cover": { "type": "string", "contentMediaType": "image/jpeg", "description": "A JPEG image, 10 MiB at most" },
                })),
                json!({ "file": "(the file)", "record": { "title": "Le Comte de Monte-Cristo", "authors": ["Alexandre Dumas"] } }),
            )),
            answer: Reply::Json(
                object(json!({
                    "status": { "type": "string", "enum": ["added", "duplicate", "restored"], "description": "duplicate and restored: the library had this file, and `record` and `cover` were not used" },
                    "book": reference("Book"),
                })),
                json!({ "status": "added", "book": book() }),
            ),
            errors: &[
                "file_needed", "file_too_large", "unsupported_format", "wrong_content", "damaged", "no_images", "volumes",
                "unsupported_archive", "archive_limits", "cover_not_jpeg", "title_needed", "date_invalid",
                "book_language_unknown", "issue_date_invalid", "issue_date_unsuitable", "issn_invalid",
                "publication_needed", "frequency_unknown", "column_not_found", "column_single", "column_value",
                "names_invalid", "name_too_long", "identifier_twice", "too_large",
            ],
        },
        Route {
            method: "get",
            path: "/libraries/{id}/trash",
            summary: "List the books in the trash",
            more: "The last one first. The owner of the token must be able to change the library.",
            parameters: json!(paging(200, 50)),
            body: None,
            answer: page("books", "TrashedBook", json!({ "id": BOOK, "type": "book", "title": "Le Comte de Monte-Cristo", "authors": ["Alexandre Dumas"], "deleted_at": "2026-12-27T10:00:00Z" })),
            errors: &[],
        },
        Route {
            method: "get",
            path: "/books",
            summary: "Find books",
            more: "A parameter given several times takes any of its values. A book must suit all the parameters.",
            parameters: filtered(json!(choose)),
            body: None,
            answer: page("books", "Book", book()),
            errors: &["search_busy", "search_too_long", "search_too_wide", "date_invalid", "too_large"],
        },
        Route {
            method: "patch",
            path: "/books",
            summary: "Change several records",
            more: "100 books and 2 MB at most. Each one is changed or not, whatever becomes of the others: the answer is 200 even if none is. A book can only be there once. Past 32 MiB of records, the answer has null instead of those that are left: read them apart.",
            parameters: json!([]),
            body: json_body(
                input(&["changes"], json!({ "changes": list(
                    input(&["id", "record"], json!({
                        "id": id("Of the book"),
                        "version": text("The one that the program read. The record is only changed if it still has it"),
                        "record": reference("Record"),
                    })),
                    "One for each book",
                ) })),
                json!({ "changes": [{ "id": BOOK, "version": "64a7f2b81c3d0", "record": { "tags": ["Aventure", "Classique"] } }] }),
            ),
            answer: Reply::Json(result(true), json!({ "results": [{ "id": BOOK, "book": book(), "error": null }] })),
            errors: &["too_large", "too_many_chosen"],
        },
        Route {
            method: "post",
            path: "/books/trash",
            summary: "Move several books to the trash",
            more: "100 books at most, each with its result: the answer is 200 even if none is moved.",
            parameters: json!([]),
            body: json_body(
                input(&["books"], json!({ "books": list(id("Of a book"), "Those to move") })),
                json!({ "books": [BOOK] }),
            ),
            answer: Reply::Json(result(false), json!({ "results": [{ "id": BOOK, "error": null }] })),
            errors: &["too_large", "too_many_chosen"],
        },
        Route {
            method: "get",
            path: "/books/{id}",
            summary: "Get a record",
            more: "",
            parameters: json!([]),
            body: None,
            answer: Reply::Book,
            errors: READ,
        },
        Route {
            method: "patch",
            path: "/books/{id}",
            summary: "Change a record",
            more: "Only the fields that are sent change. An empty text or list clears a field. With `If-Match`, the record is only changed if it still has this version.",
            parameters: json!([{ "name": "If-Match", "in": "header", "schema": { "type": "string" }, "description": "The `ETag` of the record that the program read" }]),
            body: json_body(reference("Record"), json!({ "tags": ["Aventure", "Classique"], "series": "" })),
            answer: Reply::Book,
            errors: RECORD,
        },
        Route {
            method: "delete",
            path: "/books/{id}",
            summary: "Delete a book for good",
            more: "It must be in the trash, and the owner of the token must be an administrator of the library.",
            parameters: json!([]),
            body: None,
            answer: Reply::Json(only_id(), kept.clone()),
            errors: &["book_not_found", "not_in_trash"],
        },
        Route {
            method: "get",
            path: "/books/{id}/cover",
            summary: "Get the cover",
            more: "",
            parameters: json!([]),
            body: None,
            answer: Reply::File("image/jpeg", false),
            errors: &["book_not_found", "no_cover"],
        },
        Route {
            method: "put",
            path: "/books/{id}/cover",
            summary: "Replace the cover",
            more: "The body of the request is the image itself, in JPEG, 10 MiB at most.",
            parameters: json!([]),
            body: Some(("image/jpeg", json!({ "type": "string", "contentMediaType": "image/jpeg" }), json!("(the image)"))),
            answer: Reply::Book,
            errors: &["book_not_found", "cover_not_jpeg", "too_large"],
        },
        Route {
            method: "post",
            path: "/books/{id}/formats",
            summary: "Add a file to a book, or replace one",
            more: "The record does not change. Sending the same file again changes nothing. `replace` needs the right to edit too.",
            parameters: json!([
                { "name": "replace", "in": "query", "schema": { "type": "boolean", "default": false }, "description": "Replaces the file that the book has in this format, which is lost" },
                { "name": "elsewhere", "in": "query", "schema": { "type": "boolean", "default": false }, "description": "Adds the file even if another book of the library has it" },
            ]),
            body: Some(("multipart/form-data", form(json!({})), json!({ "file": "(the file)" }))),
            answer: Reply::Json(
                object(json!({
                    "status": { "type": "string", "enum": ["added", "replaced", "unchanged"], "description": "What was done" },
                    "book": reference("Book"),
                })),
                json!({ "status": "added", "book": book() }),
            ),
            errors: &[
                "book_not_found", "file_needed", "file_too_large", "unsupported_format", "wrong_content", "damaged",
                "no_images", "volumes", "unsupported_archive", "archive_limits", "format_exists", "file_elsewhere", "too_large",
            ],
        },
        Route {
            method: "get",
            path: "/books/{id}/formats/{format}",
            summary: "Download a file",
            more: "The owner of the token must have the right to download in this library. `Range: bytes=1000-` gives the rest of a file after a cut, with `If-Range` and its `ETag` to be sure that it is the same.",
            parameters: json!([
                { "name": "Range", "in": "header", "schema": { "type": "string" }, "description": "bytes=first-last or bytes=first-. Some old files are sent whole all the same" },
                { "name": "If-Range", "in": "header", "schema": { "type": "string" }, "description": "The `ETag` of the file. If it has changed, it is sent whole" },
            ]),
            body: None,
            answer: Reply::File("application/octet-stream", true),
            errors: &["format_not_found", "download_forbidden", "file_missing"],
        },
        Route {
            method: "delete",
            path: "/books/{id}/formats/{format}",
            summary: "Delete one file of a book",
            more: "It is lost. The last file of a book cannot be deleted: move the book to the trash instead.",
            parameters: json!([]),
            body: None,
            answer: Reply::Book,
            errors: &["book_not_found", "format_not_found", "last_file"],
        },
        Route {
            method: "post",
            path: "/books/{id}/move",
            summary: "Move a book to another library",
            more: "It keeps its identifier and all that people wrote about it. The owner of the token must be able to change both libraries, and the token must have the right to add too. Moving it where it is changes nothing.",
            parameters: json!([]),
            body: json_body(
                input(&["library"], json!({
                    "library": id("Where it goes"),
                    "confirm": { "type": "boolean", "default": false, "description": "Moves it even if some people lose access to it" },
                })),
                json!({ "library": LIBRARY }),
            ),
            answer: Reply::Book,
            errors: &["book_not_found", "move_access_lost", "move_column", "move_columns_full", "move_download", "move_duplicate", "move_in_trash"],
        },
        Route {
            method: "post",
            path: "/books/{id}/trash",
            summary: "Move a book to the trash",
            more: "It can be restored. Doing it twice changes nothing.",
            parameters: json!([]),
            body: None,
            answer: Reply::Json(only_id(), kept),
            errors: READ,
        },
        Route {
            method: "post",
            path: "/books/{id}/restore",
            summary: "Take a book out of the trash",
            more: "Doing it twice changes nothing.",
            parameters: json!([]),
            body: None,
            answer: Reply::Book,
            errors: READ,
        },
        Route {
            method: "put",
            path: "/books/{id}/status",
            summary: "Tell whether a book is read",
            more: "For the owner of the token only.",
            parameters: json!([]),
            body: json_body(
                input(&["status"], json!({ "status": { "type": "string", "enum": ["unread", "reading", "read"] } })),
                json!({ "status": "read" }),
            ),
            answer: Reply::Json(reference("ReadingStatus"), json!({ "status": "read" })),
            errors: READ,
        },
        Route {
            method: "get",
            path: "/changes",
            summary: "Follow what changes",
            more: "The books added, changed or deleted since a moment, the oldest change first, each one once and as it is now. Without `since`, all the books. Go on with `next` as `since`: at once if `more` is true, later otherwise. Deleted books are told for 90 days; after that, the answer is 410 with `changes_expired`, and all the books have to be read again. A book can be told although nothing changed in it. When people lose access to a library, its books are not told as deleted.",
            parameters: json!([
                { "name": "since", "in": "query", "schema": { "type": "string" }, "description": "The `next` of the last answer, or a time in ISO 8601" },
                { "name": "limit", "in": "query", "schema": { "type": "integer", "minimum": 1, "default": 100 }, "description": "Changes in an answer, 200 at most" },
                libraries(),
            ]),
            body: None,
            answer: Reply::Json(
                object(json!({
                    "changes": list(reference("Change"), "The oldest one first"),
                    "more": { "type": "boolean", "description": "Others are waiting" },
                    "next": text("Where to go on from, for `since`. Do not count on its form"),
                })),
                json!({
                    "changes": [{ "id": BOOK, "library_id": LIBRARY, "deleted": false, "book": book() }],
                    "more": false, "next": "1798365604000000.1798365604000000.00000000000000000000000000000000",
                }),
            ),
            errors: &["changes_expired"],
        },
    ]
}

/// The answers of a route: what it gives, and its errors by status.
fn answers(route: &Route, right: Right) -> Value {
    let described = |kind: &str, schema: Value, example: Option<Value>| {
        let mut content = json!({ "schema": schema });
        if let Some(example) = example {
            content["example"] = example;
        }
        json!({ "description": "Done", "content": { kind: content } })
    };
    let header =
        |description: &str| json!({ "schema": { "type": "string" }, "description": description });
    let mut answers = Map::new();
    let done = match &route.answer {
        Reply::Json(schema, example) => {
            described("application/json", schema.clone(), Some(example.clone()))
        }
        Reply::Book => {
            let mut done = described("application/json", reference("Book"), Some(book()));
            done["headers"] =
                json!({ "ETag": header("The version of the record, for `If-Match`") });
            done
        }
        Reply::File(kind, in_parts) => {
            let bytes = json!({ "type": "string", "contentMediaType": kind });
            let mut done = described(kind, bytes, None);
            if *in_parts {
                done["headers"] = json!({
                    "ETag": header("Changes with the file"),
                    "Content-Disposition": header("With the name of the file"),
                });
                let mut part = done.clone();
                part["description"] = "The part that was asked".into();
                part["headers"] = json!({
                    "ETag": header("Changes with the file"),
                    "Content-Range": header("Which part, and the size of the file"),
                });
                answers.insert("206".to_string(), part);
                let beyond = "The file is not that long: `Content-Range` tells its size";
                answers.insert("416".to_string(), json!({ "description": beyond }));
            }
            done
        }
    };
    answers.insert("200".to_string(), done);

    let mut by_status: BTreeMap<u16, Vec<&str>> = BTreeMap::new();
    for code in ERRORS.iter().chain(route.errors) {
        let status = match *code {
            "unauthorized" => 401,
            "forbidden" | "token_right_missing" | "download_forbidden" => 403,
            "too_many_requests" | "search_busy" => 429,
            "file_too_large" | "too_large" => 413,
            "internal" => 500,
            code => status(code).as_u16(),
        };
        by_status.entry(status).or_default().push(code);
    }
    for (status, codes) in by_status {
        let mut answer = json!({
            "description": codes.iter().map(|code| format!("`{code}`")).collect::<Vec<_>>().join(", "),
            "content": { "application/json": { "schema": reference("Error"), "example": match status {
                403 => json!({ "code": "token_right_missing", "error": format!("this token does not have the right `{}`", right.name()), "params": { "right": right.name() } }),
                _ => json!({ "code": codes[0], "error": "Why, in English" }),
            } } },
        });
        if status == 429 {
            answer["headers"] = json!({ "Retry-After": header("Seconds to wait") });
        }
        answers.insert(status.to_string(), answer);
    }
    Value::Object(answers)
}

fn build() -> Value {
    let mut paths = Map::new();
    for route in routes() {
        let method: Method = route.method.to_uppercase().parse().unwrap();
        let with_colons = route.path.replace('{', ":").replace('}', "");
        let Some(Access::With(right)) = access(&method, &with_colons) else {
            unreachable!("{method} {}: programs cannot use it", route.path);
        };
        let mut parameters = route.parameters.clone();
        for (name, schema, description) in [
            (
                "id",
                json!({ "type": "string", "format": "uuid" }),
                if route.path.starts_with("/libraries") {
                    "Of the library"
                } else {
                    "Of the book"
                },
            ),
            (
                "format",
                json!({ "type": "string" }),
                "Such as EPUB, in any case",
            ),
        ] {
            if route.path.contains(&format!("{{{name}}}")) {
                parameters.as_array_mut().unwrap().push(json!({
                    "name": name, "in": "path", "required": true, "schema": schema, "description": description,
                }));
            }
        }
        let description = format!("{} Needs the right `{}`.", route.more, right.name());
        let mut operation = json!({
            "summary": route.summary,
            "operationId": operation_id(&route),
            "description": description.trim(),
            "x-right": right.name(),
            "security": [{ "token": [] }],
            "parameters": parameters,
            "responses": answers(&route, right),
        });
        if let Some((kind, schema, example)) = route.body {
            operation["requestBody"] = json!({
                "required": true, "content": { kind: { "schema": schema, "example": example } },
            });
        }
        let path = paths.entry(route.path).or_insert_with(|| json!({}));
        path[route.method] = operation;
    }
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Rayonne API for programs",
            "version": "1",
            "description": "Adds, finds, reads, changes, downloads and deletes the documents of libraries. \
                            `docs/api.md` is its guide: it also says what may change without a new version. \
                            Programs must ignore the fields that they do not know in answers.",
        },
        "servers": [{ "url": "/api/v1" }],
        "components": {
            "securitySchemes": {
                "token": { "type": "http", "scheme": "bearer", "description": "An API token, made in the settings of an account" },
            },
            "schemas": schemas(),
        },
        "paths": paths,
    })
}

/// A name for the functions of a program made from this description.
fn operation_id(route: &Route) -> String {
    let words = route.summary.split(|c: char| !c.is_alphanumeric());
    let words = words.filter(|word| !matches!(*word, "" | "a" | "the" | "of" | "is"));
    let words: Vec<String> = words.map(str::to_lowercase).collect();
    words.join("_")
}
