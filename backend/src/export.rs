//! Export d'une bibliothèque Rayonne vers une arborescence Calibre
//! (metadata.db + dossiers de livres + fichiers déchiffrés + couvertures).
//!
//! On lit d'abord toutes les données depuis PostgreSQL (asynchrone), puis on
//! écrit la base SQLite et les fichiers (synchrone, en déchiffrant à la volée).

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use sqlx::PgPool;
use uuid::Uuid;

use crate::storage::EncryptedStore;

#[derive(Debug, Default, serde::Serialize)]
pub struct ExportOutcome {
    pub books: usize,
    pub formats: usize,
    pub covers: usize,
}

struct ExFormat {
    format: String,
    name: String,
    size: i64,
    object_key: String,
}

struct ExBook {
    calibre_uuid: Option<String>,
    title: String,
    title_sort: Option<String>,
    author_sort: Option<String>,
    series: Option<String>,
    series_index: f64,
    publisher: Option<String>,
    pubdate: Option<String>,
    added_at: Option<String>,
    last_modified: Option<String>,
    isbn: Option<String>,
    comments: Option<String>,
    authors: Vec<String>,
    tags: Vec<String>,
    languages: Vec<String>,
    identifiers: Vec<(String, String)>,
    custom: Vec<(String, String)>,
    formats: Vec<ExFormat>,
    cover_object_key: Option<String>,
}

struct ColMeta {
    label: String,
    name: String,
    datatype: String,
    is_multiple: bool,
    display: String,
    normalized: bool,
}

#[derive(sqlx::FromRow)]
struct BookRow {
    id: Uuid,
    calibre_uuid: Option<String>,
    title: String,
    title_sort: Option<String>,
    author_sort: Option<String>,
    series_index: f64,
    pubdate: Option<String>,
    added_at: Option<String>,
    last_modified: Option<String>,
    isbn: Option<String>,
    comments: Option<String>,
    cover_object_key: Option<String>,
    series_name: Option<String>,
    publisher_name: Option<String>,
}

#[derive(sqlx::FromRow)]
struct FmtRow {
    format: String,
    original_name: String,
    file_size: i64,
    object_key: Option<String>,
}

#[derive(sqlx::FromRow)]
struct ColRow {
    label: String,
    name: String,
    datatype: String,
    is_multiple: bool,
    display: String,
    normalized: bool,
}

/// Exporte la bibliothèque `library_id` dans le dossier `dest`.
pub async fn export(
    pool: &PgPool,
    store: &EncryptedStore,
    library_id: Uuid,
    dest: &Path,
) -> Result<ExportOutcome> {
    let (books, columns) = read_library(pool, library_id).await?;
    write_calibre(dest, &books, &columns, store)
}

async fn read_library(pool: &PgPool, library_id: Uuid) -> Result<(Vec<ExBook>, Vec<ColMeta>)> {
    let col_rows: Vec<ColRow> = sqlx::query_as(
        "SELECT label, name, datatype, is_multiple, display::text AS display, normalized \
         FROM custom_columns WHERE library_id = $1 ORDER BY label",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await?;
    let columns: Vec<ColMeta> = col_rows
        .into_iter()
        .map(|c| ColMeta {
            label: c.label,
            name: c.name,
            datatype: c.datatype,
            is_multiple: c.is_multiple,
            display: c.display,
            normalized: c.normalized,
        })
        .collect();

    let book_rows: Vec<BookRow> = sqlx::query_as(
        "SELECT b.id, b.calibre_uuid, b.title, b.title_sort, b.author_sort, b.series_index, \
         b.pubdate::text AS pubdate, b.added_at::text AS added_at, \
         b.last_modified::text AS last_modified, b.isbn, b.comments, b.cover_object_key, \
         (SELECT name FROM series s WHERE s.id = b.series_id) AS series_name, \
         (SELECT name FROM publishers p WHERE p.id = b.publisher_id) AS publisher_name \
         FROM books b WHERE b.library_id = $1 AND b.deleted_at IS NULL \
         ORDER BY b.added_at, b.title",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await?;

    let mut books = Vec::with_capacity(book_rows.len());
    for r in book_rows {
        let authors: Vec<String> = sqlx::query_scalar(
            "SELECT a.name FROM book_authors ba JOIN authors a ON a.id = ba.author_id \
             WHERE ba.book_id = $1 ORDER BY ba.position",
        )
        .bind(r.id)
        .fetch_all(pool)
        .await?;
        let tags: Vec<String> = sqlx::query_scalar(
            "SELECT t.name FROM book_tags bt JOIN tags t ON t.id = bt.tag_id \
             WHERE bt.book_id = $1 ORDER BY t.name",
        )
        .bind(r.id)
        .fetch_all(pool)
        .await?;
        let languages: Vec<String> = sqlx::query_scalar(
            "SELECT l.code FROM book_languages bl JOIN languages l ON l.id = bl.language_id \
             WHERE bl.book_id = $1 ORDER BY bl.position",
        )
        .bind(r.id)
        .fetch_all(pool)
        .await?;
        let identifiers: Vec<(String, String)> = sqlx::query_as(
            "SELECT type, val FROM book_identifiers WHERE book_id = $1 ORDER BY type",
        )
        .bind(r.id)
        .fetch_all(pool)
        .await?;
        let custom: Vec<(String, String)> = sqlx::query_as(
            "SELECT cc.label, ccv.value FROM custom_column_values ccv \
             JOIN custom_columns cc ON cc.id = ccv.column_id WHERE ccv.book_id = $1 \
             ORDER BY cc.label",
        )
        .bind(r.id)
        .fetch_all(pool)
        .await?;
        let fmt_rows: Vec<FmtRow> = sqlx::query_as(
            "SELECT format, original_name, file_size, object_key FROM book_formats \
             WHERE book_id = $1 ORDER BY format",
        )
        .bind(r.id)
        .fetch_all(pool)
        .await?;
        let formats = fmt_rows
            .into_iter()
            .filter_map(|f| {
                f.object_key.map(|k| ExFormat {
                    format: f.format,
                    name: f.original_name,
                    size: f.file_size,
                    object_key: k,
                })
            })
            .collect();

        books.push(ExBook {
            calibre_uuid: r.calibre_uuid,
            title: r.title,
            title_sort: r.title_sort,
            author_sort: r.author_sort,
            series: r.series_name,
            series_index: r.series_index,
            publisher: r.publisher_name,
            pubdate: r.pubdate,
            added_at: r.added_at,
            last_modified: r.last_modified,
            isbn: r.isbn,
            comments: r.comments,
            authors,
            tags,
            languages,
            identifiers,
            custom,
            formats,
            cover_object_key: r.cover_object_key,
        });
    }

    Ok((books, columns))
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            other => other,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

const SCHEMA: &str = r#"
    CREATE TABLE books (id INTEGER PRIMARY KEY, title TEXT, sort TEXT, author_sort TEXT,
        series_index REAL, isbn TEXT, path TEXT, uuid TEXT, has_cover INTEGER,
        pubdate TEXT, timestamp TEXT, last_modified TEXT);
    CREATE TABLE authors (id INTEGER PRIMARY KEY, name TEXT, sort TEXT);
    CREATE TABLE books_authors_link (id INTEGER PRIMARY KEY, book INTEGER, author INTEGER);
    CREATE TABLE series (id INTEGER PRIMARY KEY, name TEXT);
    CREATE TABLE books_series_link (id INTEGER PRIMARY KEY, book INTEGER, series INTEGER);
    CREATE TABLE publishers (id INTEGER PRIMARY KEY, name TEXT);
    CREATE TABLE books_publishers_link (id INTEGER PRIMARY KEY, book INTEGER, publisher INTEGER);
    CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT);
    CREATE TABLE books_tags_link (id INTEGER PRIMARY KEY, book INTEGER, tag INTEGER);
    CREATE TABLE languages (id INTEGER PRIMARY KEY, lang_code TEXT);
    CREATE TABLE books_languages_link (id INTEGER PRIMARY KEY, book INTEGER, lang_code INTEGER, item_order INTEGER);
    CREATE TABLE identifiers (id INTEGER PRIMARY KEY, book INTEGER, type TEXT, val TEXT);
    CREATE TABLE comments (id INTEGER PRIMARY KEY, book INTEGER, text TEXT);
    CREATE TABLE data (id INTEGER PRIMARY KEY, book INTEGER, format TEXT, uncompressed_size INTEGER, name TEXT);
    CREATE TABLE custom_columns (id INTEGER PRIMARY KEY, label TEXT, name TEXT, datatype TEXT,
        is_multiple BOOL, display TEXT, normalized BOOL);
"#;

fn intern(
    map: &mut HashMap<String, i64>,
    conn: &Connection,
    table: &str,
    col: &str,
    name: &str,
) -> Result<i64> {
    if let Some(id) = map.get(name) {
        return Ok(*id);
    }
    conn.execute(
        &format!("INSERT INTO {table} ({col}) VALUES (?1)"),
        params![name],
    )?;
    let id = conn.last_insert_rowid();
    map.insert(name.to_string(), id);
    Ok(id)
}

fn write_calibre(
    dest: &Path,
    books: &[ExBook],
    columns: &[ColMeta],
    store: &EncryptedStore,
) -> Result<ExportOutcome> {
    fs::create_dir_all(dest).with_context(|| format!("création de {}", dest.display()))?;
    let dbp = dest.join("metadata.db");
    if dbp.exists() {
        fs::remove_file(&dbp)?;
    }
    let conn = Connection::open(&dbp)?;
    conn.execute_batch(SCHEMA)?;

    for (i, c) in columns.iter().enumerate() {
        let cid = (i + 1) as i64;
        conn.execute(
            "INSERT INTO custom_columns (id, label, name, datatype, is_multiple, display, normalized) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![cid, c.label, c.name, c.datatype, c.is_multiple as i64, c.display, c.normalized as i64],
        )?;
        if c.normalized {
            conn.execute(
                &format!("CREATE TABLE custom_column_{cid} (id INTEGER PRIMARY KEY, value TEXT)"),
                [],
            )?;
            conn.execute(
                &format!(
                    "CREATE TABLE books_custom_column_{cid}_link \
                     (id INTEGER PRIMARY KEY, book INTEGER, value INTEGER)"
                ),
                [],
            )?;
        } else {
            conn.execute(
                &format!(
                    "CREATE TABLE custom_column_{cid} \
                     (id INTEGER PRIMARY KEY, book INTEGER, value TEXT)"
                ),
                [],
            )?;
        }
    }

    let mut authors = HashMap::new();
    let mut series = HashMap::new();
    let mut publishers = HashMap::new();
    let mut tags = HashMap::new();
    let mut languages = HashMap::new();
    let mut out = ExportOutcome::default();

    for (bi, b) in books.iter().enumerate() {
        let bid = (bi + 1) as i64;
        let author0 = b
            .authors
            .first()
            .cloned()
            .unwrap_or_else(|| "Unknown".into());
        let path = format!("{}/{} ({})", sanitize(&author0), sanitize(&b.title), bid);

        conn.execute(
            "INSERT INTO books (id, title, sort, author_sort, series_index, isbn, path, uuid, \
             has_cover, pubdate, timestamp, last_modified) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                bid,
                b.title,
                b.title_sort,
                b.author_sort,
                b.series_index,
                b.isbn,
                path,
                b.calibre_uuid,
                b.cover_object_key.is_some() as i64,
                b.pubdate,
                b.added_at,
                b.last_modified,
            ],
        )?;

        for name in &b.authors {
            let aid = intern(&mut authors, &conn, "authors", "name", name)?;
            conn.execute(
                "INSERT INTO books_authors_link (book, author) VALUES (?1, ?2)",
                params![bid, aid],
            )?;
        }
        if let Some(s) = &b.series {
            let sid = intern(&mut series, &conn, "series", "name", s)?;
            conn.execute(
                "INSERT INTO books_series_link (book, series) VALUES (?1, ?2)",
                params![bid, sid],
            )?;
        }
        if let Some(p) = &b.publisher {
            let pid = intern(&mut publishers, &conn, "publishers", "name", p)?;
            conn.execute(
                "INSERT INTO books_publishers_link (book, publisher) VALUES (?1, ?2)",
                params![bid, pid],
            )?;
        }
        for t in &b.tags {
            let tid = intern(&mut tags, &conn, "tags", "name", t)?;
            conn.execute(
                "INSERT INTO books_tags_link (book, tag) VALUES (?1, ?2)",
                params![bid, tid],
            )?;
        }
        for (ord, code) in b.languages.iter().enumerate() {
            let lid = intern(&mut languages, &conn, "languages", "lang_code", code)?;
            conn.execute(
                "INSERT INTO books_languages_link (book, lang_code, item_order) VALUES (?1, ?2, ?3)",
                params![bid, lid, ord as i64],
            )?;
        }
        for (ty, val) in &b.identifiers {
            conn.execute(
                "INSERT INTO identifiers (book, type, val) VALUES (?1, ?2, ?3)",
                params![bid, ty, val],
            )?;
        }
        if let Some(cm) = &b.comments {
            conn.execute(
                "INSERT INTO comments (book, text) VALUES (?1, ?2)",
                params![bid, cm],
            )?;
        }
        for (label, value) in &b.custom {
            if let Some((i, c)) = columns.iter().enumerate().find(|(_, c)| &c.label == label) {
                let cid = (i + 1) as i64;
                if c.normalized {
                    let existing: Option<i64> = conn
                        .query_row(
                            &format!("SELECT id FROM custom_column_{cid} WHERE value = ?1"),
                            params![value],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let vid = match existing {
                        Some(v) => v,
                        None => {
                            conn.execute(
                                &format!("INSERT INTO custom_column_{cid} (value) VALUES (?1)"),
                                params![value],
                            )?;
                            conn.last_insert_rowid()
                        }
                    };
                    conn.execute(
                        &format!(
                            "INSERT INTO books_custom_column_{cid}_link (book, value) \
                             VALUES (?1, ?2)"
                        ),
                        params![bid, vid],
                    )?;
                } else {
                    conn.execute(
                        &format!("INSERT INTO custom_column_{cid} (book, value) VALUES (?1, ?2)"),
                        params![bid, value],
                    )?;
                }
            }
        }

        let bookdir = dest.join(&path);
        fs::create_dir_all(&bookdir)?;
        for f in &b.formats {
            let fname = format!("{}.{}", f.name, f.format.to_lowercase());
            let mut file = fs::File::create(bookdir.join(&fname))?;
            std::io::copy(&mut store.open(&f.object_key)?, &mut file)?;
            conn.execute(
                "INSERT INTO data (book, format, uncompressed_size, name) VALUES (?1, ?2, ?3, ?4)",
                params![bid, f.format, f.size, f.name],
            )?;
            out.formats += 1;
        }
        if let Some(ck) = &b.cover_object_key {
            let bytes = store.load(ck)?;
            fs::write(bookdir.join("cover.jpg"), &bytes)?;
            out.covers += 1;
        }
        out.books += 1;
    }

    Ok(out)
}
