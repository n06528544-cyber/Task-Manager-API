//! `/api/v1/auth/*` and `/api/v1/me` handlers.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use validator::Validate;

use crate::AppState;
use crate::auth::AuthUser;
use crate::error::{AppError, ErrorEnvelope, from_json_rejection};
use crate::models::auth::{
    AuthResponse, LoginRequest, LogoutRequest, RefreshRequest, RegisterRequest,
};
use crate::models::user::UserPublic;
use crate::services;

/// Best-effort client IP for rate-limit keys. On Vercel the platform sets
/// `x-forwarded-for` / `x-vercel-forwarded-for`; the first hop wins.
pub fn client_ip(headers: &HeaderMap) -> String {
    for name in ["x-forwarded-for", "x-vercel-forwarded-for"] {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok()) {
            if let Some(first) = value.split(',').next() {
                let trimmed = first.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_owned();
                }
            }
        }
    }
    "unknown".to_owned()
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/register",
    tag = "auth",
    operation_id = "registerUser",
    request_body = RegisterRequest,
    responses(
        (status = 201, description = "Registered; tokens issued", body = AuthResponse),
        (status = 409, description = "Email already registered", body = ErrorEnvelope),
        (status = 422, description = "Validation failed", body = ErrorEnvelope),
        (status = 429, description = "Rate limit exceeded", body = ErrorEnvelope)
    )
)]
pub async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<RegisterRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<AuthResponse>), AppError> {
    let Json(request) = payload.map_err(from_json_rejection)?;
    let response = services::auth::register(&state, request, &client_ip(&headers)).await?;
    Ok((StatusCode::CREATED, Json(response)))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    tag = "auth",
    operation_id = "loginUser",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Logged in; tokens issued", body = AuthResponse),
        (status = 401, description = "Invalid email or password", body = ErrorEnvelope),
        (status = 422, description = "Validation failed", body = ErrorEnvelope),
        (status = 429, description = "Rate limit exceeded", body = ErrorEnvelope)
    )
)]
pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<LoginRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<AuthResponse>, AppError> {
    let Json(request) = payload.map_err(from_json_rejection)?;
    let response = services::auth::login(&state, request, &client_ip(&headers)).await?;
    Ok(Json(response))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/refresh",
    tag = "auth",
    operation_id = "refreshSession",
    request_body = RefreshRequest,
    responses(
        (status = 200, description = "Rotated tokens issued", body = AuthResponse),
        (status = 401, description = "Invalid, expired or revoked refresh token (reuse revokes the whole family)", body = ErrorEnvelope),
        (status = 422, description = "Validation failed", body = ErrorEnvelope)
    )
)]
pub async fn refresh(
    State(state): State<AppState>,
    payload: Result<Json<RefreshRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<AuthResponse>, AppError> {
    let Json(request) = payload.map_err(from_json_rejection)?;
    let response = services::auth::refresh(&state, request).await?;
    Ok(Json(response))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    tag = "auth",
    operation_id = "logoutUser",
    request_body = LogoutRequest,
    responses(
        (status = 204, description = "Logged out (refresh token revoked if it existed)"),
        (status = 422, description = "Validation failed", body = ErrorEnvelope)
    )
)]
pub async fn logout(
    State(state): State<AppState>,
    payload: Result<Json<LogoutRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(request) = payload.map_err(from_json_rejection)?;
    request.validate()?;
    services::auth::logout(&state, &request.refresh_token).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/api/v1/me",
    tag = "auth",
    operation_id = "getCurrentUser",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Current user", body = UserPublic),
        (status = 401, description = "Missing or invalid access token", body = ErrorEnvelope)
    )
)]
pub async fn me(
    auth: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<UserPublic>, AppError> {
    let user = services::auth::get_me(&state, auth.user_id).await?;
    Ok(Json(user))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers_with(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.insert(
                axum::http::HeaderName::from_bytes(name.as_bytes()).expect("name"),
                axum::http::HeaderValue::from_str(value).expect("value"),
            );
        }
        headers
    }

    #[test]
    fn client_ip_uses_first_forwarded_hop() {
        let headers = headers_with(&[("x-forwarded-for", "203.0.113.7, 10.0.0.1")]);
        assert_eq!(client_ip(&headers), "203.0.113.7");
        assert_eq!(client_ip(&HeaderMap::new()), "unknown");
    }
}
