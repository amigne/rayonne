//! Imports a Calibre library into Rayonne (database and encrypted storage).
//!
//! Duplicates, whose Calibre uuid is already in the target library, are left out. Each
//! file is encrypted, then stored under a neutral name.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use anyhow::Result;
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use crate::articles;
use crate::auth::{share, AuthUser};
use crate::calibre::{CalibreBook, CalibreCustomColumn, CalibreLibrary, ImportReport};
use crate::complete::{self, covers};
use crate::content::Content;
use crate::db;
use crate::discarded;
use crate::error::AppError;
use crate::isbn;
use crate::issues::{self, read_date, Precision};
use crate::kind::Kind;
use crate::languages;
use crate::metadata::ExtractedMeta;
use crate::names::{Field, Spellings};
use crate::periodicals::reading;
use crate::roles::{self, Roles};
use crate::routes::books::Given;
use crate::storage::EncryptedStore;
use crate::style::title_sort;

/// The tag of the books that were inside others.
pub const EMBEDDED: &str = "SYSTEM:Embedded";

/// Where a file comes from that was inside that of a book.
#[derive(Clone, Copy)]
pub struct Embedded {
    pub holder: Uuid,
    /// The book from which all those inside each other come.
    pub root: Uuid,
    pub depth: i16,
}

/// Adds a book from the file that someone sent, or that was inside another, and its metadata.
/// Returns its id.
#[allow(clippy::too_many_arguments)]
pub async fn create_book_from_upload(
    pool: &PgPool,
    store: &Arc<EncryptedStore>,
    from: Result<&AuthUser, Embedded>,
    library_id: Uuid,
    meta: &ExtractedMeta,
    format: &str,
    original_name: &str,
    bytes: &Content,
    given: &Given,
) -> Result<Uuid, AppError> {
    let (file, size, sha) = discarded::store(pool, store, bytes).await?;
    // Removed later if the book does not get them.
    let mut images = [None, None];
    for (key, image) in images.iter_mut().zip([&meta.cover, &given.cover]) {
        if let Some(image) = image {
            let image = Content::from(image.clone());
            *key = Some(discarded::store(pool, store, &image).await?.0);
        }
    }
    let [cover, chosen] = images;
    let add = async || {
        let mut tx = pool.begin().await?;
        if let Err(from) = from {
            // Nothing is taken out of a book in the trash.
            sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM books WHERE id = $1 AND library_id = $2 AND deleted_at IS NULL \
                 FOR SHARE",
            )
            .bind(from.holder)
            .bind(library_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::rejected("book_not_found", "no such book"))?;
        }
        let kind = Kind::of_files([format], meta.is_manga);
        let book_id = insert_upload(&mut tx, library_id, meta, kind, cover.as_deref()).await?;
        sqlx::query(
            "INSERT INTO book_formats \
             (book_id, format, original_name, file_size, object_key, sha256, embedded_root, \
              embedded_depth) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(book_id)
        .bind(format)
        .bind(original_name)
        .bind(size)
        .bind(&file)
        .bind(&sha)
        .bind(from.err().map(|from| from.root))
        .bind(from.err().map_or(0, |from| from.depth))
        .execute(&mut *tx)
        .await?;
        if from.is_err() {
            add_tags(&mut tx, library_id, book_id, &[EMBEDDED.to_string()]).await?;
        }
        let images = [&cover, &chosen].into_iter().flatten();
        for key in images.chain([&file]) {
            discarded::kept(&mut tx, key).await?;
        }
        complete::from_file(&mut tx, book_id).await?;
        complete::enqueue_new(&mut tx, book_id, None).await?;
        if let Some(record) = &given.record {
            complete::edit_by_person(&mut tx, library_id, book_id, record).await?;
        }
        if let Some(chosen) = &chosen {
            covers::choose(&mut tx, book_id, chosen).await?;
        }
        tx.commit().await?;
        Ok(book_id)
    };
    let place = match from {
        Ok(person) => Some(share::to_write(person).await?),
        // One at a time.
        Err(_) => None,
    };
    let mut added: Result<Uuid, AppError> = add().await;
    for _ in 1..db::TRIES {
        // Two books with the same names, in another order, wait for each other.
        match &added {
            Err(AppError::Database(e)) if db::is_deadlock(e) => added = add().await,
            _ => break,
        }
    }
    drop(place);
    if added.is_err() {
        let keys = [Some(&*file), cover.as_deref(), chosen.as_deref()];
        let keys: Vec<&str> = keys.into_iter().flatten().collect();
        // They will be removed later in any case.
        if discarded::unused(pool, &keys).await.is_ok() {
            discarded::remove_some(pool, store).await.ok();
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
    (library, book_id): (Uuid, Uuid),
    file: &NewFile<'_>,
    replace: bool,
) -> Result<bool, AppError> {
    let mut tx = pool.begin().await?;
    // One change at a time for a book, which may also have been deleted. Not `FOR UPDATE`, here and
    // wherever the files of a book are changed next: a task that writes twice about a file makes
    // PostgreSQL look at its book again, and would wait for us while we wait for this file.
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM books WHERE id = $1 AND library_id = $2 AND deleted_at IS NULL \
         FOR NO KEY UPDATE",
    )
    .bind(book_id)
    .bind(library)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::rejected("book_not_found", "no such book"))?;
    let current: Option<(String, Option<String>, i64)> = sqlx::query_as(
        // Locked, or a cleaning that ends now would leave its file to nobody.
        "SELECT original_name, object_key, file_size FROM book_formats \
         WHERE book_id = $1 AND format = $2 FOR NO KEY UPDATE",
    )
    .bind(book_id)
    .bind(file.format)
    .fetch_optional(&mut *tx)
    .await?;
    let replaced = current.is_some();
    let (name, old, size) = current.unwrap_or_default();
    if replaced && !replace {
        crate::audit::skip();
        return Err(AppError::RejectedWith(
            "format_exists",
            "the book has a file in this format: ask again with `replace`".to_string(),
            serde_json::json!({ "format": file.format, "name": name }),
        ));
    }
    if let Some(key) = old {
        // With its size, so that an export that has begun still finds it. Old ones may have none.
        sqlx::query(
            "INSERT INTO discarded_files (object_key, size) VALUES ($1, $2) \
             ON CONFLICT DO NOTHING",
        )
        .bind(key)
        .bind(size.max(1))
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
         clean_log = NULL, isbns = NULL, cleaned_at = NULL, clean_number = NULL, original_sha256 = NULL, original_size = NULL, \
         embedded_root = NULL, embedded_depth = 0",
    )
    .bind(book_id)
    .bind(file.format)
    .bind(file.original_name)
    .bind(file.size)
    .bind(file.object_key)
    .bind(file.sha256)
    .execute(&mut *tx)
    .await?;
    discarded::kept(&mut tx, file.object_key).await?;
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
            let known = Spellings::load(&mut *db, field, library_id, [name.as_str()]).await?;
            let name = known.same(name);
            *id = Some(upsert_named(&mut *db, field.name(), library_id, &name).await?);
        }
    }
    let spell = |known: Spellings, names: &[String]| -> Vec<String> {
        names.iter().map(|name| known.same(name)).collect()
    };
    let people = meta.roles.values().flatten().chain(&meta.authors);
    let people = people.map(String::as_str);
    let known = Spellings::load(&mut *db, Field::Authors, library_id, people).await?;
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
    let tags = meta.tags.iter().map(String::as_str);
    let known = Spellings::load(&mut *db, Field::Tags, library_id, tags).await?;
    let tags = spell(known, &meta.tags);
    let (published, precision) = meta.pubdate.as_deref().and_then(read_date).unzip();
    let book_id: Uuid = sqlx::query_scalar(
        "INSERT INTO books (library_id, title, title_sort, author_sort, publisher_id, series_id, series_index, pubdate, \
         comments, cover_object_key, has_cover, added_at, last_modified, kind, title_is_file_name, date_precision) \
         VALUES ($1, $2, $9, NULLIF($10, ''), $3, $4, COALESCE($5, 1), \
         $6::timestamp AT TIME ZONE 'UTC', $7, $8, $8 IS NOT NULL, now(), now(), $11, $12, $13) RETURNING id",
    )
    .bind(library_id)
    .bind(&meta.title)
    .bind(linked[0])
    .bind(linked[1])
    .bind(meta.series_index)
    .bind(published)
    .bind(&meta.description)
    .bind(cover)
    .bind(title_sort(&meta.title, meta.language.as_deref()))
    .bind(roles::sort_key(&authors))
    .bind(kind)
    .bind(meta.title_is_file_name)
    .bind(precision.and_then(Precision::stored))
    .fetch_one(&mut *db)
    .await?;

    roles::store(&mut *db, library_id, book_id, &authors, &roles).await?;
    add_tags(&mut *db, library_id, book_id, &tags).await?;
    // What a file says is not always a language.
    if let Some(code) = meta.language.as_deref().and_then(languages::code) {
        add_languages(&mut *db, library_id, book_id, &[code]).await?;
    }
    let identifiers = meta.identifiers.iter();
    let identifiers = identifiers.map(|(kind, val)| (&**kind, &**val)).collect();
    set_identifiers(&mut *db, book_id, identifiers).await?;
    if let Some(isbn) = &meta.isbn {
        isbn::set(&mut *db, book_id, Some(isbn)).await?;
    }
    Ok(book_id)
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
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
pub async fn existing_uuids(pool: &PgPool, library_id: Uuid) -> Result<HashMap<String, bool>> {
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

/// Prepares a library of Rayonne for the books of this one: names and custom columns.
/// Gives the columns by label. It can be done again.
pub async fn prepare(
    pool: &PgPool,
    library_id: Uuid,
    lib: &CalibreLibrary,
) -> Result<HashMap<String, Uuid>> {
    let columns = upsert_custom_columns(pool, library_id, lib).await?;

    // Before the books, so that nothing has to be compared with what they add.
    // What is already known is kept.
    let mut used = HashSet::new();
    for book in &lib.books {
        used.extend(book.authors.iter().map(|name| ("authors", name)));
        used.extend(book.series.iter().map(|name| ("series", name)));
        used.extend(book.publisher.iter().map(|name| ("publishers", name)));
        used.extend(book.tags.iter().map(|name| ("tags", name)));
    }
    let names = lib.names.iter();
    let names: Vec<_> = names
        .filter(|n| used.contains(&(n.table, &n.name)))
        .collect();
    // By groups: whoever saves a book with one of these names waits for the end of its group.
    for names in names.chunks(200) {
        let mut tx = pool.begin().await?;
        for n in names {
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
    }

    Ok(columns)
}

/// A file of a book that is in storage.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Stored {
    /// Its format, or none for the cover.
    pub format: Option<String>,
    /// Without its extension.
    pub name: String,
    pub key: String,
    pub size: i64,
    pub sha256: String,
    /// It is a comic that says so.
    #[serde(default)]
    pub is_manga: bool,
}

/// Imports a whole folder at once.
#[cfg(test)]
pub async fn import(
    pool: &PgPool,
    store: &EncryptedStore,
    library_id: Uuid,
    lib: &CalibreLibrary,
) -> Result<ImportOutcome> {
    let existing = existing_uuids(pool, library_id).await?;
    let columns = prepare(pool, library_id, lib).await?;
    let run = complete::new_run(pool, library_id, "import", None).await?;
    let mut out = ImportOutcome::default();
    for book in &lib.books {
        if let Some(trashed) = existing.get(&book.uuid) {
            out.skip(*trashed);
            continue;
        }
        let mut files = Vec::new();
        for file in book.files() {
            let path = lib.root.join(&book.path).join(file.file_name());
            if let Ok(bytes) = std::fs::read(path) {
                files.push(Stored {
                    format: file.format,
                    name: file.name,
                    key: store.store(&bytes)?,
                    size: bytes.len() as i64,
                    sha256: hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes)),
                    is_manga: crate::metadata::is_manga(bytes.into()),
                });
            }
        }
        let mut tx = pool.begin().await?;
        let id = import_book(&mut tx, library_id, book, &columns, &files).await?;
        complete::enqueue_new(&mut tx, id, Some(run)).await?;
        tx.commit().await?;
        out.add(book, &files);
    }
    Ok(out)
}

impl ImportOutcome {
    /// Counts a book that is there already.
    pub fn skip(&mut self, trashed: bool) {
        match trashed {
            true => self.skipped_trashed += 1,
            false => self.skipped_duplicates += 1,
        }
    }

    pub fn add(&mut self, book: &CalibreBook, files: &[Stored]) {
        self.imported += 1;
        files.iter().for_each(|file| self.add_file(file));
        self.unknown_languages
            .extend(book.unknown_languages.iter().cloned());
    }

    pub fn add_file(&mut self, file: &Stored) {
        match file.format {
            Some(_) => self.formats_stored += 1,
            None => self.covers_stored += 1,
        }
    }
}

pub async fn upsert_named(
    db: impl PgExecutor<'_>,
    table: &str,
    library_id: Uuid,
    name: &str,
) -> sqlx::Result<Uuid> {
    // `table` comes from a fixed list, never from a user.
    let sql = format!(
        "INSERT INTO {table} (library_id, name) VALUES ($1, $2) \
         ON CONFLICT (library_id, name) DO UPDATE SET name = EXCLUDED.name RETURNING id"
    );
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(library_id)
        .bind(name)
        .fetch_one(db)
        .await
}

/// Gives a book identifiers, by type. They replace those of the same types.
pub async fn set_identifiers(
    db: &mut PgConnection,
    book: Uuid,
    identifiers: BTreeMap<&str, &str>,
) -> sqlx::Result<()> {
    let (types, values): (Vec<_>, Vec<_>) = identifiers.into_iter().unzip();
    sqlx::query(
        "INSERT INTO book_identifiers (book_id, type, val) \
         SELECT $1, * FROM unnest($2::text[], $3::text[]) \
         ON CONFLICT (book_id, type) DO UPDATE SET val = EXCLUDED.val",
    )
    .bind(book)
    .bind(types)
    .bind(values)
    .execute(db)
    .await?;
    Ok(())
}

/// Links tags to a book, all together, so that the search follows once.
pub async fn add_tags(
    db: &mut PgConnection,
    library: Uuid,
    book: Uuid,
    names: &[String],
) -> sqlx::Result<()> {
    let mut ids = Vec::with_capacity(names.len());
    for name in names {
        ids.push(upsert_named(&mut *db, "tags", library, name).await?);
    }
    sqlx::query(
        "INSERT INTO book_tags (book_id, tag_id) SELECT $1, unnest($2::uuid[]) \
         ON CONFLICT DO NOTHING",
    )
    .bind(book)
    .bind(ids)
    .execute(db)
    .await?;
    Ok(())
}

/// The same for languages, in their order.
pub async fn add_languages(
    db: &mut PgConnection,
    library: Uuid,
    book: Uuid,
    codes: &[impl AsRef<str>],
) -> sqlx::Result<()> {
    let mut ids = Vec::with_capacity(codes.len());
    for code in codes {
        ids.push(upsert_language(&mut *db, library, code.as_ref()).await?);
    }
    sqlx::query(
        "INSERT INTO book_languages (book_id, language_id, position) \
         SELECT $1, n.id, n.position - 1 \
         FROM unnest($2::uuid[]) WITH ORDINALITY AS n (id, position) \
         ORDER BY n.position ON CONFLICT DO NOTHING",
    )
    .bind(book)
    .bind(ids)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn upsert_language(
    db: impl PgExecutor<'_>,
    library_id: Uuid,
    code: &str,
) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO languages (library_id, code) VALUES ($1, $2) \
         ON CONFLICT (library_id, code) DO UPDATE SET code = EXCLUDED.code RETURNING id",
    )
    .bind(library_id)
    .bind(code)
    .fetch_one(db)
    .await
}

/// The label of a column in the library: its own, or another one when a column of another type
/// has it, whose values would not suit. The same is found again the next time.
async fn suitable_label(
    pool: &PgPool,
    library: Uuid,
    lib: &CalibreLibrary,
    column: &CalibreCustomColumn,
) -> Result<String> {
    for n in 1.. {
        let label = match n {
            1 => column.label.clone(),
            n => format!("{}_{n}", column.label),
        };
        let mut others = lib.custom_columns.iter();
        if n > 1 && others.any(|other| other.label == label) {
            continue;
        }
        let same: Option<bool> = sqlx::query_scalar(
            "SELECT datatype = $3 AND is_multiple = $4 FROM custom_columns \
             WHERE library_id = $1 AND label = $2",
        )
        .bind(library)
        .bind(&label)
        .bind(&column.datatype)
        .bind(column.is_multiple)
        .fetch_optional(pool)
        .await?;
        if same != Some(false) {
            return Ok(label);
        }
    }
    unreachable!("there is always another number")
}

async fn upsert_custom_columns(
    pool: &PgPool,
    library_id: Uuid,
    lib: &CalibreLibrary,
) -> Result<HashMap<String, Uuid>> {
    let mut map = HashMap::new();
    for col in &lib.custom_columns {
        let label = suitable_label(pool, library_id, lib, col).await?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO custom_columns (library_id, label, name, datatype, is_multiple, display, \
             normalized, editable) VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7, $8) \
             ON CONFLICT (library_id, label) DO UPDATE SET name = EXCLUDED.name, \
             display = EXCLUDED.display, normalized = EXCLUDED.normalized, \
             editable = EXCLUDED.editable RETURNING id",
        )
        .bind(library_id)
        .bind(label)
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

/// Adds a book with its files, which are in storage.
pub async fn import_book(
    db: &mut PgConnection,
    library_id: Uuid,
    book: &CalibreBook,
    columns: &HashMap<String, Uuid>,
    files: &[Stored],
) -> Result<Uuid, sqlx::Error> {
    let series_id = match &book.series {
        Some(s) => Some(upsert_named(&mut *db, "series", library_id, s).await?),
        None => None,
    };
    let publisher_id = match &book.publisher {
        Some(p) => Some(upsert_named(&mut *db, "publishers", library_id, p).await?),
        None => None,
    };
    let formats = book.formats.iter().map(|f| f.format.as_str());
    let kind = book.kind.unwrap_or_else(|| {
        let is_manga = files.iter().any(|file| file.is_manga);
        Kind::of_files(formats, is_manga)
    });
    let calibre_uuid = (!book.uuid.is_empty()).then_some(book.uuid.as_str());

    // PostgreSQL takes `infinity`, which is no date to show.
    let date =
        |n| format!("CASE WHEN isfinite(${n}::text::timestamptz) THEN ${n}::text::timestamptz END");
    let book_id: Uuid = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "INSERT INTO books (library_id, calibre_id, calibre_uuid, title, title_sort, author_sort, \
         series_id, series_index, publisher_id, pubdate, added_at, last_modified, isbn, comments, \
         calibre_rating, has_cover, kind) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, {}, \
         LEAST(COALESCE({}, now()), now()), COALESCE({}, now()), $13, $14, $15, false, $16) \
         RETURNING id",
        date(10),
        date(11),
        date(12),
    )))
    .bind(library_id)
    .bind(book.id)
    .bind(calibre_uuid)
    .bind(&book.title)
    .bind(book.sort.as_deref())
    .bind(
        book.author_sort
            .as_deref()
            .filter(|_| !kind.is_periodical()),
    )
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
    .fetch_one(&mut *db)
    .await?;

    if kind.is_periodical() {
        // Calibre needs authors: those that it has are not real.
        let (name, issue) = (book.series.as_deref(), &book.issue);
        issues::import(&mut *db, book_id, kind, name, &book.title, issue).await?;
        articles::store(&mut *db, book_id, &book.articles).await?;
    } else {
        issues::import_precision(&mut *db, book_id, book.issue.date.as_deref()).await?;
        let mut seen = HashSet::new();
        let authors = book.authors.iter().filter(|name| seen.insert(*name));
        let authors = roles::with_main(authors.cloned().collect(), &book.roles);
        roles::store(&mut *db, library_id, book_id, &authors, &book.roles).await?;
    }

    add_tags(&mut *db, library_id, book_id, &book.tags).await?;
    add_languages(&mut *db, library_id, book_id, &book.languages).await?;

    if book.kind.is_some() {
        complete::told_types(&mut *db, &[book_id]).await?;
    }
    let mut identifiers = BTreeMap::new();
    for (typ, val) in &book.identifiers {
        if let (true, "issn", Some(series), Some(issn)) =
            (kind.is_periodical(), &**typ, series_id, reading::issn(val))
        {
            // That of the publication. What is already known is kept.
            sqlx::query("UPDATE series SET issn = $2 WHERE id = $1 AND issn IS NULL")
                .bind(series)
                .bind(issn)
                .execute(&mut *db)
                .await?;
            continue;
        }
        identifiers.insert(&**typ, &**val);
    }
    // People see, and change, that of the identifiers.
    let isbn = book.isbn.as_deref().filter(|isbn| !isbn.is_empty());
    if !identifiers
        .keys()
        .any(|kind| kind.eq_ignore_ascii_case("isbn"))
    {
        identifiers.extend(isbn.map(|isbn| ("isbn", isbn)));
    }
    set_identifiers(&mut *db, book_id, identifiers).await?;

    let (mut ids, mut values, mut positions, mut extras) = (vec![], vec![], vec![], vec![]);
    for (position, cv) in book.custom.iter().enumerate() {
        if let Some(column_id) = columns.get(&cv.label) {
            ids.push(*column_id);
            values.push(cv.value.as_str());
            positions.push(position as i32);
            extras.push(cv.extra);
        }
    }
    sqlx::query(
        "INSERT INTO custom_column_values (column_id, book_id, value, position, extra) \
         SELECT c, $1, v, p, e FROM unnest($2::uuid[], $3::text[], $4::int[], $5::float8[]) \
         AS new (c, v, p, e)",
    )
    .bind(book_id)
    .bind(ids)
    .bind(values)
    .bind(positions)
    .bind(extras)
    .execute(&mut *db)
    .await?;

    for file in files {
        add_file(&mut *db, book_id, file).await?;
    }
    Ok(book_id)
}

/// Gives a book a file that it does not have.
pub async fn add_file(db: &mut PgConnection, book: Uuid, file: &Stored) -> sqlx::Result<bool> {
    let added = match &file.format {
        Some(format) => {
            sqlx::query(
                "INSERT INTO book_formats (book_id, format, original_name, file_size, \
                 object_key, sha256) VALUES ($1, $2, $3, $4, $5, $6) \
                 ON CONFLICT (book_id, format) DO NOTHING",
            )
            .bind(book)
            .bind(format)
            .bind(&file.name)
            .bind(file.size)
            .bind(&file.key)
            .bind(&file.sha256)
            .execute(db)
            .await?
        }
        None => {
            sqlx::query(
                "UPDATE books SET cover_object_key = $2, has_cover = true \
                 WHERE id = $1 AND cover_object_key IS NULL",
            )
            .bind(book)
            .bind(&file.key)
            .execute(db)
            .await?
        }
    };
    Ok(added.rows_affected() > 0)
}
