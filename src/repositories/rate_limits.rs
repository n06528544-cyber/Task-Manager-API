//! Postgres-backed fixed-window rate limiting.
//!
//! In-memory counters are not shared between serverless instances, so the
//! counters live in the `rate_limits` table: one atomic upsert-and-increment
//! per attempt, keyed by (caller key, window start).

use sqlx_core::row::Row;
use sqlx_postgres::PgPool;

use crate::error::AppError;

/// Increment the counter for `key` in the current fixed window and return
/// the new count. The caller compares it against its limit; a count greater
/// than the limit means "reject".
pub async fn hit(pool: &PgPool, key: &str, window_secs: i64) -> Result<i64, AppError> {
    let row = sqlx_core::query::query(
        "INSERT INTO rate_limits (key, window_start, \"count\") \
         VALUES ($1, to_timestamp(floor(extract(epoch FROM now())::double precision / $2) * $2), 1) \
         ON CONFLICT (key, window_start) \
         DO UPDATE SET \"count\" = rate_limits.\"count\" + 1 \
         RETURNING CAST(\"count\" AS BIGINT) AS \"count\"",
    )
    .bind(key)
    .bind(window_secs as f64)
    .fetch_one(pool)
    .await?;
    Ok(row.try_get("count")?)
}
