//! Removes from storage the files of deleted libraries, and those that others have
//! replaced. Their keys are kept until this is done, so that none is forgotten when
//! storage does not answer or when the server stops.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use sqlx::{PgConnection, PgPool};

use crate::content::{self, Content};
use crate::storage::EncryptedStore;

/// How many files to remove between two looks at the database.
const BATCH: i64 = 100;
/// Batches that a request removes: someone waits for its answer, and the server does the rest.
const MAX_BATCHES: usize = 3;
/// Files that cannot be removed, one after the other, before giving up until the next time.
const MAX_FAILURES: usize = 5;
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

/// Removes all that can be. Files that resist do not hold the others, and give an error at
/// the end. One at a time, because this holds a connection to the database while storage
/// answers: when someone else is at it, they do it for all.
pub async fn remove(pool: &PgPool, store: &Arc<EncryptedStore>) -> Result<()> {
    remove_batches(pool, store, usize::MAX).await
}

/// Same, during a request: only a part when there are many.
pub async fn remove_some(pool: &PgPool, store: &Arc<EncryptedStore>) -> Result<()> {
    remove_batches(pool, store, MAX_BATCHES).await
}

async fn remove_batches(pool: &PgPool, store: &Arc<EncryptedStore>, most: usize) -> Result<()> {
    let Ok(_turn) = store.removing.try_lock() else {
        return Ok(());
    };
    let mut failed: Vec<String> = Vec::new();
    let mut error = None;
    for _ in 0..most {
        // Locked until they are gone: nothing can start to use one meanwhile. In any order, so
        // that it does not start each time with those that resist.
        let mut tx = pool.begin().await?;
        let keys: Vec<String> = sqlx::query_scalar(
            "SELECT object_key FROM discarded_files \
                 WHERE removable_at <= now() AND (size = 0 OR NOT $2) \
                 AND object_key <> ALL($3) ORDER BY random() LIMIT $1 \
             FOR UPDATE SKIP LOCKED",
        )
        .bind(BATCH)
        .bind(EXPORTS.load(Ordering::SeqCst) > 0)
        .bind(&failed)
        .fetch_all(&mut *tx)
        .await?;
        if keys.is_empty() {
            break;
        }
        let store = store.clone();
        let (removed, resisting, problem) = tokio::task::spawn_blocking(move || {
            let (mut removed, mut resisting, mut problem) = (Vec::new(), Vec::new(), None);
            for key in keys {
                match store.delete(&key) {
                    Ok(()) => removed.push(key),
                    Err(e) => {
                        resisting.push(key);
                        problem = Some(e);
                    }
                }
                // The storage itself does not answer.
                if removed.is_empty() && resisting.len() >= MAX_FAILURES {
                    break;
                }
            }
            (removed, resisting, problem)
        })
        .await?;
        sqlx::query("DELETE FROM discarded_files WHERE object_key = ANY($1)")
            .bind(&removed)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        error = error.or(problem);
        failed.extend(resisting);
        if removed.is_empty() && failed.len() >= MAX_FAILURES {
            break;
        }
    }
    error.map_or(Ok(()), Err)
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
         OR EXISTS (SELECT FROM reading_copies WHERE object_key = $1) \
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
            let temporary = tokio::task::spawn_blocking(move || {
                content::clean_temporary(&std::env::temp_dir(), before)
            });
            match temporary.await {
                Ok(Ok(0)) => {}
                Ok(Ok(removed)) => tracing::info!(removed, "old temporary files removed"),
                Ok(Err(e)) => tracing::warn!(error = %e, "removing old temporary files"),
                Err(e) => tracing::warn!(error = %e, "removing old temporary files"),
            }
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
    async fn a_file_that_resists_does_not_hold_the_others(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let mut keys = Vec::new();
        for _ in 0..3 {
            keys.push(app.store.store(b"content").unwrap());
        }
        keys.sort();
        for key in &keys {
            sqlx::query(
                "INSERT INTO discarded_files (object_key, removable_at) VALUES ($1, now())",
            )
            .bind(key)
            .execute(&pool)
            .await
            .unwrap();
        }
        // A folder cannot be removed as a file.
        let file = app.dir.join(&keys[0]);
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(remove(&pool, &app.store).await.is_err());
        let left: Vec<String> = sqlx::query_scalar("SELECT object_key FROM discarded_files")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(left, keys[..1]);
        std::fs::remove_dir(&file).unwrap();
        // Someone is at it already.
        let turn = app.store.removing.lock().await;
        remove(&pool, &app.store).await.unwrap();
        let left = "SELECT count(*) FROM discarded_files";
        let count = || sqlx::query_scalar::<_, i64>(left).fetch_one(&pool);
        assert_eq!(count().await.unwrap(), 1);
        drop(turn);
        remove(&pool, &app.store).await.unwrap();
        assert_eq!(count().await.unwrap(), 0);
    }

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

    #[sqlx::test]
    async fn a_request_only_removes_a_part(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let most = MAX_BATCHES as i64 * BATCH;
        // Those that storage does not have are as good as removed.
        sqlx::query(
            "INSERT INTO discarded_files (object_key, removable_at) \
             SELECT md5(n::text), now() FROM generate_series(1, $1) n",
        )
        .bind(most + 7)
        .execute(&pool)
        .await
        .unwrap();
        let left = "SELECT count(*) FROM discarded_files";
        let count = || sqlx::query_scalar::<_, i64>(left).fetch_one(&pool);
        remove_some(&pool, &app.store).await.unwrap();
        assert_eq!(count().await.unwrap(), 7);
        remove(&pool, &app.store).await.unwrap();
        assert_eq!(count().await.unwrap(), 0);
    }
}
