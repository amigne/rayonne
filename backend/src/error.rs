use axum::body::Body;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

/// An error of the application, answered in JSON.
///
/// Answers have a `code` that does not change, for interfaces to translate, and an
/// `error` in English, for programs and people who write them. [`CODES`] lists the
/// codes, and the interface has a text for each.
#[derive(Debug)]
pub enum AppError {
    /// No session, or it is over.
    Unauthorized,
    /// At sign-in. Does not tell what is wrong.
    WrongCredentials,
    Forbidden,
    /// Of an API token, by its name.
    MissingRight(&'static str),
    TooManyRequests,
    /// Too many searches run already.
    SearchBusy,
    /// An API token made too many requests, and has to wait for these seconds.
    TooFast(u64),
    /// Reading the book is allowed, but not taking its files away.
    NoDownload,
    /// With the size that is accepted, in bytes.
    FileTooLarge(usize),
    /// The answer would be.
    TooLarge(&'static str),
    /// Something that cannot be done as it was asked.
    Rejected(&'static str, String),
    /// Same, with values for the translated text.
    RejectedWith(&'static str, String, Value),
    Database(sqlx::Error),
    Internal(String),
}

/// Every `code` of the API.
pub const CODES: &[&str] = &[
    "account_deactivated",
    "account_not_found",
    "address_invalid",
    "ai_busy",
    "ai_failed",
    "ai_key",
    "ai_limit",
    "ai_refused",
    "already_member",
    "already_on",
    "annotation_not_found",
    "archive_limits",
    "article_title_needed",
    "articles_invalid",
    "articles_unsuitable",
    "assistant_address",
    "assistant_unknown",
    "bad_request",
    "batch_empty",
    "batch_not_found",
    "batch_too_big",
    "book_language_unknown",
    "book_not_found",
    "captcha_keys",
    "captcha_needed",
    "captcha_refused",
    "catalogue_not_found",
    "changes_expired",
    "chapter_not_found",
    "cleaning_empty",
    "cleaning_running",
    "column_not_found",
    "column_single",
    "column_value",
    "completion_empty",
    "cover_not_jpeg",
    "damaged",
    "date_invalid",
    "deletion_changed",
    "display_invalid",
    "download_forbidden",
    "edit_not_found",
    "edit_too_long",
    "email_invalid",
    "email_taken",
    "encrypted",
    "export_expired",
    "export_too_large",
    "field_unknown",
    "file_elsewhere",
    "file_missing",
    "file_needed",
    "file_protected",
    "file_too_large",
    "folder_no_library",
    "folder_not_found",
    "forbidden",
    "format_exists",
    "format_needed",
    "format_not_found",
    "frequency_unknown",
    "hidden_minutes",
    "identifier_twice",
    "image_address",
    "image_too_large",
    "image_unreachable",
    "image_unreadable",
    "import_access_needed",
    "import_failed",
    "import_none",
    "import_other_source",
    "import_running",
    "import_source_needed",
    "internal",
    "invitation_invalid",
    "invitation_not_found",
    "issn_invalid",
    "issue_date_invalid",
    "issue_date_unsuitable",
    "language_invalid",
    "last_admin",
    "last_file",
    "last_global_admin",
    "library_not_found",
    "link_over",
    "mcp_off",
    "member_needed",
    "mode_unknown",
    "module_key",
    "module_key_again",
    "module_known",
    "module_not_found",
    "module_redirects",
    "module_status",
    "module_unreachable",
    "module_url_invalid",
    "module_version",
    "module_wrong",
    "move_access_lost",
    "move_column",
    "move_columns_full",
    "move_download",
    "move_duplicate",
    "move_in_trash",
    "move_not_found",
    "move_same_library",
    "name",
    "name_invalid",
    "name_needed",
    "name_taken",
    "name_too_long",
    "names_invalid",
    "nextcloud_not_found",
    "nextcloud_over",
    "nextcloud_refused",
    "no_cover",
    "no_images",
    "no_library",
    "no_previous_cover",
    "no_such_account",
    "not_a_comic",
    "not_found",
    "not_in_trash",
    "notes_too_large",
    "nothing_to_change",
    "page_not_found",
    "page_too_large",
    "password_too_short",
    "port_invalid",
    "price_invalid",
    "provider_unknown",
    "publication_needed",
    "rating_invalid",
    "rating_needs_format",
    "rating_without_format",
    "reading_waiting",
    "record_changed",
    "role_unknown",
    "scan_copy_missing",
    "scans_empty",
    "scans_unavailable",
    "search_busy",
    "search_too_long",
    "search_too_wide",
    "second_factor_not_started",
    "second_factor_off",
    "server_paths_off",
    "share_invalid",
    "shop_invalid",
    "sign_in_off",
    "source_busy",
    "source_failed",
    "source_key",
    "source_limit",
    "source_not_configured",
    "text_missing",
    "text_waiting",
    "title_needed",
    "token_ended",
    "token_limits",
    "token_name",
    "token_not_found",
    "token_right_missing",
    "token_rights",
    "too_large",
    "too_many_chosen",
    "too_many_exports",
    "too_many_modules",
    "too_many_requests",
    "too_many_shops",
    "unauthorized",
    "undo_empty",
    "unsupported_archive",
    "unsupported_format",
    "value_needed",
    "volumes",
    "webdav_address",
    "webdav_busy",
    "webdav_no_library",
    "webdav_refused",
    "webdav_too_large",
    "webdav_unreachable",
    "wrong_code",
    "wrong_content",
    "wrong_credentials",
    "wrong_password",
];

impl AppError {
    pub fn rejected(code: &'static str, message: &str) -> Self {
        AppError::Rejected(code, message.to_string())
    }

    /// A request that is not well formed, which the interface never sends.
    pub fn malformed(reason: impl ToString) -> Self {
        AppError::Rejected("bad_request", reason.to_string())
    }
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        AppError::Database(e)
    }
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        AppError::Internal(format!("{e:#}"))
    }
}

/// The code of an error, left on the answer for those who know what to do with it.
#[derive(Clone, Copy)]
pub struct Code(pub &'static str);

impl AppError {
    /// The status, the code, the message and the values of an answer.
    fn told(self) -> (StatusCode, &'static str, String, Option<Value>) {
        const REFUSED: StatusCode = StatusCode::BAD_REQUEST;
        let told = |status, code, message: &str| (status, code, message.to_string(), None);
        match self {
            AppError::Unauthorized => told(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "a valid session or token is needed",
            ),
            AppError::WrongCredentials => told(
                StatusCode::UNAUTHORIZED,
                "wrong_credentials",
                "wrong email address, password or code",
            ),
            AppError::Forbidden => told(
                StatusCode::FORBIDDEN,
                "forbidden",
                "this account is not allowed to do this",
            ),
            AppError::NoDownload => told(
                StatusCode::FORBIDDEN,
                "download_forbidden",
                "this account cannot download the files of this library",
            ),
            AppError::MissingRight(right) => (
                StatusCode::FORBIDDEN,
                "token_right_missing",
                format!("this token does not have the right `{right}`"),
                Some(json!({ "right": right })),
            ),
            AppError::TooManyRequests => told(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_requests",
                "too many attempts, try again later",
            ),
            AppError::SearchBusy => told(
                StatusCode::TOO_MANY_REQUESTS,
                "search_busy",
                "too many searches at the same time, try again later",
            ),
            AppError::TooFast(seconds) => (
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_requests",
                format!("too many requests: wait for {seconds} s"),
                Some(json!({ "seconds": seconds })),
            ),
            AppError::FileTooLarge(max) => {
                let max = max / (1024 * 1024);
                (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "file_too_large",
                    format!("the file is larger than {max} MiB"),
                    Some(json!({ "max": max })),
                )
            }
            AppError::TooLarge(message) => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                message.to_string(),
                None,
            ),
            AppError::Rejected(code, message) => (REFUSED, code, message, None),
            AppError::RejectedWith(code, message, params) => (REFUSED, code, message, Some(params)),
            // A character that PostgreSQL does not store, in a text or in JSON.
            AppError::Database(sqlx::Error::Database(e))
                if matches!(e.code().as_deref(), Some("22021" | "22P05")) =>
            {
                let message = "a text has a character that cannot be stored".to_string();
                (REFUSED, "bad_request", message, None)
            }
            AppError::Database(e) => {
                tracing::error!(error = %e, "database error");
                internal()
            }
            AppError::Internal(m) => {
                tracing::error!(error = %m, "internal error");
                internal()
            }
        }
    }

    /// What an answer says about it.
    pub fn describe(self) -> Value {
        let (_, code, message, params) = self.told();
        body(code, &message, params)
    }
}

fn body(code: &str, message: &str, params: Option<Value>) -> Value {
    let mut body = json!({ "error": message, "code": code });
    if let Some(params) = params {
        body["params"] = params;
    }
    body
}

fn internal() -> (StatusCode, &'static str, String, Option<Value>) {
    let message = "the server met an error, which is in its log";
    let status = StatusCode::INTERNAL_SERVER_ERROR;
    (status, "internal", message.to_string(), None)
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let wait = match self {
            AppError::TooFast(seconds) => Some(seconds),
            AppError::SearchBusy => Some(5),
            _ => None,
        };
        let (status, code, message, params) = self.told();
        let mut response = (status, Json(body(code, &message, params))).into_response();
        response.extensions_mut().insert(Code(code));
        if let Some(seconds) = wait {
            let headers = response.headers_mut();
            headers.insert(header::RETRY_AFTER, seconds.into());
        }
        response
    }
}

/// Gives a code to the errors that come from the framework, which are only text:
/// JSON that cannot be read, an identifier that is not one, an unknown method.
pub async fn with_code(response: Response) -> Response {
    let status = response.status();
    let kind = response.headers().get(header::CONTENT_TYPE);
    let json = kind.is_some_and(|kind| kind.as_bytes().starts_with(b"application/json"));
    let code = match status {
        _ if json => return response,
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => "not_found",
        StatusCode::PAYLOAD_TOO_LARGE => "too_large",
        // Tells the size of the file, for the next request.
        StatusCode::RANGE_NOT_SATISFIABLE => return response,
        _ if status.is_client_error() => "bad_request",
        _ if status.is_server_error() => "internal",
        _ => return response,
    };
    let (mut head, body) = response.into_parts();
    let text = axum::body::to_bytes(body, 4096).await.unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let message = match text.trim() {
        "" => status.canonical_reason().unwrap_or("error"),
        text => text,
    };
    let body = json!({ "error": message, "code": code }).to_string();
    head.headers.remove(header::CONTENT_LENGTH);
    let json = header::HeaderValue::from_static("application/json");
    head.headers.insert(header::CONTENT_TYPE, json);
    Response::from_parts(head, Body::from(body))
}

pub async fn no_route() -> StatusCode {
    StatusCode::NOT_FOUND
}

#[cfg(test)]
mod tests {
    use axum::http::Method;
    use sqlx::PgPool;

    use super::*;
    use crate::test_support::{TestApp, Token};

    /// The text of all sources, without this file.
    fn sources(folder: &str, all: &mut String) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.to_str().unwrap();
            if path.is_dir() {
                sources(name, all);
            } else if !name.ends_with("src/error.rs") {
                all.push_str(&std::fs::read_to_string(&path).unwrap());
            }
        }
    }

    #[test]
    fn all_codes_are_listed() {
        let mut all = String::new();
        sources(concat!(env!("CARGO_MANIFEST_DIR"), "/src"), &mut all);
        let mut used = 0;
        for start in ["Rejected(", "RejectedWith(", "rejected(", "reject("] {
            for (at, _) in all.match_indices(start) {
                let rest = all[at + start.len()..].trim_start();
                // Others are patterns, or pass a code on.
                let Some(code) = rest.strip_prefix('"').and_then(|r| r.split('"').next()) else {
                    continue;
                };
                assert!(CODES.contains(&code), "{code} is not in CODES");
                used += 1;
            }
        }
        assert!(used > 50, "{used}");
        assert!(CODES.is_sorted(), "sort the codes");
    }

    #[sqlx::test]
    async fn every_error_has_a_code(pool: PgPool) {
        let app = TestApp::new(pool);
        let who = app.user().await;
        let nobody = Token(String::new());
        let library = app.library().await;
        let (list, books) = ("/libraries", format!("/libraries/{library}/books"));
        for (who, method, path, body, status, code) in [
            (&nobody, Method::GET, "/me", "", 401, "unauthorized"),
            (
                &nobody,
                Method::POST,
                "/auth/login",
                r#"{"email":"a@example.org","password":"p"}"#,
                401,
                "wrong_credentials",
            ),
            (&who, Method::GET, &books, "", 403, "forbidden"),
            (
                &who,
                Method::GET,
                "/books/not-an-id",
                "",
                400,
                "bad_request",
            ),
            (&who, Method::POST, list, "{", 400, "bad_request"),
            (&who, Method::POST, list, "{}", 422, "bad_request"),
            (&who, Method::PATCH, list, "{}", 405, "not_found"),
            (&who, Method::GET, "/nothing/here", "", 404, "not_found"),
        ] {
            let (found, body) = app.raw(who, method, path, body).await;
            let answer: Value = serde_json::from_slice(&body).expect(path);
            assert_eq!(
                (found.as_u16(), &answer["code"]),
                (status, &json!(code)),
                "{path}"
            );
            assert!(CODES.contains(&code));
            assert!(answer["error"].is_string());
        }
    }
}
