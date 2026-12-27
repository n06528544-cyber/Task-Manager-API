//! Liveness (`/health`) and readiness (`/ready`) endpoints, outside the
//! `/api/v1` prefix.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Serialize;
use utoipa::ToSchema;

use crate::error::ErrorEnvelope;
use crate::AppState;

#[derive(Debug, Serialize, ToSchema)]
pub struct RootResponse {
    pub name: String,
    pub version: String,
    pub docs: String,
    pub health: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HealthResponse {
    pub status: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ReadyResponse {
    pub status: String,
    pub db: String,
}

/// Landing response for `GET /` so opening the deployed URL explains itself.
pub async fn root() -> Json<RootResponse> {
    Json(RootResponse {
        name: env!("CARGO_PKG_NAME").to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        docs: "/docs".to_owned(),
        health: "/health".to_owned(),
    })
}

#[utoipa::path(
    get,
    path = "/health",
    tag = "system",
    responses(
        (status = 200, description = "Service is up", body = HealthResponse)
    )
)]
pub async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_owned(),
    })
}

#[utoipa::path(
    get,
    path = "/ready",
    tag = "system",
    responses(
        (status = 200, description = "Service is ready and the database answers", body = ReadyResponse),
        (status = 503, description = "Database is unreachable", body = ReadyResponse)
    )
)]
pub async fn ready(
    State(state): State<AppState>,
) -> (StatusCode, Json<ReadyResponse>) {
    let probe = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        sqlx::query("SELECT 1").execute(&state.pool),
    )
    .await;
    match probe {
        Ok(Ok(_)) => (
            StatusCode::OK,
            Json(ReadyResponse {
                status: "ready".to_owned(),
                db: "ok".to_owned(),
            }),
        ),
        Ok(Err(err)) => {
            tracing::error!(error = %err, "readiness probe failed");
            not_ready()
        }
        Err(_elapsed) => {
            tracing::error!("readiness probe timed out");
            not_ready()
        }
    }
}

/// Readiness for the degraded (misconfigured) router: no pool exists.
pub async fn ready_without_db() -> (StatusCode, Json<ReadyResponse>) {
    not_ready()
}

fn not_ready() -> (StatusCode, Json<ReadyResponse>) {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(ReadyResponse {
            status: "not_ready".to_owned(),
            db: "unavailable".to_owned(),
        }),
    )
}
