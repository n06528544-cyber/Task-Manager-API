//! Task DTOs, enums, sort/cursor types for pagination.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Todo,
    InProgress,
    Done,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Todo => "todo",
            TaskStatus::InProgress => "in_progress",
            TaskStatus::Done => "done",
        }
    }

    pub fn parse(value: &str) -> Result<Self, AppError> {
        match value {
            "todo" => Ok(TaskStatus::Todo),
            "in_progress" => Ok(TaskStatus::InProgress),
            "done" => Ok(TaskStatus::Done),
            _ => Err(AppError::field_error(
                "status",
                "must be one of todo, in_progress, done",
            )),
        }
    }
}

impl std::fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskPriority {
    Low,
    Medium,
    High,
}

impl TaskPriority {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskPriority::Low => "low",
            TaskPriority::Medium => "medium",
            TaskPriority::High => "high",
        }
    }

    pub fn parse(value: &str) -> Result<Self, AppError> {
        match value {
            "low" => Ok(TaskPriority::Low),
            "medium" => Ok(TaskPriority::Medium),
            "high" => Ok(TaskPriority::High),
            _ => Err(AppError::field_error(
                "priority",
                "must be one of low, medium, high",
            )),
        }
    }
}

impl std::fmt::Display for TaskPriority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Sort orders supported by `GET /tasks`. The value is parsed against a
/// whitelist and then mapped to fixed SQL fragments in the repository —
/// sort keys are never interpolated into SQL from user input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskSort {
    CreatedDesc,
    CreatedAsc,
    DueAsc,
    DueDesc,
}

impl TaskSort {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskSort::CreatedDesc => "created_at_desc",
            TaskSort::CreatedAsc => "created_at_asc",
            TaskSort::DueAsc => "due_at_asc",
            TaskSort::DueDesc => "due_at_desc",
        }
    }

    pub fn parse(value: &str) -> Result<Self, AppError> {
        match value {
            "created_at_desc" => Ok(TaskSort::CreatedDesc),
            "created_at_asc" => Ok(TaskSort::CreatedAsc),
            "due_at_asc" => Ok(TaskSort::DueAsc),
            "due_at_desc" => Ok(TaskSort::DueDesc),
            _ => Err(AppError::field_error(
                "sort",
                "must be one of created_at_desc, created_at_asc, due_at_asc, due_at_desc",
            )),
        }
    }
}

impl Default for TaskSort {
    fn default() -> Self {
        TaskSort::CreatedDesc
    }
}

/// Keyset cursor position: the last row of the previous page. Encoded as
/// base64url(no-pad) JSON so clients can treat it as opaque.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorPosition {
    pub sort: TaskSort,
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub due_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CursorPayload {
    sort: String,
    id: Uuid,
    created_at: DateTime<Utc>,
    #[serde(default)]
    due_at: Option<DateTime<Utc>>,
}

pub fn encode_cursor(position: &CursorPosition) -> String {
    let payload = CursorPayload {
        sort: position.sort.as_str().to_owned(),
        id: position.id,
        created_at: position.created_at,
        due_at: position.due_at,
    };
    // Serializing this fixed shape cannot fail in practice; fall back to an
    // empty cursor (which the decoder rejects) instead of panicking.
    let json = serde_json::to_vec(&payload).unwrap_or_default();
    URL_SAFE_NO_PAD.encode(json)
}

pub fn decode_cursor(raw: &str) -> Result<CursorPosition, AppError> {
    let invalid = || AppError::field_error("cursor", "is invalid or expired");
    let bytes = URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| invalid())?;
    let payload: CursorPayload =
        serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let sort = TaskSort::parse(&payload.sort).map_err(|_| invalid())?;
    Ok(CursorPosition {
        sort,
        id: payload.id,
        created_at: payload.created_at,
        due_at: payload.due_at,
    })
}

/// Task as returned by the API.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
pub struct TaskResponse {
    pub id: Uuid,
    pub user_id: Uuid,
    pub title: String,
    pub description: Option<String>,
    pub status: TaskStatus,
    pub priority: TaskPriority,
    pub due_at: Option<DateTime<Utc>>,
    /// Optimistic-locking version. Starts at 1, increments on every update.
    /// Send it back in PATCH; a stale version yields `409 conflict`.
    pub version: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl TaskResponse {
    pub fn cursor_position(&self, sort: TaskSort) -> CursorPosition {
        CursorPosition {
            sort,
            id: self.id,
            created_at: self.created_at,
            due_at: self.due_at,
        }
    }
}

pub fn task_from_row(row: &sqlx::postgres::PgRow) -> Result<TaskResponse, AppError> {
    let status_raw: String = row.try_get("status")?;
    let priority_raw: String = row.try_get("priority")?;
    // The database CHECK constraints guarantee these parse; a failure here is
    // corrupt data, surfaced as a generic 500 (details stay server-side).
    let status = TaskStatus::parse(&status_raw)
        .map_err(|_| AppError::Internal("corrupt task status in database".into()))?;
    let priority = TaskPriority::parse(&priority_raw)
        .map_err(|_| AppError::Internal("corrupt task priority in database".into()))?;
    Ok(TaskResponse {
        id: row.try_get("id")?,
        user_id: row.try_get("user_id")?,
        title: row.try_get("title")?,
        description: row.try_get("description")?,
        status,
        priority,
        due_at: row.try_get("due_at")?,
        version: row.try_get("version")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateTaskRequest {
    #[validate(length(min = 1, max = 200, message = "title must be 1 to 200 characters"))]
    pub title: String,
    #[validate(length(max = 5000, message = "description must be at most 5000 characters"))]
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub status: Option<TaskStatus>,
    #[serde(default)]
    pub priority: Option<TaskPriority>,
    #[serde(default)]
    pub due_at: Option<DateTime<Utc>>,
}

/// PATCH body. Every field is optional except `version` (required,
/// optimistic locking). `description: null` / `due_at: null` clear the field;
/// omitting them leaves them unchanged — hence `Option<Option<T>>`.
///
/// `#[schema(...)]` on the clearable fields keeps the generated OpenAPI
/// honest about nullability.
#[derive(Debug, Deserialize, Validate, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateTaskRequest {
    #[validate(length(min = 1, max = 200, message = "title must be 1 to 200 characters"))]
    #[serde(default)]
    pub title: Option<String>,
    #[validate(length(max = 5000, message = "description must be at most 5000 characters"))]
    #[serde(default)]
    pub description: Option<Option<String>>,
    #[serde(default)]
    pub status: Option<TaskStatus>,
    #[serde(default)]
    pub priority: Option<TaskPriority>,
    #[serde(default)]
    pub due_at: Option<Option<DateTime<Utc>>>,
    #[validate(range(min = 1, message = "version must be at least 1"))]
    pub version: i32,
}

/// Query parameters for `GET /tasks`. Parsed manually in the service so bad
/// enum/limit/cursor values produce the shared `422` envelope.
#[derive(Debug, Deserialize, Default)]
pub struct ListTasksQuery {
    pub status: Option<String>,
    pub priority: Option<String>,
    pub sort: Option<String>,
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskListResponse {
    pub items: Vec<TaskResponse>,
    /// Opaque cursor for the next page, or `null` when this is the last page.
    pub next_cursor: Option<String>,
}

/// Fully parsed list filter passed from the service to the repository.
#[derive(Debug, Clone)]
pub struct TaskListFilter {
    pub status: Option<TaskStatus>,
    pub priority: Option<TaskPriority>,
    pub sort: TaskSort,
    pub cursor: Option<CursorPosition>,
    pub limit: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_serde_uses_snake_case() {
        assert_eq!(
            serde_json::to_string(&TaskStatus::InProgress).expect("serialize"),
            "\"in_progress\""
        );
        let parsed: TaskStatus =
            serde_json::from_str("\"in_progress\"").expect("deserialize");
        assert_eq!(parsed, TaskStatus::InProgress);
    }

    #[test]
    fn cursor_roundtrip_preserves_position() {
        let position = CursorPosition {
            sort: TaskSort::DueAsc,
            id: Uuid::new_v4(),
            created_at: DateTime::parse_from_rfc3339("2026-12-27T10:00:00Z")
                .expect("date")
                .with_timezone(&Utc),
            due_at: None,
        };
        let encoded = encode_cursor(&position);
        assert!(!encoded.contains('='));
        let decoded = decode_cursor(&encoded).expect("decode");
        assert_eq!(decoded, position);
    }

    #[test]
    fn invalid_cursor_is_a_validation_error() {
        let err = decode_cursor("!!!not-base64!!!").expect_err("must fail");
        assert!(matches!(err, AppError::Validation { .. }));
    }

    #[test]
    fn sort_parse_accepts_only_documented_values() {
        assert_eq!(TaskSort::parse("due_at_desc").expect("ok"), TaskSort::DueDesc);
        assert!(TaskSort::parse("title; DROP TABLE tasks").is_err());
    }
}
