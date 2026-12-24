//! Import d'une bibliothèque Calibre vers Rayonne (base de données + stockage chiffré).
//!
//! Les doublons (même uuid Calibre déjà présent dans la bibliothèque cible) sont
//! ignorés. Chaque fichier est chiffré puis stocké sous un nom d'objet neutre.

use std::collections::HashMap;

use anyhow::Result;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use crate::calibre::{CalibreBook, CalibreLibrary, ImportReport};
use crate::metadata::ExtractedMeta;
use crate::storage::EncryptedStore;

/// Adds a book from an uploaded file and its metadata. Returns its id.
#[allow(clippy::too_many_arguments)]
pub async fn create_book_from_upload(
    pool: &PgPool,
    store: &EncryptedStore,
    library_id: Uuid,
    meta: &ExtractedMeta,
    format: &str,
    original_name: &str,
    bytes: &[u8],
    sha: &str,
) -> Result<Uuid> {
    let file = store.store(bytes)?;
    let cover = meta.cover.as_ref().map(|image| store.store(image));
    let cover = cover.transpose()?;
    let added = async {
        let mut tx = pool.begin().await?;
        let book_id = insert_upload(&mut tx, library_id, meta, cover.as_deref()).await?;
        sqlx::query(
            "INSERT INTO book_formats \
             (book_id, format, original_name, file_size, object_key, sha256) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(book_id)
        .bind(format)
        .bind(original_name)
        .bind(bytes.len() as i64)
        .bind(&file)
        .bind(sha)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(book_id)
    };
    let added: Result<Uuid> = added.await;
    if added.is_err() {
        // Nothing refers to them.
        for key in [Some(&file), cover.as_ref()].into_iter().flatten() {
            store.delete(key).ok();
        }
    }
    added
}

async fn insert_upload(
    db: &mut PgConnection,
    library_id: Uuid,
    meta: &ExtractedMeta,
    cover: Option<&str>,
) -> Result<Uuid> {
    let mut linked = [None, None];
    for (id, (table, name)) in linked
        .iter_mut()
        .zip([("publishers", &meta.publisher), ("series", &meta.series)])
    {
        if let Some(name) = name {
            *id = Some(upsert_named(&mut *db, table, library_id, name).await?);
        }
    }
    let book_id: Uuid = sqlx::query_scalar(
        "INSERT INTO books (library_id, title, publisher_id, series_id, series_index, pubdate, \
         comments, cover_object_key, has_cover, added_at, last_modified) \
         VALUES ($1, $2, $3, $4, COALESCE($5, 1), $6::timestamp AT TIME ZONE 'UTC', $7, $8, \
         $8 IS NOT NULL, now(), now()) RETURNING id",
    )
    .bind(library_id)
    .bind(&meta.title)
    .bind(linked[0])
    .bind(linked[1])
    .bind(meta.series_index)
    .bind(&meta.pubdate)
    .bind(&meta.description)
    .bind(cover)
    .fetch_one(&mut *db)
    .await?;

    for (position, name) in meta.authors.iter().enumerate() {
        let id = upsert_named(&mut *db, "authors", library_id, name).await?;
        sqlx::query(
            "INSERT INTO book_authors (book_id, author_id, position) VALUES ($1, $2, $3) \
             ON CONFLICT (book_id, author_id) DO NOTHING",
        )
        .bind(book_id)
        .bind(id)
        .bind(position as i32)
        .execute(&mut *db)
        .await?;
    }
    for name in &meta.tags {
        let id = upsert_named(&mut *db, "tags", library_id, name).await?;
        sqlx::query(
            "INSERT INTO book_tags (book_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(book_id)
        .bind(id)
        .execute(&mut *db)
        .await?;
    }
    if let Some(code) = &meta.language {
        let id = upsert_language(&mut *db, library_id, code).await?;
        sqlx::query(
            "INSERT INTO book_languages (book_id, language_id, position) VALUES ($1, $2, 0)",
        )
        .bind(book_id)
        .bind(id)
        .execute(&mut *db)
        .await?;
    }
    for (kind, val) in &meta.identifiers {
        sqlx::query(
            "INSERT INTO book_identifiers (book_id, type, val) VALUES ($1, $2, $3) \
             ON CONFLICT (book_id, type) DO UPDATE SET val = EXCLUDED.val",
        )
        .bind(book_id)
        .bind(kind)
        .bind(val)
        .execute(&mut *db)
        .await?;
    }
    Ok(book_id)
}

#[derive(Debug, Default, serde::Serialize)]
pub struct ImportOutcome {
    pub imported: usize,
    pub skipped_duplicates: usize,
    /// Books that are in the trash. They stay there: importing a whole library
    /// again must not undo deletions.
    pub skipped_trashed: usize,
    pub formats_stored: usize,
    pub covers_stored: usize,
}

/// Calibre identifiers of the library's books, and whether each is in the trash.
async fn existing_uuids(pool: &PgPool, library_id: Uuid) -> Result<HashMap<String, bool>> {
    let rows: Vec<(String, bool)> = sqlx::query_as(
        "SELECT calibre_uuid, deleted_at IS NOT NULL FROM books \
         WHERE library_id = $1 AND calibre_uuid IS NOT NULL",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Rapport avant écriture : ne modifie rien.
pub async fn report(pool: &PgPool, library_id: Uuid, lib: &CalibreLibrary) -> Result<ImportReport> {
    let existing = existing_uuids(pool, library_id).await?;
    let mut report = lib.report(&existing.keys().cloned().collect());
    report.trashed_books = lib
        .books
        .iter()
        .filter(|b| existing.get(&b.uuid) == Some(&true))
        .count();
    Ok(report)
}

/// Importe effectivement la bibliothèque dans la bibliothèque Rayonne cible.
pub async fn import(
    pool: &PgPool,
    store: &EncryptedStore,
    library_id: Uuid,
    lib: &CalibreLibrary,
) -> Result<ImportOutcome> {
    let existing = existing_uuids(pool, library_id).await?;
    let columns = upsert_custom_columns(pool, library_id, lib).await?;

    let mut out = ImportOutcome::default();
    for book in &lib.books {
        match existing.get(&book.uuid) {
            Some(true) => out.skipped_trashed += 1,
            Some(false) => out.skipped_duplicates += 1,
            None => {}
        }
        if existing.contains_key(&book.uuid) {
            continue;
        }
        import_book(pool, store, library_id, lib, book, &columns, &mut out).await?;
        out.imported += 1;
    }
    Ok(out)
}

pub async fn upsert_named(
    db: impl PgExecutor<'_>,
    table: &str,
    library_id: Uuid,
    name: &str,
) -> Result<Uuid> {
    // `table` provient d'une liste fixe interne, jamais d'une entrée utilisateur.
    let sql = format!(
        "INSERT INTO {table} (library_id, name) VALUES ($1, $2) \
         ON CONFLICT (library_id, name) DO UPDATE SET name = EXCLUDED.name RETURNING id"
    );
    Ok(sqlx::query_scalar(&sql)
        .bind(library_id)
        .bind(name)
        .fetch_one(db)
        .await?)
}

pub async fn upsert_language(
    db: impl PgExecutor<'_>,
    library_id: Uuid,
    code: &str,
) -> Result<Uuid> {
    Ok(sqlx::query_scalar(
        "INSERT INTO languages (library_id, code) VALUES ($1, $2) \
         ON CONFLICT (library_id, code) DO UPDATE SET code = EXCLUDED.code RETURNING id",
    )
    .bind(library_id)
    .bind(code)
    .fetch_one(db)
    .await?)
}

async fn upsert_custom_columns(
    pool: &PgPool,
    library_id: Uuid,
    lib: &CalibreLibrary,
) -> Result<HashMap<String, Uuid>> {
    let mut map = HashMap::new();
    for col in &lib.custom_columns {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO custom_columns (library_id, label, name, datatype, is_multiple, display, \
             normalized) VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7) \
             ON CONFLICT (library_id, label) DO UPDATE SET name = EXCLUDED.name, \
             datatype = EXCLUDED.datatype, is_multiple = EXCLUDED.is_multiple, \
             display = EXCLUDED.display, normalized = EXCLUDED.normalized RETURNING id",
        )
        .bind(library_id)
        .bind(&col.label)
        .bind(&col.name)
        .bind(&col.datatype)
        .bind(col.is_multiple)
        .bind(&col.display)
        .bind(col.normalized)
        .fetch_one(pool)
        .await?;
        map.insert(col.label.clone(), id);
    }
    Ok(map)
}

#[allow(clippy::too_many_arguments)]
async fn import_book(
    pool: &PgPool,
    store: &EncryptedStore,
    library_id: Uuid,
    lib: &CalibreLibrary,
    book: &CalibreBook,
    columns: &HashMap<String, Uuid>,
    out: &mut ImportOutcome,
) -> Result<()> {
    let series_id = match &book.series {
        Some(s) => Some(upsert_named(pool, "series", library_id, s).await?),
        None => None,
    };
    let publisher_id = match &book.publisher {
        Some(p) => Some(upsert_named(pool, "publishers", library_id, p).await?),
        None => None,
    };
    let calibre_uuid = (!book.uuid.is_empty()).then_some(book.uuid.as_str());

    let book_id: Uuid = sqlx::query_scalar(
        "INSERT INTO books (library_id, calibre_id, calibre_uuid, title, title_sort, author_sort, \
         series_id, series_index, publisher_id, pubdate, added_at, last_modified, isbn, comments, \
         has_cover) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::timestamptz, \
         COALESCE($11::timestamptz, now()), COALESCE($12::timestamptz, now()), $13, $14, false) \
         RETURNING id",
    )
    .bind(library_id)
    .bind(book.id)
    .bind(calibre_uuid)
    .bind(&book.title)
    .bind(book.sort.as_deref())
    .bind(book.author_sort.as_deref())
    .bind(series_id)
    .bind(book.series_index)
    .bind(publisher_id)
    .bind(book.pubdate.as_deref())
    .bind(book.timestamp.as_deref())
    .bind(book.last_modified.as_deref())
    .bind(book.isbn.as_deref())
    .bind(book.comments.as_deref())
    .fetch_one(pool)
    .await?;

    for (pos, name) in book.authors.iter().enumerate() {
        let author_id = upsert_named(pool, "authors", library_id, name).await?;
        sqlx::query(
            "INSERT INTO book_authors (book_id, author_id, position) VALUES ($1, $2, $3) \
             ON CONFLICT (book_id, author_id) DO NOTHING",
        )
        .bind(book_id)
        .bind(author_id)
        .bind(pos as i32)
        .execute(pool)
        .await?;
    }

    for name in &book.tags {
        let tag_id = upsert_named(pool, "tags", library_id, name).await?;
        sqlx::query(
            "INSERT INTO book_tags (book_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(book_id)
        .bind(tag_id)
        .execute(pool)
        .await?;
    }

    for (pos, code) in book.languages.iter().enumerate() {
        let lang_id = upsert_language(pool, library_id, code).await?;
        sqlx::query(
            "INSERT INTO book_languages (book_id, language_id, position) VALUES ($1, $2, $3) \
             ON CONFLICT (book_id, language_id) DO NOTHING",
        )
        .bind(book_id)
        .bind(lang_id)
        .bind(pos as i32)
        .execute(pool)
        .await?;
    }

    for (typ, val) in &book.identifiers {
        sqlx::query(
            "INSERT INTO book_identifiers (book_id, type, val) VALUES ($1, $2, $3) \
             ON CONFLICT (book_id, type) DO UPDATE SET val = EXCLUDED.val",
        )
        .bind(book_id)
        .bind(typ)
        .bind(val)
        .execute(pool)
        .await?;
    }

    for cv in &book.custom {
        if let Some(column_id) = columns.get(&cv.label) {
            sqlx::query(
                "INSERT INTO custom_column_values (column_id, book_id, value) VALUES ($1, $2, $3)",
            )
            .bind(column_id)
            .bind(book_id)
            .bind(&cv.value)
            .execute(pool)
            .await?;
        }
    }

    for fmt in &book.formats {
        let path = book.format_path(&lib.root, fmt);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                // Fichier de format absent (p. ex. non récupéré d'une source WebDAV) :
                // on l'ignore et on poursuit plutôt que d'interrompre l'import.
                tracing::warn!(path = %path.display(), error = %e, "fichier de format introuvable, ignoré");
                continue;
            }
        };
        let sha = hex::encode(Sha256::digest(&bytes));
        let object_key = store.store(&bytes)?;
        sqlx::query(
            "INSERT INTO book_formats (book_id, format, original_name, file_size, object_key, \
             sha256) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (book_id, format) DO NOTHING",
        )
        .bind(book_id)
        .bind(&fmt.format)
        .bind(&fmt.name)
        .bind(fmt.size)
        .bind(&object_key)
        .bind(&sha)
        .execute(pool)
        .await?;
        out.formats_stored += 1;
    }

    if let Some(cover) = book.cover_path(&lib.root) {
        if let Ok(bytes) = std::fs::read(&cover) {
            let object_key = store.store(&bytes)?;
            sqlx::query("UPDATE books SET cover_object_key = $1, has_cover = true WHERE id = $2")
                .bind(&object_key)
                .bind(book_id)
                .execute(pool)
                .await?;
            out.covers_stored += 1;
        }
    }

    Ok(())
}
