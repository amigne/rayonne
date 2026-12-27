//! Asks the sources about the books that wait, in the background.
//!
//! What waits is in `completions`, so that nothing is lost when the server stops. A
//! book waits for its file to be cleaned and read first: its ISBN can be there.

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use serde_json::{json, Map, Value};
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::covers::{self, Better, Poor, Proposed};
use super::decide::{Case, Decision, Field, Said, Values};
use super::judge::{Question, Verdict};
use super::{current, origins, undo, write, write_cover};
use crate::ai::Model;
use crate::audit;
use crate::batches::ask_all;
use crate::error::AppError;
use crate::isbn::{self, Edition};
use crate::kind::Kind;
use crate::languages;
use crate::names::{self, Spellings};
use crate::proposals::{self, Extent};
use crate::settings::Settings;
use crate::sources::{self, isbn13, Found, Lookup, Pace, Record, Source};
use crate::storage::EncryptedStore;

const POLL: Duration = Duration::from_secs(5);
/// Books that are asked about at the same time.
const AT_ONCE: i64 = 3;
/// Minutes to wait when a source does not answer. After the last one, the others are
/// enough.
const DELAYS: [i32; 6] = [1, 5, 15, 60, 240, 720];
const MAX_TEXT_CHARS: usize = 5000;
const MAX_NAME_CHARS: usize = 200;
const MAX_NAMES: usize = 10;

pub struct Completer {
    pool: PgPool,
    store: Arc<EncryptedStore>,
    settings: Arc<Settings>,
    pace: Arc<Pace>,
}

#[derive(sqlx::FromRow)]
struct Job {
    book_id: Uuid,
    library_id: Uuid,
    title: String,
    kind: Kind,
    answers: String,
    tries: i32,
    with_ai: bool,
    /// Who asked for it, if someone did.
    user_id: Option<Uuid>,
}

impl Completer {
    pub fn new(
        pool: PgPool,
        store: Arc<EncryptedStore>,
        settings: Arc<Settings>,
        pace: Arc<Pace>,
    ) -> Self {
        Self {
            pool,
            store,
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
                Err(e) => tracing::warn!(error = ?e, "completing books"),
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Completes a few books. Returns false if none can be now.
    pub async fn next(&self) -> Result<bool, AppError> {
        if self.undo_next().await? {
            return Ok(true);
        }
        // Books added alone go before those of large imports. A file that cannot be read
        // does not hold its book back forever.
        let jobs: Vec<Job> = sqlx::query_as(
            "SELECT c.book_id, b.library_id, b.title, b.kind, c.answers, c.tries, \
             l.completes_with_ai AS with_ai, r.started_by AS user_id \
             FROM completions c JOIN books b ON b.id = c.book_id \
             JOIN libraries l ON l.id = b.library_id \
             LEFT JOIN completion_runs r ON r.id = c.run_id \
             WHERE c.state = 'waiting' AND b.deleted_at IS NULL \
             AND (c.resume_at IS NULL OR c.resume_at <= now()) \
             AND (c.queued_at < now() - interval '1 day' OR NOT EXISTS ( \
               SELECT FROM book_formats f WHERE f.book_id = b.id AND f.object_key IS NOT NULL \
               AND (f.clean_key IS DISTINCT FROM f.object_key \
                 OR f.format IN ('EPUB', 'PDF', 'CBZ', 'CBR') \
                 AND f.isbn_key IS DISTINCT FROM f.object_key))) \
             ORDER BY c.run_id IS NOT NULL, c.queued_at, c.book_id LIMIT $1",
        )
        .bind(AT_ONCE)
        .fetch_all(&self.pool)
        .await?;
        if jobs.is_empty() {
            return Ok(false);
        }
        let mut sources = Source::all(&self.settings).await?;
        sources.retain(Source::completes);
        let done = join_all(jobs.iter().map(|job| self.complete(job, &sources))).await;
        for (job, done) in jobs.iter().zip(done) {
            if let Err(e) = done {
                // The others go on.
                tracing::warn!(book = %job.book_id, error = ?e, "completing a book");
                self.later(job, None).await?;
            }
        }
        Ok(true)
    }

    async fn undo_next(&self) -> Result<bool, AppError> {
        let mut tx = self.pool.begin().await?;
        let next: Option<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT b.id, b.library_id FROM completions c JOIN books b ON b.id = c.book_id \
             WHERE c.state = 'undoing' LIMIT 1",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some((book, library)) = next else {
            return Ok(false);
        };
        undo(&mut tx, library, book).await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn complete(&self, job: &Job, sources: &[Source]) -> Result<(), AppError> {
        if job.kind.is_periodical() || sources.is_empty() {
            return self.end(job, "left").await;
        }
        let record = proposals::record(&self.pool, job.book_id).await?;
        let lookup = Lookup {
            pool: &self.pool,
            user: None,
            pace: &self.pace,
            record: &record,
            language: "",
            extent: Extent::Missing,
        };
        let mut answers: Map<String, Value> =
            serde_json::from_str(&job.answers).unwrap_or_default();
        let (_, problem) = ask_all(sources, &lookup, &mut answers).await?;
        let last = job.tries as usize >= DELAYS.len();
        if problem.is_some() && !last {
            return self.later(job, Some(&answers)).await;
        }
        let failed = answers.values().any(|answer| answer["error"].is_string());
        let mut said = Vec::new();
        for source in sources {
            let found = answers.get(source.id()).cloned().unwrap_or_default();
            // Those that failed or were not asked have no such form.
            let found: Option<Found> = serde_json::from_value(found).unwrap_or_default();
            said.extend(found.and_then(|found| read(source.id(), &record, found)));
        }
        self.save(job, &record, sources, said, problem.is_some() || failed)
            .await
    }

    async fn save(
        &self,
        job: &Job,
        asked: &Record,
        sources: &[Source],
        mut said: Vec<Said>,
        unanswered: bool,
    ) -> Result<(), AppError> {
        for said in &mut said {
            self.spell(job.library_id, &mut said.values).await?;
        }
        // Not while the book is locked: it takes a while.
        let mut connection = self.pool.acquire().await?;
        let case = case(&mut connection, job.book_id, said.clone(), unanswered).await?;
        drop(connection);
        let verdict = self.judge(job, &case).await?;
        let poor = covers::poor(&self.pool, &self.store, job.book_id).await?;
        let better = match &poor {
            Some(_) => covers::better(&self.store, sources, &case.decide().covers).await?,
            None => None,
        };
        let cover = (poor.as_ref(), better.as_ref());
        let is_used = self
            .write(job, asked, said, unanswered, verdict, cover)
            .await;
        if let Some(better) = better.filter(|_| !matches!(is_used, Ok(true))) {
            self.store.delete(&better.key)?;
        }
        is_used.map(drop)
    }

    /// Returns whether the new cover is used.
    async fn write(
        &self,
        job: &Job,
        asked: &Record,
        said: Vec<Said>,
        unanswered: bool,
        verdict: Option<Verdict>,
        (poor, better): (Option<&Poor>, Option<&Better>),
    ) -> Result<bool, AppError> {
        let mut tx = self.pool.begin().await?;
        // As every change of a book does, so that they come one after the other.
        let isbn: Option<Option<String>> = sqlx::query_scalar(
            "SELECT NULLIF(isbn, '') FROM books \
             WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(job.book_id)
        .fetch_optional(&mut *tx)
        .await?;
        let waits: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM completions WHERE book_id = $1 AND state = 'waiting')",
        )
        .bind(job.book_id)
        .fetch_one(&mut *tx)
        .await?;
        let Some(isbn) = isbn.filter(|_| waits) else {
            return Ok(false);
        };
        if isbn != asked.isbn.clone().filter(|isbn| !isbn.is_empty()) {
            // Someone corrected it: these answers are about another book.
            sqlx::query("UPDATE completions SET answers = '{}' WHERE book_id = $1")
                .bind(job.book_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(false);
        }
        let case = self::case(&mut tx, job.book_id, said, unanswered).await?;
        let mut decision: Decision = case.decide();
        if let Some(verdict) = &verdict {
            verdict.apply(&case, &mut decision);
        }
        let mut fields = write(&mut tx, job.library_id, job.book_id, &decision).await?;
        let mut is_used = false;
        if let Some(poor) = poor {
            let origin = origins(&mut tx, job.book_id).await?.remove(&Field::Cover);
            if covers::replace(&mut tx, job.book_id, poor, better).await? {
                write_cover(&mut tx, job.book_id, origin).await?;
                fields.push(Field::Cover);
                is_used = better.is_some();
            }
        }
        sqlx::query(
            "UPDATE completions SET state = 'done', answers = '{}', resume_at = NULL, \
             ended_at = now(), changed = $2 WHERE book_id = $1",
        )
        .bind(job.book_id)
        .bind(!fields.is_empty())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        if !fields.is_empty() {
            let names: Vec<&str> = fields.iter().map(|field| field.name()).collect();
            let details = json!({ "fields": names, "to_check": decision.doubts.len() });
            audit::automatic(
                &self.pool,
                "book.complete",
                job.library_id,
                (job.book_id, &job.title),
                details,
            )
            .await?;
        }
        Ok(is_used)
    }

    /// What the AI says of a book: what it already said, or an answer to what the fixed
    /// rules leave open. Without one, these rules are enough.
    async fn judge(&self, job: &Job, case: &Case) -> Result<Option<Verdict>, AppError> {
        if !job.with_ai {
            return Ok(None);
        }
        let known: Option<Option<Json<Verdict>>> =
            sqlx::query_scalar("SELECT verdict FROM completions WHERE book_id = $1")
                .bind(job.book_id)
                .fetch_optional(&self.pool)
                .await?;
        if let Some(verdict) = known.flatten() {
            return Ok(Some(verdict.0));
        }
        let Some(question) = Question::of(case, &case.decide()) else {
            return Ok(None);
        };
        let Some(model) = Model::resolve(&self.settings).await? else {
            return Ok(None);
        };
        let who = (job.library_id, job.user_id);
        let (verdict, usage) = match question.ask(&self.pool, &model, who, case).await {
            Ok(answer) => answer,
            Err(e @ AppError::Rejected(..)) => {
                // Also when the limit is reached: the book does not wait for the next month.
                tracing::info!(book = %job.book_id, error = ?e, "completing without the AI");
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        sqlx::query(
            "UPDATE completions SET verdict = $2, model = $3, input_tokens = $4, \
             output_tokens = $5 WHERE book_id = $1",
        )
        .bind(job.book_id)
        .bind(Json(&verdict))
        .bind(&model.name)
        .bind(usage.input)
        .bind(usage.output)
        .execute(&self.pool)
        .await?;
        Ok(Some(verdict))
    }

    /// Writes names as the library does, when they are certainly the same.
    async fn spell(&self, library: Uuid, values: &mut Values) -> Result<(), AppError> {
        for (field, names) in [
            (names::Field::Authors, Field::Authors),
            (names::Field::Authors, Field::Roles),
            (names::Field::Series, Field::Series),
            (names::Field::Publishers, Field::Publisher),
            (names::Field::Tags, Field::Tags),
        ] {
            let Some(value) = values.get_mut(&names) else {
                continue;
            };
            let known = Spellings::load(&self.pool, field, library).await?;
            let spell = |value: &mut Value| {
                if let Value::String(name) = value {
                    *name = known.same(name);
                }
            };
            match value {
                Value::Array(list) => list.iter_mut().for_each(spell),
                Value::Object(map) => {
                    for (key, value) in map.iter_mut() {
                        match value {
                            Value::Array(list) => list.iter_mut().for_each(spell),
                            value if key == "name" => spell(value),
                            _ => {}
                        }
                    }
                }
                value => spell(value),
            }
        }
        Ok(())
    }

    async fn end(&self, job: &Job, state: &str) -> Result<(), AppError> {
        sqlx::query(
            "UPDATE completions SET state = $2, answers = '{}', ended_at = now() \
             WHERE book_id = $1 AND state = 'waiting'",
        )
        .bind(job.book_id)
        .bind(state)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Comes back to a book later, for the sources that did not answer.
    async fn later(&self, job: &Job, answers: Option<&Map<String, Value>>) -> Result<(), AppError> {
        let Some(delay) = DELAYS.get(job.tries as usize) else {
            return self.end(job, "failed").await;
        };
        sqlx::query(
            "UPDATE completions SET tries = tries + 1, answers = COALESCE($2, answers), \
             resume_at = now() + make_interval(mins => $3) \
             WHERE book_id = $1 AND state = 'waiting'",
        )
        .bind(job.book_id)
        .bind(answers.map(|answers| Value::Object(answers.clone()).to_string()))
        .bind(delay)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// All that is known of a book.
async fn case(
    db: &mut PgConnection,
    book: Uuid,
    said: Vec<Said>,
    unanswered: bool,
) -> Result<Case, AppError> {
    let found: Vec<Json<isbn::Found>> = sqlx::query_scalar(
        "SELECT isbns FROM book_formats WHERE book_id = $1 AND isbns IS NOT NULL",
    )
    .bind(book)
    .fetch_all(&mut *db)
    .await?;
    let mut candidates: Vec<String> = Vec::new();
    for candidate in found.into_iter().flat_map(|found| found.0.candidates) {
        if candidate.edition != Edition::Other && !candidates.contains(&candidate.isbn) {
            candidates.push(candidate.isbn);
        }
    }
    let origins = origins(&mut *db, book).await?;
    let origins = origins
        .into_iter()
        .map(|(f, o)| (f, (o.origin, o.confirmed)));
    Ok(Case {
        current: current(&mut *db, book).await?,
        origins: origins.collect(),
        said,
        candidates,
        unanswered,
    })
}

/// What a source says, in the form of a record.
fn read(source: &str, record: &Record, found: Found) -> Option<Said> {
    let cover = found.cover.as_deref().and_then(|path| path.split_once('/'));
    let cover = cover.map(|(_, id)| Proposed {
        source: source.to_string(),
        id: id.to_string(),
        is_exact: found.cover_is_exact,
    });
    let matched = found.matched?;
    let facts = found.facts;
    let text = |text: Option<String>, max: usize| {
        let text = text?.trim().to_string();
        (!text.is_empty() && text.chars().count() <= max).then_some(json!(text))
    };
    let list = |names: Vec<String>| {
        let names = names.into_iter().map(Some);
        let names = names.filter_map(|name| text(name, MAX_NAME_CHARS));
        let names: Vec<Value> = names.take(MAX_NAMES).collect();
        (!names.is_empty()).then_some(Value::Array(names))
    };
    let mut values = Values::new();
    let mut set = |field, value: Option<Value>| {
        values.extend(value.map(|value| (field, value)));
    };
    set(Field::Title, text(Some(matched.title), MAX_NAME_CHARS * 2));
    set(Field::Authors, list(matched.authors));
    if record.kind == Kind::Comic {
        let roles = facts.roles.into_iter();
        let roles: Map<String, Value> = roles
            .filter_map(|(role, names)| Some((role.name().to_string(), list(names)?)))
            .collect();
        set(
            Field::Roles,
            (!roles.is_empty()).then_some(Value::Object(roles)),
        );
    }
    let number = facts.series_number.filter(|n| *n >= 0.0);
    let series = text(facts.series, MAX_NAME_CHARS);
    set(
        Field::Series,
        series.map(|name| json!({ "name": name, "index": number })),
    );
    set(Field::Publisher, text(facts.publisher, MAX_NAME_CHARS));
    let date = facts.published.and_then(|date| sources::date(&date));
    set(Field::Pubdate, date.map(Value::from));
    let language = facts.language.as_deref().and_then(languages::code);
    set(Field::Languages, language.map(|code| json!([code])));
    let isbn = facts.isbn.as_deref().and_then(isbn13);
    set(Field::Isbn, isbn.map(Value::from));
    set(Field::Comments, text(facts.summary, MAX_TEXT_CHARS));
    set(Field::Tags, list(facts.tags));
    Some(Said {
        source: source.to_string(),
        by_isbn: matched.by_isbn,
        values,
        cover,
    })
}
