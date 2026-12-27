//! Registration, login, refresh-token rotation (with reuse detection),
//! logout, and the current-user lookup.

use chrono::{Duration, Utc};
use uuid::Uuid;
use validator::Validate;

use crate::auth::{
    create_access_token, generate_refresh_token, hash_password_blocking,
    hash_refresh_token, verify_dummy_password_blocking, verify_password_blocking,
};
use crate::error::AppError;
use crate::models::auth::{AuthResponse, LoginRequest, RefreshRequest, RegisterRequest};
use crate::models::user::{normalize_email, UserPublic, UserRecord};
use crate::repositories::{rate_limits, refresh_tokens, users};
use crate::AppState;

async fn check_rate_limit(
    state: &AppState,
    key: String,
    limit: i64,
) -> Result<(), AppError> {
    let count = rate_limits::hit(&state.pool, &key, state.config.rate_limit_window_secs)
        .await?;
    if count > limit {
        tracing::info!(rate_limit_key = %key, count, limit, "rate limit exceeded");
        return Err(AppError::RateLimited);
    }
    Ok(())
}

async fn issue_tokens(
    state: &AppState,
    user: &UserRecord,
    family_id: Uuid,
) -> Result<AuthResponse, AppError> {
    let refresh_plain = generate_refresh_token();
    let refresh_expires_at = Utc::now() + Duration::seconds(state.config.refresh_token_ttl_secs);
    refresh_tokens::create(
        &state.pool,
        user.id,
        family_id,
        &hash_refresh_token(&refresh_plain),
        refresh_expires_at,
    )
    .await?;
    let access_token = create_access_token(
        user.id,
        &state.config.jwt_secret,
        state.config.access_token_ttl_secs,
    )?;
    Ok(AuthResponse {
        access_token,
        refresh_token: refresh_plain,
        token_type: "Bearer".to_owned(),
        expires_in: state.config.access_token_ttl_secs,
        user: UserPublic::from(user),
    })
}

pub async fn register(
    state: &AppState,
    request: RegisterRequest,
    client_ip: &str,
) -> Result<AuthResponse, AppError> {
    request.validate()?;
    check_rate_limit(
        state,
        format!("register:{client_ip}"),
        state.config.register_rate_limit,
    )
    .await?;

    let email = normalize_email(&request.email);
    let password = request.password.clone();
    let password_hash = tokio::task::spawn_blocking(move || {
        hash_password_blocking(&password)
    })
    .await
    .map_err(|err| {
        tracing::error!(error = %err, "password hashing task failed");
        AppError::Internal("password hashing failed".into())
    })??;

    let user = match users::create(&state.pool, &email, &password_hash).await {
        Ok(user) => user,
        Err(err) if err.is_unique_violation() => return Err(AppError::EmailTaken),
        Err(err) => return Err(err),
    };
    issue_tokens(state, &user, Uuid::new_v4()).await
}

pub async fn login(
    state: &AppState,
    request: LoginRequest,
    client_ip: &str,
) -> Result<AuthResponse, AppError> {
    request.validate()?;
    let email = normalize_email(&request.email);
    check_rate_limit(
        state,
        format!("login:{client_ip}:{email}"),
        state.config.login_rate_limit,
    )
    .await?;

    let user = users::find_by_email(&state.pool, &email).await?;
    let password = request.password.clone();
    let verified = match &user {
        Some(user) => {
            let stored_hash = user.password_hash.clone();
            tokio::task::spawn_blocking(move || {
                verify_password_blocking(&password, &stored_hash)
            })
            .await
            .map_err(|err| {
                tracing::error!(error = %err, "password verification task failed");
                AppError::Internal("password verification failed".into())
            })?
        }
        None => {
            // Unknown email: verify against a dummy hash so the response time
            // does not reveal whether the account exists.
            tokio::task::spawn_blocking(move || verify_dummy_password_blocking(&password))
                .await
                .map_err(|err| {
                    tracing::error!(error = %err, "password verification task failed");
                    AppError::Internal("password verification failed".into())
                })?;
            false
        }
    };
    if !verified {
        return Err(AppError::InvalidCredentials);
    }
    let user = user.expect("verified credentials imply a user row");
    issue_tokens(state, &user, Uuid::new_v4()).await
}

/// Rotate a refresh token. Presenting a revoked token is treated as token
/// theft: the entire family (every token descending from the same login) is
/// revoked and the caller must log in again.
pub async fn refresh(
    state: &AppState,
    request: RefreshRequest,
) -> Result<AuthResponse, AppError> {
    request.validate()?;
    let presented_hash = hash_refresh_token(&request.refresh_token);
    let record = refresh_tokens::find_by_hash(&state.pool, &presented_hash)
        .await?
        .ok_or_else(|| AppError::InvalidToken("invalid refresh token".into()))?;

    if record.revoked_at.is_some() {
        tracing::warn!(
            family_id = %record.family_id,
            user_id = %record.user_id,
            "revoked refresh token presented again; revoking token family"
        );
        refresh_tokens::revoke_family(&state.pool, record.family_id).await?;
        return Err(AppError::TokenReuseDetected);
    }
    if record.expires_at <= Utc::now() {
        return Err(AppError::InvalidToken("refresh token expired".into()));
    }

    let new_plain = generate_refresh_token();
    let new_expires_at = Utc::now() + Duration::seconds(state.config.refresh_token_ttl_secs);
    let rotated = refresh_tokens::rotate(
        &state.pool,
        record.id,
        record.user_id,
        record.family_id,
        &hash_refresh_token(&new_plain),
        new_expires_at,
    )
    .await?;
    if !rotated {
        // Lost a race with a concurrent refresh of the same token.
        tracing::warn!(
            family_id = %record.family_id,
            "concurrent refresh of the same token; revoking token family"
        );
        refresh_tokens::revoke_family(&state.pool, record.family_id).await?;
        return Err(AppError::TokenReuseDetected);
    }

    let user = users::find_by_id(&state.pool, record.user_id)
        .await?
        .ok_or_else(|| AppError::InvalidToken("invalid refresh token".into()))?;
    let access_token = create_access_token(
        user.id,
        &state.config.jwt_secret,
        state.config.access_token_ttl_secs,
    )?;
    Ok(AuthResponse {
        access_token,
        refresh_token: new_plain,
        token_type: "Bearer".to_owned(),
        expires_in: state.config.access_token_ttl_secs,
        user: UserPublic::from(&user),
    })
}

/// Revoke the presented refresh token, if it exists. Unknown tokens are a
/// no-op so logout stays idempotent and cannot probe token validity.
pub async fn logout(state: &AppState, refresh_token: &str) -> Result<(), AppError> {
    let presented_hash = hash_refresh_token(refresh_token);
    if let Some(record) = refresh_tokens::find_by_hash(&state.pool, &presented_hash).await? {
        // Reuse after logout is detected by refresh(): the token is revoked.
        refresh_tokens::revoke(&state.pool, record.id).await?;
    }
    Ok(())
}

pub async fn get_me(state: &AppState, user_id: Uuid) -> Result<UserPublic, AppError> {
    let user = users::find_by_id(&state.pool, user_id)
        .await?
        .ok_or_else(|| AppError::Unauthorized("user no longer exists".into()))?;
    Ok(UserPublic::from(&user))
}
