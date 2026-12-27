//! `/api/v1/tasks` handlers. Every handler takes [`AuthUser`]; ownership is
//! enforced in the repository (`user_id` filter) and surfaced as `404`.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use uuid::Uuid;

use crate::AppState;
use crate::auth::AuthUser;
use crate::error::{
    AppError, ErrorEnvelope, from_json_rejection, from_path_rejection, from_query_rejection,
};
use crate::models::task::{
    CreateTaskRequest, ListTasksQuery, TaskListResponse, TaskResponse, UpdateTaskRequest,
};
use crate::services;

#[utoipa::path(
    get,
    path = "/api/v1/tasks",
    tag = "tasks",
    operation_id = "listTasks",
    security(("bearer_auth" = [])),
    params(
        ("status" = Option<String>, Query, description = "Filter by status: todo, in_progress, done"),
        ("priority" = Option<String>, Query, description = "Filter by priority: low, medium, high"),
        ("sort" = Option<String>, Query, description = "Sort order: created_at_desc (default), created_at_asc, due_at_asc, due_at_desc"),
        ("limit" = Option<i64>, Query, description = "Page size, 1 to 100 (default 20)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from the previous page's next_cursor")
    ),
    responses(
        (status = 200, description = "Page of tasks owned by the caller", body = TaskListResponse),
        (status = 401, description = "Missing or invalid access token", body = ErrorEnvelope),
        (status = 422, description = "Invalid status, priority, sort, limit or cursor", body = ErrorEnvelope)
    )
)]
pub async fn list_tasks(
    auth: AuthUser,
    State(state): State<AppState>,
    query: Result<Query<ListTasksQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<TaskListResponse>, AppError> {
    let Query(query) = query.map_err(from_query_rejection)?;
    let response = services::tasks::list_tasks(&state, auth.user_id, query).await?;
    Ok(Json(response))
}

#[utoipa::path(
    post,
    path = "/api/v1/tasks",
    tag = "tasks",
    operation_id = "createTask",
    security(("bearer_auth" = [])),
    request_body = CreateTaskRequest,
    responses(
        (status = 201, description = "Created task", body = TaskResponse),
        (status = 401, description = "Missing or invalid access token", body = ErrorEnvelope),
        (status = 422, description = "Validation failed", body = ErrorEnvelope)
    )
)]
pub async fn create_task(
    auth: AuthUser,
    State(state): State<AppState>,
    payload: Result<Json<CreateTaskRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<TaskResponse>), AppError> {
    let Json(request) = payload.map_err(from_json_rejection)?;
    let task = services::tasks::create_task(&state, auth.user_id, request).await?;
    Ok((StatusCode::CREATED, Json(task)))
}

#[utoipa::path(
    get,
    path = "/api/v1/tasks/{id}",
    tag = "tasks",
    operation_id = "getTask",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "Task id")),
    responses(
        (status = 200, description = "Task", body = TaskResponse),
        (status = 401, description = "Missing or invalid access token", body = ErrorEnvelope),
        (status = 404, description = "Task not found for this user", body = ErrorEnvelope)
    )
)]
pub async fn get_task(
    auth: AuthUser,
    State(state): State<AppState>,
    path: Result<Path<Uuid>, axum::extract::rejection::PathRejection>,
) -> Result<Json<TaskResponse>, AppError> {
    let Path(id) = path.map_err(from_path_rejection)?;
    let task = services::tasks::get_task(&state, auth.user_id, id).await?;
    Ok(Json(task))
}

#[utoipa::path(
    patch,
    path = "/api/v1/tasks/{id}",
    tag = "tasks",
    operation_id = "updateTask",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "Task id")),
    request_body = UpdateTaskRequest,
    responses(
        (status = 200, description = "Updated task (version incremented)", body = TaskResponse),
        (status = 401, description = "Missing or invalid access token", body = ErrorEnvelope),
        (status = 404, description = "Task not found for this user", body = ErrorEnvelope),
        (status = 409, description = "Version conflict: the task changed since it was loaded", body = ErrorEnvelope),
        (status = 422, description = "Validation failed", body = ErrorEnvelope)
    )
)]
pub async fn update_task(
    auth: AuthUser,
    State(state): State<AppState>,
    path: Result<Path<Uuid>, axum::extract::rejection::PathRejection>,
    payload: Result<Json<UpdateTaskRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<TaskResponse>, AppError> {
    let Path(id) = path.map_err(from_path_rejection)?;
    let Json(request) = payload.map_err(from_json_rejection)?;
    let task = services::tasks::update_task(&state, auth.user_id, id, request).await?;
    Ok(Json(task))
}

#[utoipa::path(
    delete,
    path = "/api/v1/tasks/{id}",
    tag = "tasks",
    operation_id = "deleteTask",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "Task id")),
    responses(
        (status = 204, description = "Task deleted"),
        (status = 401, description = "Missing or invalid access token", body = ErrorEnvelope),
        (status = 404, description = "Task not found for this user", body = ErrorEnvelope)
    )
)]
pub async fn delete_task(
    auth: AuthUser,
    State(state): State<AppState>,
    path: Result<Path<Uuid>, axum::extract::rejection::PathRejection>,
) -> Result<StatusCode, AppError> {
    let Path(id) = path.map_err(from_path_rejection)?;
    services::tasks::delete_task(&state, auth.user_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
