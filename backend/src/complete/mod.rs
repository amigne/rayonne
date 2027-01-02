//! Completes new books and comics by themselves, and marks those to check.
//!
//! [`job`] asks the sources, [`decide`] chooses, and this module reads and writes the
//! records: where each value comes from, what is doubtful, and what was there before.

pub mod covers;
pub mod decide;
pub mod job;
pub mod judge;
#[cfg(test)]
pub(crate) mod tests;
pub mod together;

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json;
use sqlx::{PgConnection, PgExecutor, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::ai::Usage;
use crate::error::AppError;
use crate::import::{self, EMBEDDED};
use crate::issues::{self, read_date, IssueEdit};
use crate::kind::Kind;
use crate::names;
use crate::roles;
use crate::routes::edit::{self, BookEdit, Taken};
use crate::sources;
use decide::{Choice, Decision, Field, Origin, Reason, Values};

/// Whether the book `b` has something to check.
pub const TO_CHECK: &str = "EXISTS (SELECT FROM book_doubts d WHERE d.book_id = b.id)";

/// Tokens for a book, until enough of them were asked about.
const TYPICAL: Usage = Usage {
    input: 1500,
    output: 500,
};
const ENOUGH_BOOKS: i64 = 10;

/// The values of a book.
pub async fn current(db: &mut PgConnection, book: Uuid) -> sqlx::Result<Values> {
    let values: Json<BTreeMap<Field, Value>> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT jsonb_build_object('type', b.kind, 'title', b.title, \
         'number', b.issue_number, 'edition', b.issue_edition, \
         'authors', COALESCE((SELECT jsonb_agg(a.name ORDER BY l.position) FROM book_authors l \
           JOIN authors a ON a.id = l.author_id WHERE l.book_id = b.id AND l.main), '[]'), \
         'roles', {}, \
         'series', (SELECT jsonb_build_object('name', s.name, 'index', b.series_index) \
           FROM series s WHERE s.id = b.series_id), \
         'publisher', (SELECT p.name FROM publishers p WHERE p.id = b.publisher_id), \
         'pubdate', issue_date(b.pubdate, b.date_precision), \
         'languages', COALESCE((SELECT jsonb_agg(v.code ORDER BY l.position) \
           FROM book_languages l JOIN languages v ON v.id = l.language_id \
           WHERE l.book_id = b.id), '[]'), \
         'isbn', COALESCE(NULLIF(b.isbn, ''), (SELECT i.val FROM book_identifiers i \
           WHERE i.book_id = b.id AND i.type = 'isbn')), \
         'comments', b.comments, \
         'tags', COALESCE((SELECT jsonb_agg(t.name ORDER BY t.name) FROM book_tags l \
           JOIN tags t ON t.id = l.tag_id WHERE l.book_id = b.id), '[]')) \
         FROM books b WHERE b.id = $1",
        roles::OF_BOOK
    )))
    .bind(book)
    .fetch_one(db)
    .await?;
    let mut values = values.0;
    values.retain(|_, value| !is_empty(value));
    Ok(values)
}

/// Whether it was inside another book, which its tags say.
fn is_embedded(values: &Values) -> bool {
    let tags = values.get(&Field::Tags).and_then(Value::as_array);
    tags.is_some_and(|tags| tags.iter().any(|tag| tag == EMBEDDED))
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(list) => list.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

/// Where a value comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Provenance {
    #[serde(skip, default = "whole")]
    pub field: Field,
    pub origin: Origin,
    /// Identifiers of the sources that gave it.
    pub sources: Vec<String>,
    /// When it was written.
    pub at: String,
    /// Someone said that it is right.
    pub confirmed: bool,
    /// If the AI chose it: the values between which it did.
    #[serde(default)]
    pub among: Option<Json<Vec<Choice>>>,
}

fn whole() -> Field {
    Field::Record
}

pub async fn origins(
    db: &mut PgConnection,
    book: Uuid,
) -> sqlx::Result<BTreeMap<Field, Provenance>> {
    let rows: Vec<Provenance> = sqlx::query_as(
        "SELECT field, origin, sources, confirmed, among, \
         to_char(at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS at \
         FROM book_origins WHERE book_id = $1",
    )
    .bind(book)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|row| (row.field, row)).collect())
}

async fn set_origin(
    db: &mut PgConnection,
    book: Uuid,
    fields: &[Field],
    origin: Origin,
    sources: &[String],
) -> sqlx::Result<()> {
    let fields: Vec<&str> = fields.iter().map(|field| field.name()).collect();
    sqlx::query(
        "INSERT INTO book_origins (book_id, field, origin, sources) \
         SELECT $1, unnest($2::text[]), $3, $4 \
         ON CONFLICT (book_id, field) DO UPDATE SET origin = EXCLUDED.origin, \
         sources = EXCLUDED.sources, at = now(), confirmed = false, among = NULL",
    )
    .bind(book)
    .bind(fields)
    .bind(origin)
    .bind(sources)
    .execute(db)
    .await?;
    Ok(())
}

/// Tells that all that is known of a new book comes from its file.
pub async fn from_file(db: &mut PgConnection, book: Uuid) -> sqlx::Result<()> {
    let mut known: Vec<Field> = current(&mut *db, book).await?.into_keys().collect();
    let has_cover: bool = sqlx::query_scalar("SELECT has_cover FROM books WHERE id = $1")
        .bind(book)
        .fetch_one(&mut *db)
        .await?;
    known.extend(has_cover.then_some(Field::Cover));
    set_origin(db, book, &known, Origin::File, &[]).await
}

/// Books that are completed together: `kind` is `import` or `books`.
pub async fn new_run(
    db: impl PgExecutor<'_>,
    library: Uuid,
    kind: &str,
    user: Option<Uuid>,
) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO completion_runs (library_id, kind, started_by) VALUES ($1, $2, $3) \
         RETURNING id",
    )
    .bind(library)
    .bind(kind)
    .bind(user)
    .fetch_one(db)
    .await
}

/// Has a book completed once it is ready, if its library wants it.
pub async fn enqueue_new(db: &mut PgConnection, book: Uuid, run: Option<Uuid>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO completions (book_id, run_id) \
         SELECT b.id, $2 FROM books b JOIN libraries l ON l.id = b.library_id \
         WHERE b.id = $1 AND l.completes \
         ON CONFLICT DO NOTHING",
    )
    .bind(book)
    .bind(run)
    .execute(db)
    .await?;
    Ok(())
}

/// Applies what someone changes: from now on, these values are theirs, even those that
/// they emptied.
pub async fn edit_by_person(
    db: &mut PgConnection,
    library: Uuid,
    book: Uuid,
    change: &BookEdit,
) -> Result<(), AppError> {
    let before = current(&mut *db, book).await?;
    edit::apply(&mut *db, library, book, change).await?;
    let after = current(&mut *db, book).await?;
    // Someone says that nobody knows it: the sources are not asked for it any more.
    let is_unknown = |field| field == Field::Pubdate && change.empties_date();
    let changed: Vec<Field> = Field::ALL
        .into_iter()
        .filter(|field| before.get(field) != after.get(field) || is_unknown(*field))
        .collect();
    if !changed.is_empty() {
        set_origin(&mut *db, book, &changed, Origin::Person, &[]).await?;
        for taken in &change.taken {
            let taken_as_is = taken.fields.iter().copied();
            let fields: Vec<Field> = taken_as_is.filter(|f| changed.contains(f)).collect();
            add_source(&mut *db, book, &fields, taken).await?;
        }
        let names: Vec<&str> = changed.iter().map(|field| field.name()).collect();
        sqlx::query("DELETE FROM book_doubts WHERE book_id = $1 AND field = ANY($2)")
            .bind(book)
            .bind(names)
            .execute(&mut *db)
            .await?;
    }
    let kind = |values: &Values| {
        let name = values.get(&Field::Type)?.as_str()?;
        Some(Kind::from_name(name)?.in_sources())
    };
    if changed.contains(&Field::Type) && kind(&before) != kind(&after) {
        chosen_types(&mut *db, library, &[book], None).await?;
    } else if change.kind().is_some() {
        told_types(&mut *db, &[book]).await?;
    }
    let names_it = [Field::Isbn, Field::Title, Field::Authors];
    if changed.iter().any(|field| names_it.contains(field)) {
        ask_again(&mut *db, &[book]).await?;
    } else if changed.contains(&Field::Series) {
        // The sources still speak of this book, but the AI was told of the former series.
        sqlx::query(
            "UPDATE completions SET queued_at = clock_timestamp(), verdict = NULL \
             WHERE book_id = $1 AND state = 'waiting'",
        )
        .bind(book)
        .execute(&mut *db)
        .await?;
    }
    if changed.contains(&Field::Isbn) {
        // The cover can now be found.
        sqlx::query(
            "UPDATE completions c SET state = 'waiting', queued_at = now(), ended_at = NULL, \
             answers = '{}', tries = 0, resume_at = NULL, limited = false, verdict = NULL \
             FROM books b \
             JOIN libraries l ON l.id = b.library_id WHERE b.id = c.book_id AND b.id = $1 \
             AND c.state IN ('done', 'failed') AND l.completes AND NOT b.has_cover",
        )
        .bind(book)
        .execute(db)
        .await?;
    }
    Ok(())
}

/// Forgets what the sources and the AI said of these documents, if they still wait: it was
/// about others.
async fn ask_again(db: &mut PgConnection, books: &[Uuid]) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE completions SET queued_at = clock_timestamp(), answers = '{}', tries = 0, \
         resume_at = NULL, limited = false, verdict = NULL \
         WHERE book_id = ANY($1) AND state = 'waiting'",
    )
    .bind(books)
    .execute(db)
    .await?;
    Ok(())
}

/// Someone gave these documents a name: it is theirs, wherever the former one came from.
pub async fn named_by_person(
    db: &mut PgConnection,
    books: &[Uuid],
    fields: &[Field],
) -> sqlx::Result<()> {
    let fields: Vec<&str> = fields.iter().map(|field| field.name()).collect();
    sqlx::query(
        "INSERT INTO book_origins (book_id, field, origin) \
         SELECT book, field, 'person' FROM unnest($1::uuid[]) book, unnest($2::text[]) field \
         ON CONFLICT (book_id, field) DO UPDATE SET origin = 'person', sources = '{}', \
         at = now(), among = NULL",
    )
    .bind(books)
    .bind(fields)
    .execute(db)
    .await?;
    Ok(())
}

/// Someone said that the type of these documents is right, or what it is among those that are the
/// same for the sources: what is known of them stays.
pub async fn told_types(db: &mut PgConnection, books: &[Uuid]) -> sqlx::Result<()> {
    named_by_person(&mut *db, books, &[Field::Type]).await?;
    sqlx::query("DELETE FROM book_doubts WHERE book_id = ANY($1) AND field = 'type'")
        .bind(books)
        .execute(db)
        .await?;
    Ok(())
}

/// Someone gave these documents their type: it is not questioned any more, what was
/// doubtful in the old one does not matter, and they are completed as what they are.
pub async fn chosen_types(
    db: &mut PgConnection,
    library: Uuid,
    books: &[Uuid],
    user: Option<Uuid>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO book_origins (book_id, field, origin) SELECT unnest($1::uuid[]), 'type', \
         'person' ON CONFLICT (book_id, field) DO UPDATE SET origin = 'person', sources = '{}', \
         at = now(), among = NULL",
    )
    .bind(books)
    .execute(&mut *db)
    .await?;
    sqlx::query("DELETE FROM book_doubts WHERE book_id = ANY($1)")
        .bind(books)
        .execute(&mut *db)
        .await?;
    ask_again(&mut *db, books).await?;
    let run = match books.len() > 1 {
        true => Some(new_run(&mut *db, library, "books", user).await?),
        false => None,
    };
    sqlx::query(
        "INSERT INTO completions (book_id, run_id) \
         SELECT b.id, $2 FROM books b JOIN libraries l ON l.id = b.library_id \
         WHERE b.id = ANY($1) AND l.completes \
         ON CONFLICT (book_id) DO UPDATE SET run_id = $2, state = 'waiting', \
         queued_at = now(), ended_at = NULL, answers = '{}', tries = 0, resume_at = NULL, \
         limited = false, verdict = NULL WHERE completions.state NOT IN ('waiting', 'undoing')",
    )
    .bind(books)
    .bind(run)
    .execute(db)
    .await?;
    Ok(())
}

/// Tells which source someone took values from: they are theirs, but the source is named.
async fn add_source(
    db: &mut PgConnection,
    book: Uuid,
    fields: &[Field],
    taken: &Taken,
) -> Result<(), AppError> {
    if !sources::is_known(&taken.source) {
        return Err(AppError::rejected(
            "source_not_configured",
            "not a known source",
        ));
    }
    if fields.is_empty() {
        return Ok(());
    }
    let fields: Vec<&str> = fields.iter().map(|field| field.name()).collect();
    sqlx::query(
        "UPDATE book_origins SET sources = array_append(sources, $3) \
         WHERE book_id = $1 AND field = ANY($2) AND NOT $3 = ANY(sources)",
    )
    .bind(book)
    .bind(fields)
    .bind(&taken.source)
    .execute(&mut *db)
    .await?;
    let page = taken.url.as_deref().filter(|url| url.len() <= 500);
    if let Some(page) = page.and_then(sources::link) {
        set_pages(db, book, &[(taken.source.clone(), page)]).await?;
    }
    Ok(())
}

/// Takes the values of books as they are for right, or only those of these fields. Returns how
/// many books were to check.
pub async fn confirm(
    db: &mut PgConnection,
    books: &[Uuid],
    fields: Option<&[Field]>,
) -> sqlx::Result<u64> {
    let fields = fields.map(|fields| fields.iter().map(|f| f.name()).collect::<Vec<_>>());
    // An empty value was also looked at.
    sqlx::query(
        "INSERT INTO book_origins (book_id, field, origin, confirmed) \
         SELECT book_id, field, 'person', true FROM book_doubts WHERE book_id = ANY($1) \
         AND ($2::text[] IS NULL OR field = ANY($2)) \
         ON CONFLICT (book_id, field) DO UPDATE SET confirmed = true",
    )
    .bind(books)
    .bind(&fields)
    .execute(&mut *db)
    .await?;
    let confirmed: i64 = sqlx::query_scalar(
        "WITH gone AS (DELETE FROM book_doubts WHERE book_id = ANY($1) \
           AND ($2::text[] IS NULL OR field = ANY($2)) RETURNING book_id) \
         SELECT count(DISTINCT book_id) FROM gone",
    )
    .bind(books)
    .bind(&fields)
    .fetch_one(db)
    .await?;
    Ok(confirmed as u64)
}

/// A doubt, with the value that the book has.
#[derive(Serialize, sqlx::FromRow)]
pub struct Marked {
    pub field: Field,
    pub reason: Reason,
    pub choices: Json<Vec<Choice>>,
}

pub async fn doubts(db: &mut PgConnection, book: Uuid) -> sqlx::Result<Vec<Marked>> {
    let mut doubts: Vec<Marked> =
        sqlx::query_as("SELECT field, reason, choices FROM book_doubts WHERE book_id = $1")
            .bind(book)
            .fetch_all(db)
            .await?;
    doubts.sort_by_key(|doubt| doubt.field);
    Ok(doubts)
}

/// Remembers the page of a book in each source.
async fn set_pages(
    db: &mut PgConnection,
    book: Uuid,
    pages: &[(String, String)],
) -> sqlx::Result<()> {
    for (source, url) in pages {
        sqlx::query(
            "INSERT INTO book_pages (book_id, source, url) VALUES ($1, $2, $3) \
             ON CONFLICT (book_id, source) DO UPDATE SET url = EXCLUDED.url",
        )
        .bind(book)
        .bind(source)
        .bind(url)
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

/// Puts back where a value came from. Nobody knows without an origin.
async fn put_origin(
    db: &mut PgConnection,
    book: Uuid,
    field: Field,
    origin: Option<&Provenance>,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM book_origins WHERE book_id = $1 AND field = $2")
        .bind(book)
        .bind(field)
        .execute(&mut *db)
        .await?;
    if let Some(origin) = origin {
        sqlx::query(
            "INSERT INTO book_origins (book_id, field, origin, sources, at, confirmed, among) \
             VALUES ($1, $2, $3, $4, $5::timestamptz, $6, $7)",
        )
        .bind(book)
        .bind(field)
        .bind(origin.origin)
        .bind(&origin.sources)
        .bind(&origin.at)
        .bind(origin.confirmed)
        .bind(&origin.among)
        .execute(db)
        .await?;
    }
    Ok(())
}

async fn before(db: &mut PgConnection, book: Uuid) -> sqlx::Result<Before> {
    let before: Option<Option<Json<Before>>> =
        sqlx::query_scalar("SELECT before FROM completions WHERE book_id = $1")
            .bind(book)
            .fetch_optional(db)
            .await?;
    Ok(before.flatten().map(|before| before.0).unwrap_or_default())
}

/// What the procedure changed, as it was.
#[derive(Default, Serialize, Deserialize)]
struct Before {
    /// Null if there was nothing.
    values: BTreeMap<Field, Value>,
    /// Null if nobody knew.
    origins: BTreeMap<Field, Option<Provenance>>,
    title_sort: Option<String>,
    author_sort: Option<String>,
    /// The title was made from the rest.
    #[serde(default)]
    title_built: bool,
    /// What it told of the publication of an issue, which had nothing there.
    #[serde(default)]
    publication: Option<Told>,
}

/// Values that a completion gave to a publication, where there were none.
#[derive(Serialize, Deserialize)]
struct Told {
    series: Uuid,
    issn: Option<String>,
    frequency: Option<String>,
}

/// What the publications of a library have, before a completion.
type Publications = HashMap<Uuid, (Option<String>, Option<String>)>;

async fn publications(db: &mut PgConnection, library: Uuid) -> sqlx::Result<Publications> {
    let known: Vec<(Uuid, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, issn, frequency FROM series \
         WHERE library_id = $1 AND (issn IS NOT NULL OR frequency IS NOT NULL)",
    )
    .bind(library)
    .fetch_all(db)
    .await?;
    let known = known.into_iter();
    Ok(known.map(|(id, issn, often)| (id, (issn, often))).collect())
}

/// Remembers what the completion of an issue told of its publication, to take it back with the
/// rest.
async fn write_publication(
    db: &mut PgConnection,
    book: Uuid,
    known: &Publications,
) -> sqlx::Result<()> {
    let now: Option<(Uuid, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT s.id, s.issn, s.frequency FROM books b JOIN series s ON s.id = b.series_id \
         WHERE b.id = $1",
    )
    .bind(book)
    .fetch_optional(&mut *db)
    .await?;
    let Some((series, issn, frequency)) = now else {
        return Ok(());
    };
    let had = known.get(&series).cloned().unwrap_or_default();
    let told = Told {
        series,
        issn: issn.filter(|_| had.0.is_none()),
        frequency: frequency.filter(|_| had.1.is_none()),
    };
    if told.issn.is_none() && told.frequency.is_none() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE completions SET before = jsonb_set(before, '{publication}', $2) \
         WHERE book_id = $1 AND before IS NOT NULL",
    )
    .bind(book)
    .bind(Json(told))
    .execute(db)
    .await?;
    Ok(())
}

/// Takes back what a completion told of a publication, unless someone changed it since, or the
/// completion of another issue relied on it.
async fn undo_publication(db: &mut PgConnection, book: Uuid, told: &Told) -> sqlx::Result<()> {
    let undone = sqlx::query(
        "UPDATE series s SET issn = CASE WHEN s.issn = $3 THEN NULL ELSE s.issn END, \
         other_issns = CASE WHEN s.issn = $3 THEN '{}' ELSE s.other_issns END, \
         frequency = CASE WHEN s.frequency = $4 THEN NULL ELSE s.frequency END \
         WHERE s.id = $2 AND NOT EXISTS (SELECT FROM books b JOIN completions c \
           ON c.book_id = b.id WHERE b.series_id = s.id AND b.id <> $1 \
           AND c.before->'values' ? 'series')",
    )
    .bind(book)
    .bind(told.series)
    .bind(&told.issn)
    .bind(&told.frequency)
    .execute(&mut *db)
    .await?;
    if undone.rows_affected() == 0 {
        // It goes with the last of those that rely on it.
        sqlx::query(
            "UPDATE completions SET before = jsonb_set(before, '{publication}', $3) \
             WHERE book_id = (SELECT b.id FROM books b JOIN completions c ON c.book_id = b.id \
               WHERE b.series_id = $2 AND b.id <> $1 AND c.before->'values' ? 'series' \
               ORDER BY b.added_at, b.id LIMIT 1)",
        )
        .bind(book)
        .bind(told.series)
        .bind(Json(told))
        .execute(db)
        .await?;
    } else if told.frequency.is_some() {
        issues::rebuild_titles(db, issues::Among::Series(told.series)).await?;
    }
    Ok(())
}

/// Writes a decision, and keeps what it replaces. The book is locked. Returns the
/// fields that changed.
async fn write(
    tx: &mut Transaction<'_, Postgres>,
    library: Uuid,
    book: Uuid,
    decision: &Decision,
) -> Result<Vec<Field>, AppError> {
    let old = current(&mut *tx, book).await?;
    let old_origins = origins(&mut *tx, book).await?;
    let sorts: (Option<String>, Option<String>, bool) =
        sqlx::query_as("SELECT title_sort, author_sort, title_built FROM books WHERE id = $1")
            .bind(book)
            .fetch_one(&mut **tx)
            .await?;
    let mut change = BookEdit::default();
    for changed in &decision.changes {
        fill(&mut change, changed.field, &changed.value);
    }
    number_after(&mut change, &old);
    if let Some(frequency) = decision.frequency {
        let issue = change.issue.get_or_insert_with(IssueEdit::default);
        issue.frequency = Some(frequency.name().to_string());
    }
    edit::apply(&mut *tx, library, book, &change).await?;
    if change.tags.is_some() && is_embedded(&old) {
        import::add_tags(&mut *tx, library, book, &[EMBEDDED.to_string()]).await?;
    }
    let new = current(&mut *tx, book).await?;
    let fields: Vec<Field> = Field::ALL
        .into_iter()
        .filter(|field| old.get(field) != new.get(field))
        .collect();
    for field in &fields {
        // Roles also bring authors.
        let from = decision
            .changes
            .iter()
            .find(|c| c.field == *field || c.field == Field::Roles && *field == Field::Authors);
        let sources = from.map(|c| c.sources.clone()).unwrap_or_default();
        let origin = match from {
            Some(change) => change.origin,
            // Made again from the rest.
            None if *field == Field::Title => Origin::File,
            None => Origin::Source,
        };
        set_origin(&mut *tx, book, &[*field], origin, &sources).await?;
    }
    for (field, among) in &decision.chosen {
        sqlx::query("UPDATE book_origins SET among = $3 WHERE book_id = $1 AND field = $2")
            .bind(book)
            .bind(field)
            .bind(Json(among))
            .execute(&mut **tx)
            .await?;
    }
    if !fields.is_empty() {
        let before: Option<Json<Before>> =
            sqlx::query_scalar("SELECT before FROM completions WHERE book_id = $1")
                .bind(book)
                .fetch_one(&mut **tx)
                .await?;
        // After several times, what was there before the first one.
        let mut before = before.map_or_else(
            || Before {
                title_sort: sorts.0,
                author_sort: sorts.1,
                title_built: sorts.2,
                ..Before::default()
            },
            |before| before.0,
        );
        for field in &fields {
            before
                .values
                .entry(*field)
                .or_insert_with(|| old.get(field).cloned().unwrap_or_default());
            before
                .origins
                .entry(*field)
                .or_insert_with(|| old_origins.get(field).cloned());
        }
        sqlx::query("UPDATE completions SET before = $2 WHERE book_id = $1")
            .bind(book)
            .bind(Json(before))
            .execute(&mut **tx)
            .await?;
    }

    // That of the cover lasts as long as this cover.
    sqlx::query("DELETE FROM book_doubts WHERE book_id = $1 AND field <> 'cover'")
        .bind(book)
        .execute(&mut **tx)
        .await?;
    for doubt in &decision.doubts {
        sqlx::query(
            "INSERT INTO book_doubts (book_id, field, reason, choices) VALUES ($1, $2, $3, $4)",
        )
        .bind(book)
        .bind(doubt.field)
        .bind(doubt.reason)
        .bind(Json(&doubt.choices))
        .execute(&mut **tx)
        .await?;
    }
    Ok(fields)
}

/// Remembers that the cover was replaced.
async fn write_cover(
    db: &mut PgConnection,
    book: Uuid,
    origin: Option<Provenance>,
) -> sqlx::Result<()> {
    let (before, title_sort, author_sort, title_built): (Option<Json<Before>>, _, _, _) =
        sqlx::query_as(
            "SELECT c.before, b.title_sort, b.author_sort, b.title_built FROM completions c \
         JOIN books b ON b.id = c.book_id WHERE c.book_id = $1",
        )
        .bind(book)
        .fetch_one(&mut *db)
        .await?;
    let mut before = before.map_or_else(
        || Before {
            title_sort,
            author_sort,
            title_built,
            ..Before::default()
        },
        |before| before.0,
    );
    before.origins.entry(Field::Cover).or_insert(origin);
    sqlx::query("UPDATE completions SET before = $2 WHERE book_id = $1")
        .bind(book)
        .bind(Json(before))
        .execute(db)
        .await?;
    Ok(())
}

/// A book that goes to another series without a number does not keep that of the former one.
pub async fn number_series(
    db: &mut PgConnection,
    book: Uuid,
    change: &mut BookEdit,
) -> sqlx::Result<()> {
    if change.series.is_some() && change.series_index.is_none() {
        number_after(change, &current(db, book).await?);
    }
    Ok(())
}

fn number_after(change: &mut BookEdit, old: &Values) {
    let former = old.get(&Field::Series).and_then(|s| s["name"].as_str());
    let (Some(former), Some(name)) = (former, change.series.as_deref()) else {
        return;
    };
    let is_other = !name.trim().is_empty() && !names::alike(names::Field::Series, former, name);
    if is_other && change.series_index.is_none() {
        change.series_index = Some(1.0);
    }
}

/// Puts a value in an edit. Null empties the field.
fn fill(edit: &mut BookEdit, field: Field, value: &Value) {
    let text = || Some(value.as_str().unwrap_or_default().to_string());
    let list = || Some(serde_json::from_value(value.clone()).unwrap_or_default());
    match field {
        // The ISBN is never written here.
        Field::Record | Field::Isbn | Field::Cover => {}
        Field::Type => edit.set_kind(serde_json::from_value(value.clone()).ok()),
        Field::Title => edit.title = text(),
        Field::Authors => edit.authors = list(),
        Field::Roles => {
            edit.roles = Some(serde_json::from_value(value.clone()).unwrap_or_default())
        }
        Field::Series => {
            edit.series = Some(value["name"].as_str().unwrap_or_default().to_string());
            edit.series_index = value["index"].as_f64();
            if let Some(issn) = value["issn"].as_str() {
                let issue = edit.issue.get_or_insert_with(IssueEdit::default);
                issue.issn = Some(issn.to_string());
            }
        }
        Field::Publisher => edit.publisher = text(),
        Field::Number => edit.issue.get_or_insert_with(IssueEdit::default).number = text(),
        Field::Edition => edit.issue.get_or_insert_with(IssueEdit::default).edition = text(),
        Field::Pubdate => {
            edit.date_precision = value.as_str().and_then(read_date).map(|date| date.1);
            edit.pubdate = text();
        }
        Field::Languages => edit.languages = list(),
        Field::Comments => edit.comments = text(),
        Field::Tags => edit.tags = list(),
    }
}

/// Brings back what the procedure changed in a book, except what someone changed or confirmed
/// since. Returns false if there is nothing to bring back.
pub async fn undo(
    tx: &mut Transaction<'_, Postgres>,
    library: Uuid,
    book: Uuid,
) -> Result<bool, AppError> {
    sqlx::query("SELECT FROM books WHERE id = $1 FOR NO KEY UPDATE")
        .bind(book)
        .execute(&mut **tx)
        .await?;
    let before: Option<Option<Json<Before>>> =
        sqlx::query_scalar("SELECT before FROM completions WHERE book_id = $1")
            .bind(book)
            .fetch_optional(&mut **tx)
            .await?;
    let had_doubts = sqlx::query("DELETE FROM book_doubts WHERE book_id = $1")
        .bind(book)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    sqlx::query(
        "UPDATE completions SET state = 'undone', before = NULL, draft = false, \
         answers = '{}' WHERE book_id = $1",
    )
    .bind(book)
    .execute(&mut **tx)
    .await?;
    let Some(before) = before.flatten().map(|before| before.0) else {
        return Ok(had_doubts > 0);
    };
    // Also for the values of the file that the AI preferred.
    sqlx::query("UPDATE book_origins SET among = NULL WHERE book_id = $1")
        .bind(book)
        .execute(&mut **tx)
        .await?;
    let origins = origins(&mut *tx, book).await?;
    let is_ours = |field: &Field| {
        let origin = origins.get(field).filter(|o| !o.confirmed);
        let origin = origin.map(|o| o.origin);
        matches!(
            origin,
            Some(Origin::Source | Origin::Ai | Origin::AiAlone | Origin::File)
        )
    };
    let mut fields: HashSet<Field> = before.values.keys().copied().filter(is_ours).collect();
    // These two only make sense together.
    let people = [Field::Authors, Field::Roles];
    if people
        .iter()
        .any(|f| before.values.contains_key(f) && !fields.contains(f))
    {
        fields.retain(|field| !people.contains(field));
    }
    let mut change = BookEdit::default();
    for field in &fields {
        match *field == Field::Title && before.title_built {
            true => fill(&mut change, *field, &json!("")),
            false => fill(&mut change, *field, &before.values[field]),
        }
    }
    if fields.contains(&Field::Roles) && !fields.contains(&Field::Authors) {
        let authors = current(&mut *tx, book).await?.remove(&Field::Authors);
        fill(&mut change, Field::Authors, &authors.unwrap_or_default());
    }
    if fields.contains(&Field::Series) && change.series_index.is_none() {
        change.series_index = Some(1.0);
    }
    let mut attempt = sqlx::Connection::begin(&mut **tx).await?;
    match edit::apply(&mut attempt, library, book, &change).await {
        // It is no longer an issue whose title is made: it keeps the title that it has.
        Err(AppError::Rejected("title_needed", _)) if before.title_built => {
            attempt.rollback().await?;
            fields.remove(&Field::Title);
            change.title = None;
            edit::apply(&mut *tx, library, book, &change).await?;
        }
        applied => {
            applied?;
            attempt.commit().await?;
        }
    }
    // They can come from Calibre, and not from the title and the authors.
    for (field, column, sort) in [
        (Field::Title, "title_sort", &before.title_sort),
        (Field::Authors, "author_sort", &before.author_sort),
        (Field::Languages, "title_sort", &before.title_sort),
    ] {
        let title_stays = field != Field::Languages
            || fields.contains(&Field::Title)
            || !before.values.contains_key(&Field::Title);
        if fields.contains(&field) && title_stays {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE books SET {column} = $2 WHERE id = $1"
            )))
            .bind(book)
            .bind(sort)
            .execute(&mut **tx)
            .await?;
        }
    }
    let cover = origins.get(&Field::Cover);
    let is_chosen = cover.is_some_and(|o| o.confirmed || o.origin == Origin::Person);
    if before.origins.contains_key(&Field::Cover) && !is_chosen {
        covers::undo(&mut *tx, book).await?;
        fields.insert(Field::Cover);
    }
    for field in &fields {
        let origin = before.origins.get(field).and_then(Option::as_ref);
        put_origin(&mut *tx, book, *field, origin).await?;
    }
    if let Some(told) = before
        .publication
        .as_ref()
        .filter(|_| fields.contains(&Field::Series))
    {
        undo_publication(&mut *tx, book, told).await?;
    }
    if fields.contains(&Field::Type) {
        // It was not an issue.
        set_origin(&mut *tx, book, &[Field::Type], Origin::Person, &[]).await?;
    }
    sqlx::query("UPDATE books SET last_modified = now() WHERE id = $1")
        .bind(book)
        .execute(&mut **tx)
        .await?;
    Ok(true)
}

/// What asking the AI about a book takes, on average, with this model. Tells whether it
/// was measured.
pub async fn typical_usage(pool: &PgPool, model: &str) -> sqlx::Result<(Usage, bool)> {
    let (books, input, output): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), COALESCE(sum(input_tokens), 0)::bigint, \
         COALESCE(sum(output_tokens), 0)::bigint \
         FROM completions WHERE model = $1 AND input_tokens > 0",
    )
    .bind(model)
    .fetch_one(pool)
    .await?;
    Ok(match books >= ENOUGH_BOOKS {
        true => {
            let (input, output) = (input / books, output / books);
            (Usage { input, output }, true)
        }
        false => (TYPICAL, false),
    })
}

/// What the page of a book tells about its completion.
pub async fn describe(db: &mut PgConnection, book: Uuid) -> sqlx::Result<Value> {
    let state: Option<(String, bool)> =
        sqlx::query_as("SELECT state, before IS NOT NULL FROM completions WHERE book_id = $1")
            .bind(book)
            .fetch_optional(&mut *db)
            .await?;
    let origins = origins(&mut *db, book).await?;
    let pages: Vec<(String, String)> =
        sqlx::query_as("SELECT source, url FROM book_pages WHERE book_id = $1")
            .bind(book)
            .fetch_all(&mut *db)
            .await?;
    let pages: BTreeMap<String, String> = pages.into_iter().collect();
    Ok(json!({
        "state": state.as_ref().map(|(state, _)| state),
        "can_undo": state.is_some_and(|(_, can)| can),
        "doubts": doubts(db, book).await?,
        "origins": origins,
        // Of the book in the sources that know it.
        "pages": pages,
    }))
}
