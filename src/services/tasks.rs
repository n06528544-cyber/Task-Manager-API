//! Task business rules: validation, ownership (always via the repository's
//! `user_id` filter, surfaced as 404), pagination, and optimistic locking.

use uuid::Uuid;
use validator::Validate;

use crate::error::AppError;
use crate::models::task::{
    decode_cursor, encode_cursor, CreateTaskRequest, ListTasksQuery, TaskListFilter,
    TaskListResponse, TaskPriority, TaskResponse, TaskSort, TaskStatus, UpdateTaskRequest,
};
use crate::repositories::tasks::{self, TaskPatch};
use crate::AppState;

pub const DEFAULT_PAGE_LIMIT: i64 = 20;
pub const MAX_PAGE_LIMIT: i64 = 100;

fn validated_title(title: &str) -> Result<String, AppError> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err(AppError::field_error(
            "title",
            "must not be blank",
        ));
    }
    if trimmed.chars().count() > 200 {
        return Err(AppError::field_error(
            "title",
            "must be at most 200 characters",
        ));
    }
    Ok(trimmed.to_owned())
}

pub async fn create_task(
    state: &AppState,
    user_id: Uuid,
    request: CreateTaskRequest,
) -> Result<TaskResponse, AppError> {
    request.validate()?;
    let title = validated_title(&request.title)?;
    let status = request.status.unwrap_or(TaskStatus::Todo);
    let priority = request.priority.unwrap_or(TaskPriority::Medium);
    tasks::create(
        &state.pool,
        user_id,
        &title,
        request.description.as_deref(),
        status.as_str(),
        priority.as_str(),
        request.due_at,
    )
    .await
}

pub async fn list_tasks(
    state: &AppState,
    user_id: Uuid,
    query: ListTasksQuery,
) -> Result<TaskListResponse, AppError> {
    let status = match &query.status {
        Some(raw) => Some(TaskStatus::parse(raw)?),
        None => None,
    };
    let priority = match &query.priority {
        Some(raw) => Some(TaskPriority::parse(raw)?),
        None => None,
    };
    let sort = match &query.sort {
        Some(raw) => TaskSort::parse(raw)?,
        None => TaskSort::default(),
    };
    let limit = query.limit.unwrap_or(DEFAULT_PAGE_LIMIT);
    if !(1..=MAX_PAGE_LIMIT).contains(&limit) {
        return Err(AppError::field_error(
            "limit",
            format!("must be between 1 and {MAX_PAGE_LIMIT}"),
        ));
    }
    let cursor = match &query.cursor {
        Some(raw) => {
            let decoded = decode_cursor(raw)?;
            if decoded.sort != sort {
                return Err(AppError::field_error(
                    "cursor",
                    "was issued for a different sort order",
                ));
            }
            Some(decoded)
        }
        None => None,
    };

    let filter = TaskListFilter {
        status,
        priority,
        sort,
        cursor,
        limit,
    };
    // Fetch one extra row to know whether another page exists.
    let mut items = tasks::list_for_user(&state.pool, user_id, &filter).await?;
    let next_cursor = if items.len() > limit as usize {
        items.truncate(limit as usize);
        items
            .last()
            .map(|task| encode_cursor(&task.cursor_position(sort)))
    } else {
        None
    };
    Ok(TaskListResponse { items, next_cursor })
}

pub async fn get_task(
    state: &AppState,
    user_id: Uuid,
    id: Uuid,
) -> Result<TaskResponse, AppError> {
    tasks::find_by_id_for_user(&state.pool, id, user_id)
        .await?
        .ok_or_else(|| AppError::not_found("task"))
}

pub async fn update_task(
    state: &AppState,
    user_id: Uuid,
    id: Uuid,
    request: UpdateTaskRequest,
) -> Result<TaskResponse, AppError> {
    request.validate()?;
    let title = match &request.title {
        Some(raw) => Some(validated_title(raw)?),
        None => None,
    };
    let patch = TaskPatch {
        title,
        description: request.description.clone(),
        status: request.status.map(|status| status.as_str()),
        priority: request.priority.map(|priority| priority.as_str()),
        due_at: request.due_at,
    };

    match tasks::update_for_user(&state.pool, id, user_id, request.version, &patch).await? {
        Some(task) => Ok(task),
        None => {
            // Either the task does not exist for this user (404, including
            // another user's task) or its version moved on (409).
            match tasks::find_by_id_for_user(&state.pool, id, user_id).await? {
                Some(existing) => Err(AppError::version_conflict(
                    existing.version,
                    request.version,
                )),
                None => Err(AppError::not_found("task")),
            }
        }
    }
}

pub async fn delete_task(
    state: &AppState,
    user_id: Uuid,
    id: Uuid,
) -> Result<(), AppError> {
    let deleted = tasks::delete_for_user(&state.pool, id, user_id).await?;
    if deleted {
        Ok(())
    } else {
        Err(AppError::not_found("task"))
    }
}
