//! Gives a good cover to new books.
//!
//! The good cover of a file is kept. Otherwise that of a source takes its place, and
//! the one before is kept to be brought back. A book without a cover has one made by
//! the interface, from its title and its authors: it is never stored nor exported.

use std::sync::Arc;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::decide::{Field, Origin, Reason};
use super::set_origin;
use crate::apart;
use crate::error::AppError;
use crate::sources::Source;
use crate::storage::EncryptedStore;

/// A cover that a source has.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposed {
    pub source: String,
    pub id: String,
    /// It is certainly that of this edition.
    pub is_exact: bool,
}

/// A book whose cover can be replaced, when it was looked at.
pub struct Poor {
    /// The cover that it has.
    key: Option<String>,
}

/// A cover to use, once stored.
pub struct Better {
    pub key: String,
    source: String,
    is_exact: bool,
}

/// Returns nothing if the cover is good, or if someone chose it.
pub async fn poor(
    pool: &PgPool,
    store: &Arc<EncryptedStore>,
    book: Uuid,
) -> Result<Option<Poor>, AppError> {
    let row: Option<(Option<String>, bool)> = sqlx::query_as(
        "SELECT cover_object_key, EXISTS (SELECT FROM book_origins o \
         WHERE o.book_id = b.id AND o.field = 'cover' AND (o.origin = 'person' OR o.confirmed)) \
         FROM books b WHERE id = $1",
    )
    .bind(book)
    .fetch_optional(pool)
    .await?;
    let Some((key, false)) = row else {
        return Ok(None);
    };
    let Some(name) = key.clone() else {
        return Ok(Some(Poor { key }));
    };
    let store = store.clone();
    let image = tokio::task::spawn_blocking(move || store.load(&name));
    let image = image.await.map_err(|e| AppError::Internal(e.to_string()))?;
    let flaw = match image {
        Ok(image) => apart::flaw(&image).await,
        Err(e) => Err(e.into()),
    };
    // The rest of the record does not wait for it.
    let flaw = flaw.unwrap_or_else(|e| {
        tracing::warn!(%book, "a cover cannot be read: {e:?}");
        None
    });
    Ok(flaw.map(|_| Poor { key }))
}

/// The first good cover among those proposed.
pub async fn better(
    store: &Arc<EncryptedStore>,
    sources: &[Source],
    proposed: &[Proposed],
) -> Result<Option<Better>, AppError> {
    for one in proposed {
        let Some(source) = sources.iter().find(|source| source.id() == one.source) else {
            continue;
        };
        let Some(image) = source.cover(&one.id).await else {
            continue;
        };
        let Some(image) = apart::cover(&image).await? else {
            continue;
        };
        if apart::flaw(&image).await?.is_some() {
            continue;
        }
        let store = store.clone();
        let stored = tokio::task::spawn_blocking(move || store.store(&image));
        let key = stored
            .await
            .map_err(|e| AppError::Internal(e.to_string()))??;
        return Ok(Some(Better {
            key,
            source: one.source.clone(),
            is_exact: one.is_exact,
        }));
    }
    Ok(None)
}

/// Replaces a poor cover, or removes that of a file when nothing is better. The book is
/// locked. Returns false if nothing changed, and then the new one is of no use.
pub async fn replace(
    db: &mut PgConnection,
    book: Uuid,
    poor: &Poor,
    better: Option<&Better>,
) -> Result<bool, AppError> {
    let (key, origin): (Option<String>, Option<Origin>) = sqlx::query_as(
        "SELECT cover_object_key, (SELECT origin FROM book_origins o \
         WHERE o.book_id = b.id AND o.field = 'cover') FROM books b WHERE id = $1",
    )
    .bind(book)
    .fetch_one(&mut *db)
    .await?;
    // Someone replaced it in the meantime.
    if key != poor.key || origin == Some(Origin::Person) {
        return Ok(false);
    }
    let Some(better) = better else {
        // Those of Calibre stay: they also go back there.
        if key.is_none() || origin != Some(Origin::File) {
            return Ok(false);
        }
        put(&mut *db, book, None).await?;
        sqlx::query("DELETE FROM book_origins WHERE book_id = $1 AND field = 'cover'")
            .bind(book)
            .execute(db)
            .await?;
        return Ok(true);
    };
    put(&mut *db, book, Some(&better.key)).await?;
    let sources = [better.source.clone()];
    set_origin(&mut *db, book, &[Field::Cover], Origin::Source, &sources).await?;
    if !better.is_exact {
        sqlx::query(
            "INSERT INTO book_doubts (book_id, field, reason) VALUES ($1, $2, $3) \
             ON CONFLICT DO NOTHING",
        )
        .bind(book)
        .bind(Field::Cover)
        .bind(Reason::Edition)
        .execute(db)
        .await?;
    }
    Ok(true)
}

/// Changes the cover, and keeps the one before. Only one is.
async fn put(db: &mut PgConnection, book: Uuid, key: Option<&str>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO discarded_files (object_key) \
         SELECT previous_cover_key FROM books WHERE id = $1 \
         AND previous_cover_key IS NOT NULL AND cover_object_key IS NOT NULL \
         ON CONFLICT DO NOTHING",
    )
    .bind(book)
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "UPDATE books SET previous_cover_key = COALESCE(cover_object_key, previous_cover_key), \
         cover_object_key = $2, has_cover = $2 IS NOT NULL, cover_color = NULL, \
         cover_color_key = NULL, last_modified = now() WHERE id = $1",
    )
    .bind(book)
    .bind(key)
    .execute(db)
    .await?;
    Ok(())
}

/// The file of a book that has no cover turned out to have one. Returns false if the book got
/// one meanwhile.
pub async fn found_in_file(db: &mut PgConnection, book: Uuid, key: &str) -> sqlx::Result<bool> {
    let lacks: Option<bool> = sqlx::query_scalar(
        "SELECT cover_object_key IS NULL AND deleted_at IS NULL AND NOT EXISTS \
         (SELECT FROM book_origins o WHERE o.book_id = b.id AND o.field = 'cover' \
          AND o.origin = 'person') FROM books b WHERE id = $1 FOR UPDATE",
    )
    .bind(book)
    .fetch_optional(&mut *db)
    .await?;
    if lacks != Some(true) {
        return Ok(false);
    }
    put(&mut *db, book, Some(key)).await?;
    set_origin(db, book, &[Field::Cover], Origin::File, &[]).await?;
    Ok(true)
}

/// Someone chose this cover.
pub async fn choose(db: &mut PgConnection, book: Uuid, key: &str) -> sqlx::Result<()> {
    put(&mut *db, book, Some(key)).await?;
    is_chosen(db, book).await
}

/// Someone wants the cover before this one, which takes its place. Returns false if
/// there is none.
pub async fn bring_back(db: &mut PgConnection, book: Uuid) -> sqlx::Result<bool> {
    let swapped = sqlx::query(
        "UPDATE books SET cover_object_key = previous_cover_key, has_cover = true, \
         previous_cover_key = cover_object_key, cover_color = NULL, cover_color_key = NULL, \
         last_modified = now() WHERE id = $1 AND previous_cover_key IS NOT NULL",
    )
    .bind(book)
    .execute(&mut *db)
    .await?;
    if swapped.rows_affected() == 0 {
        return Ok(false);
    }
    is_chosen(db, book).await?;
    Ok(true)
}

async fn is_chosen(db: &mut PgConnection, book: Uuid) -> sqlx::Result<()> {
    set_origin(&mut *db, book, &[Field::Cover], Origin::Person, &[]).await?;
    sqlx::query("DELETE FROM book_doubts WHERE book_id = $1 AND field = 'cover'")
        .bind(book)
        .execute(db)
        .await?;
    Ok(())
}

/// Puts back the cover that the book had, and forgets the one of the source.
pub async fn undo(db: &mut PgConnection, book: Uuid) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO discarded_files (object_key) \
         SELECT cover_object_key FROM books WHERE id = $1 AND cover_object_key IS NOT NULL \
         ON CONFLICT DO NOTHING",
    )
    .bind(book)
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "UPDATE books SET cover_object_key = previous_cover_key, \
         has_cover = previous_cover_key IS NOT NULL, previous_cover_key = NULL, \
         cover_color = NULL, cover_color_key = NULL WHERE id = $1",
    )
    .bind(book)
    .execute(db)
    .await?;
    Ok(())
}
