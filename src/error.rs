//! One [`AppError`] type for the whole API, mapped to a single HTTP error
//! envelope: `{"error":{"code","message","details","request_id"}}`.
//!
//! Internal error details (SQL messages, panic text, ...) are logged with
//! [`tracing`] and never sent to clients; 5xx responses always carry the
//! generic message `"internal server error"`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use utoipa::ToSchema;

tokio::task_local! {
    /// Request ID for the request currently being handled, set by the
    /// request-id middleware so error responses can echo it.
    pub static REQUEST_ID: String;
}

/// Request ID of the in-flight request, or a fresh UUID outside middleware
/// (unit tests, degraded router).
pub fn current_request_id() -> String {
    REQUEST_ID
        .try_with(|id| id.clone())
        .unwrap_or_else(|_| uuid::Uuid::new_v4().to_string())
}

/// Error body documented in OpenAPI. `details` is `null` unless the error
/// carries structured data (field validation errors, conflict versions).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    pub details: Value,
    pub request_id: String,
}

/// Envelope returned for every API error.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ErrorEnvelope {
    pub error: ErrorBody,
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("validation failed: {message}")]
    Validation { message: String, details: Value },

    #[error("bad request: {0}")]
    BadRequest(String),

    #[error("unauthorized: {0}")]
    Unauthorized(String),

    #[error("invalid credentials")]
    InvalidCredentials,

    #[error("invalid token: {0}")]
    InvalidToken(String),

    #[error("refresh token reuse detected")]
    TokenReuseDetected,

    #[error("not found: {0}")]
    NotFound(String),

    #[error("conflict: {message}")]
    Conflict { message: String, details: Value },

    #[error("email already registered")]
    EmailTaken,

    #[error("rate limit exceeded")]
    RateLimited,

    #[error("service unavailable: {0}")]
    ServiceUnavailable(String),

    #[error("database error: {0}")]
    Database(#[from] sqlx_core::Error),

    #[error("internal error: {0}")]
    Internal(String),
}

impl AppError {
    pub fn validation(message: impl Into<String>) -> Self {
        AppError::Validation {
            message: message.into(),
            details: Value::Null,
        }
    }

    pub fn validation_details(message: impl Into<String>, details: Value) -> Self {
        AppError::Validation {
            message: message.into(),
            details,
        }
    }

    pub fn field_error(field: &str, message: impl Into<String>) -> Self {
        AppError::validation_details("validation failed", json!({ field: [message.into()] }))
    }

    /// Optimistic-locking failure carrying both versions for the client.
    pub fn version_conflict(current_version: i32, provided_version: i32) -> Self {
        AppError::Conflict {
            message: "task was modified by another request; reload it and retry".to_owned(),
            details: json!({
                "current_version": current_version,
                "provided_version": provided_version,
            }),
        }
    }

    pub fn not_found(resource: &str) -> Self {
        AppError::NotFound(resource.to_owned())
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        AppError::Conflict {
            message: message.into(),
            details: Value::Null,
        }
    }

    pub fn status_code(&self) -> StatusCode {
        match self {
            AppError::Validation { .. } => StatusCode::UNPROCESSABLE_ENTITY,
            AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
            AppError::Unauthorized(_)
            | AppError::InvalidCredentials
            | AppError::InvalidToken(_)
            | AppError::TokenReuseDetected => StatusCode::UNAUTHORIZED,
            AppError::NotFound(_) => StatusCode::NOT_FOUND,
            AppError::Conflict { .. } | AppError::EmailTaken => StatusCode::CONFLICT,
            AppError::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            AppError::ServiceUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            AppError::Database(_) | AppError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            AppError::Validation { .. } => "validation_error",
            AppError::BadRequest(_) => "bad_request",
            AppError::Unauthorized(_) => "unauthorized",
            AppError::InvalidCredentials => "invalid_credentials",
            AppError::InvalidToken(_) => "invalid_token",
            AppError::TokenReuseDetected => "token_reuse_detected",
            AppError::NotFound(_) => "not_found",
            AppError::Conflict { .. } => "conflict",
            AppError::EmailTaken => "email_taken",
            AppError::RateLimited => "rate_limited",
            AppError::ServiceUnavailable(_) => "service_unavailable",
            AppError::Database(_) | AppError::Internal(_) => "internal_error",
        }
    }

    /// Message safe to show a client. 5xx always uses a generic message.
    pub fn client_message(&self) -> String {
        match self {
            AppError::Validation { message, .. } => message.clone(),
            AppError::BadRequest(message)
            | AppError::Unauthorized(message)
            | AppError::InvalidToken(message)
            | AppError::ServiceUnavailable(message) => message.clone(),
            AppError::InvalidCredentials => "invalid email or password".to_owned(),
            AppError::TokenReuseDetected => {
                "refresh token reuse detected; please log in again".to_owned()
            }
            AppError::NotFound(resource) => format!("{resource} not found"),
            AppError::Conflict { message, .. } => message.clone(),
            AppError::EmailTaken => "email already registered".to_owned(),
            AppError::RateLimited => "too many attempts; try again later".to_owned(),
            AppError::Database(_) | AppError::Internal(_) => "internal server error".to_owned(),
        }
    }

    pub fn details(&self) -> Value {
        match self {
            AppError::Validation { details, .. } => details.clone(),
            AppError::Conflict { details, .. } => details.clone(),
            _ => Value::Null,
        }
    }

    /// True when this is the Postgres unique-violation SQLSTATE (23505).
    pub fn is_unique_violation(&self) -> bool {
        match self {
            AppError::Database(sqlx_core::Error::Database(db)) => {
                db.code().as_deref() == Some("23505")
            }
            _ => false,
        }
    }
}

impl From<validator::ValidationErrors> for AppError {
    fn from(errors: validator::ValidationErrors) -> Self {
        let mut details: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (field, kind) in errors.0.iter() {
            let messages = match kind {
                validator::ValidationErrorsKind::Field(field_errors) => field_errors
                    .iter()
                    .map(|err| err.message.as_deref().unwrap_or("invalid value").to_owned())
                    .collect::<Vec<_>>(),
                // Our DTOs have no nested validated structs, but stay total
                // if that ever changes: report a generic message per field.
                validator::ValidationErrorsKind::Struct(_)
                | validator::ValidationErrorsKind::List(_) => {
                    vec!["invalid value".to_owned()]
                }
            };
            details.insert(field.to_string(), messages);
        }
        let details = serde_json::to_value(details).unwrap_or(Value::Null);
        AppError::Validation {
            message: "validation failed".to_owned(),
            details,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status_code();
        if status.is_server_error() {
            // Server-side log keeps the real cause; the client sees only the
            // generic message produced by client_message().
            tracing::error!(
                code = self.code(),
                status = status.as_u16(),
                error = %self,
                "request failed with server error"
            );
        }
        let body = ErrorEnvelope {
            error: ErrorBody {
                code: self.code().to_owned(),
                message: self.client_message(),
                details: self.details(),
                request_id: current_request_id(),
            },
        };
        (status, Json(body)).into_response()
    }
}

/// Map an Axum JSON-body rejection to the shared envelope. The raw serde
/// error is deliberately not exposed.
pub fn from_json_rejection(rejection: axum::extract::rejection::JsonRejection) -> AppError {
    if rejection.status() == StatusCode::UNSUPPORTED_MEDIA_TYPE {
        AppError::BadRequest("content-type must be application/json".to_owned())
    } else {
        AppError::BadRequest("invalid JSON body".to_owned())
    }
}

pub fn from_query_rejection(rejection: axum::extract::rejection::QueryRejection) -> AppError {
    let _ = rejection;
    AppError::BadRequest("invalid query parameters".to_owned())
}

pub fn from_path_rejection(rejection: axum::extract::rejection::PathRejection) -> AppError {
    let _ = rejection;
    AppError::BadRequest("invalid path parameter".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::response::IntoResponse;

    #[tokio::test]
    async fn envelope_shape_and_request_id() {
        let app_error = AppError::field_error("email", "must be a valid email");
        let response = REQUEST_ID
            .scope("req-test-1".to_owned(), async { app_error.into_response() })
            .await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let value: Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(value["error"]["code"], "validation_error");
        assert_eq!(value["error"]["request_id"], "req-test-1");
        assert_eq!(
            value["error"]["details"]["email"][0],
            "must be a valid email"
        );
    }

    #[tokio::test]
    async fn server_errors_do_not_leak_details() {
        let app_error = AppError::Internal("pq: password authentication failed".into());
        let response = app_error.into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("password authentication"));
        assert!(text.contains("internal server error"));
    }
}
