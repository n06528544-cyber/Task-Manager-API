//! Normal HTTP server for local development and Docker.
//!
//! Migrations run here only when `RUN_MIGRATIONS=true` (the docker-compose
//! setup); production/serverless never migrates at startup — CI runs the
//! `migrate` binary with a direct database URL instead.

use std::error::Error;
use std::sync::Arc;

use sqlx::postgres::PgPoolOptions;
use taskforge_api::config::Config;
use taskforge_api::AppState;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let _ = dotenvy::dotenv();
    taskforge_api::init_tracing();

    let config = Config::from_env()?;
    let pool = PgPoolOptions::new()
        .max_connections(config.pool_max_connections)
        .connect(&config.database_url)
        .await?;

    if std::env::var("RUN_MIGRATIONS").as_deref() == Ok("true") {
        taskforge_api::run_migrations(&pool).await?;
        tracing::info!("database migrations applied (RUN_MIGRATIONS=true)");
    }

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(8080);
    let state = AppState {
        pool,
        config: Arc::new(config),
    };
    let app = taskforge_api::router(state);

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!(port, "taskforge-api listening");
    axum::serve(listener, app).await?;
    Ok(())
}
