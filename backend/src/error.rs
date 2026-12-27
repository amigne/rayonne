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
    /// With the size that is accepted, in bytes.
    FileTooLarge(usize),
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
    "email_invalid",
    "email_taken",
    "encrypted",
    "export_expired",
    "field_unknown",
    "file_elsewhere",
    "file_missing",
    "file_needed",
    "file_too_large",
    "folder_no_library",
    "folder_not_found",
    "forbidden",
    "format_exists",
    "format_not_found",
    "frequency_unknown",
    "import_access_needed",
    "import_failed",
    "import_none",
    "import_other_source",
    "import_running",
    "import_source_needed",
    "internal",
    "invitation_invalid",
    "issn_invalid",
    "issue_date_invalid",
    "issue_date_unsuitable",
    "language_invalid",
    "last_admin",
    "last_global_admin",
    "library_not_found",
    "member_needed",
    "mode_unknown",
    "move_access_lost",
    "move_column",
    "move_download",
    "move_duplicate",
    "move_in_trash",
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
    "page_not_found",
    "password_too_short",
    "price_invalid",
    "provider_unknown",
    "publication_needed",
    "rating_invalid",
    "rating_needs_format",
    "rating_without_format",
    "role_unknown",
    "scan_copy_missing",
    "scans_empty",
    "scans_unavailable",
    "search_too_wide",
    "second_factor_not_started",
    "second_factor_off",
    "server_paths_off",
    "share_invalid",
    "shop_invalid",
    "source_busy",
    "source_failed",
    "source_key",
    "source_limit",
    "source_not_configured",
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
    "too_many_requests",
    "too_many_shops",
    "unauthorized",
    "undo_empty",
    "unsupported_archive",
    "unsupported_format",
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

fn answer(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({ "error": message, "code": code }))).into_response()
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        const REFUSED: StatusCode = StatusCode::BAD_REQUEST;
        match self {
            AppError::Unauthorized => answer(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "a valid session or token is needed",
            ),
            AppError::WrongCredentials => answer(
                StatusCode::UNAUTHORIZED,
                "wrong_credentials",
                "wrong email address, password or code",
            ),
            AppError::Forbidden => answer(
                StatusCode::FORBIDDEN,
                "forbidden",
                "this account is not allowed to do this",
            ),
            AppError::MissingRight(right) => {
                let body = json!({
                    "error": format!("this token does not have the right `{right}`"),
                    "code": "token_right_missing",
                    "params": { "right": right },
                });
                (StatusCode::FORBIDDEN, Json(body)).into_response()
            }
            AppError::TooManyRequests => answer(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_requests",
                "too many attempts, try again later",
            ),
            AppError::FileTooLarge(max) => {
                let max = max / (1024 * 1024);
                let body = json!({
                    "error": format!("the file is larger than {max} MiB"),
                    "code": "file_too_large",
                    "params": { "max": max },
                });
                (StatusCode::PAYLOAD_TOO_LARGE, Json(body)).into_response()
            }
            AppError::Rejected(code, message) => answer(REFUSED, code, &message),
            AppError::RejectedWith(code, message, params) => {
                let body = json!({ "error": message, "code": code, "params": params });
                (REFUSED, Json(body)).into_response()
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
}

fn internal() -> Response {
    let message = "the server met an error, which is in its log";
    answer(StatusCode::INTERNAL_SERVER_ERROR, "internal", message)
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
