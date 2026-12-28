//! Recognises issues of newspapers and magazines, and completes their records.
//!
//! [`clues`] gathers what a document says of itself, [`reading`] reads it, and [`decide`]
//! chooses. The catalogues are only asked about publications that the library lacks.

pub mod clues;
pub mod decide;
pub mod reading;
#[cfg(test)]
mod tests;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::complete::decide::{Case, Decision, Field};
use crate::issues::PERIODICAL;
use crate::kind::Kind;
use crate::settings::Settings;
use crate::sources::periodicals::{self as catalogues, Catalogue, Publication, Wanted};
use crate::sources::Pace;
pub use clues::Clues;
use decide::{Found, Known, Match, Nature, Sibling};

/// What a new document is.
pub enum Seen {
    Issue(Clues, Vec<Known>, Option<Match>),
    Maybe(Clues),
    Book,
}

/// Looks at a document whose type is not sure, or that is an issue.
pub async fn look(
    pool: &PgPool,
    library: Uuid,
    book: Uuid,
    kind: Kind,
    mut clues: Clues,
) -> sqlx::Result<Seen> {
    if kind.is_periodical() {
        // What someone wrote is right.
        let told: Option<String> = sqlx::query_scalar(
            "SELECT s.name FROM books b JOIN series s ON s.id = b.series_id \
             LEFT JOIN book_origins o ON o.book_id = b.id AND o.field = 'series' \
             WHERE b.id = $1 AND (o.confirmed OR COALESCE(o.origin, 'person') = 'person')",
        )
        .bind(book)
        .fetch_optional(pool)
        .await?;
        clues.declared.publication = told.or(clues.declared.publication);
    }
    let known = known(pool, library, book).await?;
    let attached = decide::attach(&clues, &known);
    let has_isbn: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM books WHERE id = $1 AND isbn <> '') OR EXISTS \
         (SELECT FROM book_formats WHERE book_id = $1 AND isbns->'candidates' <> '[]')",
    )
    .bind(book)
    .fetch_one(pool)
    .await?;
    let nature = match kind.is_periodical() {
        true => Nature::Issue,
        false => decide::nature(&clues, attached.as_ref(), has_isbn),
    };
    Ok(match nature {
        Nature::Issue => Seen::Issue(clues, known, attached),
        Nature::Maybe => Seen::Maybe(clues),
        Nature::Book => Seen::Book,
    })
}

/// The publications of a library. That of this document only counts if others have it,
/// or once it has its ISSN: there is then nothing to ask.
async fn known(pool: &PgPool, library: Uuid, book: Uuid) -> sqlx::Result<Vec<Known>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT s.id, s.name, s.frequency, s.issn, s.other_issns, \
         bool_or(b.id <> $2) AS has_others, mode() WITHIN GROUP (ORDER BY b.kind) AS kind, \
         COALESCE(array_agg(DISTINCT b.issue_edition) \
           FILTER (WHERE b.issue_edition IS NOT NULL), '{{}}') AS editions \
         FROM series s JOIN books b ON b.series_id = s.id \
         WHERE s.library_id = $1 AND (b.id <> $2 OR s.issn IS NOT NULL) \
         AND b.deleted_at IS NULL AND {PERIODICAL} \
         GROUP BY s.id ORDER BY count(*) DESC, s.name"
    )))
    .bind(library)
    .bind(book)
    .fetch_all(pool)
    .await
}

/// Finds the publication: in the library, and only then in the catalogues.
pub async fn identify<'a>(
    pool: &PgPool,
    pace: &Pace,
    settings: &Settings,
    clues: &Clues,
    (known, attached): (&'a [Known], Option<Match>),
    language: Option<&str>,
) -> Result<Found<'a>, crate::error::AppError> {
    if let Some(attached) = attached {
        let known = &known[attached.place];
        let mut found = Found {
            known: Some(known),
            edition: attached.edition,
            ..Found::default()
        };
        // What the other issues say of it.
        let (publisher, language) = common(pool, known.id).await?;
        found.answer.found.push(Publication {
            name: known.name.clone(),
            publisher,
            language: language.as_deref().and_then(crate::languages::code),
            ..Publication::default()
        });
        return Ok(found);
    }
    let catalogues = Catalogue::all(settings).await?;
    let wanted = Wanted {
        issns: &clues.issns,
        name: clues.publication().unwrap_or_default(),
        language: language.and_then(crate::languages::code),
        year: clues.year(),
    };
    Ok(Found {
        answer: catalogues::find(pool, pace, &catalogues, &wanted).await,
        ..Found::default()
    })
}

/// The publisher and the language of the latest issues that have them.
async fn common(pool: &PgPool, series: Uuid) -> sqlx::Result<(Option<String>, Option<String>)> {
    sqlx::query_as(
        "SELECT (SELECT p.name FROM books b JOIN publishers p ON p.id = b.publisher_id \
            WHERE b.series_id = $1 AND b.deleted_at IS NULL \
            ORDER BY b.pubdate DESC NULLS LAST, b.id LIMIT 1), \
         (SELECT l.code FROM books b JOIN book_languages bl ON bl.book_id = b.id \
            JOIN languages l ON l.id = bl.language_id \
            WHERE b.series_id = $1 AND b.deleted_at IS NULL \
            ORDER BY b.pubdate DESC NULLS LAST, b.id, bl.position LIMIT 1)",
    )
    .bind(series)
    .fetch_one(pool)
    .await
}

/// The other issues of the publication, or of the one that has this name.
async fn siblings(
    db: &mut PgConnection,
    library: Uuid,
    book: Uuid,
    name: &str,
) -> sqlx::Result<Vec<Sibling>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT b.id, b.title, b.issue_number AS number, b.issue_edition AS edition, \
         issue_date(b.pubdate, b.date_precision) AS date \
         FROM books b JOIN series s ON s.id = b.series_id \
         WHERE s.library_id = $1 AND b.id <> $2 AND s.name = $3 AND b.deleted_at IS NULL \
         AND {PERIODICAL} ORDER BY b.added_at, b.id"
    )))
    .bind(library)
    .bind(book)
    .bind(name)
    .fetch_all(db)
    .await
}

/// What to write in an issue.
pub async fn decide(
    db: &mut PgConnection,
    (library, book, kind): (Uuid, Uuid, Kind),
    case: &Case,
    clues: &Clues,
    found: &Found<'_>,
) -> sqlx::Result<Decision> {
    let own = case
        .current
        .get(&Field::Series)
        .filter(|_| !case.is_open(Field::Series));
    let own = own.and_then(|series| series["name"].as_str());
    let catalogued = found.answer.found.first().map(|p| &*p.name);
    let name = own.or(found.known.map(|k| &*k.name)).or(catalogued);
    let name = name.or(clues.publication()).unwrap_or_default();
    let siblings = siblings(db, library, book, name).await?;
    Ok(decide::decide(case, kind, clues, found, &siblings))
}

/// Keeps with a publication what the catalogues say of it, where nobody said otherwise.
pub async fn remember(
    db: &mut PgConnection,
    book: Uuid,
    publication: &Publication,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE series s SET issn = $2, other_issns = $3 FROM books b \
         WHERE b.id = $1 AND s.id = b.series_id AND s.issn IS NULL",
    )
    .bind(book)
    .bind(&publication.issn)
    .bind(&publication.others)
    .execute(db)
    .await?;
    Ok(())
}
