//! SQL for the `users` table.

use sqlx_postgres::PgPool;
use uuid::Uuid;

use crate::error::AppError;
use crate::models::user::{UserRecord, user_from_row};

pub async fn create(
    pool: &PgPool,
    email: &str,
    password_hash: &str,
) -> Result<UserRecord, AppError> {
    let row = sqlx_core::query::query(
        "INSERT INTO users (email, password_hash) VALUES ($1, $2) \
         RETURNING id, email, password_hash, created_at",
    )
    .bind(email)
    .bind(password_hash)
    .fetch_one(pool)
    .await?;
    user_from_row(&row)
}

pub async fn find_by_email(pool: &PgPool, email: &str) -> Result<Option<UserRecord>, AppError> {
    let row =
        sqlx_core::query::query("SELECT id, email, password_hash, created_at FROM users WHERE email = $1")
            .bind(email)
            .fetch_optional(pool)
            .await?;
    row.as_ref().map(user_from_row).transpose()
}

pub async fn find_by_id(pool: &PgPool, id: Uuid) -> Result<Option<UserRecord>, AppError> {
    let row = sqlx_core::query::query("SELECT id, email, password_hash, created_at FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    row.as_ref().map(user_from_row).transpose()
}
