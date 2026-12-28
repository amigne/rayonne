//! From what a source says of a book, what is worth proposing to someone.

use serde::Serialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::AppError;
use crate::kind::Kind;
use crate::languages;
use crate::names::{self, Field, Spellings};
use crate::roles::{self, Roles};
use crate::sources::{self, valid_isbn, Found, Record};

const MAX_SUMMARY_CHARS: usize = 5000;
const MAX_NAME_CHARS: usize = 200;
const MAX_AUTHORS: usize = 10;
const MAX_TAGS: usize = 10;
/// Descriptions are rarely that long; the start says what the book is about.
const MAX_DESCRIPTION_CHARS: usize = 20_000;

/// Values to choose from, under the names that `PATCH /books/{id}` takes. Those
/// without a proposal are absent.
#[derive(PartialEq, Default, Serialize)]
#[serde(default)]
pub struct Proposals {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    /// Who did what in a comic that does not tell it.
    #[serde(skip_serializing_if = "Roles::is_empty")]
    pub roles: Roles,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comments: Option<String>,
    /// Only new ones.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_index: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    publisher: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pubdate: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub isbn: Option<String>,
}

/// What is known of a book.
pub async fn record(pool: &PgPool, book_id: Uuid) -> Result<Record, AppError> {
    let query = format!(
        "SELECT b.kind, {} AS roles, b.title, {} AS isbn, b.comments AS description, \
         COALESCE((SELECT array_agg(a.name ORDER BY ba.position) FROM book_authors ba \
           JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id AND ba.main), '{{}}') AS authors, \
         (SELECT name FROM series s WHERE s.id = b.series_id) AS series, \
         CASE WHEN b.series_id IS NOT NULL THEN b.series_index::float8 END AS number, \
         (SELECT name FROM publishers p WHERE p.id = b.publisher_id) AS publisher, \
         to_char(b.pubdate AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS published, \
         COALESCE((SELECT array_agg(l.code ORDER BY bl.position) FROM book_languages bl \
           JOIN languages l ON l.id = bl.language_id WHERE bl.book_id = b.id), '{{}}') AS languages, \
         COALESCE((SELECT array_agg(t.name ORDER BY t.name) FROM book_tags bt \
           JOIN tags t ON t.id = bt.tag_id WHERE bt.book_id = b.id), '{{}}') AS tags \
         FROM books b WHERE b.id = $1",
        roles::OF_BOOK,
        crate::isbn::OF_BOOK
    );
    let mut record: Record = sqlx::query_as(sqlx::AssertSqlSafe(query))
        .bind(book_id)
        .fetch_one(pool)
        .await?;
    record.description = record
        .description
        .map(|text| text.chars().take(MAX_DESCRIPTION_CHARS).collect());
    Ok(record)
}

/// What of an answer can replace something.
#[derive(Clone, Copy, PartialEq)]
pub enum Extent {
    /// All that would change something. Unless the source has the same ISBN, it
    /// only fills in what is missing, besides the summary.
    Changes,
    /// Only what the book does not have, and more tags.
    Missing,
}

/// Keeps what can be saved, written as the library already does.
pub async fn check(
    pool: &PgPool,
    library_id: Uuid,
    record: &Record,
    found: Found,
    extent: Extent,
) -> Result<Proposals, AppError> {
    let facts = found.facts;
    let missing = extent == Extent::Missing;
    // What the record says is only questioned by a source that has the same ISBN.
    let sure = !missing && found.matched.as_ref().is_some_and(|m| m.by_isbn);
    let text = |text: Option<String>, max: usize| {
        let text = text?.trim().to_string();
        // Models may write that they do not know instead of giving nothing.
        let nothing = ["", "null", "unknown", "n/a"].contains(&text.to_lowercase().as_str());
        (!nothing && text.chars().count() <= max).then_some(text)
    };
    // Whether a value would be another one, and not just another spelling.
    let new = |name: &str, current: &Option<String>| match current {
        Some(current) => sure && sources::plain(current) != sources::plain(name),
        None => true,
    };

    let mut proposals = Proposals {
        comments: text(facts.summary, MAX_SUMMARY_CHARS).filter(|summary| {
            match &record.description {
                Some(current) => !missing && current != summary,
                None => true,
            }
        }),
        pubdate: facts
            .published
            .and_then(|date| sources::date(&date))
            .filter(|date| match &record.published {
                // A year alone does not question a whole date in this year.
                Some(current) => {
                    let known = date.trim_end_matches("-01");
                    sure && !current.starts_with(known)
                }
                None => true,
            }),
        languages: facts
            .language
            .and_then(|language| languages::code(&language))
            .filter(|code| {
                let mut current = record.languages.iter();
                let same = |c: &String| languages::code(c) == Some(*code);
                record.languages.is_empty() || sure && !current.any(same)
            })
            .map(str::to_string)
            .into_iter()
            .collect(),
        isbn: facts
            .isbn
            .filter(|_| record.isbn.is_none())
            .and_then(|isbn| valid_isbn(&isbn)),
        ..Proposals::default()
    };
    if sources::author(record).is_none() {
        let authors = match found.matched {
            Some(matched) => matched.authors,
            None => facts.authors,
        };
        let authors = authors.into_iter().map(Some);
        let authors: Vec<String> = authors.filter_map(|a| text(a, MAX_NAME_CHARS)).collect();
        if !authors.is_empty() {
            let names = authors.iter().take(MAX_AUTHORS).map(String::as_str);
            let known = Spellings::load(pool, Field::Authors, library_id, names).await?;
            for author in authors.iter().take(MAX_AUTHORS) {
                let author = known.alike(author);
                if !proposals.authors.contains(&author) {
                    proposals.authors.push(author);
                }
            }
        }
    }
    if record.kind == Kind::Comic && record.roles.is_empty() && !facts.roles.is_empty() {
        let roles = facts.roles.into_iter().map(|(role, names)| {
            let names = names.into_iter().take(MAX_AUTHORS).map(Some);
            let names = names.filter_map(|name| text(name, MAX_NAME_CHARS));
            (role, names.collect())
        });
        let roles: Vec<(_, Vec<String>)> = roles.collect();
        let names = roles.iter().flat_map(|(_, names)| names);
        let names = names.map(String::as_str);
        let known = Spellings::load(pool, Field::Authors, library_id, names).await?;
        for (role, names) in roles {
            let names: Vec<String> = names.iter().map(|name| known.alike(name)).collect();
            if !names.is_empty() {
                proposals.roles.insert(role, names);
            }
        }
    }
    let publisher = text(facts.publisher, MAX_NAME_CHARS);
    if let Some(publisher) = publisher.filter(|name| new(name, &record.publisher)) {
        let known = Spellings::load(pool, Field::Publishers, library_id, [&*publisher]).await?;
        proposals.publisher = Some(known.alike(&publisher));
    }
    let series = text(facts.series, MAX_NAME_CHARS);
    if let Some(series) = series.filter(|name| new(name, &record.series)) {
        let known = Spellings::load(pool, Field::Series, library_id, [&*series]).await?;
        proposals.series = Some(known.alike(&series));
        proposals.series_index = facts.series_number.filter(|n| *n >= 0.0);
    }
    if !facts.tags.is_empty() {
        let names = facts.tags.iter().map(|tag| tag.trim());
        let known = Spellings::load(pool, Field::Tags, library_id, names).await?;
        for tag in facts.tags {
            let tag = known.alike(tag.trim());
            let length = tag.chars().count();
            let mut present = record.tags.iter().chain(&proposals.tags);
            let present = present.any(|other| names::alike(Field::Tags, other, &tag));
            if length == 0 || length > 60 || present {
                continue;
            }
            proposals.tags.push(tag);
            if proposals.tags.len() == MAX_TAGS {
                break;
            }
        }
    }
    Ok(proposals)
}

/// What a source answered, as the interface shows it.
pub async fn answer(
    pool: &PgPool,
    library_id: Uuid,
    record: &Record,
    found: Option<Found>,
    extent: Extent,
) -> Result<Value, AppError> {
    let Some(found) = found else {
        return Ok(json!({ "matched": null, "cover": null, "proposals": {} }));
    };
    let (matched, cover) = (json!(found.matched), json!(found.cover));
    let proposals = check(pool, library_id, record, found, extent).await?;
    Ok(json!({ "matched": matched, "cover": cover, "proposals": proposals }))
}
