//! Background work: text of the books and of their scans, then vectors, colours and lengths, smaller
//! files, questions about many books, completion of new ones, and imports.
//!
//! It runs in the server, or in a process of its own (`rayonne worker`) if the
//! server has `RAYONNE_WORKER=external`.

use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt;
use sqlx::{PgConnection, PgPool};

use crate::batches::Batches;
use crate::clean::job::Cleaner;
use crate::complete::job::Completer;
use crate::imports::job::{Importer, Setup};
use crate::indexer::Indexer;
use crate::looks::Looks;
use crate::outlines::Outliner;
use crate::reading_copies::Maker;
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

/// Before a job that failed starts again.
const AGAIN: Duration = Duration::from_secs(60);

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
    let (pool, store, settings, pace) = (&pool, &store, &settings, &pace);
    tokio::join!(
        keep("text of the books", || {
            Indexer::new(pool.clone(), store.clone()).run()
        }),
        keep("colours and lengths", || {
            Looks::new(pool.clone(), store.clone()).run()
        }),
        keep("versions for reading", || {
            Maker::new(pool.clone(), store.clone()).run()
        }),
        keep("lists of comics", || {
            Outliner::new(pool.clone(), store.clone()).run()
        }),
        keep("scans", || Reader::new(pool.clone(), store.clone()).run()),
        keep("PDFs with text", || {
            Copier::new(pool.clone(), store.clone()).run()
        }),
        keep("cleaning", || {
            Cleaner::new(pool.clone(), store.clone()).run()
        }),
        keep("vectors", || {
            VectorIndexer::new(pool.clone(), settings.clone()).run()
        }),
        keep("questions about many books", || {
            Batches::new(pool.clone(), settings.clone(), pace.clone()).run()
        }),
        keep("imports", || {
            Importer::new(pool.clone(), store.clone(), imports.clone()).run()
        }),
        keep("completion", || {
            Completer::new(pool.clone(), store.clone(), settings.clone(), pace.clone()).run()
        })
    );
}

/// Starts a job again when it fails unexpectedly: the others go on meanwhile.
async fn keep<F: Future>(job: &str, start: impl Fn() -> F) {
    keep_after(AGAIN, job, start).await;
}

async fn keep_after<F: Future>(again: Duration, job: &str, start: impl Fn() -> F) {
    // What it was doing is given up: nothing of it is used again.
    while AssertUnwindSafe(start()).catch_unwind().await.is_err() {
        tracing::error!(
            job,
            "a background job failed unexpectedly, it will start again"
        );
        tokio::time::sleep(again).await;
    }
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
    use std::cell::Cell;

    use super::*;

    #[tokio::test]
    async fn a_job_that_fails_starts_again() {
        let (starts, turns) = (Cell::new(0), Cell::new(0));
        let failing = keep_after(Duration::from_millis(200), "test", || async {
            starts.set(starts.get() + 1);
            tokio::task::yield_now().await;
            assert!(starts.get() == 3, "not yet");
        });
        let other = async {
            while starts.get() < 3 {
                turns.set(turns.get() + 1);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::join!(failing, other);
        assert_eq!(starts.get(), 3);
        assert!(turns.get() > 10, "the other one went on");
    }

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
