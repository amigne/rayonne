//! Reads a Calibre library (`metadata.db`) and reports what an import would do.
//!
//! The SQLite database of Calibre is opened read-only and rebuilt in memory (books,
//! authors, series, formats, identifiers, custom columns). The report then gives the
//! volumes and the duplicates **before anything is written**.
#![allow(dead_code)] // not everything that is read is imported

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Deref;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, ensure, Result};
use rusqlite::config::DbConfig;
use rusqlite::limits::Limit;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row};
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::articles::{self, Article};
use crate::calibre_marks;
use crate::error::AppError;
use crate::issues::IssueEdit;
use crate::kind::Kind;
use crate::languages;
use crate::metadata::is_date;
use crate::roles::{Role, Roles};
use crate::text::without_nul;

#[derive(Debug, Clone)]
pub struct CalibreFormat {
    pub format: String, // in capitals: EPUB, PDF, CBZ…
    pub name: String,   // name of the file without extension (data.name)
    pub size: i64,
}

#[derive(Debug, Clone)]
pub struct CalibreCustomColumn {
    pub id: i64,
    pub label: String,
    pub name: String,
    pub datatype: String,
    pub is_multiple: bool,
    pub display: String, // JSON brut
    pub normalized: bool,
    pub editable: bool,
}

#[derive(Debug, Clone)]
pub struct CalibreCustomValue {
    pub label: String,
    pub value: String,
    /// Number in the series, for a series column.
    pub extra: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct CalibreBook {
    pub id: i64,
    /// If Rayonne exported it.
    pub kind: Option<Kind>,
    pub uuid: String,
    pub title: String,
    pub sort: Option<String>,
    pub author_sort: Option<String>,
    pub authors: Vec<String>,
    /// Those that an export of Rayonne gives.
    pub roles: Roles,
    /// The same, for a newspaper or a magazine.
    pub issue: IssueEdit,
    pub articles: Vec<Article>,
    pub series: Option<String>,
    pub series_index: f64,
    /// In half stars.
    pub rating: Option<i64>,
    pub publisher: Option<String>,
    pub pubdate: Option<String>,
    pub timestamp: Option<String>,
    pub last_modified: Option<String>,
    pub isbn: Option<String>,
    pub tags: Vec<String>,
    /// Codes, in order.
    pub languages: Vec<String>,
    /// What the library has as languages, and that are none.
    pub unknown_languages: Vec<String>,
    pub identifiers: Vec<(String, String)>,
    pub comments: Option<String>,
    pub path: String,
    pub has_cover: bool,
    pub formats: Vec<CalibreFormat>,
    pub custom: Vec<CalibreCustomValue>,
}

/// A file of a book, in the folder of this book.
#[derive(Debug, Clone)]
pub struct CalibreFile {
    /// None for the cover.
    pub format: Option<String>,
    /// Without its extension.
    pub name: String,
    pub size: i64,
}

impl CalibreFile {
    pub fn file_name(&self) -> String {
        match &self.format {
            Some(format) => format!("{}.{}", self.name, format.to_lowercase()),
            None => format!("{}.jpg", self.name),
        }
    }
}

/// Of the names of a book together, and of its texts: far more than any record needs, and
/// little enough to read many records at once.
const MAX_NAMES_BYTES: usize = 64 << 10;
const MAX_TEXTS_BYTES: usize = 1 << 20;
const MAX_TITLE_CHARS: usize = 2000;
/// Far more than file systems accept.
const MAX_FILE_NAME_BYTES: usize = 1000;
const MAX_COLUMNS: usize = 500;
/// Tables, views, indexes and triggers. Each column has about ten.
const MAX_OBJECTS: i64 = 20_000;
/// Of these columns, for one book.
const MAX_VALUES: usize = 5000;
/// Of the settings of all the custom columns: they are read each time a book is shown.
const MAX_SETTINGS_BYTES: usize = 1 << 20;

fn cut(text: &mut String, chars: usize) {
    if let Some((end, _)) = text.char_indices().nth(chars) {
        text.truncate(end);
    }
}

const MAX_PATH_BYTES: usize = 4096;

impl CalibreBook {
    /// Removes the characters that PostgreSQL does not take.
    fn clean(&mut self) {
        let texts = [&mut self.title, &mut self.uuid, &mut self.path];
        let others = [
            &mut self.sort,
            &mut self.author_sort,
            &mut self.series,
            &mut self.publisher,
            &mut self.isbn,
            &mut self.comments,
        ];
        let lists = [
            &mut self.authors,
            &mut self.tags,
            &mut self.languages,
            &mut self.unknown_languages,
        ];
        texts.into_iter().for_each(without_nul);
        others.into_iter().flatten().for_each(without_nul);
        lists.into_iter().flatten().for_each(without_nul);
        for (kind, value) in &mut self.identifiers {
            without_nul(kind);
            without_nul(value);
        }
        for format in &mut self.formats {
            without_nul(&mut format.format);
            without_nul(&mut format.name);
        }
        for custom in &mut self.custom {
            without_nul(&mut custom.value);
        }
    }

    /// Leaves out what goes beyond these limits.
    fn bound(&mut self) {
        self.without_nul();
        for title in [Some(&mut self.title), self.sort.as_mut()] {
            title
                .into_iter()
                .for_each(|title| cut(title, MAX_TITLE_CHARS));
        }
        self.author_sort
            .iter_mut()
            .for_each(|sort| cut(sort, MAX_TITLE_CHARS));
        let mut left = MAX_NAMES_BYTES;
        let mut fits = |name: &String| {
            let fits = name.len() <= left;
            left -= if fits { name.len() } else { 0 };
            fits
        };
        self.authors.truncate(MAX_NAMES);
        self.tags.truncate(MAX_NAMES);
        self.identifiers.truncate(MAX_NAMES);
        self.authors.retain(&mut fits);
        self.tags.retain(&mut fits);
        // The database keeps an index of them, where long ones do not fit.
        self.identifiers
            .retain(|(kind, value)| kind.len() <= 100 && value.len() <= 2000 && fits(value));
        cut(&mut self.uuid, 100);
        self.isbn.iter_mut().for_each(|isbn| cut(isbn, 100));
        self.unknown_languages.truncate(10);
        let languages = self.languages.iter_mut().chain(&mut self.unknown_languages);
        languages.for_each(|language| cut(language, 100));
        if self.path.len() > MAX_PATH_BYTES {
            self.path.clear();
            self.formats.clear();
            self.has_cover = false;
        }
        self.formats.retain(|format| format.format.len() <= 20);
        self.formats.truncate(50);
        self.formats
            .retain(|format| format.name.len() <= MAX_FILE_NAME_BYTES && fits(&format.name));
        let mut left = MAX_TEXTS_BYTES;
        if let Some(comments) = &mut self.comments {
            comments.truncate(comments.floor_char_boundary(left));
            left -= comments.len();
        }
        self.custom.truncate(MAX_VALUES);
        self.custom.retain(|value| {
            // An empty value takes some room too.
            let size = value.value.len() + value.label.len() + 16;
            let fits = size <= left;
            left -= if fits { size } else { 0 };
            fits
        });
    }

    /// PostgreSQL has no room for this character.
    fn without_nul(&mut self) {
        let texts = [
            Some(&mut self.uuid),
            Some(&mut self.title),
            self.sort.as_mut(),
            self.author_sort.as_mut(),
            self.series.as_mut(),
            self.publisher.as_mut(),
            self.isbn.as_mut(),
            self.comments.as_mut(),
        ];
        let lists = [
            &mut self.authors,
            &mut self.tags,
            &mut self.languages,
            &mut self.unknown_languages,
        ];
        let identifiers = self.identifiers.iter_mut().flat_map(|(k, v)| [k, v]);
        let texts = texts
            .into_iter()
            .flatten()
            .chain(lists.into_iter().flatten());
        for text in texts.chain(identifiers) {
            text.retain(|c| c != '\0');
        }
    }

    /// The same for what the columns of Rayonne gave.
    fn bound_marked(&mut self) {
        let issue = &mut self.issue;
        let texts = [
            &mut issue.frequency,
            &mut issue.number,
            &mut issue.date,
            &mut issue.edition,
        ];
        let names = self.roles.values_mut().flatten();
        let all = texts.into_iter().flatten().chain(names);
        all.for_each(|text| cut(text, 500));
        let mut left = MAX_NAMES_BYTES;
        for names in self.roles.values_mut() {
            names.truncate(MAX_NAMES);
            names.retain(|name| {
                let fits = name.len() <= left;
                left -= if fits { name.len() } else { 0 };
                fits
            });
        }
        self.roles.retain(|_, names| !names.is_empty());
    }

    /// Its formats, then its cover, whose size is not known.
    pub fn files(&self) -> Vec<CalibreFile> {
        let formats = self.formats.iter().map(|format| CalibreFile {
            format: Some(format.format.clone()),
            name: format.name.clone(),
            size: format.size,
        });
        let cover = self.has_cover.then(|| CalibreFile {
            format: None,
            name: "cover".to_string(),
            size: 0,
        });
        formats.chain(cover).collect()
    }

    pub fn size(&self) -> i64 {
        self.formats.iter().map(|format| format.size.max(0)).sum()
    }
}

/// How an author, a series, a publisher or a tag is sorted, and its web page.
#[derive(Debug, Clone)]
pub struct CalibreName {
    /// Table, also in Rayonne.
    pub table: &'static str,
    pub name: String,
    pub sort: Option<String>,
    pub link: String,
}

pub struct CalibreLibrary {
    pub root: PathBuf,
    pub names: Vec<CalibreName>,
    pub books: Vec<CalibreBook>,
    pub custom_columns: Vec<CalibreCustomColumn>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ImportReport {
    pub books: usize,
    pub new_books: usize,
    pub duplicate_books: usize,
    pub trashed_books: usize, // duplicates that are in the trash
    pub distinct_authors: usize,
    pub distinct_series: usize,
    pub formats: usize,
    pub custom_columns: usize,
    pub duplicates: Vec<String>, // "title (uuid)" of those already in the target library
    /// Of the new books: the import leaves them out.
    pub unknown_languages: BTreeSet<String>,
}

/// True if `path` only goes down from its base: no `..`, no root, no prefix.
fn stays_below_base(path: &str) -> bool {
    Path::new(path)
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
}

/// Rejects file locations that would leave the library folder.
///
/// `metadata.db` may come from a remote server, so its paths are untrusted: they
/// decide where files are read and, for WebDAV imports, written.
fn check_locations(book: &CalibreBook) -> Result<()> {
    ensure!(
        stays_below_base(&book.path),
        "unsafe path for book {}",
        book.id
    );
    for fmt in &book.formats {
        let safe_name = !fmt.name.contains(['/', '\\']);
        let safe_format = !fmt.format.is_empty()
            && fmt
                .format
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_');
        ensure!(
            safe_name && safe_format,
            "unsafe file name for book {}",
            book.id
        );
    }
    Ok(())
}

/// Calibre writes the commas of author names as `|`.
fn author_name(name: String) -> String {
    short(name.replace('|', ","))
}

/// The database has an index of names, which refuses the longest.
fn short(mut name: String) -> String {
    without_nul(&mut name);
    cut(&mut name, 500);
    name
}

/// Much more than a library of 100,000 books needs.
const MAX_TIME: Duration = Duration::from_secs(600);
const MAX_READ_BYTES: usize = 512 << 20;
const MAX_SORTED_BYTES: i64 = 256 << 20;
/// Longest text or statement.
const MAX_VALUE_BYTES: i32 = 32 << 20;
/// People of one role, or tags, of one book: they are compared with each other. As many as a
/// record takes.
const MAX_NAMES: usize = 500;
/// What a value costs in memory besides its text.
const VALUE_BYTES: usize = 32;

/// A database that anyone can have made, read within limits.
struct Database {
    conn: Connection,
    /// Bytes that may still be read.
    left: Cell<usize>,
    end: Instant,
}

impl Deref for Database {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.conn
    }
}

impl Database {
    fn new(mut conn: Connection, time: Duration) -> Result<Self> {
        let end = Instant::now() + time;
        conn.progress_handler(10_000, Some(move || Instant::now() > end))?;
        conn.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_VALUE_BYTES)?;
        conn.pragma_update(None, "trusted_schema", false)?;
        // A view can compute without an end. Nothing here reads one, even through a table.
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false)?;
        // What SQLite sorts would otherwise go to the disk, without a limit. This one is for
        // the whole process: an import or an export that meets it fails.
        conn.pragma_update(None, "temp_store", "memory")?;
        conn.pragma_update_and_check(None, "hard_heap_limit", MAX_SORTED_BYTES, |_| Ok(()))?;
        // Something else can have the name of a table. SQLite writes itself the start of what
        // makes one, unlike the other values of a row.
        // Its table is read as it is: `pragma_table_list` prepares each view many times, which
        // nothing stops. SQLite reads the types in any case.
        let (objects, wrong): (i64, i64) = conn.query_row(
            "SELECT count(*), count(*) FILTER (WHERE (lower(type) = 'view' \
               OR lower(type) = 'table' AND COALESCE(sql, '') NOT LIKE 'CREATE TABLE %') \
             AND (lower(name) IN ('books', 'authors', 'series', 'publishers', \
               'tags', 'languages', 'ratings', 'comments', 'identifiers', 'data', \
               'custom_columns') OR name LIKE 'books\\_%\\_link' ESCAPE '\\' \
               OR name LIKE 'custom\\_column\\_%' ESCAPE '\\')) FROM sqlite_schema",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        ensure!(objects <= MAX_OBJECTS, "too many tables");
        ensure!(wrong == 0, "a view replaces a table");
        // SQLite does not look at the time during one computation, which can take hours.
        let computed: i64 = conn.query_row(
            "SELECT count(*) FROM sqlite_schema s, pragma_table_xinfo(s.name) c \
             WHERE lower(s.type) = 'table' AND s.sql LIKE 'CREATE TABLE %' AND c.hidden IN (2, 3)",
            [],
            |r| r.get(0),
        )?;
        ensure!(computed == 0, "a column is computed");
        Ok(Self {
            conn,
            left: Cell::new(MAX_READ_BYTES),
            end,
        })
    }

    /// Counts what a row has.
    fn count(&self, row: &Row) -> rusqlite::Result<()> {
        let mut size = 0;
        for i in 0..row.as_ref().column_count() {
            size += VALUE_BYTES
                + match row.get_ref(i)? {
                    ValueRef::Text(bytes) | ValueRef::Blob(bytes) => bytes.len(),
                    _ => 0,
                };
        }
        self.take(size)
    }

    /// SQLite does not look at the time during short statements.
    fn check_time(&self) -> Result<()> {
        ensure!(Instant::now() <= self.end, "too long to read");
        Ok(())
    }

    fn take(&self, size: usize) -> rusqlite::Result<()> {
        let left = self.left.get().checked_sub(size).ok_or_else(|| {
            let code = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_TOOBIG);
            rusqlite::Error::SqliteFailure(code, Some("too much to read".to_string()))
        })?;
        self.left.set(left);
        Ok(())
    }

    /// The only text of a row.
    fn text(&self, row: &Row, column: usize) -> rusqlite::Result<String> {
        self.count(row)?;
        row.get(column)
    }
}

/// Whether a table has a column, which depends on the version of Calibre.
fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let sql = "SELECT count(*) FROM pragma_table_info(?1) WHERE name = ?2";
    let mut stmt = conn.prepare_cached(sql)?;
    Ok(stmt.query_row([table, column], |r| r.get::<_, i64>(0))? > 0)
}

fn collect_strings(conn: &Database, sql: &str, book_id: i64) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([book_id], |r| conn.text(r, 0))?;
    let rows = rows.take(MAX_NAMES);
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// The settings of a column as PostgreSQL can keep them. It writes all the digits of numbers,
/// such as the hundred thousand of `1e100000`.
fn settings(display: &str) -> String {
    fn clean(value: &mut Value) {
        match value {
            Value::Number(number) => {
                let size = number.as_f64().map_or(f64::INFINITY, f64::abs);
                if size != 0.0 && !(1e-6..1e15).contains(&size) {
                    *value = Value::Null;
                }
            }
            Value::String(text) => without_nul(text),
            Value::Array(values) => values.iter_mut().for_each(clean),
            Value::Object(values) => {
                values.retain(|key, _| !key.contains('\0'));
                values.values_mut().for_each(clean);
            }
            _ => {}
        }
    }
    let mut value: Value = serde_json::from_str(display).unwrap_or_default();
    if !value.is_object() {
        return "{}".to_string();
    }
    clean(&mut value);
    value.to_string()
}

/// Whether a text is a moment as Calibre writes them, which PostgreSQL takes:
/// `2011-05-06 07:08:09.123456+00:00`, or a part of it.
pub fn is_moment(text: &str) -> bool {
    /// What follows two digits below a number.
    fn after(text: &str, below: u8) -> Option<&str> {
        let (digits, rest) = text.split_at_checked(2)?;
        let is_number = digits.bytes().all(|b| b.is_ascii_digit());
        (is_number && digits.parse::<u8>().ok()? < below).then_some(rest)
    }
    fn time(text: &str) -> Option<&str> {
        let mut rest = after(text.strip_prefix([' ', 'T'])?, 24)?;
        rest = after(rest.strip_prefix(':')?, 60)?;
        if let Some(seconds) = rest.strip_prefix(':') {
            rest = after(seconds, 60)?;
        }
        if let Some(parts) = rest.strip_prefix('.') {
            rest = parts.trim_start_matches(|c: char| c.is_ascii_digit());
            if !(1..=9).contains(&(parts.len() - rest.len())) {
                return None;
            }
        }
        match rest.strip_prefix(['+', '-']) {
            Some(zone) => after(after(zone, 15)?.strip_prefix(':')?, 60),
            None => Some(rest.strip_prefix('Z').unwrap_or(rest)),
        }
    }
    let Some((day, rest)) = text.split_at_checked(10) else {
        return false;
    };
    is_date(day) && (rest.is_empty() || time(rest) == Some(""))
}

/// Takes out the columns that Rayonne added to what it exported, and gives their
/// values back to the books.
fn take_marked(columns: &mut Vec<CalibreCustomColumn>, books: &mut [CalibreBook]) {
    let marked = columns.extract_if(.., |c| calibre_marks::mark(&c.display).is_some());
    let marks: HashMap<String, &str> = marked
        .filter_map(|c| Some((c.label, calibre_marks::mark(&c.display)?)))
        .collect();
    for book in books.iter_mut().filter(|_| !marks.is_empty()) {
        for custom in book.custom.extract_if(.., |v| marks.contains_key(&v.label)) {
            let mark = marks[&custom.label];
            if let Some(role) = Role::from_name(mark) {
                let names = book.roles.entry(role).or_default();
                if names.len() < MAX_NAMES && !names.contains(&custom.value) {
                    names.push(custom.value);
                }
                continue;
            }
            let value = custom.value;
            match mark {
                calibre_marks::FREQUENCY => book.issue.frequency = Some(value),
                calibre_marks::NUMBER => book.issue.number = Some(value),
                calibre_marks::DATE => book.issue.date = Some(value),
                calibre_marks::EDITION => book.issue.edition = Some(value),
                calibre_marks::ARTICLES => book.articles = articles::from_calibre(&value),
                _ => book.kind = Kind::from_name(&value).or(book.kind),
            }
        }
        book.bound_marked();
    }
}

impl CalibreLibrary {
    /// Same as [`open`](Self::open), for a folder that someone chose and that has a
    /// `metadata.db`. The log tells why it cannot be read, but not where it is.
    pub fn open_chosen(root: impl Into<PathBuf>) -> Result<Self, AppError> {
        Self::open(root).map_err(Self::unreadable)
    }

    fn unreadable(e: anyhow::Error) -> AppError {
        // In quotes and escaped: names of the database can be part of the reason.
        tracing::warn!(reason = ?format!("{e:#}"), "a Calibre library cannot be read");
        AppError::rejected("import_failed", "this Calibre library cannot be read")
    }

    /// Same as [`open_chosen`](Self::open_chosen), beside the requests: it can take long.
    pub async fn open_apart(root: PathBuf) -> Result<Self, AppError> {
        // Of all the people who ask at the same time.
        static READING: Semaphore = Semaphore::const_new(2);
        let place = READING.acquire().await;
        let read = tokio::task::spawn_blocking(move || {
            // It goes on for those who leave.
            let _place = place;
            Self::open(root)
        });
        let read = read.await.map_err(|e| AppError::Internal(e.to_string()))?;
        read.map_err(Self::unreadable)
    }

    /// Opens and reads the Calibre library whose folder has this `metadata.db`.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let db = root.join("metadata.db");
        // The error of SQLite has the whole path, which must not reach the log.
        let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| anyhow!("opening metadata.db: {:?}", e.sqlite_error_code()))?;
        let conn = Database::new(conn, MAX_TIME)?;

        let mut custom_columns = Self::read_custom_columns(&conn)?;
        let mut books = Self::read_books(&conn, &custom_columns)?;
        take_marked(&mut custom_columns, &mut books);
        let names = Self::read_names(&conn)?;
        books.iter().try_for_each(check_locations)?;

        Ok(Self {
            root,
            names,
            books,
            custom_columns,
        })
    }

    fn read_names(conn: &Database) -> Result<Vec<CalibreName>> {
        let mut names = Vec::new();
        for table in ["authors", "series", "publishers", "tags"] {
            let column = |name, missing| match has_column(conn, table, name) {
                Ok(true) => Ok(name),
                Ok(false) => Ok(missing),
                Err(e) => Err(e),
            };
            let (sort, link) = (column("sort", "NULL")?, column("link", "''")?);
            let mut stmt = conn.prepare(&format!("SELECT name, {sort}, {link} FROM {table}"))?;
            let rows = stmt.query_map([], |r| {
                conn.count(r)?;
                Ok(CalibreName {
                    table,
                    name: match table {
                        "authors" => author_name(r.get(0)?),
                        _ => short(r.get(0)?),
                    },
                    sort: r.get::<_, Option<String>>(1)?.map(short),
                    link: {
                        let mut link = r.get::<_, Option<String>>(2)?.unwrap_or_default();
                        without_nul(&mut link);
                        cut(&mut link, MAX_TITLE_CHARS);
                        link
                    },
                })
            })?;
            names.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);
        }
        Ok(names)
    }

    fn read_custom_columns(conn: &Database) -> Result<Vec<CalibreCustomColumn>> {
        let editable = match has_column(conn, "custom_columns", "editable")? {
            true => "editable",
            false => "1",
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT id, label, name, datatype, is_multiple, display, normalized, {editable} \
             FROM custom_columns ORDER BY id LIMIT {MAX_COLUMNS}",
        ))?;
        let rows = stmt.query_map([], |r| {
            conn.count(r)?;
            Ok(CalibreCustomColumn {
                id: r.get(0)?,
                label: r.get(1)?,
                name: r.get(2)?,
                datatype: r.get(3)?,
                is_multiple: r.get::<_, i64>(4)? != 0,
                display: r.get(5)?,
                normalized: r.get::<_, i64>(6)? != 0,
                editable: r.get::<_, i64>(7)? != 0,
            })
        })?;
        let mut columns = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut left = MAX_SETTINGS_BYTES;
        for i in 0..columns.len() {
            let (before, others) = columns.split_at_mut(i);
            let column = &mut others[0];
            for (text, chars) in [
                (&mut column.label, 500),
                (&mut column.name, 500),
                (&mut column.datatype, 50),
            ] {
                without_nul(text);
                cut(text, chars);
            }
            // The values are found by the label.
            if before.iter().any(|other| other.label == column.label) {
                let taken = before.iter().chain(&others[1..]);
                let taken = taken.map(|other| other.label.as_str());
                let label = calibre_marks::free_label(&others[0].label, taken);
                others[0].label = label;
            }
            let column = &mut others[0];
            match left.checked_sub(column.display.len()) {
                Some(rest) => {
                    left = rest;
                    column.display = settings(&column.display);
                }
                None => column.display = "{}".to_string(),
            }
        }
        Ok(columns)
    }

    fn read_books(conn: &Database, columns: &[CalibreCustomColumn]) -> Result<Vec<CalibreBook>> {
        // Calibre 9 removed this column, and those before only write among the identifiers.
        let isbn =
            "(SELECT val FROM identifiers i WHERE i.book = books.id AND lower(type) = 'isbn' \
             AND val <> '')";
        let isbn = match has_column(conn, "books", "isbn")? {
            true => format!("COALESCE({isbn}, NULLIF(isbn, ''))"),
            false => isbn.to_string(),
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT id, uuid, title, sort, author_sort, series_index, {isbn}, path, has_cover, \
             pubdate, timestamp, last_modified FROM books ORDER BY id",
        ))?;
        let cores = stmt
            .query_map([], |r| {
                conn.count(r)?;
                Ok((
                    r.get::<_, i64>(0)?,             // id
                    r.get::<_, Option<String>>(1)?,  // uuid
                    r.get::<_, String>(2)?,          // title
                    r.get::<_, Option<String>>(3)?,  // sort
                    r.get::<_, Option<String>>(4)?,  // author_sort
                    r.get::<_, Option<f64>>(5)?,     // series_index
                    r.get::<_, Option<String>>(6)?,  // isbn
                    r.get::<_, String>(7)?,          // path
                    r.get::<_, i64>(8)?,             // has_cover
                    r.get::<_, Option<String>>(9)?,  // pubdate
                    r.get::<_, Option<String>>(10)?, // timestamp
                    r.get::<_, Option<String>>(11)?, // last_modified
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let has_ratings = has_column(conn, "books_ratings_link", "rating")?;
        let mut books = Vec::with_capacity(cores.len());
        for c in cores {
            let (
                id,
                uuid,
                title,
                sort,
                author_sort,
                series_index,
                isbn,
                path,
                has_cover,
                pubdate,
                timestamp,
                last_modified,
            ) = c;

            let authors = collect_strings(
                conn,
                "SELECT a.name FROM books_authors_link l JOIN authors a ON a.id = l.author \
                 WHERE l.book = ?1 ORDER BY l.id",
                id,
            )?;
            let authors = authors.into_iter().map(author_name).collect();
            conn.check_time()?;
            let tags = collect_strings(
                conn,
                "SELECT t.name FROM books_tags_link l JOIN tags t ON t.id = l.tag \
                 WHERE l.book = ?1 ORDER BY t.name",
                id,
            )?;
            let tags = tags.into_iter().map(short).collect();
            let languages = collect_strings(
                conn,
                "SELECT lg.lang_code FROM books_languages_link l \
                 JOIN languages lg ON lg.id = l.lang_code WHERE l.book = ?1 ORDER BY l.item_order",
                id,
            )?;
            let (languages, unknown_languages) = languages::sort_out(&languages);
            let series = conn
                .query_row(
                    "SELECT s.name FROM books_series_link l JOIN series s ON s.id = l.series \
                     WHERE l.book = ?1",
                    [id],
                    |r| conn.text(r, 0),
                )
                .optional()?
                .map(short);
            let publisher = conn
                .query_row(
                    "SELECT p.name FROM books_publishers_link l \
                     JOIN publishers p ON p.id = l.publisher WHERE l.book = ?1",
                    [id],
                    |r| conn.text(r, 0),
                )
                .optional()?
                .map(short);
            let rating = match has_ratings {
                true => conn
                    .query_row(
                        "SELECT r.rating FROM books_ratings_link l \
                         JOIN ratings r ON r.id = l.rating WHERE l.book = ?1",
                        [id],
                        |r| r.get::<_, Option<i64>>(0),
                    )
                    .optional()?
                    .flatten(),
                false => None,
            };
            let comments = conn
                .query_row("SELECT text FROM comments WHERE book = ?1", [id], |r| {
                    conn.text(r, 0)
                })
                .optional()?;

            let mut ident_stmt =
                conn.prepare("SELECT type, val FROM identifiers WHERE book = ?1 ORDER BY type")?;
            let identifiers = ident_stmt
                .query_map([id], |r| {
                    conn.count(r)?;
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            let mut data_stmt = conn.prepare(
                "SELECT format, name, uncompressed_size FROM data WHERE book = ?1 ORDER BY format",
            )?;
            let formats = data_stmt
                .query_map([id], |r| {
                    conn.count(r)?;
                    Ok(CalibreFormat {
                        format: r.get::<_, String>(0)?.to_uppercase(),
                        name: r.get::<_, String>(1)?,
                        // One that no file has would make the import wait for room.
                        size: r
                            .get::<_, Option<i64>>(2)?
                            .filter(|size| (0..1 << 40).contains(size))
                            .unwrap_or(0),
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            let mut custom = Vec::new();
            for col in columns {
                conn.check_time()?;
                for (value, extra) in Self::read_custom_values(conn, col, id)? {
                    // It is copied for each value.
                    conn.take(col.label.len())?;
                    custom.push(CalibreCustomValue {
                        label: col.label.clone(),
                        value,
                        extra,
                    });
                }
            }

            let mut book = CalibreBook {
                id,
                kind: None,
                uuid: uuid.unwrap_or_default(),
                title,
                sort,
                author_sort,
                authors,
                roles: Roles::new(),
                issue: IssueEdit::default(),
                articles: Vec::new(),
                series,
                series_index: series_index
                    .filter(|index| index.is_finite())
                    .unwrap_or(1.0),
                rating: rating.filter(|rating| (0..=10).contains(rating)),
                publisher,
                // Year 101 means that the date is unknown.
                pubdate: pubdate.filter(|date| !date.starts_with("0101-01-01") && is_moment(date)),
                timestamp: timestamp.filter(|date| is_moment(date)),
                last_modified: last_modified.filter(|date| is_moment(date)),
                isbn,
                tags,
                languages,
                unknown_languages,
                identifiers,
                comments,
                path,
                has_cover: has_cover != 0,
                formats,
                custom,
            };
            book.clean();
            book.bound();
            books.push(book);
        }
        Ok(books)
    }

    fn read_custom_values(
        conn: &Database,
        col: &CalibreCustomColumn,
        book_id: i64,
    ) -> Result<Vec<(String, Option<f64>)>> {
        let table = format!("custom_column_{}", col.id);
        let sql = if col.normalized {
            let link = format!("books_custom_column_{}_link", col.id);
            let extra = match has_column(conn, &link, "extra")? {
                true => "l.extra",
                false => "NULL",
            };
            format!(
                "SELECT c.value, {extra} FROM {link} l JOIN {table} c ON c.id = l.value \
                 WHERE l.book = ?1 ORDER BY l.id"
            )
        } else {
            format!("SELECT value, NULL FROM {table} WHERE book = ?1")
        };
        let mut stmt = conn.prepare_cached(&sql)?;
        let mut rows = stmt.query([book_id])?;
        let mut values = Vec::new();
        while let Some(row) = rows.next()? {
            conn.count(row)?;
            let value = match row.get_ref(0)? {
                ValueRef::Null => continue,
                ValueRef::Integer(n) => n.to_string(),
                // The shortest text that gives the same number back.
                ValueRef::Real(n) => format!("{n:?}"),
                ValueRef::Text(text) | ValueRef::Blob(text) => {
                    let value = String::from_utf8_lossy(text).into_owned();
                    // What is not text gets longer.
                    conn.take(value.len().saturating_sub(text.len()))?;
                    value
                }
            };
            if col.datatype == "datetime" && !is_moment(&value) {
                continue;
            }
            let extra: Option<f64> = row.get(1)?;
            values.push((value, extra.filter(|extra| extra.is_finite())));
        }
        Ok(values)
    }

    /// Reports what an import would do: volumes, and duplicates among the
    /// `existing_uuids` of the target library.
    pub fn report(&self, existing_uuids: &HashSet<String>) -> ImportReport {
        let mut authors = HashSet::new();
        let mut series = HashSet::new();
        let mut formats = 0usize;
        let mut duplicates = Vec::new();
        let mut unknown_languages = BTreeSet::new();

        for b in &self.books {
            for a in &b.authors {
                authors.insert(a.clone());
            }
            if let Some(s) = &b.series {
                series.insert(s.clone());
            }
            formats += b.formats.len();
            if !b.uuid.is_empty() && existing_uuids.contains(&b.uuid) {
                duplicates.push(format!("{} ({})", b.title, b.uuid));
            } else {
                unknown_languages.extend(b.unknown_languages.iter().cloned());
            }
        }

        ImportReport {
            books: self.books.len(),
            new_books: self.books.len() - duplicates.len(),
            duplicate_books: duplicates.len(),
            trashed_books: 0,
            distinct_authors: authors.len(),
            distinct_series: series.len(),
            formats,
            custom_columns: self.custom_columns.len(),
            duplicates,
            unknown_languages,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a small Calibre library (`metadata.db` with the least it needs).
    fn build_fixture() -> PathBuf {
        let root = std::env::temp_dir().join(format!("rayonne-calibre-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let conn = Connection::open(root.join("metadata.db")).unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE books (
                id INTEGER PRIMARY KEY, title TEXT, sort TEXT, author_sort TEXT,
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
            CREATE TABLE custom_column_1 (id INTEGER PRIMARY KEY, value TEXT);
            CREATE TABLE books_custom_column_1_link (id INTEGER PRIMARY KEY, book INTEGER, value INTEGER);

            INSERT INTO books VALUES
                (1,'Le Comte de Monte-Cristo','Comte de Monte-Cristo, Le','Dumas, Alexandre',1.0,'9780000000001','Alexandre Dumas/Le Comte (1)','uuid-1',1,'1844-01-01','2026-01-01','2026-01-02'),
                (2,'Les Trois Mousquetaires','Trois Mousquetaires, Les','Dumas, Alexandre',1.0,NULL,'Alexandre Dumas/Les Trois (2)','uuid-2',0,'1844-01-01','2026-01-01','2026-01-02');
            INSERT INTO authors VALUES (1,'Alexandre Dumas','Dumas, Alexandre');
            INSERT INTO books_authors_link VALUES (1,1,1),(2,2,1);
            INSERT INTO series VALUES (1,'Les d''Artagnan');
            INSERT INTO books_series_link VALUES (1,2,1);
            INSERT INTO publishers VALUES (1,'Éditeur Test');
            INSERT INTO books_publishers_link VALUES (1,1,1);
            INSERT INTO tags VALUES (1,'Aventure'),(2,'Classique');
            INSERT INTO books_tags_link VALUES (1,1,1),(2,1,2),(3,2,1);
            INSERT INTO languages VALUES (1,'fra');
            INSERT INTO books_languages_link VALUES (1,1,1,0),(2,2,1,0);
            INSERT INTO identifiers VALUES (1,1,'isbn','9780000000001'),(2,1,'amazon','B000000001');
            INSERT INTO comments VALUES (1,1,'Un chef-d''œuvre.');
            INSERT INTO data VALUES (1,1,'EPUB',12345,'Le Comte de Monte-Cristo - Alexandre Dumas'),
                (2,1,'PDF',54321,'Le Comte de Monte-Cristo - Alexandre Dumas'),
                (3,2,'EPUB',22222,'Les Trois Mousquetaires - Alexandre Dumas');
            INSERT INTO custom_columns VALUES (1,'genre','Genre','enumeration',0,'{}',1);
            INSERT INTO custom_column_1 VALUES (1,'Roman historique');
            INSERT INTO books_custom_column_1_link VALUES (1,1,1);
            "#,
        )
        .unwrap();
        root
    }

    /// The memory of SQLite is counted for the whole process: a test that fills it makes
    /// those that run at the same time fail.
    static MEMORY: std::sync::RwLock<()> = std::sync::RwLock::new(());

    #[test]
    fn sorting_stays_within_limits() {
        let _alone = MEMORY.write();
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT); \
             CREATE TABLE books_tags_link (book, tag); \
             INSERT INTO tags VALUES (1, hex(zeroblob(1000000))); \
             WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000) \
             INSERT INTO books_tags_link SELECT 1, 1 FROM n",
        )
        .unwrap();
        let conn = Database::new(conn, MAX_TIME).unwrap();
        let sql = "SELECT t.name FROM books_tags_link l JOIN tags t ON t.id = l.tag \
                   WHERE l.book = ?1 ORDER BY t.name";
        let error = collect_strings(&conn, sql, 1).unwrap_err();
        assert!(format!("{error:#}").contains("memory"), "{error:#}");
    }

    #[test]
    fn what_the_database_cannot_hold_is_left_out() {
        let mut book = CalibreBook {
            title: "A\0B".to_string(),
            authors: vec!["\0Ada".to_string()],
            comments: Some("\0".to_string()),
            identifiers: vec![("isbn\0".to_string(), "1".to_string())],
            ..CalibreBook::default()
        };
        book.bound();
        assert_eq!((&*book.title, &*book.authors[0]), ("AB", "Ada"));
        assert_eq!(book.comments.as_deref(), Some(""));
        assert_eq!(book.identifiers[0].0, "isbn");
    }

    #[test]
    fn huge_records_lose_what_goes_beyond_the_limits() {
        let mut book = CalibreBook {
            tags: vec!["é".repeat(20_000), "Art".to_string(), "x".repeat(40_000)],
            comments: Some("é".repeat(600_000)),
            title: "é".repeat(3000),
            uuid: "u".repeat(300),
            isbn: Some("1".repeat(300)),
            formats: vec![
                CalibreFormat {
                    format: "PDF".into(),
                    name: "a".into(),
                    size: 1
                };
                100
            ],
            ..Default::default()
        };
        book.bound();
        assert_eq!(book.tags.len(), 2);
        assert_eq!(book.title.chars().count(), MAX_TITLE_CHARS);
        let isbn = book.isbn.as_ref().unwrap();
        assert_eq!(
            (book.uuid.len(), isbn.len(), book.formats.len()),
            (100, 100, 50)
        );
        book.path = "a".repeat(5000);
        book.identifiers = vec![Default::default(); 10_000];
        book.bound();
        assert_eq!((book.path.len(), book.formats.len()), (0, 0));
        assert_eq!(book.identifiers.len(), MAX_NAMES);
        assert_eq!(book.comments.unwrap().len(), 1 << 20);
    }

    #[test]
    fn reads_books_and_metadata() {
        let root = build_fixture();
        let lib = CalibreLibrary::open(&root).unwrap();
        assert_eq!(lib.books.len(), 2);
        assert_eq!(lib.custom_columns.len(), 1);

        let monte = lib.books.iter().find(|b| b.id == 1).unwrap();
        assert_eq!(monte.title, "Le Comte de Monte-Cristo");
        assert_eq!(monte.authors, vec!["Alexandre Dumas"]);
        assert_eq!(monte.publisher.as_deref(), Some("Éditeur Test"));
        assert_eq!(monte.languages, vec!["fra"]);
        assert_eq!(monte.tags, vec!["Aventure", "Classique"]);
        assert_eq!(monte.identifiers.len(), 2);
        assert_eq!(monte.comments.as_deref(), Some("Un chef-d'œuvre."));
        assert!(monte.has_cover);
        assert_eq!(monte.formats.len(), 2);
        assert_eq!(monte.custom.len(), 1);
        assert_eq!(monte.custom[0].label, "genre");
        assert_eq!(monte.custom[0].value, "Roman historique");

        let trois = lib.books.iter().find(|b| b.id == 2).unwrap();
        assert_eq!(trois.series.as_deref(), Some("Les d'Artagnan"));
        assert!(!trois.has_cover);

        std::fs::remove_dir_all(&root).ok();
    }

    /// Opens the fixture after running `sql` on its metadata.db.
    fn open_altered(sql: &str) -> Result<CalibreLibrary> {
        let root = build_fixture();
        Connection::open(root.join("metadata.db"))
            .unwrap()
            .execute_batch(sql)
            .unwrap();
        let lib = CalibreLibrary::open(&root);
        std::fs::remove_dir_all(&root).ok();
        lib
    }

    #[test]
    fn a_library_of_calibre_9_is_the_same() {
        let facts = |calibre_9: bool| {
            let folder = std::env::temp_dir().join(format!("rayonne-{}", uuid::Uuid::new_v4()));
            crate::export::tests::calibre_library(&folder);
            let db = Connection::open(folder.join("metadata.db")).unwrap();
            if calibre_9 {
                crate::export::tests::upgrade_to_calibre_9(&folder);
                assert!(!has_column(&db, "books", "isbn").unwrap());
            }
            let library = CalibreLibrary::open(&folder).unwrap();
            std::fs::remove_dir_all(&folder).ok();
            let isbn = |book: &CalibreBook| book.isbn.clone();
            let isbns: Vec<_> = library.books.iter().map(isbn).collect();
            assert_eq!(isbns, [Some("9782070000000".to_string()), None]);
            let books = library.books;
            let (names, columns) = (library.names, library.custom_columns);
            format!("{books:#?} {names:#?} {columns:#?}")
        };
        assert_eq!(facts(true), facts(false));
    }

    #[test]
    fn rejects_paths_leaving_the_library() {
        for sql in [
            "UPDATE books SET path = '../../etc' WHERE id = 1",
            "UPDATE books SET path = 'Author/../../etc' WHERE id = 1",
            "UPDATE books SET path = '/etc' WHERE id = 1",
            "UPDATE data SET name = '../escape' WHERE id = 1",
            "UPDATE data SET name = '/tmp/escape' WHERE id = 1",
            "UPDATE data SET format = 'x/../../escape' WHERE id = 1",
        ] {
            assert!(open_altered(sql).is_err(), "accepted: {sql}");
        }
    }

    #[test]
    fn accepts_unusual_but_harmless_paths() {
        for sql in [
            "UPDATE books SET path = '' WHERE id = 2",
            "UPDATE books SET path = 'J.R.R. Tolkien/Suite... (1)' WHERE id = 1",
            "UPDATE data SET name = 'Et puis.. - Auteur' WHERE id = 1",
            "UPDATE data SET format = 'ORIGINAL_EPUB' WHERE id = 1",
        ] {
            assert!(open_altered(sql).is_ok(), "rejected: {sql}");
        }
    }

    #[test]
    fn report_counts_and_duplicates() {
        let root = build_fixture();
        let lib = CalibreLibrary::open(&root).unwrap();

        let none = HashSet::new();
        let r = lib.report(&none);
        assert_eq!(r.books, 2);
        assert_eq!(r.new_books, 2);
        assert_eq!(r.duplicate_books, 0);
        assert_eq!(r.distinct_authors, 1);
        assert_eq!(r.distinct_series, 1);
        assert_eq!(r.formats, 3);
        assert_eq!(r.custom_columns, 1);

        let existing: HashSet<String> = ["uuid-1".to_string()].into_iter().collect();
        let r2 = lib.report(&existing);
        assert_eq!(r2.duplicate_books, 1);
        assert_eq!(r2.new_books, 1);
        assert_eq!(r2.duplicates.len(), 1);
        assert!(r2.duplicates[0].contains("uuid-1"));

        std::fs::remove_dir_all(&root).ok();
    }

    /// The library of the other tests, after a change.
    fn changed(sql: &str) -> Result<CalibreLibrary> {
        let _shared = MEMORY.read();
        let folder = build_fixture();
        let conn = Connection::open(folder.join("metadata.db")).unwrap();
        conn.execute_batch(sql).unwrap();
        drop(conn);
        let read = CalibreLibrary::open(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        read
    }

    #[test]
    fn settings_and_dates_are_those_that_can_be_kept() {
        let kept = r#"{"description":"é","enum_values":["a","b"],"n":[0,12,-0.5]}"#;
        assert_eq!(settings(kept), kept);
        assert_eq!(
            settings(r#"{"a":1e100,"b":[1e-200]}"#),
            r#"{"a":null,"b":[null]}"#
        );
        // Too large for a number.
        for other in ["", "x", "[]", "null", r#"{"a":1e131071}"#] {
            let kept = settings(other);
            assert!(kept == "{}" || kept == r#"{"a":null}"#, "{other} {kept}");
        }
        assert_eq!(settings(r#"{"a":"b\u0000c"}"#), r#"{"a":"bc"}"#);

        for moment in [
            "2011-05-06 07:08:09.123456+00:00",
            "2011-05-06T07:08:09Z",
            "2011-05-06 07:08-05:00",
            "2011-05-06",
        ] {
            assert!(is_moment(moment), "{moment}");
        }
        for other in [
            "infinity",
            "",
            "2011-02-30",
            "99999-01-01",
            "2011-05-06 BC",
            "now",
            "2011-05-06 25:99",
            "2011-05-06 07:08:61",
            "2011-05-06 07:08:09+99:00",
            "2011-05-06 07:08:09.",
            "2011-05-06é",
        ] {
            assert!(!is_moment(other), "{other}");
        }
    }

    #[test]
    fn a_view_cannot_replace_a_table() {
        let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n)";
        for (table, view) in [
            ("tags", "SELECT i AS id, 'x' AS name FROM n"),
            (
                "Books_Tags_Link",
                "SELECT i AS id, 1 AS book, 1 AS tag FROM n",
            ),
            ("custom_column_1", "SELECT i AS id, 'x' AS value FROM n"),
        ] {
            let sql = format!("DROP TABLE {table}; CREATE VIEW {table} AS {endless} {view}");
            let error = changed(&sql).err().unwrap().to_string();
            assert!(error.contains("a view"), "{table}: {error}");
        }
        for kind in ["VIRTUAL", "STORED"] {
            let slow = "instr(hex(zeroblob(15000000)), hex(zeroblob(7500000)) || 'b')";
            let sql = format!(
                "DROP TABLE comments; CREATE TABLE comments (id INTEGER PRIMARY KEY, \
                 book INTEGER, text TEXT GENERATED ALWAYS AS ({slow}) {kind})"
            );
            let error = changed(&sql).err().unwrap().to_string();
            assert!(error.contains("computed"), "{error}");
        }
        // What the file says of itself is not trusted: SQLite reads these words in any case.
        for sql in [
            "DROP TABLE tags; CREATE VIEW tags AS SELECT 1 AS id, 'x' AS name; \
             PRAGMA writable_schema = ON; UPDATE sqlite_schema SET type = 'VIEW' WHERE name = 'tags'",
            "DROP TABLE tags; CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT AS ('x')); \
             PRAGMA writable_schema = ON; UPDATE sqlite_schema SET type = 'TABLE' WHERE name = 'tags'",
            "DROP TABLE tags; CREATE VIEW other AS SELECT 1 AS id, 'x' AS name; \
             CREATE VIRTUAL TABLE tags USING fts5(name, content='other', content_rowid='id'); \
             PRAGMA writable_schema = ON; UPDATE sqlite_schema SET rootpage = 2 WHERE name = 'tags'",
        ] {
            assert!(changed(sql).is_err(), "{sql}");
        }
        // Many tables, and a view that cannot be read, are looked at once.
        let start = Instant::now();
        // Written as they are in the file: SQLite takes a long time to create so many.
        let many = format!(
            "CREATE VIEW lost AS SELECT * FROM missing; PRAGMA writable_schema = ON; \
             WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < {MAX_OBJECTS}) \
             INSERT INTO sqlite_schema SELECT 'table', 't' || i, 't' || i, \
               (SELECT rootpage FROM sqlite_schema WHERE name = 'tags'), \
               'CREATE TABLE t' || i || ' (a)' FROM n"
        );
        let error = changed(&many).err().unwrap().to_string();
        assert!(error.contains("too many tables"), "{error}");
        assert!(start.elapsed().as_secs() < 60);
        // Calibre has views of its own.
        let own = format!("CREATE VIEW meta AS {endless} SELECT i FROM n");
        assert!(changed(&own).is_ok());
    }

    #[test]
    fn what_is_read_has_limits() {
        // The memory of SQLite is shared with the other tests, which can reach its limit too.
        let is_too_much =
            |error: &str| error.contains("too much to read") || error.contains("out of memory");
        // One long text that many rows name.
        let sql = "UPDATE tags SET name = hex(zeroblob(5000000)); \
            WITH RECURSIVE n(i) AS (SELECT 100 UNION ALL SELECT i + 1 FROM n WHERE i < 300) \
            INSERT INTO books_tags_link (id, book, tag) \
            SELECT i, (SELECT min(id) FROM books), (SELECT min(id) FROM tags) FROM n";
        let error = format!("{:#}", changed(sql).err().unwrap());
        assert!(is_too_much(&error), "{error}");

        // The name of a column is cut before it is copied for each of its values.
        let sql = "UPDATE custom_columns SET label = hex(zeroblob(5000000)) WHERE id = 1; \
            DROP TABLE custom_column_1; \
            CREATE TABLE custom_column_1 (id INTEGER PRIMARY KEY, book INTEGER, value TEXT); \
            UPDATE custom_columns SET normalized = 0 WHERE id = 1; \
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200) \
            INSERT INTO custom_column_1 SELECT i, (SELECT min(id) FROM books), 'x' FROM n";
        let read = changed(sql).unwrap();
        let mut values = read.books.iter().flat_map(|book| &book.custom);
        assert!(values.all(|value| value.label.len() == 500));

        // The settings of the columns, read each time a book is shown.
        let sql = "UPDATE custom_columns SET label = hex(zeroblob(5000)), \
            display = '{\"enum_values\":[' || replace(hex(zeroblob(400000)), '00', '[],') || '1]}'";
        let read = changed(sql).unwrap();
        assert_eq!(read.custom_columns[0].label.len(), 500);
        assert_eq!(read.custom_columns[0].display, "{}");

        // The index of names refuses the longest.
        let read = changed("UPDATE tags SET name = hex(zeroblob(5000))").unwrap();
        let tags = read.books.iter().flat_map(|book| &book.tags);
        assert!(tags.clone().count() > 0 && tags.clone().all(|tag| tag.len() == 500));

        // People are compared with each other.
        let sql = r#"UPDATE custom_columns SET normalized = 0, display = '{"rayonne":"writer"}' WHERE id = 1;
            DROP TABLE custom_column_1;
            CREATE TABLE custom_column_1 (id INTEGER PRIMARY KEY, book INTEGER, value TEXT);
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1500)
            INSERT INTO custom_column_1 SELECT i, (SELECT min(id) FROM books), 'x' || i FROM n"#;
        let read = changed(sql).unwrap();
        let writers = read.books.iter().filter_map(|b| b.roles.get(&Role::Writer));
        assert_eq!(writers.map(Vec::len).sum::<usize>(), MAX_NAMES);

        let conn = Connection::open_in_memory().unwrap();
        let conn = Database::new(conn, Duration::from_millis(100)).unwrap();
        let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) \
            SELECT count(*) FROM n";
        let start = Instant::now();
        assert!(conn.query_row(endless, [], |r| r.get::<_, i64>(0)).is_err());
        assert!(start.elapsed() < Duration::from_secs(20));
        assert!(conn.check_time().is_err());
    }

    #[test]
    fn what_the_database_would_refuse_is_mended() {
        let sql = r#"UPDATE books SET title = 'Mon' || char(0) || 'te' WHERE id = 1;
            UPDATE custom_columns SET label = 'gen' || char(0) || 're';
            UPDATE custom_column_1 SET value = 'x' || char(0);
            INSERT INTO custom_columns VALUES (2,'genre','Other','datetime',0,'{}',0);
            CREATE TABLE custom_column_2 (id INTEGER PRIMARY KEY, book INTEGER, value TEXT);
            INSERT INTO custom_column_2 VALUES (1,1,'hier'), (2,2,'2020-02-03 04:05:06+00:00');"#;
        let read = changed(sql).unwrap();
        assert_eq!(read.books[0].title, "Monte");
        let labels = read.custom_columns.iter().map(|c| c.label.as_str());
        assert_eq!(labels.collect::<Vec<_>>(), ["genre", "genre_2"]);
        let values = read.books.iter().flat_map(|b| &b.custom);
        let values: Vec<_> = values.map(|v| (&*v.label, &*v.value)).collect();
        let moment = "2020-02-03 04:05:06+00:00";
        assert_eq!(values, [("genre", "x"), ("genre_2", moment)]);
    }
}
