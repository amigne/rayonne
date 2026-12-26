//! Search by words, in the database.

use sqlx::postgres::PgArguments;
use sqlx::{Arguments, PgConnection, PgPool, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::error::AppError;

/// Books of the libraries `$1` matching `$2` (and `$3`, the same as a LIKE pattern), best first: part
/// of the title, authors or series, even misspelt; then words of the whole
/// description; then words of the content, within one passage. Small words may
/// be missing, but books that have them all come first. `$4` lists
/// the languages in use. Conditions are added to this query, so its names must
/// not hide tables.
///
/// Only the first 10,000 passages are ranked in each language. This keeps the
/// search fast for words found nearly everywhere, where ranks mean little.
const MATCHES: &str = "\
    WITH spoken AS MATERIALIZED ( \
      SELECT language, search_query(language, $2) AS whole, \
             search_query_main(language, $2) AS query \
      FROM unnest($4::text[]) AS language \
    ), hits AS ( \
      SELECT s.book_id, 20 + word_similarity(search_fold(lower($2)), s.names) AS score \
      FROM book_search s \
      WHERE s.names LIKE search_fold(lower($3)) OR search_fold(lower($2)) <% s.names \
      UNION ALL \
      SELECT s.book_id, 10 + ts_rank(s.tsv, l.query) + (s.tsv @@ l.whole)::int \
      FROM spoken l JOIN book_search s ON s.tsv @@ l.query AND s.language = l.language \
      UNION ALL \
      SELECT p.book_id, max(ts_rank(p.tsv, l.query) + (p.tsv @@ l.whole)::int) \
      FROM spoken l CROSS JOIN LATERAL ( \
        SELECT p.book_id, p.tsv FROM passages p \
        JOIN book_formats f ON f.book_id = p.book_id AND f.format = p.format \
        JOIN books b ON b.id = p.book_id \
        WHERE p.tsv @@ l.query AND f.text_language = l.language \
          AND b.library_id = ANY($1) AND b.deleted_at IS NULL \
        LIMIT 10000 \
      ) p GROUP BY p.book_id \
    ), matches AS (SELECT book_id, max(score) AS score FROM hits GROUP BY book_id) ";

/// Share of the letters of a query that must be found in a name, by groups of
/// three. Lower finds more typing errors, and more unrelated names.
const NAME_SIMILARITY: &str = "0.5";

/// Stops searches that would keep the database busy, such as a phrase made only
/// of words found on every page.
const SEARCH_TIMEOUT: &str = "15s";

/// A LIKE pattern for the texts that contain this one.
pub fn containing(text: &str) -> String {
    let text = text
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{text}%")
}

/// What to look for in [`MATCHES`].
#[derive(Clone)]
pub struct Words {
    pub text: String,
    pub pattern: String,
    pub languages: Vec<String>,
}

impl Words {
    pub async fn new(pool: &PgPool, text: &str) -> Result<Self, sqlx::Error> {
        let languages = sqlx::query_scalar("SELECT search_languages()")
            .fetch_all(pool)
            .await?;
        Ok(Self {
            text: text.to_string(),
            pattern: containing(text),
            languages,
        })
    }

    /// Starts a query on `matches`, to which conditions can be added.
    pub fn select(
        &self,
        libraries: &[Uuid],
        select: &str,
    ) -> Result<QueryBuilder<Postgres>, sqlx::Error> {
        let mut values = PgArguments::default();
        values.add(libraries).map_err(sqlx::Error::Encode)?;
        for text in [&self.text, &self.pattern] {
            values.add(text).map_err(sqlx::Error::Encode)?;
        }
        values.add(&self.languages).map_err(sqlx::Error::Encode)?;
        Ok(QueryBuilder::with_arguments(
            format!("{MATCHES} {select}"),
            values,
        ))
    }
}

/// Prepares a transaction for a search.
pub async fn set_limits(db: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT set_config('pg_trgm.word_similarity_threshold', $1, true), \
         set_config('statement_timeout', $2, true)",
    )
    .bind(NAME_SIMILARITY)
    .bind(SEARCH_TIMEOUT)
    .execute(db)
    .await?;
    Ok(())
}

/// Tells the user when a search was stopped for taking too long, or when a date
/// of the filters is not one.
pub fn error(e: sqlx::Error) -> AppError {
    let code = e.as_database_error().and_then(|e| e.code());
    match code.as_deref() {
        Some("57014") => AppError::rejected(
            "search_too_wide",
            "the search takes too long: add a rarer word",
        ),
        Some("22007" | "22008") => AppError::rejected("date_invalid", "not a date"),
        _ => e.into(),
    }
}
