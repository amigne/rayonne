use crate::config::Config;
use sqlx::postgres::{PgPool, PgPoolOptions};
use std::time::{Duration, Instant};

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

/// Whether the database was absent for a moment: it restarts, or the connection was cut. Nobody
/// then knows whether a transaction that was ending was kept.
pub fn is_absent(e: &sqlx::Error) -> bool {
    use sqlx::Error::{Io, PoolTimedOut, Protocol, WorkerCrashed};
    let code = e.as_database_error().and_then(|e| e.code());
    matches!(e, Io(_) | PoolTimedOut | Protocol(_) | WorkerCrashed)
        // The connection, and then an administrator who stops the database, or its start.
        || code.is_some_and(|code| code.starts_with("08") || code.starts_with("57P"))
}

/// Counts the tries of a transaction that others can stop, because each waited for the other.
#[derive(Default)]
pub struct Tries(usize);

impl Tries {
    /// Whether to make it again after this error.
    pub fn again(&mut self, e: &sqlx::Error) -> bool {
        self.0 += 1;
        is_deadlock(e) && self.0 < TRIES
    }
}

/// How long a task in the background waits for the database, and between two tries.
const ABSENCE: Duration = Duration::from_secs(15 * 60);
const PAUSE: Duration = Duration::from_secs(2);

/// For a task that must not stop halfway when the database is absent for a moment.
pub struct Patience(Instant);

impl Patience {
    pub fn new() -> Self {
        Self(Instant::now())
    }

    /// Whether to try again after this error. Waits before that.
    pub async fn again(&self, e: &sqlx::Error) -> bool {
        let may = (is_absent(e) || is_deadlock(e)) && self.0.elapsed() < ABSENCE;
        if may {
            tracing::warn!(error = %e, "trying again");
            tokio::time::sleep(PAUSE).await;
        }
        may
    }
}

/// Opens a pool of connections to PostgreSQL.
pub async fn connect(config: &Config) -> anyhow::Result<PgPool> {
    let pool = PgPoolOptions::new()
        .max_connections(MAX_CONNECTIONS)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&config.database_url)
        .await?;
    Ok(pool)
}
