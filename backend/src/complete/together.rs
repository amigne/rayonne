//! Values given to many books at once.
//!
//! A change says for each property what to add, to remove, to replace or to empty: nothing is
//! emptied because a field was left empty. It is made to all the books, or to none.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::decide::{Field, Origin, Values};
use super::{current, edit_by_person, fill, origins, put_origin, Provenance};
use crate::error::AppError;
use crate::issues::read_date;
use crate::kind::Kind;
use crate::roles::{Role, Roles};
use crate::routes::edit::{self, clean_list, BookEdit};

/// What becomes of a list of names.
#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListChange {
    #[serde(default)]
    add: Vec<String>,
    #[serde(default)]
    remove: Vec<String>,
    /// These ones, whatever there was.
    replace: Option<Vec<String>>,
}

impl ListChange {
    fn is_nothing(&self) -> bool {
        self.add.is_empty() && self.remove.is_empty() && self.replace.is_none()
    }

    fn apply(&self, now: &[String]) -> Vec<String> {
        let removed: HashSet<String> = clean_list(&self.remove).into_iter().collect();
        let kept = self.replace.as_deref().unwrap_or(now).iter();
        let kept = kept.filter(|name| !removed.contains(name.trim()));
        let all: Vec<String> = kept.chain(&self.add).cloned().collect();
        clean_list(&all)
    }
}

/// The same for all the books. What is absent does not change.
#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Together {
    #[serde(rename = "type")]
    kind: Option<Kind>,
    authors: Option<ListChange>,
    #[serde(default)]
    roles: BTreeMap<Role, ListChange>,
    series: Option<String>,
    /// The number of the first book in the series, in the order of the request.
    number_from: Option<f64>,
    publisher: Option<String>,
    /// `YYYY-MM-DD`, `YYYY-MM` or `YYYY`
    pubdate: Option<String>,
    languages: Option<ListChange>,
    tags: Option<ListChange>,
    /// By column label. Those with one value only take `replace`.
    #[serde(default)]
    custom: BTreeMap<String, ListChange>,
    /// Properties that lose their value: `series`, `publisher`, `pubdate`, `authors`, `languages`,
    /// `tags`, a role, or a column as `#label`.
    #[serde(default)]
    empty: Vec<String>,
}

impl Together {
    /// Checks what does not depend on the books, and turns what is emptied into empty values.
    pub fn check(mut self) -> Result<Self, AppError> {
        let needed = |field: &str| {
            let message = format!("{field}: no value. Name it in `empty` to empty it");
            AppError::RejectedWith("value_needed", message, json!({ "field": field }))
        };
        let texts = [
            ("series", &self.series),
            ("publisher", &self.publisher),
            ("pubdate", &self.pubdate),
        ];
        for (name, value) in texts {
            if value.as_ref().is_some_and(|value| value.trim().is_empty()) {
                return Err(needed(name));
            }
        }
        let lists = [
            ("authors", &self.authors),
            ("languages", &self.languages),
            ("tags", &self.tags),
        ];
        let lists = lists
            .into_iter()
            .filter_map(|(name, list)| Some((name, list.as_ref()?)));
        let roles = self.roles.iter().map(|(role, list)| (role.name(), list));
        let columns = self.custom.iter().map(|(label, list)| (&**label, list));
        for (name, list) in lists.chain(roles).chain(columns) {
            let is_empty = |names: &Vec<String>| clean_list(names).is_empty();
            if list.replace.as_ref().is_some_and(is_empty) {
                return Err(needed(name));
            }
        }
        if self.number_from.is_some_and(|number| !number.is_finite()) {
            return Err(needed("series_index"));
        }
        for name in std::mem::take(&mut self.empty) {
            let nothing = || ListChange {
                replace: Some(Vec::new()),
                ..ListChange::default()
            };
            match name.as_str() {
                "series" => self.series = Some(String::new()),
                "publisher" => self.publisher = Some(String::new()),
                "pubdate" => self.pubdate = Some(String::new()),
                "authors" => self.authors = Some(nothing()),
                "languages" => self.languages = Some(nothing()),
                "tags" => self.tags = Some(nothing()),
                other => match (other.strip_prefix('#'), Role::ALL) {
                    (Some(label), _) => drop(self.custom.insert(label.to_string(), nothing())),
                    (None, roles) => match roles.into_iter().find(|role| role.name() == other) {
                        Some(role) => drop(self.roles.insert(role, nothing())),
                        None => return Err(needed(other)),
                    },
                },
            }
        }
        self.roles.retain(|_, list| !list.is_nothing());
        self.custom.retain(|_, list| !list.is_nothing());
        for list in [&mut self.authors, &mut self.languages, &mut self.tags] {
            if list.as_ref().is_some_and(ListChange::is_nothing) {
                *list = None;
            }
        }
        if self.fields().is_empty() {
            return Err(AppError::rejected("nothing_to_change", "nothing to change"));
        }
        Ok(self)
    }

    /// The names of the properties to change, as for one book.
    pub fn fields(&self) -> Vec<String> {
        let own = [
            ("type", self.kind.is_some()),
            ("authors", self.authors.is_some()),
            ("roles", !self.roles.is_empty()),
            ("series", self.series.is_some()),
            ("series_index", self.number_from.is_some()),
            ("publisher", self.publisher.is_some()),
            ("pubdate", self.pubdate.is_some()),
            ("languages", self.languages.is_some()),
            ("tags", self.tags.is_some()),
        ];
        let own = own.iter().filter(|(_, set)| *set);
        own.map(|(name, _)| name.to_string())
            .chain(self.custom.keys().map(|label| format!("#{label}")))
            .collect()
    }

    /// The change of the book at this place, from the values that it has.
    fn of(&self, place: usize, now: &Values, custom: &Custom) -> BookEdit {
        let list = |field: Field| -> Vec<String> {
            let value = now.get(&field).cloned().unwrap_or_default();
            serde_json::from_value(value).unwrap_or_default()
        };
        let mut edit = BookEdit {
            series: self.series.clone(),
            series_index: self.number_from.map(|first| first + place as f64),
            publisher: self.publisher.clone(),
            pubdate: self.pubdate.clone(),
            date_precision: self.pubdate.as_deref().and_then(read_date).map(|d| d.1),
            languages: self
                .languages
                .as_ref()
                .map(|c| c.apply(&list(Field::Languages))),
            tags: self.tags.as_ref().map(|c| c.apply(&list(Field::Tags))),
            ..BookEdit::default()
        };
        edit.set_kind(self.kind);
        if self.series.as_deref() == Some("") {
            edit.series_index = Some(1.0);
        }
        // Issues have a number of their own.
        let kind = now.get(&Field::Type).cloned().unwrap_or_default();
        let kind = self.kind.or_else(|| serde_json::from_value(kind).ok());
        if kind.is_some_and(Kind::is_periodical) {
            edit.series_index = None;
        }
        if self.authors.is_some() || !self.roles.is_empty() {
            let roles = now.get(&Field::Roles).cloned().unwrap_or_default();
            let roles: Roles = serde_json::from_value(roles).unwrap_or_default();
            let (authors, roles) = self.people(list(Field::Authors), roles);
            edit.authors = Some(authors);
            edit.roles = Some(roles);
        }
        if !self.custom.is_empty() {
            let of = |(label, change): (&String, &ListChange)| {
                let now = custom.get(label).into_iter().flatten();
                let now: Vec<String> = now.map(|value| value.value.clone()).collect();
                (label.clone(), change.apply(&now))
            };
            edit.set_custom(self.custom.iter().map(of).collect());
        }
        edit
    }

    /// Those who wrote or drew a book are authors, and someone who is no longer an author did
    /// neither.
    fn people(&self, authors: Vec<String>, before: Roles) -> (Vec<String>, Roles) {
        let mut roles = before.clone();
        for (role, change) in &self.roles {
            let names = change.apply(roles.get(role).map_or(&[][..], |names| names));
            roles.insert(*role, names);
        }
        let has = |roles: &Roles, name: &String, main: bool| {
            let mut all = roles.iter();
            all.any(|(role, names)| (!main || role.is_main()) && names.contains(name))
        };
        let stays = |name: &String| has(&roles, name, true) || !has(&before, name, false);
        let mut authors: Vec<String> = authors.into_iter().filter(stays).collect();
        if let Some(change) = &self.authors {
            let left = change.apply(&authors);
            for (role, names) in &mut roles {
                let is_new = |name: &String| {
                    let asked = self.roles.get(role);
                    asked.is_some_and(|c| c.add.iter().any(|added| added.trim() == name))
                };
                if role.is_main() {
                    names.retain(|name| left.contains(name) || is_new(name));
                }
            }
            authors = left;
        }
        (authors, roles)
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
struct CustomValue {
    #[serde(skip)]
    label: String,
    value: String,
    position: i32,
    extra: Option<f64>,
}
/// Values of the columns that change, by label.
type Custom = BTreeMap<String, Vec<CustomValue>>;

/// What a book had, or has, among what changes.
#[derive(Default, Serialize, Deserialize)]
struct State {
    values: Values,
    custom: Custom,
    /// Kept with the number of the series, which a book has even without a series.
    series_index: Option<f64>,
    title_sort: Option<String>,
    author_sort: Option<String>,
    /// Only for what there was before.
    #[serde(default)]
    origins: BTreeMap<Field, Option<Provenance>>,
    /// Rows of `book_doubts`.
    #[serde(default)]
    doubts: Value,
}

async fn state(db: &mut PgConnection, book: Uuid, labels: &[String]) -> sqlx::Result<State> {
    let values = current(&mut *db, book).await?;
    let mut custom = Custom::new();
    if !labels.is_empty() {
        let rows: Vec<CustomValue> = sqlx::query_as(
            "SELECT c.label, v.value, v.position, v.extra FROM custom_column_values v \
             JOIN custom_columns c ON c.id = v.column_id \
             WHERE v.book_id = $1 AND c.label = ANY($2) ORDER BY v.position",
        )
        .bind(book)
        .bind(labels)
        .fetch_all(&mut *db)
        .await?;
        for mut row in rows {
            // What is read back from an edit has no label in its rows.
            let label = std::mem::take(&mut row.label);
            custom.entry(label).or_default().push(row);
        }
    }
    let (series_index, title_sort, author_sort) = sqlx::query_as(
        "SELECT series_index::float8, title_sort, author_sort FROM books WHERE id = $1",
    )
    .bind(book)
    .fetch_one(db)
    .await?;
    Ok(State {
        values,
        custom,
        series_index,
        title_sort,
        author_sort,
        ..State::default()
    })
}

/// These two only make sense together.
const PEOPLE: [Field; 2] = [Field::Authors, Field::Roles];

/// Changes the book at this place of the request. Returns whether it has other values, which
/// are kept with the former ones.
pub async fn change(
    db: &mut PgConnection,
    library: Uuid,
    (book, place): (Uuid, usize),
    change: &Together,
    edit: Uuid,
) -> Result<bool, AppError> {
    let labels: Vec<String> = change.custom.keys().cloned().collect();
    let mut before = state(&mut *db, book, &labels).await?;
    let mut known = origins(&mut *db, book).await?;
    let doubts: Value = sqlx::query_scalar(
        "SELECT COALESCE(jsonb_agg(to_jsonb(d)), '[]') FROM book_doubts d WHERE book_id = $1",
    )
    .bind(book)
    .fetch_one(&mut *db)
    .await?;

    let own = change.of(place, &before.values, &before.custom);
    edit_by_person(&mut *db, library, book, &own).await?;

    let mut after = state(&mut *db, book, &labels).await?;
    let mut fields: Vec<Field> = Field::ALL
        .into_iter()
        .filter(|field| before.values.get(field) != after.values.get(field))
        .collect();
    let same_custom = before.custom == after.custom;
    // Nobody knew it, but now someone said so.
    let is_told = own.empties_date()
        && !fields.contains(&Field::Pubdate)
        && known.get(&Field::Pubdate).map(|p| p.origin) != Some(Origin::Person);
    fields.extend(is_told.then_some(Field::Pubdate));
    if fields.is_empty() && same_custom && before.series_index == after.series_index {
        return Ok(false);
    }
    if PEOPLE.iter().any(|field| fields.contains(field)) {
        fields.retain(|field| !PEOPLE.contains(field));
        fields.extend(PEOPLE);
    }
    for values in [&mut before.values, &mut after.values] {
        values.retain(|field, _| fields.contains(field));
    }
    before.origins = fields
        .iter()
        .map(|field| (*field, known.remove(field)))
        .collect();
    before.doubts = doubts;
    sqlx::query("UPDATE books SET last_modified = now() WHERE id = $1")
        .bind(book)
        .execute(&mut *db)
        .await?;
    sqlx::query(
        "INSERT INTO book_edit_values (edit_id, book_id, before, after) VALUES ($1, $2, $3, $4)",
    )
    .bind(edit)
    .bind(book)
    .bind(Json(before))
    .bind(Json(after))
    .execute(db)
    .await?;
    Ok(true)
}

/// Gives a book its former values back, except those that someone changed since. Returns
/// whether some were.
pub async fn put_back(
    db: &mut PgConnection,
    library: Uuid,
    book: Uuid,
    edit: Uuid,
) -> Result<bool, AppError> {
    let kept: Option<(Json<State>, Json<State>)> = sqlx::query_as(
        "DELETE FROM book_edit_values WHERE edit_id = $1 AND book_id = $2 RETURNING before, after",
    )
    .bind(edit)
    .bind(book)
    .fetch_optional(&mut *db)
    .await?;
    let Some((Json(before), Json(after))) = kept else {
        return Ok(false);
    };
    let labels: HashSet<&String> = before.custom.keys().chain(after.custom.keys()).collect();
    let labels: Vec<String> = labels.into_iter().cloned().collect();
    let now = state(&mut *db, book, &labels).await?;
    let mut fields: Vec<Field> = before.origins.keys().copied().collect();
    let is_same = |field: &Field| now.values.get(field) == after.values.get(field);
    fields.retain(|field| is_same(field) && *field != Field::Title);
    if PEOPLE.iter().any(|field| !fields.contains(field)) {
        fields.retain(|field| !PEOPLE.contains(field));
    }

    let mut own = BookEdit::default();
    for field in &fields {
        fill(
            &mut own,
            *field,
            before.values.get(field).unwrap_or(&Value::Null),
        );
    }
    let same_number = now.series_index == after.series_index;
    let had_number = before.series_index != after.series_index;
    if fields.contains(&Field::Series) || (had_number && same_number) {
        own.series_index = before.series_index;
    }
    let changes_own = !own.fields().is_empty();
    if changes_own {
        edit::apply(&mut *db, library, book, &own).await?;
    }
    // They can come from Calibre, and not from the title and the authors.
    for (is_ours, column, sort, same) in [
        (
            fields.contains(&Field::Languages) || fields.contains(&Field::Series),
            "title_sort",
            &before.title_sort,
            now.title_sort == after.title_sort,
        ),
        (
            fields.contains(&Field::Authors),
            "author_sort",
            &before.author_sort,
            now.author_sort == after.author_sort,
        ),
    ] {
        if is_ours && same {
            let sql = format!("UPDATE books SET {column} = $2 WHERE id = $1");
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(book)
                .bind(sort)
                .execute(&mut *db)
                .await?;
        }
    }
    let mut changes_custom = false;
    for label in labels {
        if now.custom.get(&label) != after.custom.get(&label) {
            continue;
        }
        changes_custom = true;
        sqlx::query(
            "DELETE FROM custom_column_values v USING custom_columns c \
             WHERE c.id = v.column_id AND c.library_id = $1 AND c.label = $2 AND v.book_id = $3",
        )
        .bind(library)
        .bind(&label)
        .bind(book)
        .execute(&mut *db)
        .await?;
        let rows = before.custom.get(&label).cloned().unwrap_or_default();
        sqlx::query(
            "INSERT INTO custom_column_values (column_id, book_id, value, position, extra) \
             SELECT c.id, $3, r.value, r.position, r.extra FROM custom_columns c, \
             jsonb_to_recordset($4) AS r (value text, position int, extra float8) \
             WHERE c.library_id = $1 AND c.label = $2",
        )
        .bind(library)
        .bind(&label)
        .bind(book)
        .bind(Json(rows))
        .execute(&mut *db)
        .await?;
    }
    for field in &fields {
        let origin = before.origins.get(field).and_then(Option::as_ref);
        put_origin(&mut *db, book, *field, origin).await?;
    }
    if !changes_own && !changes_custom {
        return Ok(false);
    }
    // What was doubtful is so again.
    let names: Vec<&str> = fields.iter().map(|field| field.name()).collect();
    sqlx::query(
        "INSERT INTO book_doubts SELECT d.* FROM jsonb_populate_recordset(NULL::book_doubts, $1) d \
         WHERE d.field = ANY($2) OR $3 ON CONFLICT DO NOTHING",
    )
    .bind(&before.doubts)
    .bind(names)
    // Another type forgets all of them.
    .bind(fields.contains(&Field::Type))
    .execute(&mut *db)
    .await?;
    sqlx::query("UPDATE books SET last_modified = now() WHERE id = $1")
        .bind(book)
        .execute(db)
        .await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(change: Value) -> Together {
        serde_json::from_value(change).unwrap()
    }
    fn people(change: Value) -> (Vec<String>, Value) {
        let roles = json!({ "writer": ["Ann"], "artist": ["Bob"], "translator": ["Tim"] });
        let authors = ["Ann", "Bob", "Cid"].map(String::from).to_vec();
        let (authors, roles) =
            asked(change).people(authors, serde_json::from_value(roles).unwrap());
        (authors, json!(roles))
    }

    #[test]
    fn people_and_authors_stay_together() {
        // Someone who no longer drew it is no longer an author.
        let (authors, _) = people(json!({ "roles": { "artist": { "replace": ["Zoé"] } } }));
        assert_eq!(authors, ["Ann", "Cid"]);
        let (authors, roles) = people(json!({ "authors": { "remove": ["Ann"], "add": ["Dan"] } }));
        assert_eq!(authors, ["Bob", "Cid", "Dan"]);
        assert_eq!(roles["writer"], json!([]));
        assert_eq!(roles["translator"], json!(["Tim"]));
    }

    #[test]
    fn nothing_is_emptied_by_accident() {
        for change in [
            json!({ "series": " " }),
            json!({ "tags": { "replace": ["", " "] } }),
            json!({ "roles": { "writer": { "replace": [] } } }),
            json!({ "custom": { "read": { "replace": [] } } }),
            json!({ "empty": ["title"] }),
        ] {
            let refused = asked(change).check().err().unwrap();
            assert_eq!(refused.describe()["code"], "value_needed");
        }
        for change in [json!({}), json!({ "tags": {}, "custom": { "a": {} } })] {
            let refused = asked(change).check().err().unwrap();
            assert_eq!(refused.describe()["code"], "nothing_to_change");
        }
        let change = asked(json!({ "empty": ["series", "tags", "writer", "#read"] }));
        let fields = change.check().ok().unwrap().fields();
        assert_eq!(fields, ["roles", "series", "tags", "#read"]);
    }
}
