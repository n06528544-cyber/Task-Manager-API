//! SQL for opaque rotating refresh tokens.
//!
//! Only the SHA-256 hash of a token is stored. Tokens belong to a *family*
//! created at login: each successful refresh revokes the presented token and
//! issues a new one in the same family. Presenting an already-revoked token
//! is treated as theft and revokes the whole family (see the auth service).

use chrono::{DateTime, Utc};
use sqlx_core::row::Row;
use sqlx_postgres::PgPool;
use uuid::Uuid;

use crate::error::AppError;

#[derive(Debug, Clone)]
pub struct RefreshTokenRecord {
    pub id: Uuid,
    pub user_id: Uuid,
    pub family_id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

fn record_from_row(row: &sqlx_postgres::PgRow) -> Result<RefreshTokenRecord, AppError> {
    Ok(RefreshTokenRecord {
        id: row.try_get("id")?,
        user_id: row.try_get("user_id")?,
        family_id: row.try_get("family_id")?,
        expires_at: row.try_get("expires_at")?,
        revoked_at: row.try_get("revoked_at")?,
    })
}

pub async fn create(
    pool: &PgPool,
    user_id: Uuid,
    family_id: Uuid,
    token_hash: &str,
    expires_at: DateTime<Utc>,
) -> Result<Uuid, AppError> {
    let row = sqlx_core::query::query(
        "INSERT INTO refresh_tokens (user_id, family_id, token_hash, expires_at) \
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(user_id)
    .bind(family_id)
    .bind(token_hash)
    .bind(expires_at)
    .fetch_one(pool)
    .await?;
    Ok(row.try_get("id")?)
}

pub async fn find_by_hash(
    pool: &PgPool,
    token_hash: &str,
) -> Result<Option<RefreshTokenRecord>, AppError> {
    let row = sqlx_core::query::query(
        "SELECT id, user_id, family_id, expires_at, revoked_at \
         FROM refresh_tokens WHERE token_hash = $1",
    )
    .bind(token_hash)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(record_from_row).transpose()
}

/// Revoke one token. Returns `true` if a live token was revoked.
pub async fn revoke(pool: &PgPool, id: Uuid) -> Result<bool, AppError> {
    let result = sqlx_core::query::query(
        "UPDATE refresh_tokens SET revoked_at = now() \
         WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// Revoke every live token in a family (reuse detection / theft response).
pub async fn revoke_family(pool: &PgPool, family_id: Uuid) -> Result<u64, AppError> {
    let result = sqlx_core::query::query(
        "UPDATE refresh_tokens SET revoked_at = now() \
         WHERE family_id = $1 AND revoked_at IS NULL",
    )
    .bind(family_id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Atomically revoke the presented token and insert its replacement in the
/// same family. Returns `false` when the presented token was already revoked
/// (lost a race with a concurrent refresh), in which case nothing changes.
pub async fn rotate(
    pool: &PgPool,
    presented_id: Uuid,
    user_id: Uuid,
    family_id: Uuid,
    new_token_hash: &str,
    new_expires_at: DateTime<Utc>,
) -> Result<bool, AppError> {
    let mut tx = pool.begin().await?;
    let revoked = sqlx_core::query::query(
        "UPDATE refresh_tokens SET revoked_at = now() \
         WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind(presented_id)
    .execute(&mut *tx)
    .await?;
    if revoked.rows_affected() != 1 {
        tx.rollback().await?;
        return Ok(false);
    }
    sqlx_core::query::query(
        "INSERT INTO refresh_tokens (user_id, family_id, token_hash, expires_at) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(user_id)
    .bind(family_id)
    .bind(new_token_hash)
    .bind(new_expires_at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}
