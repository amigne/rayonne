//! Removes from storage the files of deleted libraries, and those that others have
//! replaced. Their keys are kept until this is done, so that none is forgotten when
//! storage does not answer or when the server stops.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use sqlx::PgPool;

use crate::storage::EncryptedStore;

/// How many files to remove between two looks at the database.
const BATCH: i64 = 100;

pub async fn remove(pool: &PgPool, store: &Arc<EncryptedStore>) -> Result<()> {
    loop {
        let keys: Vec<String> =
            sqlx::query_scalar("SELECT object_key FROM discarded_files ORDER BY 1 LIMIT $1")
                .bind(BATCH)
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
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}
