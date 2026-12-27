//! Imports a Calibre library into Rayonne (database and encrypted storage).
//!
//! Duplicates, whose Calibre uuid is already in the target library, are left out. Each
//! file is encrypted, then stored under a neutral name.

use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::Result;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use crate::articles;
use crate::calibre::{CalibreBook, CalibreLibrary, ImportReport};
use crate::complete;
use crate::error::AppError;
use crate::isbn;
use crate::issues;
use crate::kind::Kind;
use crate::languages;
use crate::metadata::ExtractedMeta;
use crate::names::{Field, Spellings};
use crate::roles::{self, Roles};
use crate::storage::EncryptedStore;
use crate::style::title_sort;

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
        let kind = Kind::of_formats([format]);
        let book_id = insert_upload(&mut tx, library_id, meta, kind, cover.as_deref()).await?;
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
        complete::from_file(&mut tx, book_id).await?;
        complete::enqueue_new(&mut tx, book_id, None).await?;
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

/// A stored file that becomes one of a book.
pub struct NewFile<'a> {
    pub format: &'a str,
    pub original_name: &'a str,
    pub size: i64,
    pub object_key: &'a str,
    pub sha256: &'a str,
}

/// Gives a file to a book. Only with `replace` can it take the place of another one:
/// this returns true, and that file is then to be removed from storage. What is
/// computed from a file follows, since its key has changed.
pub async fn put_file(
    pool: &PgPool,
    book_id: Uuid,
    file: &NewFile<'_>,
    replace: bool,
) -> Result<bool, AppError> {
    let mut tx = pool.begin().await?;
    // One change at a time for a book, which may also have been deleted.
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM books WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(book_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::rejected("book_not_found", "no such book"))?;
    let current: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT original_name, object_key FROM book_formats WHERE book_id = $1 AND format = $2",
    )
    .bind(book_id)
    .bind(file.format)
    .fetch_optional(&mut *tx)
    .await?;
    let replaced = current.is_some();
    let (name, old) = current.unwrap_or_default();
    if replaced && !replace {
        crate::audit::skip();
        return Err(AppError::RejectedWith(
            "format_exists",
            "the book has a file in this format: ask again with `replace`".to_string(),
            serde_json::json!({ "format": file.format, "name": name }),
        ));
    }
    if let Some(key) = old {
        sqlx::query("INSERT INTO discarded_files (object_key) VALUES ($1) ON CONFLICT DO NOTHING")
            .bind(key)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        "INSERT INTO book_formats \
         (book_id, format, original_name, file_size, object_key, sha256) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (book_id, format) DO UPDATE SET original_name = EXCLUDED.original_name, \
         file_size = EXCLUDED.file_size, object_key = EXCLUDED.object_key, \
         sha256 = EXCLUDED.sha256, clean_tries = 0, clean_result = NULL, clean_detail = NULL, \
         clean_log = NULL, isbns = NULL, cleaned_at = NULL, clean_number = NULL, original_sha256 = NULL, original_size = NULL",
    )
    .bind(book_id)
    .bind(file.format)
    .bind(file.original_name)
    .bind(file.size)
    .bind(file.object_key)
    .bind(file.sha256)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(replaced)
}

async fn insert_upload(
    db: &mut PgConnection,
    library_id: Uuid,
    meta: &ExtractedMeta,
    kind: Kind,
    cover: Option<&str>,
) -> Result<Uuid> {
    let mut linked = [None, None];
    for (id, (field, name)) in linked.iter_mut().zip([
        (Field::Publishers, &meta.publisher),
        (Field::Series, &meta.series),
    ]) {
        if let Some(name) = name {
            let known = Spellings::load(&mut *db, field, library_id).await?;
            let name = known.same(name);
            *id = Some(upsert_named(&mut *db, field.name(), library_id, &name).await?);
        }
    }
    let spell = |known: Spellings, names: &[String]| -> Vec<String> {
        names.iter().map(|name| known.same(name)).collect()
    };
    let known = Spellings::load(&mut *db, Field::Authors, library_id).await?;
    let mut roles = Roles::new();
    for (role, names) in &meta.roles {
        let mut names: Vec<String> = names.iter().map(|name| known.same(name)).collect();
        let mut seen = HashSet::new();
        names.retain(|name| seen.insert(name.clone()));
        roles.insert(*role, names);
    }
    let mut authors = spell(known, &meta.authors);
    let mut seen = HashSet::new();
    authors.retain(|name| seen.insert(name.clone()));
    let authors = roles::with_main(authors, &roles);
    let known = Spellings::load(&mut *db, Field::Tags, library_id).await?;
    let tags = spell(known, &meta.tags);
    let book_id: Uuid = sqlx::query_scalar(
        "INSERT INTO books (library_id, title, title_sort, author_sort, publisher_id, series_id, series_index, pubdate, \
         comments, cover_object_key, has_cover, added_at, last_modified, kind) \
         VALUES ($1, $2, $9, NULLIF($10, ''), $3, $4, COALESCE($5, 1), \
         $6::timestamp AT TIME ZONE 'UTC', $7, $8, $8 IS NOT NULL, now(), now(), $11) RETURNING id",
    )
    .bind(library_id)
    .bind(&meta.title)
    .bind(linked[0])
    .bind(linked[1])
    .bind(meta.series_index)
    .bind(&meta.pubdate)
    .bind(&meta.description)
    .bind(cover)
    .bind(title_sort(&meta.title, meta.language.as_deref()))
    .bind(roles::sort_key(&authors))
    .bind(kind)
    .fetch_one(&mut *db)
    .await?;

    roles::store(&mut *db, library_id, book_id, &authors, &roles).await?;
    for name in &tags {
        let id = upsert_named(&mut *db, "tags", library_id, name).await?;
        sqlx::query(
            "INSERT INTO book_tags (book_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(book_id)
        .bind(id)
        .execute(&mut *db)
        .await?;
    }
    // What a file says is not always a language.
    if let Some(code) = meta.language.as_deref().and_then(languages::code) {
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
    if let Some(isbn) = &meta.isbn {
        isbn::set(&mut *db, book_id, Some(isbn)).await?;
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
    /// Left out, because Calibre does not know them either.
    pub unknown_languages: BTreeSet<String>,
}

/// Calibre identifiers of the library's books, as an export gives them, and whether each is in the trash.
async fn existing_uuids(pool: &PgPool, library_id: Uuid) -> Result<HashMap<String, bool>> {
    let rows: Vec<(String, bool)> = sqlx::query_as(
        "SELECT COALESCE(calibre_uuid, id::text), deleted_at IS NOT NULL FROM books \
         WHERE library_id = $1",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// What an import would do. Changes nothing.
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

/// Imports into a library of Rayonne.
pub async fn import(
    pool: &PgPool,
    store: &EncryptedStore,
    library_id: Uuid,
    lib: &CalibreLibrary,
) -> Result<ImportOutcome> {
    let existing = existing_uuids(pool, library_id).await?;
    let columns = upsert_custom_columns(pool, library_id, lib).await?;

    // Before the books, so that nothing has to be compared with what they add.
    // What is already known is kept.
    let mut tx = pool.begin().await?;
    let mut used = HashSet::new();
    for book in &lib.books {
        used.extend(book.authors.iter().map(|name| ("authors", name)));
        used.extend(book.series.iter().map(|name| ("series", name)));
        used.extend(book.publisher.iter().map(|name| ("publishers", name)));
        used.extend(book.tags.iter().map(|name| ("tags", name)));
    }
    for n in lib
        .names
        .iter()
        .filter(|n| used.contains(&(n.table, &n.name)))
    {
        let sort = if n.table == "tags" { "" } else { "sort, " };
        let value = if n.table == "tags" { "" } else { "$4, " };
        let update = match n.table {
            "tags" => String::new(),
            table => format!("sort = COALESCE({table}.sort, EXCLUDED.sort), "),
        };
        let sql = format!(
            "INSERT INTO {table} (library_id, name, {sort}link) VALUES ($1, $2, {value}$3) \
             ON CONFLICT (library_id, name) DO UPDATE SET {update}\
             link = CASE WHEN {table}.link = '' THEN EXCLUDED.link ELSE {table}.link END",
            table = n.table
        );
        let query = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(library_id)
            .bind(&n.name)
            .bind(&n.link);
        let query = match n.table {
            "tags" => query,
            _ => query.bind(&n.sort),
        };
        query.execute(&mut *tx).await?;
    }
    tx.commit().await?;

    let mut out = ImportOutcome::default();
    let mut run = None;
    for book in &lib.books {
        match existing.get(&book.uuid) {
            Some(true) => out.skipped_trashed += 1,
            Some(false) => out.skipped_duplicates += 1,
            None => {}
        }
        if existing.contains_key(&book.uuid) {
            continue;
        }
        let id = import_book(pool, store, library_id, lib, book, &columns, &mut out).await?;
        // What Calibre has is kept: only what is missing is looked for.
        let run = match run {
            Some(run) => run,
            None => *run.insert(complete::new_run(pool, library_id, "import", None).await?),
        };
        complete::enqueue_new(&mut *pool.acquire().await?, id, Some(run)).await?;
        out.unknown_languages
            .extend(book.unknown_languages.iter().cloned());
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
    // `table` comes from a fixed list, never from a user.
    let sql = format!(
        "INSERT INTO {table} (library_id, name) VALUES ($1, $2) \
         ON CONFLICT (library_id, name) DO UPDATE SET name = EXCLUDED.name RETURNING id"
    );
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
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
             normalized, editable) VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7, $8) \
             ON CONFLICT (library_id, label) DO UPDATE SET name = EXCLUDED.name, \
             datatype = EXCLUDED.datatype, is_multiple = EXCLUDED.is_multiple, \
             display = EXCLUDED.display, normalized = EXCLUDED.normalized, \
             editable = EXCLUDED.editable RETURNING id",
        )
        .bind(library_id)
        .bind(&col.label)
        .bind(&col.name)
        .bind(&col.datatype)
        .bind(col.is_multiple)
        .bind(&col.display)
        .bind(col.normalized)
        .bind(col.editable)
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
) -> Result<Uuid> {
    let series_id = match &book.series {
        Some(s) => Some(upsert_named(pool, "series", library_id, s).await?),
        None => None,
    };
    let publisher_id = match &book.publisher {
        Some(p) => Some(upsert_named(pool, "publishers", library_id, p).await?),
        None => None,
    };
    let formats = book.formats.iter().map(|f| f.format.as_str());
    let kind = book.kind.unwrap_or_else(|| Kind::of_formats(formats));
    let calibre_uuid = (!book.uuid.is_empty()).then_some(book.uuid.as_str());

    let book_id: Uuid = sqlx::query_scalar(
        "INSERT INTO books (library_id, calibre_id, calibre_uuid, title, title_sort, author_sort, \
         series_id, series_index, publisher_id, pubdate, added_at, last_modified, isbn, comments, \
         calibre_rating, has_cover, kind) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::timestamptz, \
         COALESCE($11::timestamptz, now()), COALESCE($12::timestamptz, now()), $13, $14, $15, false, $16) \
         RETURNING id",
    )
    .bind(library_id)
    .bind(book.id)
    .bind(calibre_uuid)
    .bind(&book.title)
    .bind(book.sort.as_deref())
    .bind(book.author_sort.as_deref().filter(|_| !kind.is_periodical()))
    .bind(series_id)
    .bind(book.series_index)
    .bind(publisher_id)
    .bind(book.pubdate.as_deref())
    .bind(book.timestamp.as_deref())
    .bind(book.last_modified.as_deref())
    .bind(book.isbn.as_deref())
    .bind(book.comments.as_deref())
    .bind(book.rating.map(|rating| rating as i16))
    .bind(kind)
    .fetch_one(pool)
    .await?;

    let mut tx = pool.begin().await?;
    if kind.is_periodical() {
        // Calibre needs authors: those that it has are not real.
        let (name, issue) = (book.series.as_deref(), &book.issue);
        issues::import(&mut tx, book_id, kind, name, &book.title, issue).await?;
        articles::store(&mut tx, book_id, &book.articles).await?;
    } else {
        let mut seen = HashSet::new();
        let authors = book.authors.iter().filter(|name| seen.insert(*name));
        let authors = roles::with_main(authors.cloned().collect(), &book.roles);
        roles::store(&mut tx, library_id, book_id, &authors, &book.roles).await?;
    }
    tx.commit().await?;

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

    for (position, cv) in book.custom.iter().enumerate() {
        if let Some(column_id) = columns.get(&cv.label) {
            sqlx::query(
                "INSERT INTO custom_column_values (column_id, book_id, value, position, extra) \
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(column_id)
            .bind(book_id)
            .bind(&cv.value)
            .bind(position as i32)
            .bind(cv.extra)
            .execute(pool)
            .await?;
        }
    }

    for fmt in &book.formats {
        let path = book.format_path(&lib.root, fmt);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                // A missing file, for instance one that WebDAV did not give, does not
                // stop the import.
                tracing::warn!(path = %path.display(), error = %e, "file of a format not found, left out");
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

    Ok(book_id)
}
