//! The outlines of CBR files (see [`Outline`]), kept in the database, encrypted: they have the
//! names of the pages. They are made in the background, or when a comic is opened before.

use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use sqlx::PgPool;
use uuid::Uuid;

use crate::comic::{blocking, Comic};
use crate::error::AppError;
use crate::partial::Outline;
use crate::storage::EncryptedStore;

const POLL: Duration = Duration::from_secs(10);
/// How long to leave files alone after a problem that is not theirs.
const RETRY: Duration = Duration::from_secs(600);
/// A larger one is not kept: the list is made again each time.
const MAX_BYTES: u64 = 4 << 20;

fn purpose(key: &str) -> String {
    format!("outline:{key}")
}

fn pack(outline: &Outline) -> Result<Option<Vec<u8>>> {
    let mut packed = DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    let mut size = 8;
    packed.write_all(&outline.len.to_le_bytes())?;
    for (start, bytes) in &outline.parts {
        size += 16 + bytes.len() as u64;
        if size > MAX_BYTES {
            return Ok(None);
        }
        packed.write_all(&start.to_le_bytes())?;
        packed.write_all(&(bytes.len() as u64).to_le_bytes())?;
        packed.write_all(bytes)?;
    }
    Ok(Some(packed.finish()?))
}

fn unpack(packed: &[u8]) -> Result<Outline> {
    let mut all = Vec::new();
    DeflateDecoder::new(packed)
        .take(MAX_BYTES + 1)
        .read_to_end(&mut all)?;
    ensure!(all.len() as u64 <= MAX_BYTES, "too large");
    let mut rest = &all[..];
    let number = |rest: &mut &[u8]| -> Result<u64> {
        let (number, after) = rest.split_first_chunk().context("cut")?;
        *rest = after;
        Ok(u64::from_le_bytes(*number))
    };
    let mut outline = Outline {
        len: number(&mut rest)?,
        parts: Vec::new(),
    };
    while !rest.is_empty() {
        let start = number(&mut rest)?;
        let size = usize::try_from(number(&mut rest)?)?;
        let (bytes, after) = rest.split_at_checked(size).context("cut")?;
        outline.parts.push((start, bytes.to_vec()));
        rest = after;
    }
    Ok(outline)
}

/// The outline of a stored file, if it is known.
pub async fn find(pool: &PgPool, store: &EncryptedStore, key: &str) -> Result<Option<Outline>> {
    let sealed: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT outline FROM book_formats WHERE object_key = $1 AND outline IS NOT NULL LIMIT 1",
    )
    .bind(key)
    .fetch_optional(pool)
    .await?;
    let Some(sealed) = sealed else {
        return Ok(None);
    };
    unpack(&store.open_secret(&purpose(key), &sealed)?).map(Some)
}

/// Keeps an outline, unless the file was replaced in the meantime.
pub async fn keep(
    pool: &PgPool,
    store: &EncryptedStore,
    key: &str,
    outline: &Outline,
) -> Result<()> {
    let Some(packed) = pack(outline)? else {
        return Ok(());
    };
    let sealed = store.seal_secret(&purpose(key), &packed)?;
    sqlx::query(
        "UPDATE book_formats SET outline = $2, outline_key = object_key WHERE object_key = $1",
    )
    .bind(key)
    .bind(sealed)
    .execute(pool)
    .await?;
    Ok(())
}

/// Forgets all of them: they are made again. They cannot be read with another master key.
pub async fn forget(pool: &PgPool) -> sqlx::Result<()> {
    let sql = "UPDATE book_formats SET outline = NULL, outline_key = NULL \
               WHERE outline_key IS NOT NULL";
    sqlx::query(sql).execute(pool).await?;
    Ok(())
}

/// Makes those of the files that have none.
pub struct Outliner {
    pool: PgPool,
    store: Arc<EncryptedStore>,
    /// Objects that could not be read from storage.
    unavailable: Vec<String>,
}

impl Outliner {
    pub fn new(pool: PgPool, store: Arc<EncryptedStore>) -> Self {
        Self {
            pool,
            store,
            unavailable: Vec::new(),
        }
    }

    /// Runs for as long as the server.
    pub async fn run(mut self) {
        let mut retry = tokio::time::Instant::now() + RETRY;
        loop {
            match self.next().await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => tracing::error!(error = %format!("{e:#}"), "lists of comics"),
            }
            tokio::time::sleep(POLL).await;
            if tokio::time::Instant::now() > retry {
                self.unavailable.clear();
                retry = tokio::time::Instant::now() + RETRY;
            }
        }
    }

    /// Looks at one file. Returns false if none waits.
    pub async fn next(&mut self) -> Result<bool> {
        // Taken before it is opened: one that stops the program is not tried again.
        let waiting: Option<(Uuid, String)> = sqlx::query_as(
            "UPDATE book_formats SET outline_key = object_key WHERE id = ( \
               SELECT id FROM book_formats WHERE format = 'CBR' AND object_key IS NOT NULL \
               AND outline_key IS DISTINCT FROM object_key AND object_key <> ALL($1) LIMIT 1) \
             RETURNING book_id, object_key",
        )
        .bind(&self.unavailable)
        .fetch_optional(&self.pool)
        .await?;
        let Some((book, key)) = waiting else {
            return Ok(false);
        };
        let (store, object) = (self.store.clone(), key.clone());
        match blocking(move || Comic::open_parts(&store, &object, None)).await {
            Ok(Some((_, Some(outline)))) => keep(&self.pool, &self.store, &key, &outline).await?,
            Ok(_) => {}
            Err(AppError::Internal(error)) => {
                tracing::warn!(%book, error, "the list of a comic cannot be read for now");
                sqlx::query("UPDATE book_formats SET outline_key = NULL WHERE object_key = $1")
                    .bind(&key)
                    .execute(&self.pool)
                    .await?;
                self.unavailable.push(key);
            }
            // Who opens it is told why.
            Err(_) => {}
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{rar, zip, TestApp};

    #[test]
    fn an_outline_is_the_same_once_unpacked() {
        let outline = Outline {
            len: 5000,
            parts: vec![(0, b"Rar!".to_vec()), (70, vec![]), (4000, vec![7; 900])],
        };
        let packed = pack(&outline).unwrap().unwrap();
        assert_eq!(unpack(&packed).unwrap(), outline);
        assert!(unpack(&packed[..packed.len() / 2]).is_err());
        let large = Outline {
            len: 5000,
            parts: vec![(0, vec![0; MAX_BYTES as usize])],
        };
        assert!(pack(&large).unwrap().is_none());
    }

    #[sqlx::test]
    async fn outlines_are_made_once_and_go_with_the_file(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let pages: &[(&str, &[u8])] = &[("secret name.jpg", b"1"), ("b.jpg", b"2")];
        let book = app.book(library, "CBR", &rar(pages)).await;
        // It is a ZIP archive: its list is at its end.
        app.book(library, "CBR", &zip(pages)).await;
        app.book(library, "CBR", b"nothing").await;
        app.book(library, "CBZ", &zip(pages)).await;
        let mut outliner = Outliner::new(app.pool.clone(), app.store.clone());
        for _ in 0..3 {
            assert!(outliner.next().await.unwrap());
        }
        assert!(!outliner.next().await.unwrap());

        let key = |book| {
            sqlx::query_scalar::<_, String>(
                "SELECT object_key FROM book_formats WHERE book_id = $1",
            )
            .bind(book)
            .fetch_one(&app.pool)
        };
        let first = key(book).await.unwrap();
        let outline = find(&app.pool, &app.store, &first).await.unwrap().unwrap();
        assert!(outline.parts.len() > 1);
        let kept: Vec<Vec<u8>> =
            sqlx::query_scalar("SELECT outline FROM book_formats WHERE outline IS NOT NULL")
                .fetch_all(&app.pool)
                .await
                .unwrap();
        assert_eq!(kept.len(), 1);
        // Names of pages are not readable in the database.
        assert!(memchr::memmem::find(&kept[0], b"secret").is_none());

        // One that another key protects is made again.
        forget(&app.pool).await.unwrap();
        assert!(find(&app.pool, &app.store, &first).await.unwrap().is_none());
        while outliner.next().await.unwrap() {}
        assert!(find(&app.pool, &app.store, &first).await.unwrap().is_some());

        // Another file: the outline of the old one is gone, and is not taken for its own.
        let other = app.store.store(&rar(&[("c.jpg", b"3")])).unwrap();
        sqlx::query("UPDATE book_formats SET object_key = $2 WHERE book_id = $1")
            .bind(book)
            .bind(&other)
            .execute(&app.pool)
            .await
            .unwrap();
        assert!(find(&app.pool, &app.store, &other).await.unwrap().is_none());
        keep(&app.pool, &app.store, &first, &outline).await.unwrap();
        assert!(find(&app.pool, &app.store, &first).await.unwrap().is_none());
        assert!(outliner.next().await.unwrap());
        assert!(find(&app.pool, &app.store, &other).await.unwrap().is_some());

        // What cannot be read for now is tried again later.
        sqlx::query("UPDATE book_formats SET object_key = $2 WHERE book_id = $1")
            .bind(book)
            .bind(EncryptedStore::new_name())
            .execute(&app.pool)
            .await
            .unwrap();
        assert!(outliner.next().await.unwrap());
        assert!(!outliner.next().await.unwrap());
        outliner.unavailable.clear();
        assert!(outliner.next().await.unwrap());
    }
}
