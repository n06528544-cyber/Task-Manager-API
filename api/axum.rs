//! Vercel function entry point. This file only wires things up: it builds
//! the shared router once per function instance (so the pool is created
//! once) and hands it to `vercel_runtime` behind `VercelLayer`.
//!
//! If configuration is missing/invalid or the database is unreachable at
//! cold start, the function serves the degraded health/docs router instead
//! of crashing — a misconfigured deploy then looks different from broken
//! code in smoke tests and logs, and recovers on the next cold start after
//! the environment is fixed.

use taskforge_api::config::Config;
use tower::ServiceBuilder;
use vercel_runtime::{Error, axum::VercelLayer};

#[tokio::main]
async fn main() -> Result<(), Error> {
    let _ = dotenvy::dotenv();
    taskforge_api::init_tracing();

    let app = match Config::from_env() {
        Ok(config) => match taskforge_api::build_app(config).await {
            Ok(app) => app,
            Err(err) => {
                tracing::error!(
                    error = %err,
                    "failed to build app (database unreachable?); serving degraded router"
                );
                taskforge_api::degraded_router()
            }
        },
        Err(err) => {
            tracing::error!(
                error = %err,
                "invalid environment configuration; serving degraded router"
            );
            taskforge_api::degraded_router()
        }
    };

    let app = ServiceBuilder::new()
        .layer(VercelLayer::new())
        .service(app);
    vercel_runtime::run(app).await
}
