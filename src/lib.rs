//! taskforge-api library.
//!
//! [`router`] builds the full Axum router from an [`AppState`]; the Vercel
//! function (`api/axum.rs`), the local server (`src/bin/local.rs`), and the
//! integration tests all share it. [`build_app`] additionally creates the
//! connection pool from a [`Config`].

pub mod auth;
pub mod config;
pub mod error;
pub mod models;
pub mod repositories;
pub mod routes;
pub mod services;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::{get, post};
use sqlx_postgres::PgPool;
use sqlx_postgres::PgPoolOptions;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

use crate::config::Config;
use crate::error::{AppError, REQUEST_ID};
use crate::routes::ApiDoc;

/// Shared application state. `PgPool` is clone-cheap; `Config` sits behind
/// an `Arc` so cloning state per request is cheap.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
}

/// Request id carried in request extensions (and the error envelope, via the
/// task-local in `error`), echoed back as the `x-request-id` header.
#[derive(Debug, Clone)]
pub struct RequestId(pub String);

/// Initialize `tracing` from `RUST_LOG` (default `info`). Safe to call more
/// than once; later calls are no-ops.
pub fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

/// Create the pool (once per process / function instance) and the router.
/// The pool uses the *pooled* `DATABASE_URL`; migrations are never run here.
pub async fn build_app(config: Config) -> Result<Router, AppError> {
    let pool = PgPoolOptions::new()
        .max_connections(config.pool_max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&config.database_url)
        .await?;
    let state = AppState {
        pool,
        config: Arc::new(config),
    };
    Ok(router(state))
}

/// Run the migrations from `./migrations` (relative to the working
/// directory: repo root in CI/local runs, `/app` in the Docker image).
/// Used by the `migrate` binary, the local server (opt-in), and tests —
/// never at Vercel function startup. Loaded at runtime instead of via
/// the `migrate!` macro so the `macros` feature — and the MySQL/SQLite
/// drivers it pulls into this Postgres-only build — stays out (ADR-009).
pub async fn run_migrations(pool: &PgPool) -> Result<(), AppError> {
    let migrator = sqlx_core::migrate::Migrator::new(std::path::Path::new("migrations"))
        .await
        .map_err(|err| {
            tracing::error!(error = %err, "loading migrations failed");
            AppError::Internal(format!("loading migrations failed: {err}"))
        })?;
    migrator.run(pool).await.map_err(|err| {
        tracing::error!(error = %err, "database migration failed");
        AppError::Internal(format!("database migration failed: {err}"))
    })?;
    Ok(())
}

/// Build the full router from state: system routes and docs outside the
/// prefix, the versioned API under `/api/v1`, plus middleware (request ID,
/// CORS, tracing, body limit, timeout).
pub fn router(state: AppState) -> Router {
    let config = state.config.clone();

    let api_v1 = Router::new()
        .route("/auth/register", post(routes::auth::register))
        .route("/auth/login", post(routes::auth::login))
        .route("/auth/refresh", post(routes::auth::refresh))
        .route("/auth/logout", post(routes::auth::logout))
        .route("/me", get(routes::auth::me))
        .route(
            "/tasks",
            get(routes::tasks::list_tasks).post(routes::tasks::create_task),
        )
        .route(
            "/tasks/{id}",
            get(routes::tasks::get_task)
                .patch(routes::tasks::update_task)
                .delete(routes::tasks::delete_task),
        );

    let app = Router::new()
        .route("/", get(routes::health::root))
        .route("/health", get(routes::health::health))
        .route("/ready", get(routes::health::ready))
        .nest("/api/v1", api_v1)
        .merge(SwaggerUi::new("/docs").url("/openapi.json", ApiDoc::openapi()))
        .fallback(not_found_fallback)
        .with_state(state);

    layer_router(app, &config)
}

/// Health/docs-only router served by the Vercel entry point when the
/// environment or database is misconfigured, so "no DATABASE_URL" is
/// distinguishable from "code is broken" in deployment logs and smoke tests.
/// API routes answer `503 service_unavailable` in the shared envelope.
pub fn degraded_router() -> Router {
    Router::new()
        .route("/", get(routes::health::root))
        .route("/health", get(routes::health::health))
        .route("/ready", get(routes::health::ready_without_db))
        .merge(SwaggerUi::new("/docs").url("/openapi.json", ApiDoc::openapi()))
        .fallback(service_unavailable_fallback)
        .layer(axum::middleware::from_fn(request_id_middleware))
}

fn layer_router(app: Router, config: &Config) -> Router {
    app.layer(TimeoutLayer::with_status_code(
        StatusCode::REQUEST_TIMEOUT,
        Duration::from_secs(config.request_timeout_secs),
    ))
    .layer(RequestBodyLimitLayer::new(config.max_body_bytes))
    .layer(TraceLayer::new_for_http())
    .layer(build_cors(&config.cors_allowed_origins))
    .layer(axum::middleware::from_fn(request_id_middleware))
}

fn build_cors(origins: &[String]) -> CorsLayer {
    let values: Vec<HeaderValue> = origins
        .iter()
        .filter_map(|origin| HeaderValue::from_str(origin).ok())
        .collect();
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(values))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
}

async fn not_found_fallback() -> AppError {
    AppError::not_found("route")
}

async fn service_unavailable_fallback() -> AppError {
    AppError::ServiceUnavailable("service is not configured".to_owned())
}

async fn request_id_middleware(mut request: Request, next: Next) -> Response {
    let incoming = request
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| is_safe_request_id(value))
        .map(str::to_owned);
    let request_id = incoming.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    request
        .extensions_mut()
        .insert(RequestId(request_id.clone()));

    let mut response = REQUEST_ID
        .scope(request_id.clone(), next.run(request))
        .await;
    if let Ok(value) = HeaderValue::from_str(&request_id) {
        response.headers_mut().insert("x-request-id", value);
    }
    response
}

fn is_safe_request_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
