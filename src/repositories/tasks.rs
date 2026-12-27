//! SQL for the `tasks` table.
//!
//! Ownership invariant: every statement filters by `user_id` in addition to
//! the task id. Another user's task is therefore indistinguishable from a
//! missing one, and services translate "no row" into `404`.

use chrono::{DateTime, Utc};
use sqlx_core::query_builder::QueryBuilder;
use sqlx_postgres::PgPool;
use uuid::Uuid;

use crate::error::AppError;
use crate::models::task::{TaskListFilter, TaskResponse, TaskSort, task_from_row};

const COLUMNS: &str =
    "id, user_id, title, description, status, priority, due_at, version, created_at, updated_at";

pub async fn create(
    pool: &PgPool,
    user_id: Uuid,
    title: &str,
    description: Option<&str>,
    status: &str,
    priority: &str,
    due_at: Option<DateTime<Utc>>,
) -> Result<TaskResponse, AppError> {
    let row = sqlx_core::query::query(&format!(
        "INSERT INTO tasks (user_id, title, description, status, priority, due_at) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING {COLUMNS}"
    ))
    .bind(user_id)
    .bind(title)
    .bind(description)
    .bind(status)
    .bind(priority)
    .bind(due_at)
    .fetch_one(pool)
    .await?;
    task_from_row(&row)
}

pub async fn find_by_id_for_user(
    pool: &PgPool,
    id: Uuid,
    user_id: Uuid,
) -> Result<Option<TaskResponse>, AppError> {
    let row = sqlx_core::query::query(&format!(
        "SELECT {COLUMNS} FROM tasks WHERE id = $1 AND user_id = $2"
    ))
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(task_from_row).transpose()
}

/// Parameters for a PATCH that touch only the fields the caller supplied.
/// `Some(None)` for description/due_at means "clear the column".
pub struct TaskPatch {
    pub title: Option<String>,
    pub description: Option<Option<String>>,
    pub status: Option<&'static str>,
    pub priority: Option<&'static str>,
    pub due_at: Option<Option<DateTime<Utc>>>,
}

/// Optimistically-locked update: the `WHERE version = expected` guard makes
/// concurrent patches serialize in Postgres — exactly one of them matches,
/// the other updates zero rows and the service reports `409`.
///
/// Returns `None` when no row matched (task missing, owned by someone else,
/// or version moved on); the service distinguishes those cases.
pub async fn update_for_user(
    pool: &PgPool,
    id: Uuid,
    user_id: Uuid,
    expected_version: i32,
    patch: &TaskPatch,
) -> Result<Option<TaskResponse>, AppError> {
    let row = sqlx_core::query::query(&format!(
        "UPDATE tasks SET \
            title       = CASE WHEN $3::boolean THEN $4::text ELSE title END, \
            description = CASE WHEN $5::boolean THEN $6::text ELSE description END, \
            status      = CASE WHEN $7::boolean THEN $8::text ELSE status END, \
            priority    = CASE WHEN $9::boolean THEN $10::text ELSE priority END, \
            due_at      = CASE WHEN $11::boolean THEN $12::timestamptz ELSE due_at END, \
            version     = version + 1, \
            updated_at  = now() \
         WHERE id = $1 AND user_id = $2 AND version = $13 \
         RETURNING {COLUMNS}"
    ))
    .bind(id)
    .bind(user_id)
    .bind(patch.title.is_some())
    .bind(patch.title.as_deref())
    .bind(patch.description.is_some())
    .bind(
        patch
            .description
            .as_ref()
            .and_then(|value| value.as_deref()),
    )
    .bind(patch.status.is_some())
    .bind(patch.status)
    .bind(patch.priority.is_some())
    .bind(patch.priority)
    .bind(patch.due_at.is_some())
    .bind(patch.due_at.flatten())
    .bind(expected_version)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(task_from_row).transpose()
}

pub async fn delete_for_user(pool: &PgPool, id: Uuid, user_id: Uuid) -> Result<bool, AppError> {
    let result = sqlx_core::query::query("DELETE FROM tasks WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() == 1)
}

/// Keyset-paginated list. `filter.limit` rows are fetched by the caller as
/// `limit + 1` so it can tell whether a next page exists; this function
/// simply applies `limit` as given.
pub async fn list_for_user(
    pool: &PgPool,
    user_id: Uuid,
    filter: &TaskListFilter,
) -> Result<Vec<TaskResponse>, AppError> {
    let mut builder = QueryBuilder::new(format!("SELECT {COLUMNS} FROM tasks WHERE user_id = "));
    builder.push_bind(user_id);

    if let Some(status) = filter.status {
        builder.push(" AND status = ");
        builder.push_bind(status.as_str());
    }
    if let Some(priority) = filter.priority {
        builder.push(" AND priority = ");
        builder.push_bind(priority.as_str());
    }

    match (filter.sort, &filter.cursor) {
        (TaskSort::CreatedDesc, Some(cursor)) => {
            builder.push(" AND (created_at, id) < (");
            builder.push_bind(cursor.created_at);
            builder.push(", ");
            builder.push_bind(cursor.id);
            builder.push(")");
        }
        (TaskSort::CreatedAsc, Some(cursor)) => {
            builder.push(" AND (created_at, id) > (");
            builder.push_bind(cursor.created_at);
            builder.push(", ");
            builder.push_bind(cursor.id);
            builder.push(")");
        }
        (TaskSort::DueAsc, Some(cursor)) => {
            // NULLS LAST ordering: rows after the cursor are later due dates,
            // equal due dates with a greater id, then all undated rows.
            match cursor.due_at {
                Some(due_at) => {
                    builder.push(" AND (due_at > ");
                    builder.push_bind(due_at);
                    builder.push(" OR (due_at = ");
                    builder.push_bind(due_at);
                    builder.push(" AND id > ");
                    builder.push_bind(cursor.id);
                    builder.push(") OR due_at IS NULL)");
                }
                None => {
                    builder.push(" AND due_at IS NULL AND id > ");
                    builder.push_bind(cursor.id);
                }
            }
        }
        (TaskSort::DueDesc, Some(cursor)) => match cursor.due_at {
            Some(due_at) => {
                builder.push(" AND (due_at < ");
                builder.push_bind(due_at);
                builder.push(" OR (due_at = ");
                builder.push_bind(due_at);
                builder.push(" AND id < ");
                builder.push_bind(cursor.id);
                builder.push(") OR due_at IS NULL)");
            }
            None => {
                builder.push(" AND due_at IS NULL AND id < ");
                builder.push_bind(cursor.id);
            }
        },
        (_, None) => {}
    }

    builder.push(match filter.sort {
        TaskSort::CreatedDesc => " ORDER BY created_at DESC, id DESC",
        TaskSort::CreatedAsc => " ORDER BY created_at ASC, id ASC",
        TaskSort::DueAsc => " ORDER BY due_at ASC NULLS LAST, id ASC",
        TaskSort::DueDesc => " ORDER BY due_at DESC NULLS LAST, id DESC",
    });
    builder.push(" LIMIT ");
    builder.push_bind(filter.limit + 1);

    let rows = builder.build().fetch_all(pool).await?;
    rows.iter().map(task_from_row).collect()
}
