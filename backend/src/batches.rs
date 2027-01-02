//! Asks for metadata about many books, in the background.
//!
//! What sources find is kept until someone reviews it: a book is never changed
//! here. Batches take turns, so that a large one does not hold the others back.

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use serde_json::{json, Map, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::ai::Usage;
use crate::error::AppError;
use crate::proposals::{self, Extent, Proposals};
use crate::settings::Settings;
use crate::sources::{Found, Lookup, Pace, Record, Source};
use crate::text::value_without_nul;

const POLL: Duration = Duration::from_secs(5);
/// Books that are asked about at the same time.
const AT_ONCE: i64 = 3;
/// A source that is not available is asked this many times about a book.
const MAX_TRIES: i32 = 5;

pub struct Batches {
    pool: PgPool,
    settings: Arc<Settings>,
    pace: Arc<Pace>,
}

#[derive(sqlx::FromRow)]
struct Batch {
    id: Uuid,
    library_id: Uuid,
    started_by: Option<Uuid>,
    sources: Vec<String>,
    language: String,
}

/// A book, and what its batch has gathered so far.
pub struct Gathered {
    pub book: Uuid,
    pub answers: Map<String, Value>,
}

struct Outcome {
    gathered: Gathered,
    usage: Vec<Usage>,
    /// Why a source has to be asked again later.
    problem: Option<&'static str>,
}

impl Batches {
    pub fn new(pool: PgPool, settings: Arc<Settings>, pace: Arc<Pace>) -> Self {
        Self {
            pool,
            settings,
            pace,
        }
    }

    /// Runs for as long as the process.
    pub async fn run(self) {
        loop {
            match self.next().await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => tracing::warn!(error = ?e, "asking about many books"),
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Asks about a few books. Returns false if none can be asked about now.
    pub async fn next(&self) -> Result<bool, AppError> {
        let batch: Option<Batch> = sqlx::query_as(
            "UPDATE batches SET worked_at = clock_timestamp() WHERE id = ( \
               SELECT id FROM batches b WHERE (resume_at IS NULL OR resume_at <= now()) \
               AND EXISTS (SELECT FROM batch_books q JOIN books ON books.id = q.book_id \
                 WHERE q.batch_id = b.id AND q.state = 'waiting' AND books.deleted_at IS NULL) \
               ORDER BY worked_at NULLS FIRST, created_at LIMIT 1) \
             RETURNING id, library_id, started_by, sources, language",
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some(batch) = batch else {
            return Ok(false);
        };

        let mut sources = Source::all(&self.settings).await?;
        sources.retain(|s| s.can_be_kept() && batch.sources.iter().any(|id| id == s.id()));
        if sources.len() < batch.sources.len() {
            // The administrator may set it up again. Until then, it can be stopped.
            self.wait(&batch, "source_not_configured").await?;
            return Ok(true);
        }

        let books: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT q.book_id, q.answers FROM batch_books q JOIN books b ON b.id = q.book_id \
             WHERE q.batch_id = $1 AND q.state = 'waiting' AND b.deleted_at IS NULL \
             ORDER BY q.limited, q.position LIMIT $2",
        )
        .bind(batch.id)
        .bind(AT_ONCE)
        .fetch_all(&self.pool)
        .await?;
        let books = books.into_iter().map(|(book, answers)| Gathered {
            book,
            answers: serde_json::from_str(&answers).unwrap_or_default(),
        });
        let outcomes = join_all(books.map(|book| self.try_to_ask(&batch, &sources, book))).await;

        let mut problem = None;
        for outcome in outcomes {
            // A limit holds back fewer books than the other problems.
            problem = match problem {
                None | Some("source_limit") => outcome.problem.or(problem),
                other => other,
            };
            let book = outcome.gathered.book;
            if let Err(e) = self.save(&batch, outcome).await {
                tracing::warn!(%book, error = ?e, "keeping what was found about a book");
                self.count_try(&batch, book).await?;
                problem = Some("source_busy");
            }
        }
        match problem {
            // The others are asked about the next books in the meantime.
            Some("source_limit") if self.has_new(&batch).await? => {}
            Some(problem) => self.wait(&batch, problem).await?,
            None => {
                sqlx::query(
                    "UPDATE batches SET problem = NULL, resume_at = NULL, failures = 0 \
                     WHERE id = $1 AND failures > 0",
                )
                .bind(batch.id)
                .execute(&self.pool)
                .await?;
            }
        }
        Ok(true)
    }

    /// Whether some of its books do not wait for a source with a limit.
    async fn has_new(&self, batch: &Batch) -> sqlx::Result<bool> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM batch_books q JOIN books b ON b.id = q.book_id \
             WHERE q.batch_id = $1 AND q.state = 'waiting' AND NOT q.limited \
             AND b.deleted_at IS NULL)",
        )
        .bind(batch.id)
        .fetch_one(&self.pool)
        .await
    }

    /// Leaves a batch alone for a while, longer each time.
    async fn wait(&self, batch: &Batch, problem: &str) -> Result<(), AppError> {
        tracing::warn!(batch = %batch.id, problem, "a batch has to wait");
        sqlx::query(
            "UPDATE batches SET problem = $2, failures = failures + 1, \
             resume_at = now() + make_interval(secs => LEAST(300, 10 * 2 ^ LEAST(failures, 10))) \
             WHERE id = $1",
        )
        .bind(batch.id)
        .bind(problem)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Asks about a book. A failure of the server counts as one of a source: it is tried again
    /// later, and not for ever.
    async fn try_to_ask(
        &self,
        batch: &Batch,
        sources: &[Source],
        mut gathered: Gathered,
    ) -> Outcome {
        let (usage, problem) = match self.ask(batch, sources, &mut gathered).await {
            Ok(asked) => asked,
            Err(e) => {
                tracing::warn!(book = %gathered.book, error = ?e, "asking about a book");
                (Vec::new(), Some("source_busy"))
            }
        };
        Outcome {
            gathered,
            usage,
            problem,
        }
    }

    /// Counts a try that nothing could be kept of.
    async fn count_try(&self, batch: &Batch, book: Uuid) -> sqlx::Result<()> {
        sqlx::query(
            "UPDATE batch_books SET tries = tries + 1, \
             state = CASE WHEN tries + 1 >= $3 THEN 'failed' ELSE state END \
             WHERE book_id = $1 AND batch_id = $2 AND state = 'waiting'",
        )
        .bind(book)
        .bind(batch.id)
        .bind(MAX_TRIES)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Asks the sources that have not answered yet about a book. Returns what was used, and why
    /// a source has to be asked again later.
    async fn ask(
        &self,
        batch: &Batch,
        sources: &[Source],
        gathered: &mut Gathered,
    ) -> Result<(Vec<Usage>, Option<&'static str>), AppError> {
        let record = proposals::record(&self.pool, gathered.book).await?;
        let lookup = Lookup {
            pool: &self.pool,
            user: batch.started_by,
            by_hand: false,
            pace: &self.pace,
            record: &record,
            language: &batch.language,
            extent: Extent::Missing,
        };
        ask_all(sources, &lookup, &mut gathered.answers).await
    }

    async fn save(&self, batch: &Batch, outcome: Outcome) -> Result<(), AppError> {
        let Outcome {
            gathered: Gathered {
                book, mut answers, ..
            },
            usage,
            problem,
        } = outcome;
        let mut tx = self.pool.begin().await?;
        // The book and then its batch, as everywhere.
        sqlx::query("SELECT FROM batch_books WHERE book_id = $1 FOR UPDATE")
            .bind(book)
            .execute(&mut *tx)
            .await?;
        // Paid for, even if the batch was stopped in the meantime.
        for usage in usage {
            sqlx::query(
                "UPDATE batches SET answers = answers + 1, \
                 input_tokens = input_tokens + $2, output_tokens = output_tokens + $3 \
                 WHERE id = $1",
            )
            .bind(batch.id)
            .bind(usage.input)
            .bind(usage.output)
            .execute(&mut *tx)
            .await?;
        }

        // A wrong key is not the fault of the book.
        let counts = problem.is_some_and(|code| code.ends_with("_busy"));
        let tries: Option<i32> = sqlx::query_scalar(
            "UPDATE batch_books SET tries = tries + $3, limited = $4 \
             WHERE book_id = $1 AND batch_id = $2 AND state = 'waiting' RETURNING tries",
        )
        .bind(book)
        .bind(batch.id)
        .bind(i32::from(counts))
        .bind(problem == Some("source_limit"))
        .fetch_optional(&mut *tx)
        .await?;
        let Some(tries) = tries else {
            tx.commit().await?;
            return Ok(());
        };

        let mut state = "waiting";
        if let (Some(problem), true) = (problem, tries >= MAX_TRIES) {
            for source in &batch.sources {
                let error = || json!({ "error": problem });
                answers.entry(source.clone()).or_insert_with(error);
            }
        }
        if batch.sources.iter().all(|s| answers.contains_key(s)) {
            let failed = |answer: &Value| answer["error"].is_string();
            state = if answers.values().all(failed) {
                "failed"
            } else if self.has_something(batch, book, &answers).await? {
                "ready"
            } else {
                "nothing"
            };
        }
        if state == "nothing" {
            sqlx::query("DELETE FROM batch_books WHERE book_id = $1")
                .bind(book)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE batches SET nothing = nothing + 1 WHERE id = $1")
                .bind(batch.id)
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query("UPDATE batch_books SET state = $2, answers = $3 WHERE book_id = $1")
                .bind(book)
                .bind(state)
                .bind(Value::Object(answers).to_string())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Whether there is something for someone to review.
    async fn has_something(
        &self,
        batch: &Batch,
        book: Uuid,
        answers: &Map<String, Value>,
    ) -> Result<bool, AppError> {
        let record = proposals::record(&self.pool, book).await?;
        let covered: bool = sqlx::query_scalar("SELECT has_cover FROM books WHERE id = $1")
            .bind(book)
            .fetch_one(&self.pool)
            .await?;
        let none = json!(Proposals::default());
        for answer in review(&self.pool, batch.library_id, &record, covered, answers)
            .await?
            .values()
        {
            let proposes = answer["proposals"].is_object() && answer["proposals"] != none;
            if proposes || answer["cover"].is_string() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Takes a book out of its batch, which then no longer counts it.
pub async fn forget(db: &mut PgConnection, book: Uuid) -> sqlx::Result<()> {
    sqlx::query(
        "WITH gone AS (DELETE FROM batch_books WHERE book_id = $1 RETURNING batch_id) \
         UPDATE batches b SET books = b.books - 1 FROM gone WHERE b.id = gone.batch_id",
    )
    .bind(book)
    .execute(db)
    .await?;
    Ok(())
}

/// Asks the sources that have not answered yet, and adds what they say to `answers`.
/// Returns what was used, and why a source has to be asked again later.
pub async fn ask_all(
    sources: &[Source],
    lookup: &Lookup<'_>,
    answers: &mut Map<String, Value>,
) -> Result<(Vec<Usage>, Option<&'static str>), AppError> {
    let left = sources
        .iter()
        .filter(|source| !answers.contains_key(source.id()));
    let (last, left): (Vec<_>, Vec<_>) = left.partition(|source| source.is_last());
    // Libraries of other languages are only asked when nobody knows the book.
    let (first, others): (Vec<_>, Vec<_>) = left
        .into_iter()
        .partition(|s| s.is_first_for(lookup.record));
    let (mut usage, mut problem) = (Vec::new(), None);
    let mut new = find_all(first, lookup).await;
    let failed = |answer: &Result<_, _>| matches!(answer, Err(AppError::Rejected(code, _)) if is_passing(code));
    let known = answers.values().any(|a| a["matched"].is_object())
        || new.iter().any(|(_, answer)| {
            let found = answer.as_ref().ok().and_then(Option::as_ref);
            found.is_some_and(|found: &Found| found.matched.is_some())
        });
    if known {
        for source in others {
            let skipped = json!({ "skipped": true });
            answers.insert(source.id().to_string(), skipped);
        }
    } else if !new.iter().any(|(_, answer)| failed(answer)) {
        new.extend(find_all(others, lookup).await);
    }
    if !last.is_empty() {
        let found = new
            .iter()
            .filter_map(|(_, answer)| answer.as_ref().ok()?.as_ref());
        let kept: Vec<Found> = answers
            .values()
            .filter_map(|answer| serde_json::from_value(answer.clone()).ok())
            .collect();
        let record = lookup.record.with_hints(kept.iter().chain(found));
        let lookup = Lookup {
            record: &record,
            ..*lookup
        };
        let is_partial = new.iter().any(|(_, answer)| failed(answer));
        let mut said = find_all(last, &lookup).await;
        // It is asked again once the others can help it.
        said.retain(|(_, answer)| !(is_partial && matches!(answer, Ok(None))));
        new.extend(said);
    }
    for (source, answer) in new {
        let answer = match answer {
            Ok(found) => {
                let used = found.as_ref().map(|found| found.usage);
                usage.extend(used.filter(|_| source == "ai"));
                json!(found)
            }
            Err(AppError::Rejected(code, _)) if is_passing(code) => {
                problem = Some(code);
                continue;
            }
            Err(AppError::Rejected(code, _)) => json!({ "error": code }),
            Err(e) => return Err(e),
        };
        answers.insert(source, answer);
    }
    Ok((usage, problem))
}

/// Whether the source can answer later. Otherwise, it has failed for good.
fn is_passing(code: &str) -> bool {
    matches!(
        code,
        "source_busy" | "source_key" | "source_limit" | "ai_busy" | "ai_key" | "ai_limit"
    )
}

async fn find_all(
    sources: Vec<&Source>,
    lookup: &Lookup<'_>,
) -> Vec<(String, Result<Option<Found>, AppError>)> {
    let asked = sources.into_iter();
    join_all(
        asked.map(|source| async move { (source.id().to_string(), source.find(lookup).await) }),
    )
    .await
}

/// What the sources found, compared with the book and the library as they are
/// now: other books may have been reviewed, and names merged, in the meantime.
pub async fn review(
    pool: &PgPool,
    library: Uuid,
    record: &Record,
    has_cover: bool,
    answers: &Map<String, Value>,
) -> Result<Map<String, Value>, AppError> {
    let mut out = Map::new();
    for (source, answer) in answers {
        if answer["skipped"] == true {
            continue;
        }
        let answer = if answer["error"].is_string() {
            answer.clone()
        } else {
            let mut answer = answer.clone();
            value_without_nul(&mut answer);
            let found: Option<Found> = serde_json::from_value(answer)
                .map_err(|e| AppError::Internal(format!("kept answer: {e}")))?;
            let found = found.map(|found| Found {
                cover: found.cover.filter(|_| !has_cover),
                ..found
            });
            proposals::answer(pool, library, record, found, Extent::Missing).await?
        };
        out.insert(source.clone(), answer);
    }
    Ok(out)
}
