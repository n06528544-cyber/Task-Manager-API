//! User DTOs and the internal database record.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx_core::row::Row;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::AppError;

/// Public user shape returned by the API (never includes the password hash).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
pub struct UserPublic {
    pub id: Uuid,
    pub email: String,
    pub created_at: DateTime<Utc>,
}

impl From<&UserRecord> for UserPublic {
    fn from(user: &UserRecord) -> Self {
        UserPublic {
            id: user.id,
            email: user.email.clone(),
            created_at: user.created_at,
        }
    }
}

/// Internal `users` row.
#[derive(Debug, Clone)]
pub struct UserRecord {
    pub id: Uuid,
    pub email: String,
    pub password_hash: String,
    pub created_at: DateTime<Utc>,
}

/// Normalize an email for storage and lookup so uniqueness is
/// case-insensitive. A database unique index on `lower(email)` enforces the
/// same rule even under a race (see the initial migration).
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

pub fn user_from_row(row: &sqlx_postgres::PgRow) -> Result<UserRecord, AppError> {
    Ok(UserRecord {
        id: row.try_get("id")?,
        email: row.try_get("email")?,
        password_hash: row.try_get("password_hash")?,
        created_at: row.try_get("created_at")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_normalization_trims_and_lowercases() {
        assert_eq!(normalize_email("  Ada@Example.COM "), "ada@example.com");
    }
}
