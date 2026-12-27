//! Apply database migrations with `DATABASE_URL` (use a *direct*, non-pooled
//! connection string here — CI does exactly this before running tests, and
//! deploys should run it before promoting a release).

use std::error::Error;

use sqlx::postgres::PgPoolOptions;
use taskforge_api::config::Config;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let _ = dotenvy::dotenv();
    taskforge_api::init_tracing();

    let config = Config::from_env()?;
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&config.database_url)
        .await?;
    taskforge_api::run_migrations(&pool).await?;
    pool.close().await;
    println!("migrations applied");
    Ok(())
}
