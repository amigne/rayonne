//! Search by words, in the database.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::postgres::PgArguments;
use sqlx::{Arguments, PgConnection, PgPool, Postgres, QueryBuilder};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

use unicode_normalization::UnicodeNormalization;

use crate::auth::share::Who;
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
const LONGEST_SEARCH: Duration = Duration::from_secs(15);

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
        // As in the texts, whatever the keyboard.
        let text: String = text.nfc().collect();
        Ok(Self {
            pattern: containing(&text),
            text,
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

/// Searches that run at the same time, for everybody and for one person. Each keeps one of the
/// connections to the database, which other requests need too.
const MAX_SEARCHES: usize = 6;
const MAX_SEARCHES_OF_PERSON: usize = 2;
/// Far more than anybody types.
const MAX_QUERY_CHARS: usize = 1000;

type Searches = (Arc<Semaphore>, HashMap<Who, Arc<Semaphore>>);
static SEARCHES: Mutex<Option<Searches>> = Mutex::new(None);

/// The right to run one search.
pub struct Turn {
    _places: [OwnedSemaphorePermit; 2],
}

impl Turn {
    /// Waits for it, but not longer than a search can take.
    pub async fn take(person: Who) -> Result<Self, AppError> {
        Self::among(&SEARCHES, person, LONGEST_SEARCH).await
    }

    /// Waits much longer, for what follows an answer that was paid.
    pub async fn take_patiently(person: Who) -> Result<Self, AppError> {
        Self::among(&SEARCHES, person, LONGEST_SEARCH * 20).await
    }

    async fn among(
        searches: &Mutex<Option<Searches>>,
        person: Who,
        longest: Duration,
    ) -> Result<Self, AppError> {
        let (all, own) = {
            let mut searches = searches.lock().unwrap();
            let (all, own) = searches.get_or_insert_with(|| {
                let all = Arc::new(Semaphore::new(MAX_SEARCHES));
                (all, HashMap::new())
            });
            // Those that nobody uses.
            own.retain(|id, turns| *id == person || Arc::strong_count(turns) > 1);
            let new = || Arc::new(Semaphore::new(MAX_SEARCHES_OF_PERSON));
            (all.clone(), own.entry(person).or_insert_with(new).clone())
        };
        let both = async {
            // First one's own: those who wait for it do not stop the others.
            let own = own.acquire_owned().await?;
            Ok::<_, tokio::sync::AcquireError>([own, all.acquire_owned().await?])
        };
        match tokio::time::timeout(longest, both).await {
            Ok(both) => Ok(Self {
                _places: both.map_err(anyhow::Error::from)?,
            }),
            Err(_) => Err(AppError::SearchBusy),
        }
    }

    /// Searches apart: when the person leaves, PostgreSQL does not know and goes on, so that
    /// the turn only ends with the search.
    pub async fn run<T: Send + 'static>(
        self,
        search: impl Future<Output = Result<T, AppError>> + Send + 'static,
    ) -> Result<T, AppError> {
        let search = tokio::spawn(async move {
            let found = search.await;
            drop(self);
            found
        });
        let found = search.await;
        found.map_err(|e| AppError::Internal(e.to_string()))?
    }
}

/// Refuses what is too long to be looked for.
pub fn check(query: &str) -> Result<(), AppError> {
    match query.chars().nth(MAX_QUERY_CHARS) {
        Some(_) => Err(AppError::rejected(
            "search_too_long",
            "the search is too long: 1000 characters at most",
        )),
        None => Ok(()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_person_has_a_few_searches_at_a_time() {
        let searches = Mutex::new(None);
        let longest = Duration::from_millis(500);
        let take = |person| Turn::among(&searches, person, longest);
        let person = (Uuid::new_v4(), false);
        let mut turns = Vec::new();
        for _ in 0..MAX_SEARCHES_OF_PERSON {
            turns.push(take(person).await.unwrap());
        }
        assert!(matches!(take(person).await, Err(AppError::SearchBusy)));
        // Others can still search.
        drop(take((Uuid::new_v4(), false)).await.unwrap());
        // So can their programs.
        drop(take((person.0, true)).await.unwrap());

        // The person leaves, but the search goes on.
        let (end, ended) = tokio::sync::oneshot::channel::<()>();
        let search = turns.pop().unwrap().run(async {
            ended.await.ok();
            Ok(())
        });
        let left = tokio::time::timeout(Duration::from_millis(10), search).await;
        assert!(left.is_err());
        assert!(matches!(take(person).await, Err(AppError::SearchBusy)));
        end.send(()).unwrap();
        take(person).await.unwrap();
    }
}
