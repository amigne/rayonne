use crate::config::Config;
use sqlx::postgres::{PgPool, PgPoolOptions};
use std::time::Duration;

/// More than three people can use at the same time ([`crate::auth::share`]).
const MAX_CONNECTIONS: u32 = 20;

/// Whether two transactions waited for each other. One of them is stopped, and can be tried
/// again.
pub fn is_deadlock(e: &sqlx::Error) -> bool {
    let code = e.as_database_error().and_then(|e| e.code());
    code.as_deref() == Some("40P01")
}

/// How many times a transaction that others stopped this way is made.
pub const TRIES: usize = 3;

/// Opens a pool of connections to PostgreSQL.
pub async fn connect(config: &Config) -> anyhow::Result<PgPool> {
    let pool = PgPoolOptions::new()
        .max_connections(MAX_CONNECTIONS)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&config.database_url)
        .await?;
    Ok(pool)
}
