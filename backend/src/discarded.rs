//! Removes from storage the files of deleted libraries, and those that others have
//! replaced. Their keys are kept until this is done, so that none is forgotten when
//! storage does not answer or when the server stops.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use sqlx::PgPool;

use crate::storage::EncryptedStore;

/// How many files to remove between two looks at the database.
const BATCH: i64 = 100;

/// Exports that are being received. They know the files by their keys, some of which can
/// be those of files that cleaning has replaced since.
static EXPORTS: AtomicUsize = AtomicUsize::new(0);

/// Keeps the files that cleaning replaces, for as long as it exists.
pub struct Keep(());

impl Keep {
    pub fn new() -> Self {
        EXPORTS.fetch_add(1, Ordering::SeqCst);
        Self(())
    }
}

impl Drop for Keep {
    fn drop(&mut self) {
        EXPORTS.fetch_sub(1, Ordering::SeqCst);
    }
}

pub async fn remove(pool: &PgPool, store: &Arc<EncryptedStore>) -> Result<()> {
    loop {
        let keys: Vec<String> = sqlx::query_scalar(
            "SELECT object_key FROM discarded_files \
                 WHERE removable_at <= now() AND (size = 0 OR NOT $2) ORDER BY 1 LIMIT $1",
        )
        .bind(BATCH)
        .bind(EXPORTS.load(Ordering::SeqCst) > 0)
        .fetch_all(pool)
        .await?;
        if keys.is_empty() {
            return Ok(());
        }
        let store = store.clone();
        let (removed, outcome) = tokio::task::spawn_blocking(move || {
            let mut removed = Vec::new();
            for key in keys {
                if let Err(e) = store.delete(&key) {
                    return (removed, Err(e));
                }
                removed.push(key);
            }
            (removed, Ok(()))
        })
        .await?;
        sqlx::query("DELETE FROM discarded_files WHERE object_key = ANY($1)")
            .bind(&removed)
            .execute(pool)
            .await?;
        outcome?;
    }
}

/// Tries again what could not be removed, for as long as the server runs.
pub async fn keep_removing(pool: PgPool, store: Arc<EncryptedStore>) {
    loop {
        if let Err(e) = remove(&pool, &store).await {
            tracing::warn!(error = %e, "removing discarded files");
        }
        tokio::time::sleep(Duration::from_secs(600)).await;
    }
}
