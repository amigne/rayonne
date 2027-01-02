//! Export of a library as a ZIP archive that contains a Calibre library.
//!
//! The archive is written as it is sent. Each file is decrypted on the way, and
//! `metadata.db` comes last: it only names the files that could be read.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::articles::{self, Article};
use crate::calibre::is_moment;
use crate::calibre_marks;
use crate::content::EXPORT;
use crate::issues::{Frequency, PERIODICAL};
use crate::kind::Kind;
use crate::languages;
use crate::records;
use crate::roles::Role;
use crate::routes::edit::author_sort;
use crate::storage::EncryptedStore;
use crate::style::title_sort;
use crate::zip_stream::{Added, ZipStream};

const SCHEMA: &str = include_str!("calibre_schema.sql");
const CUSTOM_COLUMN: &str = include_str!("calibre_custom_column.sql");
/// The date Calibre gives to books without one.
pub const NO_DATE: &str = "0101-01-01 00:00:00+00:00";
/// Longest folder and file names, in characters. Windows has trouble with paths
/// of more than 260.
const MAX_FOLDER: usize = 60;
const MAX_FILE: usize = 120;
/// Of a name, which gets a number or an extension. Systems accept 255 bytes.
const MAX_NAME_BYTES: usize = 200;
/// Calibre has them there.
const COVER: &str = "cover.jpg";

/// Where an export stands. Read by others while it is being written.
#[derive(Default)]
pub struct Progress {
    pub books: AtomicUsize,
    pub bytes: AtomicU64,
    /// Files that could not be read, and are not in the archive.
    pub missing: Mutex<Vec<String>>,
    /// Left out, because Calibre does not know them.
    pub unknown_languages: Mutex<BTreeSet<String>>,
}

impl Progress {
    fn miss(&self, book: &Book, file: &str, why: impl std::fmt::Display) {
        tracing::warn!(book = %book.id, file, "not exported: {why}");
        let mut missing = self.missing.lock().unwrap();
        missing.push(format!("{} - {file}", book.title));
    }
}

/// An author, a series, a publisher or a tag.
#[derive(sqlx::FromRow)]
struct Named {
    id: Uuid,
    name: String,
    sort: Option<String>,
    link: String,
}

struct Format {
    format: String,
    name: String,
    object_key: Option<String>,
}

struct CustomValue {
    column: Uuid,
    value: String,
    extra: Option<f64>,
}

#[derive(sqlx::FromRow)]
struct Book {
    id: Uuid,
    kind: Kind,
    calibre_id: Option<i64>,
    calibre_uuid: Option<String>,
    title: String,
    title_sort: Option<String>,
    author_sort: Option<String>,
    series_index: f64,
    rating: Option<i16>,
    pubdate: Option<String>,
    added_at: String,
    last_modified: String,
    /// When it is not among the identifiers, where Calibre reads it.
    isbn: Option<String>,
    comments: Option<String>,
    cover: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Column {
    id: Uuid,
    label: String,
    name: String,
    datatype: String,
    is_multiple: bool,
    display: String,
    normalized: bool,
    editable: bool,
}

type PerBook<T> = HashMap<Uuid, Vec<T>>;

/// Everything about a library but the content of its files.
pub struct Library {
    id: Uuid,
    pub name: String,
    columns: Vec<Column>,
    books: Vec<Book>,
    authors: PerBook<Arc<Named>>,
    series: PerBook<Arc<Named>>,
    publishers: PerBook<Arc<Named>>,
    tags: PerBook<Arc<Named>>,
    languages: PerBook<String>,
    identifiers: PerBook<(String, String)>,
    custom: PerBook<CustomValue>,
    formats: PerBook<Format>,
}

/// The column that tells the types of the documents, next to those of the library.
fn type_column(others: &[Column]) -> Column {
    let names = Kind::ALL.map(Kind::name);
    Column {
        id: Uuid::new_v4(),
        label: calibre_marks::free_label("rayonne_type", others.iter().map(|c| c.label.as_str())),
        name: "Document type".to_string(),
        datatype: "enumeration".to_string(),
        is_multiple: false,
        display: calibre_marks::settings(
            calibre_marks::TYPE,
            "Read by Rayonne when it imports this library",
            serde_json::json!({ "enum_values": names, "enum_colors": [] }),
        ),
        normalized: true,
        editable: true,
    }
}

/// A column for the people who had a role.
fn role_column(role: Role, others: &[Column]) -> Column {
    let label = format!("rayonne_{}", role.name());
    Column {
        id: Uuid::new_v4(),
        label: calibre_marks::free_label(&label, others.iter().map(|c| c.label.as_str())),
        name: role.title().to_string(),
        datatype: "text".to_string(),
        is_multiple: true,
        display: calibre_marks::settings(
            role.name(),
            "Read by Rayonne when it imports this library",
            serde_json::json!({ "is_names": true }),
        ),
        normalized: true,
        editable: true,
    }
}

/// Mark, name and SQL of what issues of newspapers and magazines have.
const ISSUE_COLUMNS: [(&str, &str, &str); 4] = [
    (calibre_marks::FREQUENCY, "Frequency", "s.frequency"),
    (calibre_marks::NUMBER, "Issue number", "b.issue_number"),
    (
        calibre_marks::DATE,
        "Issue date",
        // Calibre only has whole days: a book keeps there that only its month or its year is known.
        "issue_date(b.pubdate, b.date_precision)",
    ),
    (calibre_marks::EDITION, "Edition", "b.issue_edition"),
];

fn issue_column(mark: &str, name: &str, others: &[Column]) -> Column {
    let names = Frequency::ALL.map(Frequency::name);
    let (datatype, display) = match mark {
        calibre_marks::FREQUENCY => (
            "enumeration",
            serde_json::json!({ "enum_values": names, "enum_colors": [] }),
        ),
        calibre_marks::ARTICLES => (
            "comments",
            serde_json::json!({ "interpret_as": "long-text", "heading_position": "above" }),
        ),
        _ => ("text", serde_json::json!({})),
    };
    let label = format!("rayonne_{mark}");
    Column {
        id: Uuid::new_v4(),
        label: calibre_marks::free_label(&label, others.iter().map(|c| c.label.as_str())),
        name: name.to_string(),
        datatype: datatype.to_string(),
        is_multiple: false,
        display: calibre_marks::settings(
            mark,
            "Read by Rayonne when it imports this library",
            display,
        ),
        normalized: datatype != "comments",
        editable: true,
    }
}

fn per_book<T>(rows: impl IntoIterator<Item = (Uuid, T)>) -> PerBook<T> {
    let mut map = PerBook::new();
    for (book, value) in rows {
        map.entry(book).or_default().push(value);
    }
    map
}

impl Library {
    /// About how many bytes its records take in memory.
    pub async fn weigh(pool: &PgPool, id: Uuid) -> sqlx::Result<i64> {
        let books: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM books WHERE library_id = $1 AND deleted_at IS NULL")
                .bind(id)
                .fetch_all(pool)
                .await?;
        let records: i64 = records::weights(pool, &books).await?.iter().sum();
        // What the answers of the API do not have, and the room of short values. Names, and
        // values of columns that are kept once, are there twice while the database is written.
        let more: i64 = sqlx::query_scalar(
            "WITH b AS (SELECT * FROM books WHERE library_id = $1 AND deleted_at IS NULL), \
             n AS (SELECT name, sort, link FROM authors WHERE library_id = $1 \
               UNION ALL SELECT name, sort, link FROM series WHERE library_id = $1 \
               UNION ALL SELECT name, sort, link FROM publishers WHERE library_id = $1 \
               UNION ALL SELECT name, NULL, link FROM tags WHERE library_id = $1) \
             SELECT (COALESCE((SELECT sum(400 + 2 * octet_length(name) \
                 + COALESCE(octet_length(sort), 0) + octet_length(link)) FROM n), 0) \
               + COALESCE((SELECT sum(500 + octet_length(label) + octet_length(name) \
                 + octet_length(display::text)) FROM custom_columns WHERE library_id = $1), 0) \
               + 150 * (SELECT count(*) FROM book_languages l JOIN b ON b.id = l.book_id) \
               + 350 * (SELECT count(*) FROM book_formats l JOIN b ON b.id = l.book_id) \
               + COALESCE((SELECT sum(COALESCE(octet_length(author_sort), 0) \
                 + COALESCE(octet_length(calibre_uuid), 0) \
                 + COALESCE(octet_length(issue_number), 0) \
                 + COALESCE(octet_length(issue_edition), 0)) FROM b), 0) \
               + 100 * (SELECT count(*) FROM book_authors l JOIN b ON b.id = l.book_id) \
               + 100 * (SELECT count(*) FROM book_tags l JOIN b ON b.id = l.book_id) \
               + 150 * (SELECT count(*) FROM book_identifiers l JOIN b ON b.id = l.book_id) \
               + COALESCE((SELECT sum(250 + octet_length(l.value)) \
                 FROM custom_column_values l JOIN b ON b.id = l.book_id), 0) \
               + COALESCE((SELECT sum(150 + octet_length(a.name)) FROM book_roles r \
                 JOIN b ON b.id = r.book_id JOIN authors a ON a.id = r.author_id), 0) \
               + COALESCE((SELECT sum(200 + octet_length(a.title) + octet_length(a.authors::text) \
                 + 100 * cardinality(a.authors) \
                 + COALESCE(octet_length(a.section), 0)) \
                 FROM articles a JOIN b ON b.id = a.book_id), 0))::int8",
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        Ok(records + more)
    }

    pub async fn read(pool: &PgPool, id: Uuid, with_text: bool) -> Result<Self> {
        // All queries see the library at the same moment.
        let mut tx = pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        let name = sqlx::query_scalar("SELECT name FROM libraries WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        let mut columns: Vec<Column> = sqlx::query_as(
            "SELECT id, label, name, datatype, is_multiple, display::text AS display, \
             normalized, editable FROM custom_columns WHERE library_id = $1 ORDER BY label",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        // As Calibre writes dates.
        let date = |column: &str| {
            format!(
                "replace(to_char({column} AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS.US'), \
                 '.000000', '') || '+00:00'"
            )
        };
        let books: Vec<Book> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT id, kind, calibre_id, calibre_uuid, title, title_sort, \
             CASE WHEN {PERIODICAL} THEN '' ELSE author_sort END AS author_sort, \
             CASE WHEN {PERIODICAL} THEN COALESCE( \
               substring(issue_number FROM '^[0-9]{{1,9}}$')::float8, series_index) \
             ELSE series_index END AS series_index, \
             calibre_rating AS rating, {} AS pubdate, {} AS added_at, {} AS last_modified, \
             CASE WHEN NOT EXISTS (SELECT FROM book_identifiers i WHERE i.book_id = b.id \
               AND i.type = 'isbn') THEN isbn END AS isbn, \
             comments, cover_object_key AS cover \
             FROM books b WHERE library_id = $1 AND deleted_at IS NULL \
             ORDER BY added_at, title, id",
            date("pubdate"),
            date("added_at"),
            date("last_modified"),
        )))
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;

        let mut named = Vec::new();
        for (names, links) in [
            (
                "SELECT id, name, sort, link FROM authors WHERE library_id = $1",
                "SELECT l.book_id, l.author_id FROM book_authors l JOIN books b ON b.id = l.book_id \
                 WHERE b.library_id = $1 AND b.deleted_at IS NULL AND l.main \
                 AND b.kind NOT IN ('newspaper', 'magazine') ORDER BY l.book_id, l.position",
            ),
            (
                "SELECT id, name, sort, link FROM series WHERE library_id = $1",
                "SELECT id, series_id FROM books \
                 WHERE library_id = $1 AND deleted_at IS NULL AND series_id IS NOT NULL",
            ),
            (
                "SELECT id, name, sort, link FROM publishers WHERE library_id = $1",
                "SELECT id, publisher_id FROM books \
                 WHERE library_id = $1 AND deleted_at IS NULL AND publisher_id IS NOT NULL",
            ),
            (
                "SELECT id, name, NULL AS sort, link FROM tags WHERE library_id = $1",
                "SELECT l.book_id, l.tag_id FROM book_tags l JOIN books b ON b.id = l.book_id \
                 JOIN tags n ON n.id = l.tag_id \
                 WHERE b.library_id = $1 AND b.deleted_at IS NULL ORDER BY l.book_id, n.name",
            ),
        ] {
            // Once each: many books can have the same.
            let names: Vec<Named> = sqlx::query_as(names).bind(id).fetch_all(&mut *tx).await?;
            let names: HashMap<Uuid, Arc<Named>> =
                names.into_iter().map(|n| (n.id, Arc::new(n))).collect();
            let links: Vec<(Uuid, Uuid)> =
                sqlx::query_as(links).bind(id).fetch_all(&mut *tx).await?;
            let links = links.into_iter();
            named.push(per_book(links.filter_map(|(book, name)| {
                Some((book, names.get(&name)?.clone()))
            })));
        }
        let mut named = named.into_iter();
        let mut next = || named.next().unwrap_or_default();
        let (authors, series, publishers, tags) = (next(), next(), next(), next());

        let languages: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT l.book_id, n.code FROM book_languages l JOIN languages n \
             ON n.id = l.language_id JOIN books b ON b.id = l.book_id \
             WHERE n.library_id = $1 AND b.deleted_at IS NULL ORDER BY l.book_id, l.position",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        let identifiers: Vec<(Uuid, String, String)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT i.book_id, i.type, i.val FROM book_identifiers i \
             JOIN books b ON b.id = i.book_id WHERE b.library_id = $1 AND b.deleted_at IS NULL \
             UNION SELECT b.id, 'issn', s.issn FROM books b JOIN series s ON s.id = b.series_id \
             WHERE b.library_id = $1 AND b.deleted_at IS NULL AND s.issn IS NOT NULL AND {PERIODICAL} \
             AND NOT EXISTS (SELECT FROM book_identifiers i \
               WHERE i.book_id = b.id AND i.type = 'issn') ORDER BY 2, 1"
            )))
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
        let custom: Vec<(Uuid, Uuid, String, Option<f64>)> = sqlx::query_as(
            "SELECT v.book_id, v.column_id, v.value, v.extra FROM custom_column_values v \
             JOIN custom_columns c ON c.id = v.column_id JOIN books b ON b.id = v.book_id \
             WHERE c.library_id = $1 AND b.deleted_at IS NULL \
             ORDER BY v.book_id, v.position",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        let formats: Vec<(Uuid, String, String, Option<String>)> = sqlx::query_as(
            "SELECT f.book_id, f.format, f.original_name, COALESCE(c.object_key, f.object_key) \
             FROM book_formats f JOIN books b ON b.id = f.book_id \
             LEFT JOIN scan_copies c ON $2 AND c.book_id = f.book_id AND c.format = f.format \
               AND c.source_key = f.object_key \
             WHERE b.library_id = $1 AND b.deleted_at IS NULL ORDER BY f.format",
        )
        .bind(id)
        .bind(with_text)
        .fetch_all(&mut *tx)
        .await?;

        let mut custom = per_book(custom.into_iter().map(|(book, column, value, extra)| {
            let value = CustomValue {
                column,
                value,
                extra,
            };
            (book, value)
        }));
        let column = type_column(&columns);
        for book in &books {
            custom.entry(book.id).or_default().push(CustomValue {
                column: column.id,
                value: book.kind.name().to_string(),
                extra: None,
            });
        }
        columns.push(column);
        for (mark, name, value) in ISSUE_COLUMNS {
            let has_it = match mark {
                // A January 1 that is really that day is told too: see `import_precision`.
                calibre_marks::DATE => format!(
                    "({PERIODICAL} OR b.date_precision IS NOT NULL OR b.pubdate = \
                     date_trunc('year', b.pubdate AT TIME ZONE 'UTC') AT TIME ZONE 'UTC')"
                ),
                _ => PERIODICAL.to_string(),
            };
            let values: Vec<(Uuid, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT * FROM (SELECT b.id, {value} AS value FROM books b \
                 LEFT JOIN series s ON s.id = b.series_id \
                 WHERE b.library_id = $1 AND b.deleted_at IS NULL AND {has_it}) v WHERE value IS NOT NULL"
            )))
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
            if values.is_empty() {
                continue;
            }
            let column = issue_column(mark, name, &columns);
            for (book, value) in values {
                custom.entry(book).or_default().push(CustomValue {
                    column: column.id,
                    value,
                    extra: None,
                });
            }
            columns.push(column);
        }
        let articles: Vec<(Uuid, Json<Vec<Article>>)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT b.id, jsonb_agg(jsonb_build_object('title', a.title, \
                 'authors', a.authors, 'section', a.section, 'page', a.page) ORDER BY a.position) \
                 FROM articles a JOIN books b ON b.id = a.book_id \
                 WHERE b.library_id = $1 AND b.deleted_at IS NULL AND {PERIODICAL} GROUP BY b.id"
            )))
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
        if !articles.is_empty() {
            let column = issue_column(calibre_marks::ARTICLES, "Articles", &columns);
            for (book, articles) in articles {
                custom.entry(book).or_default().push(CustomValue {
                    column: column.id,
                    value: articles::to_calibre(&articles),
                    extra: None,
                });
            }
            columns.push(column);
        }
        let people: Vec<(Uuid, Role, String)> = sqlx::query_as(
            "SELECT r.book_id, r.role, a.name FROM book_roles r \
             JOIN authors a ON a.id = r.author_id JOIN books b ON b.id = r.book_id \
             WHERE a.library_id = $1 AND b.deleted_at IS NULL \
             ORDER BY r.book_id, r.position",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        for role in Role::ALL {
            let mut people = people.iter().filter(|(_, r, _)| *r == role).peekable();
            if people.peek().is_none() {
                continue;
            }
            let column = role_column(role, &columns);
            for (book, _, name) in people {
                custom.entry(*book).or_default().push(CustomValue {
                    column: column.id,
                    value: name.clone(),
                    extra: None,
                });
            }
            columns.push(column);
        }

        Ok(Self {
            id,
            name,
            columns,
            books,
            authors,
            series,
            publishers,
            tags,
            languages: per_book(languages),
            identifiers: per_book(identifiers.into_iter().map(|(b, t, v)| (b, (t, v)))),
            custom,
            formats: per_book(formats.into_iter().map(|(book, format, name, object_key)| {
                let format = Format {
                    format,
                    name,
                    object_key,
                };
                (book, format)
            })),
        })
    }

    /// Writes the archive. Blocks for as long as it takes to receive it.
    pub fn write(
        &self,
        store: &EncryptedStore,
        out: impl Write,
        progress: &Progress,
    ) -> Result<()> {
        let root = safe_name(&self.name, MAX_FOLDER);
        let file = TempFile::new();
        let mut db = Database::create(&file.0, self)?;
        let mut zip = ZipStream::new(out);
        for book in &self.books {
            let stored = self.languages.get(&book.id).into_iter();
            let unknown = stored.flat_map(|stored| languages::sort_out(stored).1);
            progress.unknown_languages.lock().unwrap().extend(unknown);
        }

        for (book, number) in self
            .books
            .iter()
            .zip(numbers(self.books.iter().map(|b| b.calibre_id)))
        {
            let author = self.authors.get(&book.id).and_then(|a| a.first());
            let path = format!(
                "{}/{} ({number})",
                safe_name(author.map_or("Unknown", |a| &a.name), MAX_FOLDER),
                safe_name(&book.title, MAX_FOLDER)
            );
            // Adds a stored file. Returns its size, or nothing if it is unreadable.
            let mut add = |key: Option<&str>, name: &str| -> io::Result<Option<u64>> {
                let Some(key) = key else {
                    progress.miss(book, name, "never received");
                    return Ok(None);
                };
                let content = match store.open(key) {
                    Ok(content) => content,
                    Err(e) => {
                        progress.miss(book, name, e);
                        return Ok(None);
                    }
                };
                let size = content.len;
                match zip.add(&format!("{root}/{path}/{name}"), content, size)? {
                    Added::Whole(size) => {
                        progress.bytes.fetch_add(size, Ordering::Relaxed);
                        Ok(Some(size))
                    }
                    Added::Unreadable(e) => {
                        progress.miss(book, name, e);
                        Ok(None)
                    }
                }
            };

            let cover = match &book.cover {
                Some(key) => add(Some(key), COVER)?.is_some(),
                None => false,
            };
            let mut files = Vec::new();
            let mut used = HashSet::from([COVER.to_string()]);
            for f in self.formats.get(&book.id).into_iter().flatten() {
                let mut name = safe_name(&f.name, MAX_FILE);
                let format = safe_format(&f.format);
                let extension = format.to_lowercase();
                // Some systems do not tell capitals from small letters.
                while !used.insert(format!("{name}.{extension}").to_lowercase()) {
                    name.push('_');
                }
                let file = format!("{name}.{extension}");
                if let Some(size) = add(f.object_key.as_deref(), &file)? {
                    files.push((format, size, name));
                }
            }
            db.add(self, book, number, &path, cover, &files)?;
            progress.books.fetch_add(1, Ordering::Relaxed);
        }

        db.finish()?;
        let database = std::fs::File::open(&file.0)?;
        let size = database.metadata()?.len();
        zip.add(&format!("{root}/metadata.db"), database, Some(size))?;
        let missing = progress.missing.lock().unwrap().join("\n");
        if !missing.is_empty() {
            let text = format!("These files could not be read:\n\n{missing}\n");
            let size = Some(text.len() as u64);
            zip.add(&format!("{root}/missing-files.txt"), text.as_bytes(), size)?;
        }
        zip.finish()?;
        Ok(())
    }
}

/// Numbers of the books in Calibre: the ones they had, if Calibre can have them.
fn numbers(had: impl Iterator<Item = Option<i64>>) -> Vec<i64> {
    let mut used = HashSet::new();
    let kept: Vec<Option<i64>> = had
        .map(|id| id.filter(|&id| (1..=i64::from(i32::MAX)).contains(&id) && used.insert(id)))
        .collect();
    // After the others, unless there is no room there.
    let last = used.iter().max().copied().unwrap_or_default();
    let has_room = last + kept.len() as i64 <= i64::from(i32::MAX);
    let first = if has_room { last + 1 } else { 1 };
    let mut free = (first..).filter(|id| !used.contains(id));
    kept.into_iter()
        .map(|id| id.unwrap_or_else(|| free.next().unwrap_or_default()))
        .collect()
}

/// A folder or file name that all systems accept.
fn safe_name(name: &str, max: usize) -> String {
    let mut name: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .take(max)
        .collect();
    name.truncate(name.floor_char_boundary(MAX_NAME_BYTES));
    match name.trim().trim_end_matches(['.', ' ']) {
        "" => "_".to_string(),
        name => name.to_string(),
    }
}

/// The same for a format, which becomes the extension of a file.
fn safe_format(format: &str) -> String {
    format
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// A custom value as Calibre keeps it, or none if it cannot. The same numbers get the same
/// text, as SQLite does not tell them apart.
fn calibre_value(datatype: &str, value: &str) -> Option<String> {
    match datatype {
        "datetime" if !is_moment(value) => None,
        "datetime" if value.len() == 10 => Some(format!("{value} 00:00:00+00:00")),
        "int" | "bool" | "rating" | "float" => {
            let whole = value.trim().parse::<i64>().ok();
            let number = value.trim().parse::<f64>();
            let whole = whole.or_else(|| {
                let number = number.clone().ok()?;
                (number.fract() == 0.0 && number.abs() < 9.2e18).then_some(number as i64)
            });
            match (whole, number) {
                (Some(whole), _) if datatype == "rating" => {
                    (0..=10).contains(&whole).then(|| whole.to_string())
                }
                (Some(whole), _) if datatype != "float" => Some(whole.to_string()),
                // Not two zeros.
                (_, Ok(number)) => number.is_finite().then(|| format!("{:?}", number + 0.0)),
                (_, Err(_)) => Some(value.to_string()),
            }
        }
        _ => Some(value.to_string()),
    }
}

/// Removed when dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("{EXPORT}{}.db", Uuid::new_v4())))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

/// `metadata.db`
struct Database {
    db: Connection,
    /// Triggers that call functions only Calibre has. They come back at the end.
    triggers: Vec<String>,
    /// Numbers of authors, tags and so on, by table and name.
    numbers: HashMap<(String, String), i64>,
}

/// The SQL that creates the tables of the `n`th custom column.
fn custom_tables(n: usize, datatype: &str, normalized: bool) -> String {
    let (head, simple) = CUSTOM_COLUMN
        .split_once("-- not normalized\n")
        .expect("both parts");
    let sql = match normalized {
        true => head.split_once("-- normalized\n").expect("marked").1,
        false => simple,
    };
    let kind = match datatype {
        "rating" | "int" => "INT",
        "float" => "REAL",
        "datetime" => "timestamp",
        "bool" => "BOOL",
        _ => "TEXT",
    };
    let collate = if kind == "TEXT" { "COLLATE NOCASE" } else { "" };
    let extra = if datatype == "series" {
        "extra REAL,"
    } else {
        ""
    };
    sql.replace("{n}", &n.to_string())
        .replace("{type}", kind)
        .replace("{collate}", collate)
        .replace("{extra}", extra)
}

impl Database {
    fn create(path: &std::path::Path, library: &Library) -> Result<Self> {
        let db = Connection::open(path).context("creating metadata.db")?;
        // It can be made again: no need to survive a crash.
        db.execute_batch("PRAGMA synchronous = OFF; PRAGMA journal_mode = MEMORY; BEGIN;")?;
        db.execute_batch(SCHEMA)?;
        for (i, c) in library.columns.iter().enumerate() {
            db.execute(
                "INSERT INTO custom_columns \
                 (id, label, name, datatype, is_multiple, display, normalized, editable) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    i as i64 + 1,
                    c.label,
                    c.name,
                    c.datatype,
                    c.is_multiple,
                    c.display,
                    c.normalized,
                    c.editable
                ],
            )?;
            db.execute_batch(&custom_tables(i + 1, &c.datatype, c.normalized))?;
        }
        let mut triggers = Vec::new();
        for name in ["books_insert_trg", "series_insert_trg"] {
            triggers.push(db.query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = ?1",
                [name],
                |row| row.get(0),
            )?);
            db.execute_batch(&format!("DROP TRIGGER {name}"))?;
        }
        db.execute(
            "INSERT INTO library_id (uuid) VALUES (?1)",
            [library.id.to_string()],
        )?;
        Ok(Self {
            db,
            triggers,
            numbers: HashMap::new(),
        })
    }

    /// Runs an INSERT and returns the number of the new row.
    fn insert(&self, sql: &str, values: impl rusqlite::Params) -> Result<i64> {
        self.db.prepare_cached(sql)?.execute(values)?;
        Ok(self.db.last_insert_rowid())
    }

    /// Number of a value in a table, where it is added if needed. Calibre does not
    /// tell capitals from small letters there.
    fn number(
        &mut self,
        table: &str,
        value: &str,
        add: impl FnOnce(&Self) -> Result<i64>,
    ) -> Result<i64> {
        let key = (table.to_string(), value.to_ascii_lowercase());
        if let Some(number) = self.numbers.get(&key) {
            return Ok(*number);
        }
        let number = add(self)?;
        self.numbers.insert(key, number);
        Ok(number)
    }

    fn add(
        &mut self,
        library: &Library,
        book: &Book,
        number: i64,
        path: &str,
        cover: bool,
        files: &[(String, u64, String)],
    ) -> Result<()> {
        let authors = library.authors.get(&book.id);
        let sorted = |a: &Arc<Named>| a.sort.clone().unwrap_or_else(|| author_sort(&a.name));
        let sort = book.author_sort.clone().unwrap_or_else(|| {
            let names: Vec<String> = authors.into_iter().flatten().map(sorted).collect();
            names.join(" & ")
        });
        let title = book.title_sort.clone();
        self.insert(
            "INSERT INTO books (id, title, sort, author_sort, series_index, isbn, path, uuid, \
             has_cover, pubdate, timestamp, last_modified) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                number,
                book.title,
                title.unwrap_or_else(|| title_sort(&book.title, None)),
                sort,
                book.series_index,
                book.isbn.as_deref().unwrap_or_default(),
                path,
                // Stable, to recognise the book if it comes back.
                book.calibre_uuid.clone().unwrap_or(book.id.to_string()),
                cover,
                book.pubdate.as_deref().unwrap_or(NO_DATE),
                book.added_at,
                book.last_modified,
            ],
        )?;

        for (table, link, column, names) in [
            ("authors", "books_authors_link", "author", authors),
            (
                "series",
                "books_series_link",
                "series",
                library.series.get(&book.id),
            ),
            (
                "publishers",
                "books_publishers_link",
                "publisher",
                library.publishers.get(&book.id),
            ),
            ("tags", "books_tags_link", "tag", library.tags.get(&book.id)),
        ] {
            for n in names.into_iter().flatten() {
                // Calibre writes the commas of an author this way.
                let name = match table {
                    "authors" => n.name.replace(',', "|"),
                    _ => n.name.clone(),
                };
                let id = self.number(table, &name, |db| match table {
                    "tags" => db.insert(
                        "INSERT INTO tags (name, link) VALUES (?1, ?2)",
                        params![n.name, n.link],
                    ),
                    _ => {
                        let sort = match table {
                            "authors" => Some(sorted(n)),
                            "series" => {
                                let sort = n.sort.clone();
                                sort.or_else(|| Some(title_sort(&n.name, None)))
                            }
                            _ => n.sort.clone(),
                        };
                        let sql =
                            format!("INSERT INTO {table} (name, sort, link) VALUES (?1, ?2, ?3)");
                        db.insert(&sql, params![name, sort, n.link])
                    }
                })?;
                // Two names can be the same for Calibre.
                self.insert(
                    &format!("INSERT OR IGNORE INTO {link} (book, {column}) VALUES (?1, ?2)"),
                    params![number, id],
                )?;
            }
        }
        if let Some(rating) = book.rating.filter(|rating| (0..=10).contains(rating)) {
            let id = self.number("ratings", &rating.to_string(), |db| {
                db.insert("INSERT INTO ratings (rating) VALUES (?1)", [rating])
            })?;
            self.insert(
                "INSERT INTO books_ratings_link (book, rating) VALUES (?1, ?2)",
                [number, id],
            )?;
        }
        let stored = library.languages.get(&book.id);
        let codes = stored.map(|stored| languages::sort_out(stored).0);
        for (order, code) in codes.iter().flatten().enumerate() {
            let id = self.number("languages", code, |db| {
                db.insert("INSERT INTO languages (lang_code) VALUES (?1)", [code])
            })?;
            self.insert(
                "INSERT OR IGNORE INTO books_languages_link (book, lang_code, item_order) \
                 VALUES (?1, ?2, ?3)",
                [number, id, order as i64],
            )?;
        }
        for (kind, val) in library.identifiers.get(&book.id).into_iter().flatten() {
            self.insert(
                "INSERT OR IGNORE INTO identifiers (book, type, val) VALUES (?1, ?2, ?3)",
                params![number, kind, val],
            )?;
        }
        if let Some(comments) = &book.comments {
            self.insert(
                "INSERT INTO comments (book, text) VALUES (?1, ?2)",
                params![number, comments],
            )?;
        }
        for value in library.custom.get(&book.id).into_iter().flatten() {
            self.add_custom(library, number, value)?;
        }
        for (format, size, name) in files {
            self.insert(
                "INSERT INTO data (book, format, uncompressed_size, name) VALUES (?1, ?2, ?3, ?4)",
                params![number, format, *size as i64, name],
            )?;
        }
        Ok(())
    }

    fn add_custom(&mut self, library: &Library, book: i64, custom: &CustomValue) -> Result<()> {
        let Some(i) = library.columns.iter().position(|c| c.id == custom.column) else {
            return Ok(());
        };
        let (n, column) = (i + 1, &library.columns[i]);
        // SQLite turns texts into numbers according to the type of the column.
        let Some(value) = calibre_value(&column.datatype, &custom.value) else {
            return Ok(());
        };
        let table = format!("custom_column_{n}");
        if !column.normalized {
            self.insert(
                &format!("INSERT OR IGNORE INTO {table} (book, value) VALUES (?1, ?2)"),
                params![book, value],
            )?;
            return Ok(());
        }
        let id = self.number(&table, &value, |db| {
            db.insert(
                &format!("INSERT INTO {table} (value) VALUES (?1)"),
                [&value],
            )
        })?;
        match column.datatype.as_str() {
            "series" => self.insert(
                &format!(
                    "INSERT OR IGNORE INTO books_{table}_link (book, value, extra) \
                     VALUES (?1, ?2, ?3)"
                ),
                params![book, id, custom.extra.unwrap_or(1.0)],
            )?,
            _ => self.insert(
                &format!("INSERT OR IGNORE INTO books_{table}_link (book, value) VALUES (?1, ?2)"),
                [book, id],
            )?,
        };
        Ok(())
    }

    fn finish(self) -> Result<()> {
        for trigger in &self.triggers {
            self.db.execute_batch(trigger)?;
        }
        // Calibre will write the `metadata.opf` of each book, its own backup.
        self.db
            .execute_batch("INSERT INTO metadata_dirtied (book) SELECT id FROM books; COMMIT;")?;
        self.db.close().map_err(|(_, e)| e)?;
        Ok(())
    }
}

/// Exports a library to a folder and returns the number of books.
#[cfg(test)]
pub async fn export(
    pool: &PgPool,
    store: &EncryptedStore,
    library_id: Uuid,
    folder: &std::path::Path,
) -> Result<usize> {
    let library = Library::read(pool, library_id, false).await?;
    let (mut data, progress) = (Vec::new(), Progress::default());
    library.write(store, &mut data, &progress)?;
    let mut zip = zip::ZipArchive::new(io::Cursor::new(data))?;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i)?;
        let path = file.enclosed_name().context("unsafe name")?;
        let path = folder.join(path.components().skip(1).collect::<PathBuf>());
        std::fs::create_dir_all(path.parent().context("a folder")?)?;
        io::copy(&mut file, &mut std::fs::File::create(path)?)?;
    }
    Ok(progress.books.into_inner())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;

    use rusqlite::types::ValueRef;

    use super::*;
    use crate::calibre::CalibreLibrary;
    use crate::test_support::TestApp;

    /// A library as Calibre makes them, with everything that is kept.
    pub(crate) fn calibre_library(root: &Path) {
        std::fs::create_dir_all(root).unwrap();
        let db = Connection::open(root.join("metadata.db")).unwrap();
        // It is of no use after the test: nothing waits for the disk.
        db.execute_batch("PRAGMA synchronous = OFF").unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch("DROP TRIGGER books_insert_trg; DROP TRIGGER series_insert_trg;")
            .unwrap();
        for (i, (label, datatype, multiple, normalized)) in [
            ("cycle", "series", 0, true),
            ("etat", "enumeration", 0, true),
            ("lu", "bool", 0, false),
            ("mots", "text", 1, true),
            ("note", "rating", 0, true),
            ("pages", "int", 0, false),
            ("prix", "float", 0, false),
            ("quand", "datetime", 0, false),
            ("resume", "comments", 0, false),
            ("tout", "composite", 0, true),
        ]
        .into_iter()
        .enumerate()
        {
            let display = match datatype {
                "enumeration" => r#"{"enum_values": ["Neuf", "Usé"], "description": "État"}"#,
                "composite" => r#"{"composite_template": "{title}"}"#,
                _ => "{}",
            };
            db.execute(
                "INSERT INTO custom_columns \
                 (id, label, name, datatype, is_multiple, display, normalized, editable) \
                 VALUES (?1, ?2, upper(?2), ?3, ?4, ?5, ?6, ?1 <> 2)",
                params![i as i64 + 1, label, datatype, multiple, display, normalized],
            )
            .unwrap();
            db.execute_batch(&custom_tables(i + 1, datatype, normalized))
                .unwrap();
        }
        db.execute_batch(
            r#"
            INSERT INTO books (id, title, sort, timestamp, pubdate, series_index, author_sort,
                isbn, path, uuid, has_cover, last_modified) VALUES
                (3, 'Les Trois Mousquetaires', 'Trois Mousquetaires, Les',
                 '2020-01-02 03:04:05.678901+00:00', '1844-03-14 00:00:00+00:00', 1.5,
                 'Dumas, Alexandre & Maquet, A.', '', 'Alexandre Dumas/Les Trois (3)',
                 'uuid-3', 1, '2021-01-02 03:04:05+00:00'),
                (7, 'Sans rien: "a/b" ?', 'Tri à part', '2019-01-01 00:00:00+00:00',
                 '0101-01-01 00:00:00+00:00', 1.0, 'Quelqu''un', '', 'X/Sans rien (7)',
                 'uuid-7', 0, '2019-01-01 00:00:00.500000+00:00');
            INSERT INTO authors VALUES (1, 'Zoé| comtesse', 'Zoé, comtesse', 'https://z.example'),
                (2, 'Alexandre Dumas', 'Dumas, Alexandre', ''), (3, 'Auguste Maquet', 'Maquet, A.', '');
            INSERT INTO books_authors_link (book, author) VALUES (3, 2), (3, 3), (3, 1), (7, 1);
            INSERT INTO series VALUES (1, 'Les Mousquetaires', 'Mousquetaires', 'https://s.example');
            INSERT INTO books_series_link VALUES (1, 3, 1);
            INSERT INTO publishers VALUES (1, 'Éditeur', NULL, 'https://p.example');
            INSERT INTO books_publishers_link VALUES (1, 3, 1);
            INSERT INTO tags VALUES (1, 'Roman', ''), (2, 'Aventure', 'https://t.example');
            INSERT INTO books_tags_link VALUES (1, 3, 1), (2, 3, 2), (3, 7, 1);
            INSERT INTO ratings (id, rating) VALUES (1, 9);
            INSERT INTO books_ratings_link VALUES (1, 3, 1);
            INSERT INTO languages (id, lang_code) VALUES (1, 'lat'), (2, 'fra');
            INSERT INTO books_languages_link VALUES (1, 3, 2, 0), (2, 3, 1, 1);
            INSERT INTO identifiers VALUES (1, 3, 'isbn', '9782070000000'), (2, 3, 'url', 'https://a.example/?q=1');
            INSERT INTO comments VALUES (1, 3, '<p>Un pour tous,
tous pour un.</p>');
            INSERT INTO data VALUES (1, 3, 'EPUB', 6, 'Les Trois - Alexandre Dumas'),
                (2, 3, 'AZW3', 6, 'Les Trois - Alexandre Dumas'), (3, 7, 'PDF', 3, 'a'' é');
            INSERT INTO custom_column_1 (id, value) VALUES (1, 'Saga');
            INSERT INTO books_custom_column_1_link VALUES (1, 3, 1, 2.25), (2, 7, 1, 3);
            INSERT INTO custom_column_2 (id, value) VALUES (1, 'Usé');
            INSERT INTO books_custom_column_2_link VALUES (1, 3, 1);
            INSERT INTO custom_column_3 VALUES (1, 3, 1), (2, 7, 0);
            INSERT INTO custom_column_4 (id, value) VALUES (1, 'b'), (2, 'a'), (3, 'c');
            INSERT INTO books_custom_column_4_link VALUES (1, 3, 1), (2, 3, 3), (3, 3, 2);
            INSERT INTO custom_column_5 (id, value) VALUES (1, 7);
            INSERT INTO books_custom_column_5_link VALUES (1, 7, 1);
            INSERT INTO custom_column_6 VALUES (1, 3, 1234567890123);
            INSERT INTO custom_column_7 VALUES (1, 3, 0.30000000000000004), (2, 7, 5);
            INSERT INTO custom_column_8 VALUES (1, 3, '2020-02-03 04:05:06+00:00');
            INSERT INTO custom_column_9 VALUES (1, 3, '<div>Long</div>');
            "#,
        )
        .unwrap();
        for (path, content) in [
            ("Alexandre Dumas/Les Trois (3)/cover.jpg", "jpeg"),
            (
                "Alexandre Dumas/Les Trois (3)/Les Trois - Alexandre Dumas.epub",
                "epub 1",
            ),
            (
                "Alexandre Dumas/Les Trois (3)/Les Trois - Alexandre Dumas.azw3",
                "azw3 1",
            ),
            ("X/Sans rien (7)/a' é.pdf", "pdf"),
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
    }

    /// Changes a library as Calibre 9 does when it opens it (`upgrade_version_26` in its
    /// `schema_upgrades.py`), except for a view that is not read.
    pub(crate) fn upgrade_to_calibre_9(root: &Path) {
        let db = Connection::open(root.join("metadata.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE books_pages_link (
                book INTEGER PRIMARY KEY,
                pages INTEGER DEFAULT 0 NOT NULL,
                algorithm INTEGER DEFAULT 0 NOT NULL,
                format TEXT DEFAULT '' NOT NULL COLLATE NOCASE,
                format_size INTEGER DEFAULT 0 NOT NULL,
                timestamp TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
                needs_scan INTEGER NOT NULL DEFAULT 0 CHECK(needs_scan IN (0, 1)),
                FOREIGN KEY (book) REFERENCES books(id) ON DELETE CASCADE
            );
            INSERT INTO books_pages_link(book, needs_scan) SELECT id, 1 FROM books;
            DROP VIEW meta;
            ALTER TABLE books DROP COLUMN flags;
            ALTER TABLE books DROP COLUMN isbn;
            ALTER TABLE books DROP COLUMN lccn;
            PRAGMA application_id = 0x63616c69;
            PRAGMA user_version = 27;",
        )
        .unwrap();
    }

    /// Everything Calibre knows about a library, one line for each fact. Reads the
    /// database directly: what the import ignores must be seen as lost.
    fn facts(root: &Path) -> Vec<String> {
        let db = Connection::open(root.join("metadata.db")).unwrap();
        let mut queries = vec![
            "SELECT id, title, sort, timestamp, pubdate, series_index, author_sort, isbn, lccn, \
             flags, uuid, has_cover, last_modified FROM books"
                .to_string(),
            "SELECT book, (SELECT count(*) FROM books_authors_link b WHERE b.book = l.book \
             AND b.id < l.id), name, sort, link FROM books_authors_link l \
             JOIN authors a ON a.id = author"
                .to_string(),
            "SELECT book, lang_code_, link, item_order FROM books_languages_link l \
             JOIN (SELECT id AS i, lang_code AS lang_code_, link FROM languages) ON i = lang_code"
                .to_string(),
            "SELECT book, rating_, link FROM books_ratings_link \
             JOIN (SELECT id AS i, rating AS rating_, link FROM ratings) ON i = rating"
                .to_string(),
            "SELECT book, name, link FROM books_tags_link JOIN tags t ON t.id = tag".to_string(),
            "SELECT book, type, val FROM identifiers".to_string(),
            "SELECT book, text FROM comments".to_string(),
            "SELECT book, format, uncompressed_size, name FROM data".to_string(),
            "SELECT label, name, datatype, is_multiple, normalized, editable, mark_for_delete, \
             json(display) FROM custom_columns"
                .to_string(),
        ];
        for (table, column) in [("series", "series"), ("publishers", "publisher")] {
            queries.push(format!(
                "SELECT book, name, sort, link FROM books_{table}_link \
                 JOIN (SELECT id AS i, name, sort, link FROM {table}) ON i = {column}"
            ));
        }
        let mut columns = db
            .prepare("SELECT id, label, datatype, normalized FROM custom_columns")
            .unwrap();
        let mut rows = columns.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let (id, label): (i64, String) = (row.get(0).unwrap(), row.get(1).unwrap());
            let (datatype, normalized): (String, bool) = (row.get(2).unwrap(), row.get(3).unwrap());
            let extra = if datatype == "series" { "extra" } else { "0" };
            let link = format!("books_custom_column_{id}_link");
            queries.push(match normalized {
                true => format!(
                    "SELECT '{label}', book, typeof(v), v, {extra}, (SELECT count(*) FROM {link} b \
                     WHERE b.book = l.book AND b.id < l.id) FROM {link} l \
                     JOIN (SELECT id AS i, value AS v FROM custom_column_{id}) ON i = value"
                ),
                false => {
                    format!("SELECT '{label}', book, typeof(value), value FROM custom_column_{id}")
                }
            });
        }

        let mut facts = Vec::new();
        for query in queries {
            let mut statement = db.prepare(&query).unwrap();
            let count = statement.column_count();
            let mut rows = statement.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                let values = (0..count).map(|i| match row.get_ref(i).unwrap() {
                    ValueRef::Text(text) => {
                        let text = String::from_utf8_lossy(text).into_owned();
                        // The order of keys does not matter in JSON.
                        match serde_json::from_str::<serde_json::Value>(&text) {
                            Ok(json) if text.starts_with('{') => format!("{json:?}"),
                            _ => format!("{text:?}"),
                        }
                    }
                    value => format!("{value:?}"),
                });
                let values: Vec<String> = values.collect();
                let table = query.split(" FROM ").last().unwrap().split(' ').next();
                facts.push(format!("{} {}", table.unwrap(), values.join(", ")));
            }
        }

        let library = CalibreLibrary::open(root).unwrap();
        for book in &library.books {
            for file in book.files() {
                let content = std::fs::read(root.join(&book.path).join(file.file_name())).unwrap();
                let format = file.format.as_deref().unwrap_or("cover");
                facts.push(format!("content {} {format} {content:?}", book.id));
            }
        }
        facts.sort();
        facts
    }

    #[sqlx::test]
    async fn nothing_is_lost_between_calibre_and_calibre(pool: PgPool) {
        let app = TestApp::new(pool);
        let base = std::env::temp_dir().join(format!("rayonne-trip-{}", Uuid::new_v4()));
        let folder = |n: usize| base.join(n.to_string());
        calibre_library(&folder(0));
        let original = facts(&folder(0));
        // Every query found something.
        assert_eq!(original.len(), 48, "{original:#?}");

        // Import, export, and once more.
        for n in 0..2 {
            let library = app.library().await;
            let source = CalibreLibrary::open(folder(n)).unwrap();
            let outcome = crate::import::import(&app.pool, &app.store, library, &source)
                .await
                .unwrap();
            assert_eq!(outcome.imported, 2);
            // They are completed together, after those that come alone.
            let runs: Vec<(String, i64)> = sqlx::query_as(
                "SELECT r.kind, count(*) FROM completion_runs r \
                 JOIN completions c ON c.run_id = r.id WHERE r.library_id = $1 GROUP BY r.id",
            )
            .bind(library)
            .fetch_all(&app.pool)
            .await
            .unwrap();
            assert_eq!(runs, [("import".to_string(), 2)]);
            // What is to check stays here.
            sqlx::query(
                "INSERT INTO book_doubts (book_id, field, reason, choices) \
                 SELECT id, 'publisher', 'missing', '[]' FROM books WHERE library_id = $1",
            )
            .bind(library)
            .execute(&app.pool)
            .await
            .unwrap();
            let books = export(&app.pool, &app.store, library, &folder(n + 1)).await;
            assert_eq!(books.unwrap(), 2);
            let exported = facts(&folder(n + 1));
            let lost: Vec<_> = original.iter().filter(|f| !exported.contains(f)).collect();
            // The types of the two books, and the column that has them.
            let (own, exported): (Vec<_>, Vec<_>) =
                exported.into_iter().partition(|f| f.contains("rayonne"));
            assert_eq!(own.len(), 3, "{own:#?}");
            let added: Vec<_> = exported.iter().filter(|f| !original.contains(f)).collect();
            assert!(
                lost.is_empty() && added.is_empty(),
                "lost: {lost:#?}\nadded: {added:#?}"
            );
            assert_eq!(exported.len(), original.len());

            // Books are recognised when they come back.
            let back = CalibreLibrary::open(folder(n + 1)).unwrap();
            let report = crate::import::report(&app.pool, library, &back)
                .await
                .unwrap();
            assert_eq!((report.new_books, report.duplicate_books), (0, 2));
        }
        std::fs::remove_dir_all(&base).ok();
    }

    #[sqlx::test]
    async fn what_is_known_of_a_date_comes_back_from_calibre(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let dates = [
            "1971",
            "1971-03",
            "1971-01-01",
            "",
            "1972-01-01",
            "1971-01-02",
        ];
        for (i, date) in dates.iter().enumerate() {
            let book = app.book(library, "EPUB", &[i as u8]).await;
            let edit = serde_json::json!({ "title": format!("Book {i}"), "pubdate": date });
            app.patch(&writer, &format!("/books/{book}"), edit).await;
        }
        let folder = std::env::temp_dir().join(format!("rayonne-dates-{}", Uuid::new_v4()));
        export(&app.pool, &app.store, library, &folder)
            .await
            .unwrap();
        // Calibre itself has whole days. One of them is changed there.
        let calibre = rusqlite::Connection::open(folder.join("metadata.db")).unwrap();
        let first: String = calibre
            .query_row(
                "SELECT pubdate FROM books WHERE title = 'Book 1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(first.starts_with("1971-03-01"));
        drop(calibre);
        for changed in [false, true] {
            if changed {
                let calibre = rusqlite::Connection::open(folder.join("metadata.db")).unwrap();
                calibre
                    .execute_batch(
                        "DROP TRIGGER IF EXISTS books_update_trg; UPDATE books \
                         SET pubdate = '1972-05-06 00:00:00+00:00' WHERE title = 'Book 0'; \
                         UPDATE books SET pubdate = '1973-01-01 00:00:00+00:00' \
                         WHERE title = 'Book 4'",
                    )
                    .unwrap();
            }
            let other = app.library().await;
            let source = CalibreLibrary::open(&folder).unwrap();
            crate::import::import(&app.pool, &app.store, other, &source)
                .await
                .unwrap();
            let known: Vec<Option<String>> = sqlx::query_scalar(
                "SELECT issue_date(pubdate, date_precision) FROM books \
                 WHERE library_id = $1 ORDER BY title",
            )
            .bind(other)
            .fetch_all(&app.pool)
            .await
            .unwrap();
            let known: Vec<&str> = known.iter().map(|d| d.as_deref().unwrap_or("")).collect();
            let (first, last) = match changed {
                true => ("1972-05-06", "1973"),
                false => ("1971", "1972-01-01"),
            };
            assert_eq!(
                known,
                [first, "1971-03", "1971-01-01", "", last, "1971-01-02"]
            );
        }
        std::fs::remove_dir_all(&folder).ok();
    }

    #[sqlx::test]
    async fn books_made_in_rayonne_suit_calibre(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let long = "é".repeat(400);
        for (title, author) in [
            ("Le Test", "Ada Lovelace"),
            (&long, "ada lovelace"),
            ("One", "Lovelace, Ada"),
            ("Two", "Lovelace| Ada"),
        ] {
            let book = app.book(library, "EPUB", b"x").await;
            let edit =
                serde_json::json!({ "title": title, "authors": [author], "tags": ["t", "T"] });
            app.patch(&writer, &format!("/books/{book}"), edit).await;
        }
        let folder = std::env::temp_dir().join(format!("rayonne-new-{}", Uuid::new_v4()));
        export(&app.pool, &app.store, library, &folder)
            .await
            .unwrap();
        let exported = CalibreLibrary::open(&folder).unwrap();
        // Calibre does not tell capitals from small letters.
        let authors = |title: &str| {
            let book = exported.books.iter().find(|b| b.title == title);
            book.unwrap().authors.clone()
        };
        assert_eq!(authors("Le Test"), authors(&long));
        assert_eq!(authors("One"), authors("Two"));
        assert!(exported.books.iter().all(|b| b.tags.len() == 1));
        let first = exported
            .books
            .iter()
            .find(|b| b.title == "Le Test")
            .unwrap();
        assert_eq!(first.sort.as_deref(), Some("Test, Le"));
        assert!(!first.uuid.is_empty());
        assert!(exported.books.iter().all(|b| b.path.len() < 255));
        let report = crate::import::report(&app.pool, library, &exported).await;
        std::fs::remove_dir_all(&folder).ok();
        assert_eq!(report.unwrap().duplicate_books, 4);
    }

    #[sqlx::test]
    async fn languages_come_back_in_order_and_those_unknown_are_told(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let path = format!("/books/{}", app.book(library, "EPUB", b"x").await);
        let edit = serde_json::json!({ "languages": ["nl", "Breton", "fra"] });
        app.patch(&writer, &path, edit).await;
        // Stored before languages were checked.
        sqlx::query("UPDATE languages SET code = 'elvish' WHERE code = 'bre'")
            .execute(&app.pool)
            .await
            .unwrap();

        let content = Library::read(&app.pool, library, false).await.unwrap();
        let progress = Progress::default();
        content
            .write(&app.store, &mut Vec::new(), &progress)
            .unwrap();
        let told = progress.unknown_languages.into_inner().unwrap();
        assert_eq!(told, BTreeSet::from(["elvish".to_string()]));

        let folder = std::env::temp_dir().join(format!("rayonne-languages-{}", Uuid::new_v4()));
        export(&app.pool, &app.store, library, &folder)
            .await
            .unwrap();
        let exported = CalibreLibrary::open(&folder).unwrap();
        assert_eq!(exported.books[0].languages, ["nld", "fra"]);
        assert!(exported.books[0].unknown_languages.is_empty());

        // What another program wrote in a Calibre library is not always a language.
        let db = Connection::open(folder.join("metadata.db")).unwrap();
        db.execute_batch(
            "UPDATE languages SET lang_code = 'fr-CA' WHERE lang_code = 'fra';
             INSERT INTO languages (id, lang_code) VALUES (90, 'klingonese'), (91, 'fre');
             INSERT INTO books_languages_link (book, lang_code, item_order)
             SELECT id, 90, 7 FROM books UNION ALL SELECT id, 91, 8 FROM books;",
        )
        .unwrap();
        drop(db);
        let changed = CalibreLibrary::open(&folder).unwrap();
        let known = crate::import::report(&app.pool, library, &changed).await;
        assert!(known.unwrap().unknown_languages.is_empty());
        let other = app.library().await;
        let left_out = BTreeSet::from(["klingonese".to_string()]);
        let report = crate::import::report(&app.pool, other, &changed).await;
        assert_eq!(report.unwrap().unknown_languages, left_out);
        let outcome = crate::import::import(&app.pool, &app.store, other, &changed)
            .await
            .unwrap();
        std::fs::remove_dir_all(&folder).ok();
        assert_eq!((outcome.imported, outcome.unknown_languages), (1, left_out));
        let stored: Vec<String> = sqlx::query_scalar(
            "SELECT l.code FROM book_languages b JOIN languages l ON l.id = b.language_id \
             WHERE l.library_id = $1 ORDER BY b.position",
        )
        .bind(other)
        .fetch_all(&app.pool)
        .await
        .unwrap();
        assert_eq!(stored, ["nld", "fra"]);
    }

    #[sqlx::test]
    async fn untrusted_names_stay_in_the_export_folder(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        for (author, name, format) in [
            ("Author", "../../../escape", "EPUB"),
            ("Author", "/etc/escape", "EPUB"),
            ("Author", "file", "x/../../../../escape"),
            ("..", "file", "EPUB"),
            ("Jane Doe", "Title - Jane Doe", "EPUB"),
        ] {
            let book = app.book(library, "EPUB", b"book").await;
            // As if they had been stored before imports were checked.
            sqlx::query(
                "UPDATE book_formats SET original_name = $2, format = $3 WHERE book_id = $1",
            )
            .bind(book)
            .bind(name)
            .bind(format)
            .execute(&app.pool)
            .await
            .unwrap();
            sqlx::query("UPDATE books SET title = '..' WHERE id = $1 AND $2 = '..'")
                .bind(book)
                .bind(author)
                .execute(&app.pool)
                .await
                .unwrap();
            sqlx::query(
                "WITH a AS (INSERT INTO authors (library_id, name) VALUES ($1, $2) \
                 ON CONFLICT (library_id, name) DO UPDATE SET name = EXCLUDED.name RETURNING id) \
                 INSERT INTO book_authors (book_id, author_id, position) SELECT $3, id, 0 FROM a",
            )
            .bind(library)
            .bind(author)
            .bind(book)
            .execute(&app.pool)
            .await
            .unwrap();
        }

        let content = Library::read(&app.pool, library, false).await.unwrap();
        let mut data = Vec::new();
        content
            .write(&app.store, &mut data, &Progress::default())
            .unwrap();
        let zip = zip::ZipArchive::new(io::Cursor::new(data)).unwrap();
        let names: Vec<_> = zip.file_names().map(Result::unwrap).collect();
        for name in &names {
            let parts: Vec<&str> = name.split('/').collect();
            // library/author/title/file, or library/metadata.db
            assert!(matches!(parts.len(), 2 | 4), "{name}");
            assert!(
                !parts.iter().any(|p| matches!(*p, "" | "." | "..")),
                "{name}"
            );
        }
        assert_eq!(names.len(), 6);
        assert!(names.iter().any(|n| n.ends_with("/Title - Jane Doe.epub")));

        // The database names the files that are really there.
        let folder = std::env::temp_dir().join(format!("rayonne-names-{}", Uuid::new_v4()));
        export(&app.pool, &app.store, library, &folder)
            .await
            .unwrap();
        let exported = CalibreLibrary::open(&folder).unwrap();
        for book in &exported.books {
            let files = book.files();
            let file = files.iter().find(|file| file.format.is_some()).unwrap();
            let file = folder.join(&book.path).join(file.file_name());
            assert_eq!(std::fs::read(file).unwrap(), b"book");
        }
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn names_suit_all_systems() {
        for (name, expected) in [
            ("a/b\\c:d?", "a_b_c_d_"),
            ("Etc. ", "Etc"),
            ("...", "_"),
            ("", "_"),
            ("a\nb", "a_b"),
        ] {
            assert_eq!(safe_name(name, 60), expected);
        }
    }

    #[sqlx::test]
    async fn names_are_in_memory_once(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        for n in 0..20 {
            app.book(library, "EPUB", format!("{n}").as_bytes()).await;
        }
        sqlx::query(
            "WITH t AS (INSERT INTO tags (library_id, name, link) \
               SELECT $1, n::text, repeat('a', 2000) FROM generate_series(1, 200) n RETURNING id) \
             INSERT INTO book_tags (book_id, tag_id) \
               SELECT b.id, t.id FROM books b, t WHERE b.library_id = $1",
        )
        .bind(library)
        .execute(&app.pool)
        .await
        .unwrap();
        let content = Library::read(&app.pool, library, false).await.unwrap();
        let mut tags = content.tags.values();
        let first = tags.next().unwrap();
        assert_eq!((first.len(), tags.len()), (200, 19));
        for tags in tags {
            let mut both = first.iter().zip(tags);
            assert!(both.all(|(a, b)| Arc::ptr_eq(a, b)));
        }
        let weight = Library::weigh(&app.pool, library).await.unwrap();
        assert!((800_000..1_500_000).contains(&weight), "{weight}");

        // Lists of short values, which take more than their texts.
        sqlx::query(
            "WITH l AS (INSERT INTO languages (library_id, code) \
               SELECT $1, 'x' || n FROM generate_series(1, 100) n RETURNING id), \
             b AS (SELECT id FROM books WHERE library_id = $1), \
             a AS (INSERT INTO articles (book_id, position, title, authors) \
               SELECT id, 1, 'A', array_fill('b'::text, ARRAY[50]) FROM b) \
             INSERT INTO book_languages (book_id, language_id) SELECT b.id, l.id FROM b, l",
        )
        .bind(library)
        .execute(&app.pool)
        .await
        .unwrap();
        let more = Library::weigh(&app.pool, library).await.unwrap() - weight;
        assert!((400_000..500_000).contains(&more), "{more}");
    }

    #[sqlx::test]
    async fn what_calibre_would_not_open_is_left_out(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let admin = app.member(library, "admin", true).await;
        let cover = [&[0xFF, 0xD8, 0xFF][..], b"cover"].concat();
        // A comic may be a single image, whose name would be that of the cover.
        let long = "é".repeat(240);
        for (format, name, content) in [
            ("JPG", "cover", b"image"),
            ("EPUB", long.as_str(), b"books"),
        ] {
            let book = app.book(library, format, content).await;
            app.put_bytes(&admin, &format!("/books/{book}/cover"), &cover)
                .await;
            sqlx::query("UPDATE book_formats SET original_name = $2 WHERE book_id = $1")
                .bind(book)
                .bind(name)
                .execute(&app.pool)
                .await
                .unwrap();
        }
        let books: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM books ORDER BY added_at")
            .fetch_all(&app.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE books SET calibre_id = $2 WHERE id = $1")
            .bind(books[0])
            .bind(i64::MAX)
            .execute(&app.pool)
            .await
            .unwrap();
        for (label, datatype, values) in [
            ("pages", "int", ["08", "8"]),
            ("note", "rating", ["11", "10"]),
            ("prix", "float", ["NaN", "0.5"]),
            ("quand", "datetime", ["hier", "2020-02-03"]),
        ] {
            let column: Uuid = sqlx::query_scalar(
                "INSERT INTO custom_columns (library_id, label, name, datatype, normalized) \
                 VALUES ($1, $2, $2, $3, $4) RETURNING id",
            )
            .bind(library)
            .bind(label)
            .bind(datatype)
            .bind(datatype == "rating")
            .fetch_one(&app.pool)
            .await
            .unwrap();
            for (book, value) in books.iter().zip(values) {
                sqlx::query(
                    "INSERT INTO custom_column_values (book_id, column_id, value) VALUES ($1, $2, $3)",
                )
                .bind(book)
                .bind(column)
                .bind(value)
                .execute(&app.pool)
                .await
                .unwrap();
            }
        }

        let folder = std::env::temp_dir().join(format!("rayonne-odd-{}", Uuid::new_v4()));
        let written = export(&app.pool, &app.store, library, &folder).await;
        assert_eq!(written.unwrap(), 2);
        let exported = CalibreLibrary::open(&folder).unwrap();
        for book in &exported.books {
            assert!(book.id <= i64::from(i32::MAX), "{}", book.id);
            let folder = folder.join(&book.path);
            assert_eq!(std::fs::read(folder.join("cover.jpg")).unwrap(), cover);
            let file = &book.files()[0];
            assert!(file.file_name().len() <= 255);
            assert_eq!(
                std::fs::read(folder.join(file.file_name())).unwrap().len(),
                5
            );
        }
        std::fs::remove_dir_all(&folder).ok();
        let values = exported.books.iter().flat_map(|b| &b.custom);
        let mut values: Vec<_> = values.map(|v| format!("{} {}", v.label, v.value)).collect();
        values.sort();
        let kept = [
            "note 10",
            "pages 8",
            "pages 8",
            "prix 0.5",
            "quand 2020-02-03 00:00:00+00:00",
        ];
        assert_eq!(values, kept);
    }

    #[sqlx::test]
    async fn a_column_keeps_its_type_when_calibre_has_another(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        sqlx::query(
            "INSERT INTO custom_columns (library_id, label, name, datatype) \
             VALUES ($1, 'pages', 'Mine', 'text')",
        )
        .bind(library)
        .execute(&app.pool)
        .await
        .unwrap();
        let folder = std::env::temp_dir().join(format!("rayonne-type-{}", Uuid::new_v4()));
        calibre_library(&folder);
        let source = CalibreLibrary::open(&folder).unwrap();
        // The second time, they are found again.
        for _ in 0..2 {
            crate::import::import(&app.pool, &app.store, library, &source)
                .await
                .unwrap();
            let columns: Vec<(String, String)> = sqlx::query_as(
                "SELECT label, datatype FROM custom_columns WHERE label LIKE 'pages%' ORDER BY 1",
            )
            .fetch_all(&app.pool)
            .await
            .unwrap();
            let columns: Vec<_> = columns.iter().map(|(l, d)| (&**l, &**d)).collect();
            assert_eq!(columns, [("pages", "text"), ("pages_2", "int")]);
        }
        std::fs::remove_dir_all(&folder).ok();
        let label: String = sqlx::query_scalar(
            "SELECT c.label FROM custom_column_values v JOIN custom_columns c ON c.id = v.column_id \
             WHERE v.value = '1234567890123'",
        )
        .fetch_one(&app.pool)
        .await
        .unwrap();
        assert_eq!(label, "pages_2");
    }

    #[test]
    fn each_book_has_a_number_that_calibre_can_have() {
        let last = i64::from(i32::MAX);
        let of = |had: &[Option<i64>]| numbers(had.iter().copied());
        assert_eq!(of(&[None, Some(7), None]), [8, 7, 9]);
        assert_eq!(of(&[Some(7), Some(7), Some(0)]), [7, 8, 9]);
        assert_eq!(of(&[Some(last), None, Some(2), None]), [last, 1, 2, 3]);
        assert_eq!(of(&[Some(last + 1), None]), [1, 2]);
    }
}
