//! Authentication primitives: Argon2id password hashing, HS256 access JWTs,
//! opaque rotating refresh tokens, and the [`AuthUser`] Axum extractor.

use argon2::password_hash::{PasswordHash, SaltString, rand_core::OsRng};
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use chrono::Utc;
use jsonwebtoken::{DecodingKey, EncodingKey, Header, TokenData, Validation, decode, encode};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::AppState;
use crate::error::AppError;

/// Precomputed Argon2id hash of a throwaway password, verified (and the
/// result discarded) when a login email does not exist, so unknown-email and
/// wrong-password logins take a similar amount of time.
const DUMMY_PASSWORD_HASH: &str = "$argon2id$v=19$m=19456,t=3,p=1$uztea5Qyeb43JGVXEDVocA$Vt6vECdBkO7ohuM+SFeyJ1RkqbEpze1emmNShDEhRH8";

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    /// User id.
    sub: String,
    exp: i64,
    iat: i64,
    jti: String,
}

/// Hash a password with Argon2id (OWASP parameters via `Argon2::default()`).
/// Blocking CPU work — call via `tokio::task::spawn_blocking` from services.
pub fn hash_password_blocking(password: &str) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|err| {
            tracing::error!(error = %err, "password hashing failed");
            AppError::Internal("password hashing failed".into())
        })
}

/// Verify a password against a stored PHC hash. Never panics on a malformed
/// stored hash; it simply does not match.
pub fn verify_password_blocking(password: &str, stored_hash: &str) -> bool {
    match PasswordHash::new(stored_hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(err) => {
            tracing::error!(error = %err, "stored password hash is malformed");
            false
        }
    }
}

/// Burn roughly one password verification for timing equalization.
pub fn verify_dummy_password_blocking(password: &str) {
    let _ = verify_password_blocking(password, DUMMY_PASSWORD_HASH);
}

/// Issue a short-lived HS256 access token for `user_id`.
pub fn create_access_token(user_id: Uuid, secret: &str, ttl_secs: i64) -> Result<String, AppError> {
    let now = Utc::now().timestamp();
    let claims = Claims {
        sub: user_id.to_string(),
        exp: now + ttl_secs,
        iat: now,
        jti: Uuid::new_v4().to_string(),
    };
    let key = EncodingKey::from_secret(secret.as_bytes()).map_err(|err| {
        tracing::error!(error = %err, "access token key setup failed");
        AppError::Internal("token signing failed".into())
    })?;
    encode(&Header::default(), &claims, &key).map_err(|err| {
        tracing::error!(error = %err, "access token signing failed");
        AppError::Internal("token signing failed".into())
    })
}

/// Verify an access token and return the user id it was issued to. Every
/// failure (malformed, bad signature, expired) collapses to the same
/// generic 401 so clients cannot probe which check failed.
pub fn decode_access_token(token: &str, secret: &str) -> Result<Uuid, AppError> {
    let invalid = || AppError::InvalidToken("invalid or expired access token".into());
    let key = DecodingKey::from_secret(secret.as_bytes()).map_err(|_| invalid())?;
    // Leeway 0: the same server issues and verifies tokens, so there is no
    // clock-skew excuse — a token dies exactly at `exp`. (jsonwebtoken's
    // default leeway is 60s, which would keep just-expired tokens valid.)
    let validation = Validation {
        leeway: 0,
        ..Default::default()
    };
    let token_data: TokenData<Claims> = decode(token, &key, &validation).map_err(|_| invalid())?;
    Uuid::parse_str(&token_data.claims.sub).map_err(|_| invalid())
}

/// Generate a new opaque refresh token: 256 bits of OS randomness, hex
/// encoded. Only its SHA-256 hash is stored server-side.
pub fn generate_refresh_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex_encode(&bytes)
}

/// Hash a refresh token for storage/lookup.
pub fn hash_refresh_token(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    hex_encode(&digest)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Authenticated user extracted from the `Authorization: Bearer …` header.
///
/// Implemented as a `FromRequestParts` extractor so every handler declares
/// its auth requirement in its signature. Verification is stateless (JWT
/// signature + expiry), which matters on serverless: no DB hit per request.
#[derive(Debug, Clone, Copy)]
pub struct AuthUser {
    pub user_id: Uuid,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| AppError::InvalidToken("missing bearer token".into()))?;
        let token = header
            .strip_prefix("Bearer ")
            .or_else(|| header.strip_prefix("bearer "))
            .ok_or_else(|| AppError::InvalidToken("missing bearer token".into()))?
            .trim();
        if token.is_empty() {
            return Err(AppError::InvalidToken("missing bearer token".into()));
        }
        let user_id = decode_access_token(token, &state.config.jwt_secret)?;
        Ok(AuthUser { user_id })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "test-secret-with-at-least-32-characters";

    #[test]
    fn password_hash_verifies_and_rejects() {
        let hash = hash_password_blocking("correct horse battery staple").expect("hash");
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password_blocking(
            "correct horse battery staple",
            &hash
        ));
        assert!(!verify_password_blocking("wrong password", &hash));
        assert!(!verify_password_blocking("anything", "not-a-phc-string"));
    }

    #[test]
    fn access_token_roundtrip_and_tamper_rejection() {
        let user_id = Uuid::new_v4();
        let token = create_access_token(user_id, SECRET, 900).expect("sign");
        assert_eq!(
            decode_access_token(&token, SECRET).expect("decode"),
            user_id
        );
        assert!(decode_access_token(&token, "a-different-secret-32-chars-long!!").is_err());
        let tampered = format!("{token}x");
        assert!(decode_access_token(&tampered, SECRET).is_err());
        // Already-expired token (negative TTL puts exp in the past).
        let expired = create_access_token(user_id, SECRET, -3600).expect("sign");
        assert!(decode_access_token(&expired, SECRET).is_err());
    }

    #[test]
    fn refresh_tokens_are_random_and_hashed() {
        let first = generate_refresh_token();
        let second = generate_refresh_token();
        assert_ne!(first, second);
        assert_eq!(first.len(), 64);
        assert_eq!(hash_refresh_token(&first), hash_refresh_token(&first));
        assert_ne!(hash_refresh_token(&first), first);
    }
}
