//! Editing of book metadata and covers.

use std::collections::{BTreeMap, HashSet};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool, QueryBuilder};
use uuid::Uuid;

use super::batches::MAX_CHOSEN;
use super::books::book_library;
use super::AppState;
use crate::audit;
use crate::auth::{self, share, AuthUser};
use crate::calibre::is_moment;
use crate::complete::decide::Field;
use crate::complete::{self, covers};
use crate::content::Content;
use crate::db::Tries;
use crate::discarded;
use crate::error::AppError;
use crate::filters::Scope;
use crate::import::{add_languages, add_tags, set_identifiers, upsert_named};
use crate::issues::{self, read_date, Among, IssueEdit, Precision, PERIODICAL};
use crate::kind::Kind;
use crate::languages;
use crate::names;
use crate::records;
use crate::roles::{self, Roles};
use crate::style::title_sort;
use crate::words;

/// Of a list: each value costs more than the last one.
const MAX_NAMES: usize = 500;
pub const MAX_NAME_CHARS: usize = 500;
const MAX_IDENTIFIERS: usize = 100;
const MAX_TITLE_CHARS: usize = 2000;
const MAX_TEXT_CHARS: usize = 500_000;
/// Of a record. Lists show many of them at once.
const MAX_NAMES_BYTES: usize = 64 << 10;
const MAX_TEXTS_BYTES: usize = 1 << 20;

pub const MAX_COVER_BYTES: usize = 10 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    // Merged with the GET handlers declared on the same paths in `books`.
    Router::new()
        .route("/books/:id", patch(edit_book))
        .route("/libraries/:id/books/type", put(change_types))
        .route("/libraries/:id/suggestions", get(suggestions))
        .route("/suggestions", get(suggestions))
        .merge(
            Router::new()
                .route("/books/:id/cover", put(replace_cover))
                .route("/books/:id/cover/previous", post(previous_cover))
                .layer(DefaultBodyLimit::max(MAX_COVER_BYTES)),
        )
}

/// Fields to change; absent ones are left as they are. An empty text or list
/// clears the field.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BookEdit {
    /// The values that do not suit the new type are kept.
    #[serde(rename = "type")]
    pub(crate) kind: Option<Kind>,
    pub title: Option<String>,
    pub authors: Option<Vec<String>>,
    /// Those who wrote or drew it are authors too.
    pub roles: Option<Roles>,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    pub publisher: Option<String>,
    /// `YYYY-MM-DD`, `YYYY-MM` or `YYYY`: what is known. Empty when nobody knows it.
    pub pubdate: Option<String>,
    /// How much is known of a whole date, whose first day is given then.
    pub date_precision: Option<Precision>,
    pub languages: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    pub(crate) identifiers: Option<Vec<Identifier>>,
    pub comments: Option<String>,
    /// Values by custom column label.
    pub(crate) custom: Option<BTreeMap<String, Vec<String>>>,
    /// For newspapers and magazines, whose name is that of the series. With an empty
    /// title, theirs is made from all this.
    pub issue: Option<IssueEdit>,
    /// The sources that gave these values, to name them.
    #[serde(default)]
    pub taken: Vec<Taken>,
}

/// Values taken from a source as they are.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Taken {
    pub source: String,
    /// The page of the book there.
    #[serde(default)]
    pub url: Option<String>,
    pub fields: Vec<Field>,
}

impl BookEdit {
    pub fn kind(&self) -> Option<Kind> {
        self.kind
    }

    pub fn set_custom(&mut self, custom: BTreeMap<String, Vec<String>>) {
        self.custom = Some(custom);
    }

    pub fn empties_date(&self) -> bool {
        let is_empty = |date: &String| date.trim().is_empty();
        self.pubdate.as_ref().is_some_and(is_empty)
    }

    pub fn set_kind(&mut self, kind: Option<Kind>) {
        self.kind = kind;
    }

    /// The names of the fields to change. As in Calibre, custom columns start
    /// with `#`.
    pub fn fields(&self) -> Vec<String> {
        let issue = |has: fn(&IssueEdit) -> bool| self.issue.as_ref().is_some_and(has);
        let fields = [
            ("type", self.kind.is_some()),
            ("title", self.title.is_some()),
            ("authors", self.authors.is_some()),
            ("roles", self.roles.is_some()),
            ("series", self.series.is_some()),
            ("series_index", self.series_index.is_some()),
            ("publisher", self.publisher.is_some()),
            ("pubdate", self.pubdate.is_some()),
            ("languages", self.languages.is_some()),
            ("tags", self.tags.is_some()),
            ("identifiers", self.identifiers.is_some()),
            ("comments", self.comments.is_some()),
            ("issue_number", issue(|i| i.number.is_some())),
            ("issue_date", issue(|i| i.date.is_some())),
            ("issue_edition", issue(|i| i.edition.is_some())),
            ("frequency", issue(|i| i.frequency.is_some())),
            ("issn", issue(|i| i.issn.is_some())),
        ];
        let custom = self.custom.iter().flat_map(|custom| custom.keys());
        let named = fields
            .iter()
            .filter(|(_, set)| *set)
            .map(|(name, _)| name.to_string());
        named
            .chain(custom.map(|label| format!("#{label}")))
            .collect()
    }
}

#[derive(Deserialize)]
pub struct Identifier {
    #[serde(rename = "type")]
    kind: String,
    val: String,
}

pub async fn writable_book(
    state: &AppState,
    user: &AuthUser,
    book_id: Uuid,
) -> Result<Uuid, AppError> {
    let library_id = book_library(&state.pool, book_id).await?;
    auth::ensure_library_write(&state.pool, user, library_id).await?;
    Ok(library_id)
}

/// Locks a book of the library whose rights were checked. It can have been deleted, or have
/// moved, in the meantime.
pub async fn lock_book(db: &mut PgConnection, library: Uuid, book: Uuid) -> Result<(), AppError> {
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM books WHERE id = $1 AND library_id = $2 AND deleted_at IS NULL \
         FOR NO KEY UPDATE",
    )
    .bind(book)
    .bind(library)
    .fetch_optional(db)
    .await?;
    match found {
        Some(_) => Ok(()),
        None => Err(AppError::rejected("book_not_found", "no such book")),
    }
}

async fn edit_book(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    Json(edit): Json<BookEdit>,
) -> Result<Json<Value>, AppError> {
    change(&state, &user, book_id, &edit, None).await?;
    Ok(Json(json!({ "id": book_id })))
}

/// Changes a record, unless it has none of these versions any more.
pub async fn change(
    state: &AppState,
    user: &AuthUser,
    book_id: Uuid,
    edit: &BookEdit,
    versions: Option<&[String]>,
) -> Result<(), AppError> {
    audit::detail("fields", edit.fields());
    let library_id = writable_book(state, user, book_id).await?;
    let mut tries = Tries::default();
    loop {
        match change_once(state, library_id, book_id, edit, versions).await {
            // A merge of the same names waited for this one, which waited for it.
            Err(AppError::Database(e)) if tries.again(&e) => {}
            done => return done,
        }
    }
}

async fn change_once(
    state: &AppState,
    library_id: Uuid,
    book_id: Uuid,
    edit: &BookEdit,
    versions: Option<&[String]>,
) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    // Two edits cannot interleave.
    lock_book(&mut tx, library_id, book_id).await?;
    sqlx::query("UPDATE books SET last_modified = now() WHERE id = $1")
        .bind(book_id)
        .execute(&mut *tx)
        .await?;
    if let Some(versions) = versions {
        records::expect(&mut tx, book_id, versions).await?;
    }
    complete::edit_by_person(&mut tx, library_id, book_id, edit).await?;
    tx.commit().await?;
    Ok(())
}

/// Which books of the library get a type, among those of the filters in the address.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TypeChange {
    #[serde(rename = "type")]
    kind: Kind,
    /// Only these ones.
    books: Option<Vec<Uuid>>,
}

async fn change_types(
    State(state): State<AppState>,
    user: AuthUser,
    scope: Scope,
    Json(change): Json<TypeChange>,
) -> Result<Json<Value>, AppError> {
    auth::ensure_library_write(&state.pool, &user, scope.libraries[0]).await?;
    if change.books.as_ref().is_some_and(|b| b.len() > MAX_CHOSEN) {
        return Err(AppError::rejected("too_many_chosen", "too many books"));
    }
    let mut tries = Tries::default();
    let changed = loop {
        match change_types_once(&state.pool, user.id, &scope, &change).await {
            Err(AppError::Database(e)) if tries.again(&e) => {}
            changed => break changed?,
        }
    };
    if changed == 0 {
        audit::skip();
    }
    audit::detail("type", change.kind.name());
    audit::detail("books", changed);
    Ok(Json(json!({ "changed": changed })))
}

async fn change_types_once(
    pool: &PgPool,
    user: Uuid,
    scope: &Scope,
    change: &TypeChange,
) -> Result<usize, AppError> {
    let mut tx = pool.begin().await?;
    // In the same order as other changes of many books.
    let mut query = QueryBuilder::new("SELECT b.id, b.kind FROM books b WHERE b.kind <> ");
    query.push_bind(change.kind).push(" AND ");
    scope.push(&mut query);
    if let Some(books) = &change.books {
        query.push(" AND b.id = ANY(").push_bind(books).push(")");
    }
    query.push(" ORDER BY b.id FOR NO KEY UPDATE OF b");
    let found = query.build_query_as().fetch_all(&mut *tx).await;
    let found: Vec<(Uuid, Kind)> = found.map_err(words::error)?;
    let changed: Vec<Uuid> = found.iter().map(|(id, _)| *id).collect();
    // A comic that becomes a manga is the same for the sources.
    let (same, others): (Vec<_>, Vec<_>) = found
        .iter()
        .partition(|(_, kind)| kind.in_sources() == change.kind.in_sources());
    let ids = |books: Vec<&(Uuid, Kind)>| books.iter().map(|(id, _)| *id).collect();
    let (same, others): (Vec<Uuid>, Vec<Uuid>) = (ids(same), ids(others));
    sqlx::query("UPDATE books SET last_modified = now(), kind = $2 WHERE id = ANY($1)")
        .bind(&changed)
        .bind(change.kind)
        .execute(&mut *tx)
        .await?;
    issues::forget_weeks(&mut tx, &changed).await?;
    // The number or the date comes first according to the type.
    issues::rebuild_titles(&mut tx, Among::Books(&changed)).await?;
    if !same.is_empty() {
        complete::told_types(&mut tx, &same).await?;
    }
    if !others.is_empty() {
        complete::chosen_types(&mut tx, scope.libraries[0], &others, Some(user)).await?;
    }
    tx.commit().await?;
    Ok(changed.len())
}

impl BookEdit {
    async fn set_date(&self, db: &mut PgConnection, book: Uuid) -> Result<(), AppError> {
        let wrong = || {
            let why = "not a date (YYYY-MM-DD, YYYY-MM or YYYY), or not with this precision";
            AppError::rejected("date_invalid", why)
        };
        let date = self.pubdate.as_deref().ok_or_else(wrong)?.trim();
        let date = match self.date_precision {
            Some(precision) if !date.is_empty() => {
                issues::shorten(date, precision).ok_or_else(wrong)?
            }
            _ => date.to_string(),
        };
        let read = match &*date {
            "" => None,
            date => Some(read_date(date).ok_or_else(wrong)?),
        };
        let (first, precision) = read.unzip();
        let (kind, same): (Kind, Option<bool>) = sqlx::query_as(
            "SELECT kind, pubdate = $2::timestamp AT TIME ZONE 'UTC' FROM books WHERE id = $1",
        )
        .bind(book)
        .bind(&first)
        .fetch_one(&mut *db)
        .await?;
        // A program that only knows whole days gives back the first one, as it read it.
        if self.date_precision.is_none() && precision == Some(Precision::Day) && same == Some(true)
        {
            return Ok(());
        }
        let is_partial = precision.is_some_and(|precision| precision != Precision::Day);
        if kind.is_periodical() && is_partial {
            let issue = IssueEdit {
                date: Some(date),
                ..IssueEdit::default()
            };
            return issue.apply(db, book).await;
        }
        if precision == Some(Precision::Week) {
            return Err(wrong());
        }
        sqlx::query(
            "UPDATE books SET pubdate = $2::timestamp AT TIME ZONE 'UTC', date_precision = $3 \
             WHERE id = $1",
        )
        .bind(book)
        .bind(first)
        .bind(precision.and_then(Precision::stored))
        .execute(db)
        .await?;
        Ok(())
    }

    /// More than any record needs, and little enough for the database.
    fn check_size(&self) -> Result<(), AppError> {
        let is_long = |text: &str, most: usize| text.len() > most && text.chars().count() > most;
        let people = self.roles.iter().flatten().flat_map(|(_, names)| names);
        let people = people.chain(self.authors.iter().flatten());
        let own = self.series.iter().chain(&self.publisher);
        let issue = self.issue.iter();
        let own = own.chain(issue.flat_map(|issue| issue.number.iter().chain(&issue.edition)));
        let (languages, tags) = (self.languages.iter().flatten(), self.tags.iter().flatten());
        let ids = self.identifiers.iter().flatten();
        let values = || self.custom.iter().flatten().flat_map(|(_, values)| values);
        if people.clone().count().max(tags.clone().count()) > MAX_NAMES
            || languages.clone().count().max(values().count()) > MAX_NAMES
            || self.custom.as_ref().is_some_and(|c| c.len() > MAX_NAMES)
            || ids.clone().count() > MAX_IDENTIFIERS
        {
            return Err(AppError::rejected(
                "names_invalid",
                "too many names or values",
            ));
        }
        let mut values_of = BTreeMap::new();
        for id in ids.clone().filter(|id| !id.val.trim().is_empty()) {
            let (kind, value) = (id.kind.trim().to_lowercase(), id.val.trim());
            if values_of
                .insert(kind.clone(), value)
                .is_some_and(|other| other != value)
            {
                let message = format!("two identifiers have the type {kind}");
                return Err(AppError::Rejected("identifier_twice", message));
            }
        }
        let ids = ids.flat_map(|id| [&id.kind, &id.val]);
        let named = people.clone().chain(tags.clone()).chain(ids.clone());
        let mut texts = self.comments.iter().chain(values());
        if named.map(String::len).sum::<usize>() > MAX_NAMES_BYTES
            || texts.clone().map(String::len).sum::<usize>() > MAX_TEXTS_BYTES
        {
            let message = "the names or the texts are too long together";
            return Err(AppError::rejected("name_too_long", message));
        }
        let mut names = people.chain(own).chain(languages).chain(tags).chain(ids);
        if names.any(|name| is_long(name, MAX_NAME_CHARS))
            || self
                .title
                .iter()
                .any(|title| is_long(title, MAX_TITLE_CHARS))
            || texts.any(|text| is_long(text, MAX_TEXT_CHARS))
        {
            return Err(AppError::rejected(
                "name_too_long",
                "a name or a text is too long",
            ));
        }
        Ok(())
    }
}

/// Changes a book. See [`complete::edit_by_person`] for what someone asks for.
pub async fn apply(
    db: &mut PgConnection,
    library_id: Uuid,
    book_id: Uuid,
    edit: &BookEdit,
) -> Result<(), AppError> {
    edit.check_size()?;
    // It may have moved to another library, whose names are not the same.
    let is_there: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM books WHERE id = $1 AND library_id = $2 FOR NO KEY UPDATE",
    )
    .bind(book_id)
    .bind(library_id)
    .fetch_optional(&mut *db)
    .await?;
    if is_there.is_none() {
        return Err(AppError::rejected("book_not_found", "no such book"));
    }
    if let Some(kind) = edit.kind {
        sqlx::query("UPDATE books SET kind = $2 WHERE id = $1")
            .bind(book_id)
            .bind(kind)
            .execute(&mut *db)
            .await?;
        issues::forget_weeks(&mut *db, &[book_id]).await?;
    }

    let before = records::weights(&mut *db, &[book_id]).await?.iter().sum();
    if let Some(title) = &edit.title {
        let title = title.trim();
        // Without one, it is made once the rest is known.
        if !title.is_empty() {
            sqlx::query(
                "UPDATE books SET title = $2, title_sort = NULL, title_built = false WHERE id = $1",
            )
            .bind(book_id)
            .bind(title)
            .execute(&mut *db)
            .await?;
        }
    }

    if edit.authors.is_some() || edit.roles.is_some() {
        let authors = edit.authors.as_deref().map(clean_list);
        let roles = edit.roles.as_ref().map(|roles| {
            let lists = roles.iter().map(|(role, names)| (*role, clean_list(names)));
            lists.filter(|(_, names)| !names.is_empty()).collect()
        });
        let (authors, roles) = roles::edited(&mut *db, book_id, authors, roles).await?;
        roles::store(&mut *db, library_id, book_id, &authors, &roles).await?;
        sqlx::query("UPDATE books SET author_sort = NULLIF($2, '') WHERE id = $1")
            .bind(book_id)
            .bind(roles::sort_key(&authors))
            .execute(&mut *db)
            .await?;
    }

    for (value, table, column) in [
        (&edit.series, "series", "series_id"),
        (&edit.publisher, "publishers", "publisher_id"),
    ] {
        let Some(name) = value else { continue };
        let id = match name.trim() {
            "" => None,
            name => Some(upsert_named(&mut *db, table, library_id, name).await?),
        };
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE books SET {column} = $2 WHERE id = $1"
        )))
        .bind(book_id)
        .bind(id)
        .execute(&mut *db)
        .await?;
    }

    if let Some(index) = edit.series_index {
        sqlx::query("UPDATE books SET series_index = $2 WHERE id = $1")
            .bind(book_id)
            .bind(index)
            .execute(&mut *db)
            .await?;
    }

    if edit.pubdate.is_some() || edit.date_precision.is_some() {
        edit.set_date(&mut *db, book_id).await?;
    }

    if let Some(issue) = &edit.issue {
        issue.apply(&mut *db, book_id).await?;
        // Only issues have a week.
        issues::forget_weeks(&mut *db, &[book_id]).await?;
    }
    if edit
        .title
        .as_ref()
        .is_some_and(|title| title.trim().is_empty())
    {
        let built = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE books b SET title_built = true \
             WHERE b.id = $1 AND {PERIODICAL} AND b.series_id IS NOT NULL"
        )))
        .bind(book_id)
        .execute(&mut *db)
        .await?;
        if built.rows_affected() == 0 {
            return Err(AppError::rejected("title_needed", "a title is needed"));
        }
    }
    issues::rebuild_titles(&mut *db, Among::Books(&[book_id])).await?;

    if let Some(languages) = &edit.languages {
        let (languages, unknown) = languages::sort_out(languages);
        if let Some(unknown) = unknown.first() {
            return Err(AppError::RejectedWith(
                "book_language_unknown",
                format!("{unknown}: not a language of ISO 639-3"),
                json!({ "language": unknown }),
            ));
        }
        let spoken = first_language(&mut *db, book_id).await?;
        sqlx::query("DELETE FROM book_languages WHERE book_id = $1")
            .bind(book_id)
            .execute(&mut *db)
            .await?;
        add_languages(&mut *db, library_id, book_id, languages.as_slice()).await?;
        if first_language(&mut *db, book_id).await? != spoken {
            // The articles change. A sort text that someone made in Calibre stays.
            let (title, sort): (String, Option<String>) =
                sqlx::query_as("SELECT title, title_sort FROM books WHERE id = $1")
                    .bind(book_id)
                    .fetch_one(&mut *db)
                    .await?;
            if sort == Some(title_sort(&title, spoken.as_deref())) {
                sqlx::query("UPDATE books SET title_sort = NULL WHERE id = $1")
                    .bind(book_id)
                    .execute(&mut *db)
                    .await?;
            }
        }
        // The text is indexed according to the language: do it again.
        if let Some(code) = languages.first() {
            sqlx::query(
                "UPDATE book_formats SET text_key = NULL \
                 WHERE book_id = $1 AND text_language <> search_language($2)",
            )
            .bind(book_id)
            .bind(code)
            .execute(&mut *db)
            .await?;
        }
    }

    sort_title(&mut *db, book_id).await?;

    if let Some(tags) = &edit.tags {
        sqlx::query("DELETE FROM book_tags WHERE book_id = $1")
            .bind(book_id)
            .execute(&mut *db)
            .await?;
        add_tags(&mut *db, library_id, book_id, &clean_list(tags)).await?;
    }

    if let Some(identifiers) = &edit.identifiers {
        // One value per type: `check_size` refused a second one.
        let identifiers: BTreeMap<_, _> = identifiers
            .iter()
            .map(|i| (i.kind.trim().to_lowercase(), i.val.trim()))
            .filter(|(kind, val)| !kind.is_empty() && !val.is_empty())
            .collect();
        sqlx::query("DELETE FROM book_identifiers WHERE book_id = $1")
            .bind(book_id)
            .execute(&mut *db)
            .await?;
        let named = identifiers.iter().map(|(kind, val)| (&**kind, *val));
        set_identifiers(&mut *db, book_id, named.collect()).await?;
        sqlx::query("UPDATE books SET isbn = $2 WHERE id = $1")
            .bind(book_id)
            .bind(identifiers.get("isbn"))
            .execute(&mut *db)
            .await?;
    }

    if let Some(comments) = &edit.comments {
        sqlx::query("UPDATE books SET comments = NULLIF($2, '') WHERE id = $1")
            .bind(book_id)
            .bind(comments.trim())
            .execute(&mut *db)
            .await?;
    }

    for (label, values) in edit.custom.iter().flatten() {
        set_custom(db, library_id, book_id, label, values).await?;
    }
    records::check_growth(db, book_id, before).await
}

async fn set_custom(
    db: &mut PgConnection,
    library_id: Uuid,
    book_id: Uuid,
    label: &str,
    values: &[String],
) -> Result<(), AppError> {
    let column: Option<(Uuid, String, bool, String)> = sqlx::query_as(
        "SELECT id, datatype, is_multiple, display::text FROM custom_columns \
         WHERE library_id = $1 AND label = $2",
    )
    .bind(library_id)
    .bind(label)
    .fetch_optional(&mut *db)
    .await?;
    let invalid = |code: &'static str, why: &str| {
        AppError::RejectedWith(code, format!("{label}: {why}"), json!({ "column": label }))
    };
    let (column_id, datatype, is_multiple, display) =
        column.ok_or_else(|| invalid("column_not_found", "no such column"))?;

    let values = clean_list(values);
    if values.len() > 1 && !is_multiple {
        return Err(invalid("column_single", "only one value"));
    }
    let display: Value = serde_json::from_str(&display).unwrap_or_default();
    if !values.iter().all(|v| fits(&datatype, &display, v)) {
        return Err(invalid("column_value", "the value does not suit it"));
    }

    let former: Vec<(String, Option<f64>)> = sqlx::query_as(
        "DELETE FROM custom_column_values WHERE column_id = $1 AND book_id = $2 \
         RETURNING value, extra",
    )
    .bind(column_id)
    .bind(book_id)
    .fetch_all(&mut *db)
    .await?;
    // The number in a series, when only the way to write its name changes.
    let same = |name: &str| {
        let mut names = values.iter();
        names.any(|value| names::alike(names::Field::Series, name, value))
    };
    let mut former = former.into_iter();
    let extra = former.find_map(|(name, extra)| extra.filter(|_| same(&name)));
    sqlx::query(
        "INSERT INTO custom_column_values (column_id, book_id, value, position, extra) \
         SELECT $1, $2, v, p - 1, $4 FROM unnest($3::text[]) WITH ORDINALITY AS new (v, p)",
    )
    .bind(column_id)
    .bind(book_id)
    .bind(values)
    .bind(extra)
    .execute(&mut *db)
    .await?;
    Ok(())
}

/// Checks a value against a Calibre column type, as Calibre stores it.
fn fits(datatype: &str, display: &Value, value: &str) -> bool {
    match datatype {
        "int" => value.parse::<i64>().is_ok(),
        "float" => value.parse::<f64>().is_ok_and(f64::is_finite),
        "bool" => matches!(value, "0" | "1"),
        // Half stars: 10 is five stars.
        "rating" => value.parse::<u8>().is_ok_and(|v| v <= 10),
        "datetime" => is_moment(value),
        "enumeration" => display["enum_values"]
            .as_array()
            .is_none_or(|allowed| allowed.iter().any(|a| a == value)),
        // Computed by Calibre from a template.
        "composite" => false,
        _ => true,
    }
}

/// Trims values, and drops blank and repeated ones.
pub fn clean_list(values: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .iter()
        .map(|v| v.trim())
        .filter(|v| !v.is_empty() && seen.insert(*v))
        .map(str::to_string)
        .collect()
}

/// That of the articles of its title.
async fn first_language(db: &mut PgConnection, book: Uuid) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT l.code FROM book_languages bl JOIN languages l ON l.id = bl.language_id \
         WHERE bl.book_id = $1 ORDER BY bl.position LIMIT 1",
    )
    .bind(book)
    .fetch_optional(db)
    .await
}

/// Makes the sort text of a title that has none, now that its language is known.
async fn sort_title(db: &mut PgConnection, book: Uuid) -> sqlx::Result<()> {
    let title: Option<String> =
        sqlx::query_scalar("SELECT title FROM books WHERE id = $1 AND title_sort IS NULL")
            .bind(book)
            .fetch_optional(&mut *db)
            .await?;
    if let Some(title) = title {
        let language = first_language(&mut *db, book).await?;
        sqlx::query("UPDATE books SET title_sort = $2 WHERE id = $1")
            .bind(book)
            .bind(title_sort(&title, language.as_deref()))
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

/// "Alexandre Dumas" → "Dumas, Alexandre". Names with a comma are kept.
pub fn author_sort(name: &str) -> String {
    match name.rsplit_once(' ') {
        Some((first, last)) if !name.contains(',') => format!("{last}, {first}"),
        _ => name.to_string(),
    }
}

/// Replaces the cover. Only JPEG is accepted: Calibre stores covers as
/// `cover.jpg`, and the web interface converts other images.
pub async fn replace_cover(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
    image: Bytes,
) -> Result<Json<Value>, AppError> {
    // It can have taken long to come.
    auth::still(&state.pool, &user).await?;
    let library = writable_book(&state, &user, book_id).await?;
    check_cover(&image)?;
    let image = Content::from(image.to_vec());
    // Removed later if the book does not get it.
    let (new_key, ..) = discarded::store(&state.pool, &state.store, &image).await?;
    let _place = share::to_write(&user).await?;
    let mut tx = state.pool.begin().await?;
    lock_book(&mut tx, library, book_id).await?;
    discarded::kept(&mut tx, &new_key).await?;
    covers::choose(&mut tx, book_id, &new_key).await?;
    tx.commit().await?;
    Ok(Json(json!({ "id": book_id })))
}

/// Refuses what only the interface says, about values that it took from a source.
pub fn check_plain(record: &BookEdit) -> Result<(), AppError> {
    match record.taken.is_empty() {
        true => Ok(()),
        false => Err(AppError::malformed("unknown field `taken`")),
    }
}

pub fn check_cover(image: &[u8]) -> Result<(), AppError> {
    match image.starts_with(&[0xFF, 0xD8, 0xFF]) {
        true => Ok(()),
        false => Err(AppError::rejected(
            "cover_not_jpeg",
            "the cover must be a JPEG image",
        )),
    }
}

/// Brings back the cover before this one, which can then be brought back too.
async fn previous_cover(
    State(state): State<AppState>,
    user: AuthUser,
    Path(book_id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let library = writable_book(&state, &user, book_id).await?;
    let mut tx = state.pool.begin().await?;
    lock_book(&mut tx, library, book_id).await?;
    if !covers::bring_back(&mut tx, book_id).await? {
        return Err(AppError::rejected(
            "no_previous_cover",
            "no cover to bring back",
        ));
    }
    tx.commit().await?;
    Ok(Json(json!({ "id": book_id })))
}

#[derive(Deserialize)]
struct SuggestionQuery {
    field: String,
    q: String,
}

/// Values already used in the libraries that contain the given text.
async fn suggestions(
    State(state): State<AppState>,
    scope: Scope,
    Query(query): Query<SuggestionQuery>,
) -> Result<Json<Value>, AppError> {
    let (table, used) = match query.field.as_str() {
        "authors" => (
            "authors",
            "SELECT 1 FROM book_authors l JOIN books b ON b.id = l.book_id \
             WHERE l.author_id = v.id AND b.deleted_at IS NULL",
        ),
        "tags" => (
            "tags",
            "SELECT 1 FROM book_tags l JOIN books b ON b.id = l.book_id \
             WHERE l.tag_id = v.id AND b.deleted_at IS NULL",
        ),
        "series" => (
            "series",
            "SELECT 1 FROM books WHERE series_id = v.id AND deleted_at IS NULL",
        ),
        "publications" => (
            "series",
            "SELECT 1 FROM books b WHERE b.series_id = v.id AND b.deleted_at IS NULL \
             AND b.kind IN ('newspaper', 'magazine')",
        ),
        "publishers" => (
            "publishers",
            "SELECT 1 FROM books WHERE publisher_id = v.id AND deleted_at IS NULL",
        ),
        "languages" => (
            "(SELECT id, library_id, code AS name FROM languages)",
            "SELECT 1 FROM book_languages l JOIN books b ON b.id = l.book_id \
             WHERE l.language_id = v.id AND b.deleted_at IS NULL",
        ),
        "types" => (
            "(SELECT DISTINCT library_id, kind AS name FROM books WHERE deleted_at IS NULL)",
            "SELECT 1",
        ),
        "formats" => (
            "(SELECT DISTINCT b.library_id, f.format AS name FROM book_formats f \
             JOIN books b ON b.id = f.book_id WHERE b.deleted_at IS NULL)",
            "SELECT 1",
        ),
        _ => return Err(AppError::rejected("field_unknown", "unknown field")),
    };
    // There are few enough of these to choose from a whole list.
    let limit = match query.field.as_str() {
        "languages" | "formats" => 200,
        _ => 20,
    };
    let order = match query.field.as_str() {
        // The most used first.
        "languages" => {
            "sum((SELECT count(*) FROM book_languages l JOIN books b ON b.id = l.book_id \
             WHERE l.language_id = v.id AND b.deleted_at IS NULL)) DESC"
        }
        _ => "strpos(lower(name), lower($2))",
    };
    let values: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT name FROM {table} v \
         WHERE library_id = ANY($1) AND strpos(lower(name), lower($2)) > 0 AND EXISTS ({used}) \
         GROUP BY name ORDER BY {order}, name LIMIT {limit}"
    )))
    .bind(&scope.libraries)
    .bind(query.q.trim())
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(json!({ "values": values })))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use sqlx::PgPool;

    use super::*;
    use crate::calibre::CalibreLibrary;
    use crate::test_support::TestApp;

    #[test]
    fn dates() {
        use crate::metadata::is_date;
        for ok in ["2024-02-29", "1844-01-01", "0101-01-01"] {
            assert!(is_date(ok), "{ok}");
        }
        for bad in ["2023-02-29", "2024-13-01", "2024-1-1", "0000-01-01", "hier"] {
            assert!(!is_date(bad), "{bad}");
        }
    }

    #[test]
    fn sort_keys() {
        assert_eq!(author_sort("Victor Hugo"), "Hugo, Victor");
        assert_eq!(author_sort("Hugo, Victor"), "Hugo, Victor");
    }

    async fn custom_column(pool: &PgPool, library: Uuid, label: &str, kind: &str, display: Value) {
        sqlx::query(
            "INSERT INTO custom_columns (library_id, label, name, datatype, display) \
             VALUES ($1, $2, $2, $3, $4::jsonb)",
        )
        .bind(library)
        .bind(label)
        .bind(kind)
        .bind(display.to_string())
        .execute(pool)
        .await
        .unwrap();
    }

    fn full_edit() -> Value {
        json!({
            "title": " Les Misérables ",
            "authors": ["Victor Hugo", " ", "Victor Hugo", "Jean Test"],
            "series": "Classiques",
            "series_index": 2.5,
            "publisher": "Lacroix",
            "pubdate": "1862-04-03",
            "languages": ["fra", "eng"],
            "tags": ["Roman", "Histoire"],
            "identifiers": [{ "type": "ISBN", "val": "9780000000002" }],
            "comments": "Jean Valjean.",
            "custom": { "genre": ["Drame"], "pages": ["1900"] }
        })
    }

    #[sqlx::test]
    async fn edited_fields_are_visible_and_exported(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"content").await;
        let choices = json!({ "enum_values": ["Drame", "Essai"] });
        custom_column(&app.pool, library, "genre", "enumeration", choices).await;
        custom_column(&app.pool, library, "pages", "int", json!({})).await;
        let writer = app.member(library, "read_write", false).await;
        let path = format!("/books/{book}");

        assert_eq!(app.patch(&writer, &path, full_edit()).await, StatusCode::OK);
        let cover = [&[0xFF, 0xD8, 0xFF][..], b"cover"].concat();
        let cover_path = format!("{path}/cover");
        for _ in 0..3 {
            let status = app.put_bytes(&writer, &cover_path, &cover).await;
            assert_eq!(status, StatusCode::OK);
        }
        assert_eq!(app.get(&writer, &cover_path).await.1, cover);
        // The book file, its cover and the one before: the first one is gone.
        let removed = crate::discarded::remove(&app.pool, &app.store).await;
        removed.unwrap();
        assert_eq!(app.stored_objects(), 3);

        let detail = app.get_json(&writer, &path).await;
        assert_eq!(detail["title"], "Les Misérables");
        assert_eq!(detail["authors"], json!(["Victor Hugo", "Jean Test"]));
        assert_eq!(detail["isbn"], "9780000000002");
        assert!(detail["pubdate"]
            .as_str()
            .unwrap()
            .starts_with("1862-04-03"));

        let out = std::env::temp_dir().join(format!("rayonne-edit-{}", Uuid::new_v4()));
        crate::export::export(&app.pool, &app.store, library, &out)
            .await
            .unwrap();
        let exported = CalibreLibrary::open(&out).unwrap();
        std::fs::remove_dir_all(&out).ok();
        let b = &exported.books[0];
        assert_eq!(b.title, "Les Misérables");
        assert_eq!(b.sort.as_deref(), Some("Misérables, Les"));
        assert_eq!(b.authors, ["Victor Hugo", "Jean Test"]);
        assert_eq!(b.author_sort.as_deref(), Some("Hugo, Victor & Test, Jean"));
        assert_eq!(b.series.as_deref(), Some("Classiques"));
        assert_eq!(b.series_index, 2.5);
        assert_eq!(b.publisher.as_deref(), Some("Lacroix"));
        assert!(b.pubdate.as_ref().unwrap().starts_with("1862-04-03"));
        assert_eq!(b.languages, ["fra", "eng"]);
        assert_eq!(b.tags, ["Histoire", "Roman"]);
        assert_eq!(
            b.identifiers,
            [("isbn".to_string(), "9780000000002".to_string())]
        );
        assert_eq!(b.comments.as_deref(), Some("Jean Valjean."));
        assert!(b.has_cover);
        let mut custom: Vec<_> = b.custom.iter().map(|c| (&*c.label, &*c.value)).collect();
        custom.sort();
        assert_eq!(custom, [("genre", "Drame"), ("pages", "1900")]);
    }

    #[sqlx::test]
    async fn a_date_says_only_what_is_known(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let path = format!("/books/{}", app.book(library, "EPUB", b"content").await);
        let writer = app.member(library, "read_write", false).await;
        let list = format!("/libraries/{library}/books");
        for date in ["1971", "1971-03", "1971-01-01", "1971-03-04", ""] {
            let edit = json!({ "pubdate": date });
            assert_eq!(app.patch(&writer, &path, edit).await, StatusCode::OK);
            let known = if date.is_empty() {
                Value::Null
            } else {
                json!(date)
            };
            assert_eq!(app.get_json(&writer, &path).await["pubdate"], known);
            let books = app.get_json(&writer, &list).await;
            assert_eq!(books["books"][0]["published"], known);
        }
        for bad in [
            json!({ "pubdate": "2026-W11" }),
            json!({ "pubdate": "1971-13" }),
            json!({ "pubdate": "71" }),
            json!({ "pubdate": "1971", "date_precision": "day" }),
            json!({ "pubdate": "1971-01-01", "date_precision": "week" }),
            json!({ "date_precision": "year" }),
        ] {
            let status = app.patch(&writer, &path, bad.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        }

        // Only issues have a week.
        let week = json!({ "issue": { "date": "2026-W11" } });
        assert_eq!(app.patch(&writer, &path, week).await, StatusCode::OK);
        assert_eq!(app.get_json(&writer, &path).await["pubdate"], "2026-03");

        // Programs that only know whole days give back what they read.
        let shown = |edit: Value| {
            let (app, writer, path) = (&app, &writer, &path);
            async move {
                assert_eq!(app.patch(writer, path, edit).await, StatusCode::OK);
                app.get_json(writer, path).await["pubdate"].clone()
            }
        };
        assert_eq!(shown(json!({ "pubdate": "1971" })).await, "1971");
        assert_eq!(shown(json!({ "pubdate": "1971-01-01" })).await, "1971");
        let day = json!({ "pubdate": "1971-01-01", "date_precision": "day" });
        assert_eq!(shown(day).await, "1971-01-01");
        let month = json!({ "pubdate": "1971-01-01", "date_precision": "month" });
        assert_eq!(shown(month).await, "1971-01");
        assert_eq!(
            shown(json!({ "pubdate": "1971-01-02" })).await,
            "1971-01-02"
        );
    }

    #[sqlx::test]
    async fn a_date_follows_the_type_of_its_document(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let path = format!("/books/{}", app.book(library, "EPUB", b"content").await);
        let writer = app.member(library, "read_write", false).await;
        // The month of the Thursday of that week: the first one starts in December.
        for (issue, own) in [
            ("2026-W01", "2026-01"),
            ("2026-03", "2026-03"),
            ("2026", "2026"),
        ] {
            let edit = json!({ "type": "magazine", "series": "Science", "title": "",
                "issue": { "date": issue } });
            assert_eq!(app.patch(&writer, &path, edit).await, StatusCode::OK);
            assert_eq!(app.get_json(&writer, &path).await["issue"]["date"], issue);
            let edit = json!({ "type": "book", "title": "Science" });
            assert_eq!(app.patch(&writer, &path, edit).await, StatusCode::OK);
            assert_eq!(app.get_json(&writer, &path).await["pubdate"], own);
        }
        let edit = json!({ "type": "magazine", "series": "Science" });
        app.patch(&writer, &path, edit).await;
        assert_eq!(app.get_json(&writer, &path).await["issue"]["date"], "2026");
    }

    #[sqlx::test]
    async fn partial_edits_keep_or_clear_fields(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"content").await;
        custom_column(&app.pool, library, "genre", "text", json!({})).await;
        custom_column(&app.pool, library, "pages", "int", json!({})).await;
        let writer = app.member(library, "read_write", false).await;
        let path = format!("/books/{book}");
        app.patch(&writer, &path, full_edit()).await;

        let edit = json!({ "series": "", "tags": [], "custom": { "pages": [] } });
        assert_eq!(app.patch(&writer, &path, edit).await, StatusCode::OK);
        let detail = app.get_json(&writer, &path).await;
        assert_eq!(detail["series"], Value::Null);
        assert_eq!(detail["tags"], json!([]));
        assert_eq!(
            detail["custom"],
            json!([{ "label": "genre", "value": "Drame" }])
        );
        assert_eq!(detail["title"], "Les Misérables");
        assert_eq!(detail["publisher"], "Lacroix");

        // A refused edit changes nothing, even its valid fields.
        for bad in [
            json!({ "comments": "x", "title": " " }),
            json!({ "title": "x", "pubdate": "2023-02-29" }),
            json!({ "title": "x", "custom": { "pages": ["many"] } }),
            json!({ "title": "x", "custom": { "genre": ["a", "b"] } }),
            json!({ "title": "x", "custom": { "unknown": ["a"] } }),
        ] {
            let status = app.patch(&writer, &path, bad.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        }
        assert_eq!(app.get_json(&writer, &path).await, detail);
    }

    #[sqlx::test]
    async fn edits_need_write_access_to_that_library(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"content").await;
        let reader = app.member(library, "read", true).await;
        let other = app.member(app.library().await, "admin", true).await;
        let detail = app.get_json(&reader, &format!("/books/{book}")).await;
        assert_eq!(detail["can_write"], false);
        let writer = app.member(library, "read_write", false).await;
        let detail = app.get_json(&writer, &format!("/books/{book}")).await;
        assert_eq!(detail["can_write"], true);
        for who in [&reader, &other] {
            let path = format!("/books/{book}");
            let status = app.patch(who, &path, json!({ "title": "x" })).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            let status = app
                .put_bytes(who, &format!("{path}/cover"), &[0xFF, 0xD8, 0xFF])
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        let path = format!("/libraries/{library}/suggestions?field=tags&q=");
        assert_eq!(app.get(&other, &path).await.0, StatusCode::FORBIDDEN);
    }

    #[sqlx::test]
    async fn a_record_has_limits(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let path = format!("/books/{}", app.book(library, "EPUB", b"x").await);
        let names = |count: usize| -> Vec<String> { (0..count).map(|n| n.to_string()).collect() };
        let ids: Vec<Value> = (0..=MAX_IDENTIFIERS)
            .map(|n| json!({ "type": n.to_string(), "val": "x" }))
            .collect();
        let long = "é".repeat(MAX_NAME_CHARS + 1);
        for (edit, code) in [
            (json!({ "tags": names(MAX_NAMES + 1) }), "names_invalid"),
            (json!({ "authors": names(MAX_NAMES + 1) }), "names_invalid"),
            (
                json!({ "authors": names(300), "roles": { "writer": names(300) } }),
                "names_invalid",
            ),
            (json!({ "identifiers": ids }), "names_invalid"),
            (
                json!({ "identifiers": [
                    { "type": "ISBN", "val": "9780000000002" },
                    { "type": "isbn ", "val": "9780000000019" },
                ] }),
                "identifier_twice",
            ),
            (json!({ "tags": [long] }), "name_too_long"),
            (json!({ "series": long }), "name_too_long"),
            // Together.
            (
                json!({ "tags": vec!["x".repeat(MAX_NAME_CHARS); 132] }),
                "name_too_long",
            ),
            (json!({ "issue": { "number": long } }), "name_too_long"),
            (
                json!({ "title": "x".repeat(MAX_TITLE_CHARS + 1) }),
                "name_too_long",
            ),
        ] {
            let (status, refused) = app.patch_any(&writer, &path, edit).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(refused["code"], code);
        }
        let most = json!({ "tags": names(MAX_NAMES), "authors": ["é".repeat(MAX_NAME_CHARS)] });
        assert_eq!(app.patch(&writer, &path, most).await, StatusCode::OK);
        let detail = app.get_json(&writer, &path).await;
        assert_eq!(detail["tags"].as_array().unwrap().len(), MAX_NAMES);
    }

    #[sqlx::test]
    async fn only_languages_that_exist_are_taken(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let path = format!("/books/{}", app.book(library, "EPUB", b"x").await);
        let edit = |languages: &[&str]| json!({ "languages": languages, "title": "New" });

        let (status, refused) = app
            .patch_any(&writer, &path, edit(&["fra", "qwertzuiop"]))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(refused["code"], "book_language_unknown");
        assert_eq!(refused["params"]["language"], "qwertzuiop");
        // Nothing else changed.
        let detail = app.get_json(&writer, &path).await;
        assert_eq!(
            (&detail["title"], &detail["languages"]),
            (&json!("Test book"), &json!([]))
        );

        for text in [
            "français",
            "Francais",
            "French",
            "fr",
            "fre",
            "fra",
            "fr-CA",
        ] {
            let edit = edit(&["eng", text, "French", "English"]);
            assert_eq!(app.patch(&writer, &path, edit).await, StatusCode::OK);
            let detail = app.get_json(&writer, &path).await;
            assert_eq!(detail["languages"], json!(["eng", "fra"]), "{text}");
        }
        for (filter, count) in [("fr", 1), ("français", 1), ("fra", 1), ("deu", 0), ("?", 0)] {
            let filtered = format!("/libraries/{library}/books?language={filter}");
            assert_eq!(
                app.get_json(&writer, &filtered).await["total"],
                count,
                "{filter}"
            );
        }

        // The most used first.
        let other = format!("/books/{}", app.book(library, "EPUB", b"y").await);
        app.patch(&writer, &other, edit(&["fra"])).await;
        let suggested = format!("/libraries/{library}/suggestions?field=languages&q=");
        let values = app.get_json(&writer, &suggested).await;
        assert_eq!(values["values"], json!(["fra", "eng"]));

        app.patch(&writer, &path, edit(&[])).await;
        assert_eq!(app.get_json(&writer, &path).await["languages"], json!([]));
    }

    #[sqlx::test]
    async fn an_unknown_language_stays_until_languages_change(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let path = format!("/books/{}", app.book(library, "EPUB", b"x").await);
        app.patch(&writer, &path, json!({ "languages": ["fra"] }))
            .await;
        sqlx::query("UPDATE languages SET code = 'elvish'")
            .execute(&app.pool)
            .await
            .unwrap();
        let title = json!({ "title": "Other" });
        assert_eq!(app.patch(&writer, &path, title).await, StatusCode::OK);
        let kept = app.get_json(&writer, &path).await;
        assert_eq!(kept["languages"], json!(["elvish"]));
        for (languages, status) in [
            (json!(["elvish", "eng"]), StatusCode::BAD_REQUEST),
            (json!(["eng"]), StatusCode::OK),
        ] {
            let edit = json!({ "languages": languages });
            assert_eq!(app.patch(&writer, &path, edit).await, status);
        }
    }

    #[sqlx::test]
    async fn suggestions_come_from_values_in_use(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"content").await;
        let writer = app.member(library, "read_write", false).await;
        let path = format!("/books/{book}");
        for tags in [json!(["Old romance"]), json!(["Roman", "Un roman 100%"])] {
            app.patch(&writer, &path, json!({ "tags": tags })).await;
        }
        let base = format!("/libraries/{library}/suggestions?field=tags&q=");
        let found = app.get_json(&writer, &format!("{base}ROM")).await;
        assert_eq!(found["values"], json!(["Roman", "Un roman 100%"]));
        let literal = app.get_json(&writer, &format!("{base}%25")).await;
        assert_eq!(literal["values"], json!(["Un roman 100%"]));
    }

    #[sqlx::test]
    async fn a_record_does_not_grow_without_end(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let who = app.member(library, "read_write", false).await;
        let path = format!("/books/{}", app.book(library, "EPUB", b"x").await);
        let mut answers = Vec::new();
        for n in 0..6 {
            let label = format!("texts{n}");
            custom_column(&app.pool, library, &label, "text", json!({})).await;
            sqlx::query("UPDATE custom_columns SET is_multiple = true")
                .execute(&app.pool)
                .await
                .unwrap();
            let texts: Vec<String> = (0..19)
                .map(|i| format!("{i}{}", "a".repeat(50_000)))
                .collect();
            let edit = json!({ "custom": { label: texts } });
            answers.push(app.patch(&who, &path, edit).await);
        }
        assert_eq!(answers[..4], [StatusCode::OK; 4]);
        assert_eq!(answers[4..], [StatusCode::PAYLOAD_TOO_LARGE; 2]);
        // It can still become smaller.
        let less = json!({ "custom": { "texts0": [] } });
        assert_eq!(app.patch(&who, &path, less).await, StatusCode::OK);
    }

    #[sqlx::test]
    async fn a_series_of_a_column_does_not_keep_the_number_of_another(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "EPUB", b"content").await;
        custom_column(&app.pool, library, "cycle", "series", json!({})).await;
        custom_column(&app.pool, library, "quand", "datetime", json!({})).await;
        let writer = app.member(library, "read_write", false).await;
        let path = format!("/books/{book}");
        let edit = |name: &str| json!({ "custom": { "cycle": [name] } });
        app.patch(&writer, &path, edit("Dune")).await;
        sqlx::query("UPDATE custom_column_values SET extra = 3")
            .execute(&app.pool)
            .await
            .unwrap();
        for (name, extra) in [("DUNE", Some(3.0)), ("Fondation", None)] {
            app.patch(&writer, &path, edit(name)).await;
            let kept: Option<f64> = sqlx::query_scalar("SELECT extra FROM custom_column_values")
                .fetch_one(&app.pool)
                .await
                .unwrap();
            assert_eq!(kept, extra, "{name}");
        }
        for (date, status) in [
            ("2020-02-03", StatusCode::OK),
            ("2020-02-03T04:05:06Z", StatusCode::OK),
            ("infinity", StatusCode::BAD_REQUEST),
            ("2020-02-03 25:00", StatusCode::BAD_REQUEST),
        ] {
            let edit = json!({ "custom": { "quand": [date] } });
            assert_eq!(app.patch(&writer, &path, edit).await, status, "{date}");
        }
    }

    #[sqlx::test]
    async fn an_edit_that_meets_another_is_made_again(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let book = app.book(library, "EPUB", b"content").await;
        let path = format!("/books/{book}");
        let names = json!({ "series": "S", "publisher": "P" });
        app.patch(&writer, &path, names.clone()).await;

        let mut other = app.pool.begin().await.unwrap();
        // It is not the one that gives up.
        sqlx::query("SET LOCAL deadlock_timeout = '30s'")
            .execute(&mut *other)
            .await
            .unwrap();
        sqlx::query("UPDATE publishers SET name = name")
            .execute(&mut *other)
            .await
            .unwrap();
        let edit = app.patch(&writer, &path, names);
        let meet = async {
            let waits = "SELECT count(*) FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock'";
            loop {
                let waits: i64 = sqlx::query_scalar(waits)
                    .fetch_one(&app.pool)
                    .await
                    .unwrap();
                if waits > 0 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            sqlx::query("UPDATE series SET name = name")
                .execute(&mut *other)
                .await
                .unwrap();
            other.commit().await.unwrap();
        };
        let (status, ()) = tokio::join!(edit, meet);
        assert_eq!(status, StatusCode::OK);
    }

    #[sqlx::test]
    async fn a_cover_that_comes_after_the_end_of_the_session_is_refused(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let book = app.book(library, "PDF", b"text").await;
        let slow = futures_util::stream::once(async move {
            sqlx::query("DELETE FROM sessions")
                .execute(&pool)
                .await
                .map(|_| vec![0xFF, 0xD8, 0xFF])
        });
        let request = axum::http::Request::put(format!("/api/books/{book}/cover"));
        let body = axum::body::Body::from_stream(slow);
        let (status, ..) = app.exchange(&writer, request, body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let covers: i64 =
            sqlx::query_scalar("SELECT count(*) FROM books WHERE cover_object_key IS NOT NULL")
                .fetch_one(&app.pool)
                .await
                .unwrap();
        assert_eq!(covers, 0);
    }
}
