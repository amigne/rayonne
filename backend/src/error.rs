use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// Erreur applicative convertie en réponse HTTP JSON.
#[derive(Debug)]
pub enum AppError {
    Unauthorized,
    Forbidden,
    TooManyRequests,
    PayloadTooLarge(String),
    BadRequest(String),
    Database(sqlx::Error),
    Internal(String),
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

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            AppError::Unauthorized => (StatusCode::UNAUTHORIZED, "non autorisé".to_string()),
            AppError::Forbidden => (StatusCode::FORBIDDEN, "accès refusé".to_string()),
            AppError::TooManyRequests => (
                StatusCode::TOO_MANY_REQUESTS,
                "trop de tentatives, réessayez plus tard".to_string(),
            ),
            AppError::PayloadTooLarge(m) => (StatusCode::PAYLOAD_TOO_LARGE, m),
            AppError::BadRequest(m) => (StatusCode::BAD_REQUEST, m),
            AppError::Database(e) => {
                tracing::error!(error = %e, "erreur base de données");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "erreur base de données".to_string(),
                )
            }
            AppError::Internal(m) => {
                tracing::error!(error = %m, "erreur interne");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "erreur interne".to_string(),
                )
            }
        };
        (status, Json(json!({ "error": message }))).into_response()
    }
}
