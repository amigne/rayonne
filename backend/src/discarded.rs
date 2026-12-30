//! Removes from storage the files of deleted libraries, and those that others have
//! replaced. Their keys are kept until this is done, so that none is forgotten when
//! storage does not answer or when the server stops.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use sqlx::{PgConnection, PgPool};

use crate::content::Content;
use crate::storage::EncryptedStore;

/// How many files to remove between two looks at the database.
const BATCH: i64 = 100;
/// Between two looks for transfers that were never finished.
const CLEANING: Duration = Duration::from_secs(6 * 3600);
/// Age of a transfer that nobody makes any more. Another server can use the same storage.
const UNFINISHED: Duration = Duration::from_secs(48 * 3600);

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
        // Locked until they are gone: nothing can start to use one meanwhile.
        let mut tx = pool.begin().await?;
        let keys: Vec<String> = sqlx::query_scalar(
            "SELECT object_key FROM discarded_files \
                 WHERE removable_at <= now() AND (size = 0 OR NOT $2) ORDER BY 1 LIMIT $1 \
             FOR UPDATE SKIP LOCKED",
        )
        .bind(BATCH)
        .bind(EXPORTS.load(Ordering::SeqCst) > 0)
        .fetch_all(&mut *tx)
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
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        outcome?;
    }
}

/// Stores a file that nothing refers to yet. If it is not [`kept`] in the end, because the
/// request or the server stopped, it is removed later. Returns its name, size and SHA-256.
pub async fn store(
    pool: &PgPool,
    store: &Arc<EncryptedStore>,
    content: &Content,
) -> Result<(String, i64, String)> {
    let key = EncryptedStore::new_name();
    sqlx::query(
        "INSERT INTO discarded_files (object_key, removable_at) \
         VALUES ($1, now() + interval '2 days')",
    )
    .bind(&key)
    .execute(pool)
    .await?;
    let (store, name, content) = (store.clone(), key.clone(), content.clone());
    let stored = tokio::task::spawn_blocking(move || store.store_from(&name, &content[..]));
    let (size, sha) = stored.await??;
    Ok((key, size, sha))
}

/// In the transaction that gives this file to a book.
pub async fn kept(db: &mut PgConnection, key: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM discarded_files WHERE object_key = $1")
        .bind(key)
        .execute(db)
        .await?;
    Ok(())
}

/// After a failure to use files that [`store`] gave. When nobody knows whether the
/// transaction ended well, those that a book has are no longer listed, and stay.
pub async fn unused(pool: &PgPool, keys: &[&str]) -> sqlx::Result<()> {
    sqlx::query("UPDATE discarded_files SET removable_at = now() WHERE object_key = ANY($1)")
        .bind(keys)
        .execute(pool)
        .await?;
    Ok(())
}

/// Whether the database names this file. It is kept if this cannot be known.
async fn is_named(pool: &PgPool, key: &str) -> bool {
    let named = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM book_formats WHERE object_key = $1) \
         OR EXISTS (SELECT FROM books WHERE cover_object_key = $1 OR previous_cover_key = $1) \
         OR EXISTS (SELECT FROM scan_copies WHERE object_key = $1) \
         OR EXISTS (SELECT FROM imports WHERE catalogue_key = $1)",
    );
    named.bind(key).fetch_one(pool).await.unwrap_or(true)
}

/// Tries again what could not be removed, for as long as the server runs.
pub async fn keep_removing(pool: PgPool, store: Arc<EncryptedStore>) {
    let mut cleaned: Option<Instant> = None;
    loop {
        if let Err(e) = remove(&pool, &store).await {
            tracing::warn!(error = %e, "removing discarded files");
        }
        if cleaned.is_none_or(|last| last.elapsed() > CLEANING) {
            cleaned = Some(Instant::now());
            let store = store.clone();
            let before = SystemTime::now() - UNFINISHED;
            let (pool, server) = (pool.clone(), tokio::runtime::Handle::current());
            let is_named = move |key: &str| server.block_on(is_named(&pool, key));
            match tokio::task::spawn_blocking(move || store.clean(before, &is_named)).await {
                Ok(Ok(0)) => {}
                Ok(Ok(removed)) => tracing::info!(removed, "unfinished transfers removed"),
                Ok(Err(e)) => {
                    tracing::warn!(error = %format!("{e:#}"), "removing unfinished transfers")
                }
                Err(e) => tracing::warn!(error = %e, "removing unfinished transfers"),
            }
        }
        tokio::time::sleep(Duration::from_secs(600)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{epub, TestApp};

    #[sqlx::test]
    async fn a_file_that_no_book_got_is_removed_later(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let content = Content::from(b"content".to_vec());
        let (key, size, _) = store(&pool, &app.store, &content).await.unwrap();
        assert_eq!(size, 7);
        remove(&pool, &app.store).await.unwrap();
        assert!(app.store.load(&key).is_ok(), "it may still be used");
        sqlx::query("UPDATE discarded_files SET removable_at = now()")
            .execute(&pool)
            .await
            .unwrap();
        remove(&pool, &app.store).await.unwrap();
        assert!(app.store.load(&key).is_err());

        // That of a book stays.
        let library = app.library().await;
        let admin = app.member(library, "admin", true).await;
        app.upload(&admin, library, "a.epub", &epub(&["text"]))
            .await;
        let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM discarded_files")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(waiting, 0);
    }
}
