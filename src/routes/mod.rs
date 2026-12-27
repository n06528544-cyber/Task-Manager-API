//! HTTP handlers and the OpenAPI document. Router assembly lives in
//! `crate::router` (`src/lib.rs`) so Vercel, the local server, and tests all
//! share exactly one router.

pub mod auth;
pub mod health;
pub mod tasks;

use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};

use crate::error::ErrorEnvelope;
use crate::models::auth::{
    AuthResponse, LoginRequest, LogoutRequest, RefreshRequest, RegisterRequest,
};
use crate::models::task::{
    CreateTaskRequest, TaskListResponse, TaskPriority, TaskResponse, TaskStatus,
    UpdateTaskRequest,
};
use crate::models::user::UserPublic;
use crate::routes::health::{HealthResponse, ReadyResponse};

/// Adds the `bearer_auth` HTTP security scheme (JWT in the `Authorization`
/// header) to the generated OpenAPI document.
struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "bearer_auth",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("JWT")
                        .description(Some("Access token from register or login"))
                        .build(),
                ),
            );
        }
    }
}

/// OpenAPI document served at `/openapi.json`, with Swagger UI at `/docs`.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "taskforge-api",
        version = "0.1.0",
        description = "Portfolio REST API: register, log in, and manage your own tasks.",
        license(name = "MIT")
    ),
    paths(
        health::health,
        health::ready,
        auth::register,
        auth::login,
        auth::refresh,
        auth::logout,
        auth::me,
        tasks::list_tasks,
        tasks::create_task,
        tasks::get_task,
        tasks::update_task,
        tasks::delete_task
    ),
    components(
        schemas(
            AuthResponse,
            RegisterRequest,
            LoginRequest,
            RefreshRequest,
            LogoutRequest,
            UserPublic,
            TaskResponse,
            TaskListResponse,
            TaskStatus,
            TaskPriority,
            CreateTaskRequest,
            UpdateTaskRequest,
            HealthResponse,
            ReadyResponse,
            ErrorEnvelope
        )
    ),
    modifiers(&SecurityAddon),
    tags(
        (name = "auth", description = "Registration, login and token rotation"),
        (name = "tasks", description = "The caller's own tasks"),
        (name = "system", description = "Liveness and readiness probes")
    )
)]
pub struct ApiDoc;
