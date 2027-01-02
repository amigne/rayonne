//! Asks the sources about the books that wait, in the background.
//!
//! What waits is in `completions`, so that nothing is lost when the server stops. A
//! book waits for its file to be cleaned and read first: its ISBN can be there.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use serde_json::{json, Map, Value};
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::covers::{self, Better, Poor, Proposed};
use super::decide::{Case, Change, Decision, Doubt, Field, Origin, Said, Values};
use super::judge::{Question, Verdict};
use super::{
    before, current, is_empty, origins, publications, put_origin, set_pages, undo, write,
    write_cover, write_publication, Provenance,
};
use crate::ai::Model;
use crate::audit;
use crate::batches::ask_all;
use crate::discarded;
use crate::error::AppError;
use crate::import::EMBEDDED;
use crate::isbn::{self, Edition};
use crate::kind::Kind;
use crate::languages;
use crate::metadata::title_from_filename;
use crate::names::{self, Spellings};
use crate::periodicals::decide::{suspicion, Found as Publications};
use crate::periodicals::{self, clues, Clues, Seen};
use crate::proposals::{self, Extent};
use crate::settings::Settings;
use crate::sources::{self, isbn13, Found, Lookup, Pace, Record, Source};
use crate::storage::EncryptedStore;
use crate::text::value_without_nul;

const POLL: Duration = Duration::from_secs(5);
/// Books that are asked about at the same time.
const AT_ONCE: i64 = 3;
/// Minutes to wait when a source does not answer. After the last one, the others are
/// enough.
const DELAYS: [i32; 6] = [1, 5, 15, 60, 240, 720];
/// How many times a book waits for a cover that cannot be read. The rest of its record does not
/// wait longer.
const COVER_TRIES: i32 = 3;
const MAX_TEXT_CHARS: usize = 5000;
const MAX_NAME_CHARS: usize = 200;
const MAX_NAMES: usize = 10;

pub struct Completer {
    pool: PgPool,
    store: Arc<EncryptedStore>,
    settings: Arc<Settings>,
    pace: Arc<Pace>,
    /// Issues are completed one after the other: the first one of a publication tells
    /// the others what it is.
    issues: Mutex<()>,
}

#[derive(sqlx::FromRow)]
struct Job {
    book_id: Uuid,
    library_id: Uuid,
    title: String,
    kind: Kind,
    answers: String,
    /// When it was asked for. It changes when someone corrects what the sources are asked
    /// about: what is known by then is about another document.
    asked_at: String,
    tries: i32,
    /// What the other sources say was already written.
    draft: bool,
    with_ai: bool,
    /// Whether the AI can write about what no source knows.
    with_unknown: bool,
    /// Who asked for it, if someone did.
    user_id: Option<Uuid>,
}

/// The names in a value: a text, a list, a list for each role, or something that has a name.
fn texts(value: &mut Value) -> Vec<&mut String> {
    let text = |value| match value {
        &mut Value::String(ref mut text) => Some(text),
        _ => None,
    };
    match value {
        Value::Array(list) => list.iter_mut().filter_map(text).collect(),
        Value::Object(map) => {
            let mut texts = Vec::new();
            for (key, value) in map {
                match value {
                    Value::Array(list) => texts.extend(list.iter_mut().filter_map(text)),
                    value if key == "name" => texts.extend(text(value)),
                    _ => {}
                }
            }
            texts
        }
        value => text(value).into_iter().collect(),
    }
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
            issues: Mutex::new(()),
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
        match self.undo_next().await {
            Ok(false) => {}
            Ok(true) => return Ok(true),
            // Tried again later. The documents that wait go on.
            Err(e) => tracing::warn!(error = ?e, "undoing a completion"),
        }
        let mut sources = Source::all(&self.settings).await?;
        sources.retain(Source::completes);
        // Many documents can wait for a source with a limit: they are left alone until
        // it can be asked about one more.
        let mut has_room = true;
        for quota in sources.iter().filter_map(Source::quota) {
            has_room &= quota.has_room(&self.pool).await?;
        }
        // Books added alone go before those of large imports. A file that cannot be read
        // does not hold its book back forever.
        let jobs: Vec<Job> = sqlx::query_as(
            "SELECT c.book_id, b.library_id, b.title, b.kind, c.answers, \
             c.queued_at::text AS asked_at, c.tries, c.draft, \
             l.completes_with_ai AS with_ai, l.completes_unknown AS with_unknown, \
             r.started_by AS user_id \
             FROM completions c JOIN books b ON b.id = c.book_id \
             JOIN libraries l ON l.id = b.library_id \
             LEFT JOIN completion_runs r ON r.id = c.run_id \
             WHERE c.state = 'waiting' AND b.deleted_at IS NULL \
             AND (c.resume_at IS NULL OR c.resume_at <= now()) AND (NOT c.limited OR $2) \
             AND (c.queued_at < now() - interval '1 day' OR NOT EXISTS ( \
               SELECT FROM book_formats f WHERE f.book_id = b.id AND f.object_key IS NOT NULL \
               AND (f.format IN ('EPUB', 'CBZ') AND f.clean_key IS DISTINCT FROM f.object_key \
                 OR f.format IN ('EPUB', 'PDF', 'CBZ', 'CBR', 'AZW3', 'AZW', 'MOBI', 'PRC') \
                 AND f.isbn_key IS DISTINCT FROM f.object_key))) \
             ORDER BY c.run_id IS NOT NULL, c.queued_at, c.book_id LIMIT $1",
        )
        .bind(AT_ONCE)
        .bind(has_room)
        .fetch_all(&self.pool)
        .await?;
        if jobs.is_empty() {
            return Ok(false);
        }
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
             WHERE c.state = 'undoing' ORDER BY random() LIMIT 1",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some((book, library)) = next else {
            return Ok(false);
        };
        match undo(&mut tx, library, book).await {
            Ok(_) => tx.commit().await?,
            // The document changed since, and cannot be as it was: it stays as it is.
            Err(e @ (AppError::Rejected(..) | AppError::RejectedWith(..))) => {
                tx.rollback().await?;
                tracing::warn!(%book, error = ?e, "a completion cannot be undone");
                sqlx::query(
                    "UPDATE completions SET state = 'failed', ended_at = now() \
                     WHERE book_id = $1 AND state = 'undoing'",
                )
                .bind(book)
                .execute(&self.pool)
                .await?;
            }
            Err(e) => return Err(e),
        }
        Ok(true)
    }

    async fn complete(&self, job: &Job, sources: &[Source]) -> Result<(), AppError> {
        let mut suspicion = None;
        if self.can_be_issue(job).await? {
            let clues = clues::gather(&self.pool, &self.store, job.book_id).await?;
            let turn = self.issues.lock().await;
            match periodicals::look(&self.pool, job.library_id, job.book_id, job.kind, clues)
                .await?
            {
                Seen::Issue(clues, known, attached) => {
                    if self.complete_issue(job, &clues, &known, attached).await? {
                        return Ok(());
                    }
                }
                Seen::Maybe(clues) => suspicion = Some(self::suspicion(&clues)),
                Seen::Book => {}
            }
            drop(turn);
        }
        if sources.is_empty() && suspicion.is_none() {
            return self.end(job, "left").await;
        }
        let record = proposals::record(&self.pool, job.book_id).await?;
        let lookup = Lookup {
            pool: &self.pool,
            user: None,
            by_hand: false,
            pace: &self.pace,
            record: &record,
            language: "",
            extent: Extent::Missing,
        };
        let mut answers: Map<String, Value> =
            serde_json::from_str(&job.answers).unwrap_or_default();
        let (_, problem) = ask_all(sources, &lookup, &mut answers).await?;
        if problem == Some("source_limit") {
            return self.wait(job, &record, sources, answers, suspicion).await;
        }
        let last = job.tries as usize >= DELAYS.len();
        if problem.is_some() && !last {
            return self.later(job, Some(&answers)).await;
        }
        let poor = match self.poor(job).await {
            Ok(poor) => poor,
            Err(_) if job.tries < COVER_TRIES => return self.later(job, Some(&answers)).await,
            Err(_) => None,
        };
        let failed = answers.values().any(|answer| answer["error"].is_string());
        let mut answers = Answers::read(&record, sources, &answers);
        answers.suspicion = suspicion;
        answers.is_asked = !sources.is_empty();
        let unanswered = problem.is_some() || failed;
        self.save(job, &record, sources, answers, unanswered, poor)
            .await
    }

    /// Looks at the cover of a book. See [`covers::poor`].
    async fn poor(&self, job: &Job) -> Result<Option<Poor>, AppError> {
        let poor = covers::poor(&self.pool, &self.store, job.book_id).await;
        if let Err(e) = &poor {
            tracing::warn!(book = %job.book_id, error = ?e, "a cover cannot be read");
        }
        poor
    }

    /// Whether a document is an issue, or a book whose type nobody told.
    async fn can_be_issue(&self, job: &Job) -> Result<bool, AppError> {
        if job.kind != Kind::Book {
            return Ok(job.kind.is_periodical());
        }
        let mut connection = self.pool.acquire().await?;
        let origins = origins(&mut connection, job.book_id).await?;
        let told = origins.get(&Field::Type);
        Ok(!told.is_some_and(|o| o.confirmed || o.origin == Origin::Person))
    }

    /// Returns false if it is a book after all, of a collection that has an ISSN.
    async fn complete_issue(
        &self,
        job: &Job,
        clues: &Clues,
        known: &[periodicals::decide::Known],
        attached: Option<periodicals::decide::Match>,
    ) -> Result<bool, AppError> {
        let record = proposals::record(&self.pool, job.book_id).await?;
        let language = record.languages.first().map(String::as_str);
        let found = periodicals::identify(
            &self.pool,
            &self.pace,
            &self.settings,
            clues,
            (known, attached),
            language,
        )
        .await?;
        if found.answer.failed && (job.tries as usize) < DELAYS.len() {
            self.later(job, None).await?;
            return Ok(true);
        }
        let poor = match self.poor(job).await {
            Ok(poor) => poor,
            Err(_) if job.tries < COVER_TRIES => {
                self.later(job, None).await?;
                return Ok(true);
            }
            Err(_) => None,
        };
        let is_collection = found.answer.found.iter().any(|p| p.is_collection);
        if is_collection && job.kind == Kind::Book {
            return Ok(false);
        }
        let answers = Answers {
            issue: Some((clues, &found)),
            ..Answers::default()
        };
        self.save(job, &record, &[], answers, false, poor).await?;
        Ok(true)
    }

    /// A source with a limit cannot be asked more for now, and it can take days. What the
    /// others say is written in the meantime.
    async fn wait(
        &self,
        job: &Job,
        record: &Record,
        sources: &[Source],
        answers: Map<String, Value>,
        suspicion: Option<Doubt>,
    ) -> Result<(), AppError> {
        let known: Map<String, Value> = serde_json::from_str(&job.answers).unwrap_or_default();
        let is_news = answers != known;
        sqlx::query(
            "UPDATE completions SET limited = true, answers = $2 \
             WHERE book_id = $1 AND state = 'waiting' AND queued_at = $3::timestamptz",
        )
        .bind(job.book_id)
        .bind(Value::Object(answers.clone()).to_string())
        .bind(&job.asked_at)
        .execute(&self.pool)
        .await?;
        let mut said = Answers::read(record, sources, &answers);
        if !is_news || said.said.is_empty() {
            return Ok(());
        }
        said.is_draft = true;
        said.suspicion = suspicion;
        // It is looked at again in the end.
        let poor = self.poor(job).await.unwrap_or_default();
        self.save(job, record, sources, said, true, poor).await
    }

    async fn save(
        &self,
        job: &Job,
        asked: &Record,
        sources: &[Source],
        mut answers: Answers<'_>,
        unanswered: bool,
        poor: Option<Poor>,
    ) -> Result<(), AppError> {
        for said in &mut answers.said {
            self.spell(job.library_id, &mut said.values).await?;
        }
        // Not while the book is locked: it takes a while.
        let mut connection = self.pool.acquire().await?;
        let mut case = case(&mut connection, job, answers.said.clone(), unanswered).await?;
        case.about = answers.issue.map(|(clues, _)| clues.about.clone());
        // It is asked once, when all is known.
        let decision = match answers.is_draft {
            true => None,
            false => Some(decide(&mut connection, job, &case, &answers).await?),
        };
        // The AI can take minutes.
        drop(connection);
        let verdict = match &decision {
            Some(decision) => self.judge(job, &case, decision).await?,
            None => None,
        };
        let better = match &poor {
            Some(_) => {
                let proposed = case.decide().covers;
                covers::better(&self.pool, &self.store, &self.pace, sources, &proposed).await?
            }
            None => None,
        };
        let cover = (poor.as_ref(), better.as_ref());
        let is_used = self
            .write(job, asked, answers, unanswered, verdict, cover)
            .await;
        if let Some(better) = better.filter(|_| !matches!(is_used, Ok(true))) {
            // Removed from storage by the server, which knows which files its exports need.
            discarded::unused(&self.pool, &[&*better.key]).await?;
        }
        is_used.map(drop)
    }

    /// Returns whether the new cover is used.
    async fn write(
        &self,
        job: &Job,
        asked: &Record,
        answers: Answers<'_>,
        unanswered: bool,
        verdict: Option<Verdict>,
        (poor, better): (Option<&Poor>, Option<&Better>),
    ) -> Result<bool, AppError> {
        let mut tx = self.pool.begin().await?;
        // As every change of a book does, so that they come one after the other.
        let isbn: Option<Option<String>> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM books b WHERE b.id = $1 AND b.deleted_at IS NULL FOR NO KEY UPDATE",
            isbn::OF_BOOK
        )))
        .bind(job.book_id)
        .fetch_optional(&mut *tx)
        .await?;
        let waits: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM completions WHERE book_id = $1 AND state = 'waiting' \
             AND queued_at = $2::timestamptz)",
        )
        .bind(job.book_id)
        .bind(&job.asked_at)
        .fetch_one(&mut *tx)
        .await?;
        let Some(isbn) = isbn.filter(|_| waits) else {
            return Ok(false);
        };
        if isbn != asked.isbn.clone().filter(|isbn| !isbn.is_empty()) {
            // Someone corrected it: these answers are about another book.
            sqlx::query("UPDATE completions SET answers = '{}', verdict = NULL WHERE book_id = $1")
                .bind(job.book_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(false);
        }
        let mut case = self::case(&mut tx, job, answers.said.clone(), unanswered).await?;
        case.about = answers.issue.map(|(clues, _)| clues.about.clone());
        let mut decision = decide(&mut tx, job, &case, &answers).await?;
        if let Some(verdict) = &verdict {
            verdict.apply(&case, &mut decision);
        }
        if answers.is_draft {
            // It may be the one that knows it.
            decision.doubts.retain(|doubt| doubt.field != Field::Record);
        }
        set_pages(&mut tx, job.book_id, &answers.pages).await?;
        let before = drafted(&mut tx, job).await?;
        let mut taken_back = Vec::new();
        let with_roles = decision.changes.iter().find(|c| c.field == Field::Roles);
        let with_roles = with_roles.map(|c| (c.sources.clone(), c.origin));
        for (field, (value, origin)) in before {
            if decision.changes.iter().any(|change| change.field == field) {
                continue;
            }
            // The roles bring the authors.
            let roles = with_roles.clone().filter(|_| field == Field::Authors);
            if roles.is_none() {
                taken_back.push((field, origin));
            }
            let (sources, origin) = roles.unwrap_or((Vec::new(), Origin::File));
            decision.changes.push(Change {
                field,
                value: value.unwrap_or_default(),
                sources,
                origin,
            });
        }
        let known = publications(&mut tx, job.library_id).await?;
        let mut fields = write(&mut tx, job.library_id, job.book_id, &decision).await?;
        if let Some((_, found)) = answers.issue.filter(|(_, found)| found.known.is_none()) {
            if let [publication] = &found.answer.found[..] {
                periodicals::remember(&mut tx, job.book_id, publication).await?;
            }
            write_publication(&mut tx, job.book_id, &known).await?;
        }
        for (field, origin) in taken_back {
            put_origin(&mut tx, job.book_id, field, origin.as_ref()).await?;
        }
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
            "UPDATE completions SET changed = changed AND draft OR $2, draft = $3, \
             limited = $3, resume_at = NULL, state = CASE WHEN $3 THEN state ELSE 'done' END, \
             answers = CASE WHEN $3 THEN answers ELSE '{}' END, \
             ended_at = CASE WHEN $3 THEN NULL ELSE now() END WHERE book_id = $1",
        )
        .bind(job.book_id)
        .bind(!fields.is_empty())
        .bind(answers.is_draft)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        if !fields.is_empty() {
            let names: Vec<&str> = fields.iter().map(|field| field.name()).collect();
            let details = json!({ "fields": names, "to_check": decision.doubts.len() });
            let entry = audit::automatic(
                &self.pool,
                "book.complete",
                job.library_id,
                (job.book_id, &job.title),
                details,
            );
            // The book is saved: an error would delete its new cover.
            if let Err(e) = entry.await {
                tracing::error!(error = %e, "audit entry not written");
            }
        }
        Ok(is_used)
    }

    /// What the AI says of a book: what it already said, or an answer to what the fixed
    /// rules leave open. Without one, these rules are enough.
    async fn judge(
        &self,
        job: &Job,
        case: &Case,
        decision: &Decision,
    ) -> Result<Option<Verdict>, AppError> {
        if !job.with_ai {
            return Ok(None);
        }
        let known: Option<Option<Json<Verdict>>> =
            sqlx::query_scalar("SELECT verdict FROM completions WHERE book_id = $1")
                .bind(job.book_id)
                .fetch_optional(&self.pool)
                .await?;
        if let Some(Json(verdict)) = known.flatten() {
            // Sources know it since: this is another question.
            if !verdict.is_alone() || case.said.is_empty() {
                return Ok(Some(verdict).filter(|v| job.with_unknown || !v.is_alone()));
            }
        }
        let question = Question::of(case, decision);
        let alone = || Question::alone(case, decision).filter(|_| job.with_unknown);
        let Some(question) = question.or_else(alone) else {
            return Ok(None);
        };
        let Some(model) = Model::resolve(&self.settings).await? else {
            return Ok(None);
        };
        let who = (job.library_id, job.user_id);
        let (verdict, usage) = match question.ask(&self.pool, &model, who, case).await {
            Ok(answer) => answer,
            // It would say the same: it is not asked, and paid, again.
            Err(AppError::Rejected("ai_failed" | "ai_refused", _)) => Default::default(),
            Err(e @ AppError::Rejected(..)) => {
                // Also when the limit is reached: the book does not wait for the next month.
                tracing::info!(book = %job.book_id, error = ?e, "completing without the AI");
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        sqlx::query(
            "UPDATE completions SET verdict = $2, model = $3, input_tokens = $4, \
             output_tokens = $5 WHERE book_id = $1 AND queued_at = $6::timestamptz",
        )
        .bind(job.book_id)
        .bind(Json(&verdict))
        .bind(&model.name)
        .bind(usage.input)
        .bind(usage.output)
        .bind(&job.asked_at)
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
            let mut texts = texts(value);
            let asked = texts.iter().map(|text| text.as_str());
            let known = Spellings::load(&self.pool, field, library, asked).await?;
            for text in &mut texts {
                **text = known.same(text);
            }
        }
        Ok(())
    }

    async fn end(&self, job: &Job, state: &str) -> Result<(), AppError> {
        sqlx::query(
            "UPDATE completions SET state = $2, answers = '{}', ended_at = now() \
             WHERE book_id = $1 AND state = 'waiting' AND queued_at = $3::timestamptz",
        )
        .bind(job.book_id)
        .bind(state)
        .bind(&job.asked_at)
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
            "UPDATE completions SET tries = tries + 1, limited = false, answers = COALESCE($2, answers), \
             resume_at = now() + make_interval(mins => $3) \
             WHERE book_id = $1 AND state = 'waiting' AND queued_at = $4::timestamptz",
        )
        .bind(job.book_id)
        .bind(answers.map(|answers| Value::Object(answers.clone()).to_string()))
        .bind(delay)
        .bind(&job.asked_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// What to write in a book, before the AI says anything.
async fn decide(
    db: &mut PgConnection,
    job: &Job,
    case: &Case,
    answers: &Answers<'_>,
) -> Result<Decision, AppError> {
    if let Some((clues, found)) = answers.issue {
        let what = (job.library_id, job.book_id, job.kind);
        return Ok(periodicals::decide(db, what, case, clues, found).await?);
    }
    let mut decision = match answers.is_asked {
        true => case.decide(),
        false => Decision::default(),
    };
    decision.doubts.extend(answers.suspicion.clone());
    Ok(decision)
}

/// What the sources say of a book.
#[derive(Default)]
struct Answers<'a> {
    said: Vec<Said>,
    /// Its page in each of them.
    pages: Vec<(String, String)>,
    /// One of them has to be asked later.
    is_draft: bool,
    /// Whether there are sources.
    is_asked: bool,
    /// It can be an issue.
    suspicion: Option<Doubt>,
    /// What an issue says of itself, and its publication.
    issue: Option<(&'a Clues, &'a Publications<'a>)>,
}

impl Answers<'_> {
    fn read(record: &Record, sources: &[Source], answers: &Map<String, Value>) -> Self {
        let (mut said, mut pages) = (Vec::new(), Vec::new());
        for source in sources {
            let mut found = answers.get(source.id()).cloned().unwrap_or_default();
            value_without_nul(&mut found);
            // Those that failed or were not asked have no such form.
            let found: Option<Found> = serde_json::from_value(found).unwrap_or_default();
            let Some(found) = found else {
                continue;
            };
            let page = found.matched.as_ref().and_then(|m| m.url.clone());
            pages.extend(page.map(|page| (source.id().to_string(), page)));
            said.extend(read(source.id(), record, found));
        }
        Self {
            said,
            pages,
            is_asked: true,
            ..Self::default()
        }
    }
}

/// What a value was before a draft, and where it came from.
type Drafted = BTreeMap<Field, (Option<Value>, Option<Provenance>)>;

/// The fields that a draft wrote, unless someone changed or confirmed them since.
async fn drafted(db: &mut PgConnection, job: &Job) -> Result<Drafted, AppError> {
    if !job.draft {
        return Ok(Drafted::new());
    }
    let before = before(&mut *db, job.book_id).await?;
    let origins = origins(&mut *db, job.book_id).await?;
    let is_ours = |field: &Field| {
        let origin = origins.get(field);
        origin.is_some_and(|o| {
            !o.confirmed && matches!(o.origin, Origin::Source | Origin::Ai | Origin::AiAlone)
        })
    };
    let values = before
        .values
        .into_iter()
        .filter(|(field, _)| is_ours(field));
    Ok(values
        .map(|(field, value)| {
            let origin = before.origins.get(&field).cloned().flatten();
            (
                field,
                (Some(value).filter(|value| !value.is_null()), origin),
            )
        })
        .collect())
}

/// All that is known of a book. What a draft wrote does not count: the decision is made
/// again with all the answers.
async fn case(
    db: &mut PgConnection,
    job: &Job,
    said: Vec<Said>,
    unanswered: bool,
) -> Result<Case, AppError> {
    let book = job.book_id;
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
    let mut origins = origins(&mut *db, book).await?;
    let mut current = current(&mut *db, book).await?;
    for (field, (value, origin)) in drafted(&mut *db, job).await? {
        match value {
            Some(value) => current.insert(field, value),
            None => current.remove(&field),
        };
        match origin {
            Some(origin) => origins.insert(field, origin),
            None => origins.remove(&field),
        };
    }
    // It says nothing of the subject.
    if let Some(Value::Array(tags)) = current.get_mut(&Field::Tags) {
        tags.retain(|tag| tag != EMBEDDED);
    }
    current.retain(|_, value| !is_empty(value));
    let (title_built, named): (bool, Option<bool>) =
        sqlx::query_as("SELECT title_built, title_is_file_name FROM books WHERE id = $1")
            .bind(book)
            .fetch_one(&mut *db)
            .await?;
    // Without a word about it, the name of a file tells.
    let is_from_file = origins
        .get(&Field::Title)
        .is_some_and(|title| title.origin == Origin::File);
    let title_is_file_name = is_from_file
        && match named {
            Some(named) => named,
            None => {
                let files: Vec<String> =
                    sqlx::query_scalar("SELECT original_name FROM book_formats WHERE book_id = $1")
                        .bind(book)
                        .fetch_all(&mut *db)
                        .await?;
                let title = current.get(&Field::Title).and_then(Value::as_str);
                files
                    .iter()
                    // `original_name` has no extension.
                    .any(|name| title == Some(&*title_from_filename(&format!("{name}.x"))))
            }
        };
    let origins = origins
        .into_iter()
        .map(|(f, o)| (f, (o.origin, o.confirmed)));
    Ok(Case {
        current,
        origins: origins.collect(),
        said,
        candidates,
        unanswered,
        title_built,
        title_is_file_name,
        about: None,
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
