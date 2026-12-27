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

/// Works for as long as the process, once no other process does.
pub async fn run(
    pool: PgPool,
    store: Arc<EncryptedStore>,
    settings: Arc<Settings>,
    pace: Arc<Pace>,
    imports: Setup,
) {
    let mut waiting = false;
    let _lock = loop {
        match lock(&pool).await {
            Ok(Some(connection)) => break connection,
            Ok(None) if !waiting => {
                waiting = true;
                tracing::info!("another process does the background work, waiting");
            }
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "starting the background work"),
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    };
    tracing::info!("background work started");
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
