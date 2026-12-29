//! Background work: text of the books and of their scans, then vectors, colours and lengths, smaller
//! files, questions about many books, completion of new ones, and imports.
//!
//! It runs in the server, or in a process of its own (`rayonne worker`) if the
//! server has `RAYONNE_WORKER=external`.

use std::sync::Arc;
use std::time::Duration;

use sqlx::{PgConnection, PgPool};

use crate::batches::Batches;
use crate::clean::job::Cleaner;
use crate::complete::job::Completer;
use crate::imports::job::{Importer, Setup};
use crate::indexer::Indexer;
use crate::looks::Looks;
use crate::scans::copies::Copier;
use crate::scans::job::Reader;
use crate::settings::Settings;
use crate::sources::Pace;
use crate::storage::EncryptedStore;
use crate::vectors::VectorIndexer;

/// Any number, as long as nothing else uses it in this database.
const LOCK: i64 = 0x0072_6179_6f6e_6e65;
/// Between two looks at the connection that has the lock, and how long it can take to answer.
const CHECK_EVERY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
const ANSWER: Duration = Duration::from_secs(30);

/// Works for as long as the process, once no other process does.
pub async fn run(
    pool: PgPool,
    store: Arc<EncryptedStore>,
    settings: Arc<Settings>,
    pace: Arc<Pace>,
    imports: Setup,
) {
    loop {
        let lock = wait(&pool).await;
        tracing::info!("background work started");
        let (pool, store, settings) = (pool.clone(), store.clone(), settings.clone());
        // Another process can take the lock as soon as it is lost.
        tokio::select! {
            () = work(pool, store, settings, pace.clone(), imports.clone()) => {}
            () = lost(lock) => {
                tracing::warn!("the database closed the connection: background work stopped");
            }
        }
    }
}

/// Waits until no other process does the work.
async fn wait(pool: &PgPool) -> PgConnection {
    let mut waiting = false;
    loop {
        match lock(pool).await {
            Ok(Some(connection)) => return connection,
            Ok(None) if !waiting => {
                waiting = true;
                tracing::info!("another process does the background work, waiting");
            }
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "starting the background work"),
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}

/// Ends when the lock is lost with its connection, such as when the database restarts.
async fn lost(mut lock: PgConnection) {
    loop {
        tokio::time::sleep(CHECK_EVERY).await;
        let check = sqlx::query("SELECT 1").execute(&mut lock);
        if !matches!(tokio::time::timeout(ANSWER, check).await, Ok(Ok(_))) {
            return;
        }
    }
}

async fn work(
    pool: PgPool,
    store: Arc<EncryptedStore>,
    settings: Arc<Settings>,
    pace: Arc<Pace>,
    imports: Setup,
) {
    tokio::join!(
        Indexer::new(pool.clone(), store.clone()).run(),
        Looks::new(pool.clone(), store.clone()).run(),
        Reader::new(pool.clone(), store.clone()).run(),
        Copier::new(pool.clone(), store.clone()).run(),
        Cleaner::new(pool.clone(), store.clone()).run(),
        VectorIndexer::new(pool.clone(), settings.clone()).run(),
        Batches::new(pool.clone(), settings.clone(), pace.clone()).run(),
        Importer::new(pool.clone(), store.clone(), imports).run(),
        Completer::new(pool, store, settings, pace).run()
    );
}

/// Takes the lock, which lasts as long as the connection returned.
async fn lock(pool: &PgPool) -> Result<Option<PgConnection>, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let taken: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
        .bind(LOCK)
        .fetch_one(&mut *connection)
        .await?;
    Ok(taken.then(|| connection.detach()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test]
    async fn the_work_ends_with_its_lock(pool: PgPool) {
        let mut first = lock(&pool).await.unwrap().unwrap();
        assert!(lock(&pool).await.unwrap().is_none());
        let process: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut first)
            .await
            .unwrap();
        let end = tokio::spawn(lost(first));
        tokio::time::sleep(CHECK_EVERY * 2).await;
        assert!(!end.is_finished());
        // As when the database restarts.
        sqlx::query("SELECT pg_terminate_backend($1)")
            .bind(process)
            .execute(&pool)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(20), end)
            .await
            .unwrap()
            .unwrap();
        assert!(lock(&pool).await.unwrap().is_some());
    }
}
