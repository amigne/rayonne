//! Keeps the commands that change keys or files apart from the server and the worker: a file
//! stored in the meantime would keep the former key.

use std::time::Duration;

use anyhow::{bail, Context, Result};
use sqlx::{PgConnection, PgPool};

/// Any number, as long as nothing else uses it in this database.
const LOCK: i64 = 0x0072_756e_6e69_6e67;
const CHECK_EVERY: Duration = Duration::from_secs(10);
const TRY_EVERY: Duration = Duration::from_millis(100);
const TRIES: usize = 20;

const BUSY: &str = "a command is changing the keys or the files. Start again once it is done";

/// Tells the commands that this process runs, for as long as it does. Fails if one works.
pub async fn announce(pool: &PgPool) -> Result<()> {
    let Some(connection) = lock(pool, "SELECT pg_try_advisory_lock_shared($1)").await? else {
        bail!(BUSY);
    };
    tokio::spawn(keep(pool.clone(), connection));
    Ok(())
}

/// The lock is lost with its connection, such as when the database restarts.
async fn keep(pool: PgPool, mut connection: PgConnection) {
    loop {
        tokio::time::sleep(CHECK_EVERY).await;
        if sqlx::query("SELECT 1")
            .execute(&mut connection)
            .await
            .is_ok()
        {
            continue;
        }
        match lock(&pool, "SELECT pg_try_advisory_lock_shared($1)").await {
            Ok(Some(new)) => connection = new,
            Ok(None) => {
                tracing::error!("{BUSY}");
                std::process::exit(1);
            }
            Err(e) => tracing::warn!(error = %e, "the database does not answer"),
        }
    }
}

/// Makes sure that no server and no worker runs, for as long as the connection returned.
pub async fn alone(pool: &PgPool) -> Result<PgConnection> {
    let lock = lock(pool, "SELECT pg_try_advisory_lock($1)").await?;
    lock.context(
        "the server, the worker or another command runs. Nothing was changed. \
         Stop them first; with Docker: docker compose stop app worker",
    )
}

/// Asks for the lock for a moment: that of a process that has just ended is still there until
/// the database notices it.
async fn lock(pool: &PgPool, sql: &'static str) -> Result<Option<PgConnection>, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    for _ in 0..TRIES {
        let taken: bool = sqlx::query_scalar(sql)
            .bind(LOCK)
            .fetch_one(&mut *connection)
            .await?;
        if taken {
            return Ok(Some(connection.detach()));
        }
        tokio::time::sleep(TRY_EVERY).await;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Connection;

    #[sqlx::test]
    async fn commands_and_servers_do_not_run_together(pool: PgPool) {
        let command = alone(&pool).await.unwrap();
        assert!(alone(&pool).await.is_err());
        let refused = announce(&pool).await.unwrap_err();
        assert_eq!(refused.to_string(), BUSY);

        // The next one does not wait for the database to notice.
        command.close().await.unwrap();
        // A server and a worker.
        announce(&pool).await.unwrap();
        announce(&pool).await.unwrap();
        let refused = alone(&pool).await.unwrap_err().to_string();
        assert!(refused.contains("docker compose stop app worker"));
    }
}
