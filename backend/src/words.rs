//! Search by words, in the database.

use sqlx::{PgConnection, PgPool};

use crate::error::AppError;

/// Books matching `$4` (and `$5`, the same as a LIKE pattern), best first: part
/// of the title, authors or series, even misspelt; then words of the whole
/// description; then words of the content, within one passage. Small words may
/// be missing, but books that have them all come first. `$6` lists
/// the languages in use.
///
/// Only the first 10,000 passages are ranked in each language. This keeps the
/// search fast for words found nearly everywhere, where ranks mean little.
pub const MATCHES: &str = "\
    WITH languages AS MATERIALIZED ( \
      SELECT language, search_query(language, $4) AS whole, \
             search_query_main(language, $4) AS query \
      FROM unnest($6::text[]) AS language \
    ), hits AS ( \
      SELECT s.book_id, 20 + word_similarity(search_fold(lower($4)), s.names) AS score \
      FROM book_search s \
      WHERE s.names LIKE search_fold(lower($5)) OR search_fold(lower($4)) <% s.names \
      UNION ALL \
      SELECT s.book_id, 10 + ts_rank(s.tsv, l.query) + (s.tsv @@ l.whole)::int \
      FROM languages l JOIN book_search s ON s.tsv @@ l.query AND s.language = l.language \
      UNION ALL \
      SELECT p.book_id, max(ts_rank(p.tsv, l.query) + (p.tsv @@ l.whole)::int) \
      FROM languages l CROSS JOIN LATERAL ( \
        SELECT p.book_id, p.tsv FROM passages p \
        JOIN book_formats f ON f.book_id = p.book_id AND f.format = p.format \
        JOIN books b ON b.id = p.book_id \
        WHERE p.tsv @@ l.query AND f.text_language = l.language \
          AND b.library_id = $1 AND b.deleted_at IS NULL \
        LIMIT 10000 \
      ) p GROUP BY p.book_id \
    ), matches AS (SELECT book_id, max(score) AS score FROM hits GROUP BY book_id) ";

/// Share of the letters of a query that must be found in a name, by groups of
/// three. Lower finds more typing errors, and more unrelated names.
const NAME_SIMILARITY: &str = "0.5";

/// Stops searches that would keep the database busy, such as a phrase made only
/// of words found on every page.
const SEARCH_TIMEOUT: &str = "15s";

/// What to bind to `$4`, `$5` and `$6` of [`MATCHES`].
#[derive(Clone)]
pub struct Words {
    pub text: String,
    pub pattern: String,
    pub languages: Vec<String>,
}

impl Words {
    pub async fn new(pool: &PgPool, text: &str) -> Result<Self, sqlx::Error> {
        let pattern = text
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let languages = sqlx::query_scalar("SELECT search_languages()")
            .fetch_all(pool)
            .await?;
        Ok(Self {
            text: text.to_string(),
            pattern: format!("%{pattern}%"),
            languages,
        })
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

/// Tells the user when a search was stopped for taking too long.
pub fn error(e: sqlx::Error) -> AppError {
    let code = e.as_database_error().and_then(|e| e.code());
    if code.as_deref() == Some("57014") {
        AppError::BadRequest("recherche trop vaste, ajoutez un mot plus rare".to_string())
    } else {
        e.into()
    }
}
