//! Cleans the files of all books in the background, one at a time.
//!
//! A file waits as long as `book_formats.clean_key` is not its `object_key`: new and
//! replaced files are found that way, and nothing is lost when the server stops. Those that
//! people ask for are in `cleaning_files`, whether they were looked at before or not.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::log::{self, Code, Decision, Log};
use super::{Hidden, Kept, Outcome, Reason};
use crate::apart::{self, Task};
use crate::content::{Builder, Content};
use crate::discarded;
use crate::error::AppError;
use crate::import::{self, Embedded};
use crate::metadata;
use crate::routes::trash::left_in_trash;
use crate::storage::EncryptedStore;

const POLL: Duration = Duration::from_secs(10);
/// How long to leave files alone after a problem that is not theirs.
const RETRY: Duration = Duration::from_secs(600);
/// A file that stops the program is left alone after that.
const MAX_TRIES: i16 = 3;
/// Result of a file that storage could not give.
const UNAVAILABLE: &str = "unavailable";
/// Originals that wait to be removed. More could fill the disk.
const MAX_WAITING: i64 = 5 << 30;
/// How deep EPUB files can be inside each other, and how many can come from one file with all their
/// bytes: a file could be made to give others without end.
const MAX_DEPTH: i16 = 30;
const MAX_FAMILY: i64 = 500;
const MAX_FAMILY_BYTES: i64 = 5 << 30;

pub struct Cleaner {
    pool: PgPool,
    store: Arc<EncryptedStore>,
    /// Objects that storage could not give, or replace, or that could not be cleaned for now.
    unavailable: Vec<String>,
    /// The last ones of these, which wait even if someone asked for them.
    postponed: Vec<String>,
    /// Whether what people asked for comes next, or the files that wait by themselves.
    asked_next: bool,
}

#[derive(sqlx::FromRow)]
struct Job {
    book_id: Uuid,
    format: String,
    object_key: String,
    clean_tries: i16,
    /// Someone asked for it, and can stop it.
    asked: bool,
    /// Nothing changes: only what would be done is written.
    simulation: bool,
    /// When they did.
    started_at: Option<i64>,
}

/// What became of an EPUB file inside another one.
struct Taken {
    code: Code,
    /// The book that it is now.
    book: Option<Uuid>,
    title: Option<String>,
}

/// What an EPUB file inside another one is for the library.
enum Look {
    /// It was there already, or it has to stay where it is.
    Done(Taken),
    New {
        file: Content,
        sha: String,
        name: String,
        format: &'static str,
        meta: Box<metadata::ExtractedMeta>,
    },
}

/// What a simulation has already found, which would be in the library.
#[derive(Default)]
struct Foreseen {
    /// The title of each file, by its SHA-256.
    books: HashMap<String, String>,
    bytes: i64,
    /// For the files that are deeper.
    decisions: Vec<Decision>,
}

/// Why nothing more is done for now.
enum Problem {
    /// The book went to the trash or to another library: its file is to be looked at again.
    Moved,
    /// Of the storage, of the database or of the system.
    Other(anyhow::Error),
}

impl From<AppError> for Problem {
    fn from(error: AppError) -> Self {
        Self::Other(anyhow::anyhow!("{error:?}"))
    }
}

impl From<sqlx::Error> for Problem {
    fn from(error: sqlx::Error) -> Self {
        Self::Other(error.into())
    }
}

impl Cleaner {
    pub fn new(pool: PgPool, store: Arc<EncryptedStore>) -> Self {
        Self {
            pool,
            store,
            unavailable: Vec::new(),
            postponed: Vec::new(),
            asked_next: false,
        }
    }

    /// Runs for as long as the server.
    pub async fn run(mut self) {
        let mut retry = tokio::time::Instant::now() + RETRY;
        loop {
            match self.next().await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => tracing::error!(error = %format!("{e:#}"), "cleaning files"),
            }
            tokio::time::sleep(POLL).await;
            if tokio::time::Instant::now() > retry {
                self.unavailable.clear();
                self.postponed.clear();
                retry = tokio::time::Instant::now() + RETRY;
            }
        }
    }

    /// Cleans one file. Returns false if there is none.
    pub async fn next(&mut self) -> Result<bool> {
        let waiting: i64 =
            sqlx::query_scalar("SELECT COALESCE(sum(size), 0)::bigint FROM discarded_files")
                .fetch_one(&self.pool)
                .await?;
        if waiting > MAX_WAITING {
            return Ok(false);
        }
        let Some(job) = self.job().await? else {
            return Ok(false);
        };
        let format = match job.format.as_str() {
            "EPUB" => "EPUB",
            "CBZ" => "CBZ",
            _ => {
                let reason = Reason::Format.code();
                self.record(&job, reason, None, &Log::default()).await?;
                return Ok(true);
            }
        };
        if job.clean_tries >= MAX_TRIES {
            tracing::warn!(book = %job.book_id, format = job.format, "file left as it is");
            self.record(&job, "interrupted", None, &Log::default())
                .await?;
            return Ok(true);
        }
        self.tries(&job, job.clean_tries + 1).await?;

        let (store, key) = (self.store.clone(), job.object_key.clone());
        let data = match tokio::task::spawn_blocking(move || store.whole(&key)).await? {
            Ok(data) => data,
            Err(e) => return self.later(&job, e).await,
        };
        let holder: Option<(Uuid, bool, Option<Uuid>, i16)> = sqlx::query_as(
            "SELECT b.library_id, b.deleted_at IS NOT NULL, f.embedded_root, f.embedded_depth \
             FROM books b JOIN book_formats f ON f.book_id = b.id \
             WHERE b.id = $1 AND f.format = $2",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .fetch_optional(&self.pool)
        .await?;
        let Some((library, in_trash, root, depth)) = holder else {
            return Ok(true);
        };
        let from = Embedded {
            holder: job.book_id,
            root: root.unwrap_or(job.book_id),
            depth: depth + 1,
        };
        let mut kept = Kept {
            all: in_trash,
            ..Default::default()
        };
        let mut foreseen = Foreseen::default();
        let mut taken: BTreeMap<usize, Taken> = BTreeMap::new();
        // Those of the first pass: the last one may say nothing of them.
        let mut first: Vec<Hidden> = Vec::new();
        // Again without those that could not be taken out: they stay in the file.
        let (outcome, log, taken_out) = loop {
            let (outcome, mut log, hidden) = match apart::clean(format, &data, kept.clone()).await {
                Ok(done) => done,
                Err(error) => {
                    // Not the fault of the file, or not only: it waits, and this counts as a try.
                    tracing::warn!(book = %job.book_id, ?error, "the file cannot be cleaned for now");
                    self.postponed.push(job.object_key.clone());
                    self.unavailable.push(job.object_key);
                    return Ok(true);
                }
            };
            let is_new = matches!(outcome, Outcome::Cleaned(_));
            if matches!(outcome, Outcome::Left(_)) {
                // The file stays as it is, and the books that it gave are in the library.
                let given = first.iter().filter_map(|one| {
                    let done = taken.get(&one.index).filter(|done| done.is_found())?;
                    Some(done.as_kept().decision(one))
                });
                log.put_first(given.collect());
                break (outcome, log, None);
            }
            let known = kept.some.len();
            for one in &hidden {
                if taken.contains_key(&one.index) || !(one.stays || is_new) {
                    continue;
                }
                // Nothing is added any more once it is stopped.
                if self.was_stopped(&job).await? {
                    return Ok(true);
                }
                let done = match in_trash {
                    true => Ok(Taken::left(Code::EpubInTrash)),
                    false if taken.len() >= super::MAX_HIDDEN => Ok(Taken::left(Code::EpubLimit)),
                    false if job.simulation => {
                        self.foresee(library, &from, &data, one, &mut foreseen)
                            .await
                    }
                    false => self.take_out(library, &from, &data, one).await,
                };
                let done = match done {
                    Ok(done) => done,
                    Err(Problem::Moved) => {
                        self.tries(&job, job.clean_tries).await?;
                        return Ok(true);
                    }
                    Err(Problem::Other(e)) => return self.later(&job, e).await,
                };
                if !done.is_found() && !one.stays {
                    kept.some.push(one.index);
                }
                taken.insert(one.index, done);
            }
            if kept.some.len() > known {
                if first.is_empty() {
                    first = hidden;
                }
                continue;
            }
            let decisions = hidden.iter().filter_map(|one| {
                let done = taken.get(&one.index)?;
                Some(done.decision(one))
            });
            let mut decisions: Vec<Decision> = decisions.collect();
            decisions.append(&mut foreseen.decisions);
            log.put_first(decisions);
            let leaves = is_new && hidden.iter().any(|one| !one.stays);
            break (outcome, log, leaves.then_some(library));
        };
        match outcome {
            Outcome::Cleaned(new) if job.simulation => {
                let saved = data.len() as i64 - new.len() as i64;
                self.simulated(&job, "cleaned", None, &log, saved).await?;
            }
            Outcome::Cleaned(new) => {
                self.replace(&job, &data, new, &log, taken_out).await?;
            }
            Outcome::Unchanged => self.record(&job, "unchanged", None, &log).await?,
            Outcome::Left(reason) => {
                let detail = match &reason {
                    Reason::Refused(difference, file) => {
                        let file = file.replace('\0', "");
                        Some(json!({ "difference": difference, "file": file }))
                    }
                    _ => None,
                };
                self.record(&job, reason.code(), detail, &log).await?;
            }
        }
        if in_trash && !job.simulation {
            // Restored meanwhile: the books that it holds can be taken out now.
            sqlx::query(
                "UPDATE book_formats f SET clean_key = NULL, clean_tries = 0 FROM books b \
                 WHERE b.id = f.book_id AND b.id = $1 AND f.format = $2 \
                 AND b.deleted_at IS NULL AND f.clean_log @> $3",
            )
            .bind(job.book_id)
            .bind(&job.format)
            .bind(left_in_trash())
            .execute(&self.pool)
            .await?;
        }
        Ok(true)
    }

    /// Says what would become of an EPUB file that is inside another one, and of those in it.
    async fn foresee(
        &self,
        library: Uuid,
        from: &Embedded,
        data: &[u8],
        one: &Hidden,
        foreseen: &mut Foreseen,
    ) -> Result<Taken, Problem> {
        let mut first = None;
        let mut waiting = Vec::new();
        match self.look(library, from, data, one, foreseen).await? {
            Look::Done(taken) => return Ok(taken),
            Look::New {
                file, sha, meta, ..
            } => {
                foreseen.bytes += file.len() as i64;
                foreseen.books.insert(sha, meta.title.clone());
                let file = aside(file).await?;
                waiting.push((file, one.name.clone(), from.depth + 1));
                first.replace(Taken::new(one, None, meta.title));
            }
        }
        while let Some((file, path, depth)) = waiting.pop() {
            let from = Embedded { depth, ..*from };
            let kept = Kept {
                just_look: true,
                ..Default::default()
            };
            let (outcome, _, hidden) = apart::clean("EPUB", &file[..], kept).await?;
            if matches!(outcome, Outcome::Left(_)) {
                continue;
            }
            for mut one in hidden {
                let taken = match self.look(library, &from, &file, &one, foreseen).await? {
                    Look::Done(taken) => taken,
                    Look::New {
                        file, sha, meta, ..
                    } => {
                        foreseen.bytes += file.len() as i64;
                        foreseen.books.insert(sha, meta.title.clone());
                        let file = aside(file).await?;
                        waiting.push((file, format!("{path} > {}", one.name), depth + 1));
                        Taken::new(&one, None, meta.title)
                    }
                };
                one.name = format!("{path} > {}", one.name);
                let mut decision = taken.decision(&one);
                // This file does not get smaller by that.
                (decision.before, decision.after) = (None, None);
                foreseen.decisions.push(decision);
            }
        }
        Ok(first.expect("a new book"))
    }

    /// Makes a book of an EPUB file that is inside another one, unless the library has it.
    async fn take_out(
        &self,
        library: Uuid,
        from: &Embedded,
        data: &[u8],
        one: &Hidden,
    ) -> Result<Taken, Problem> {
        let nothing = Foreseen::default();
        let look = self.look(library, from, data, one, &nothing).await?;
        let (file, name, format, meta) = match look {
            Look::Done(taken) => return Ok(taken),
            Look::New {
                file,
                name,
                format,
                meta,
                ..
            } => (file, name, format, meta),
        };
        let stem = name.rsplit_once('.').map_or(&*name, |(stem, _)| stem);
        let given = Default::default();
        let added = import::create_book_from_upload(
            &self.pool,
            &self.store,
            Err(*from),
            library,
            &meta,
            format,
            stem,
            &file,
            &given,
        );
        let book = match added.await {
            Ok(book) => book,
            Err(AppError::Rejected("book_not_found", _)) => return Err(Problem::Moved),
            Err(e) => return Err(e.into()),
        };
        tracing::info!(from = %from.holder, %book, "a book was inside another one");
        Ok(Taken::new(one, Some(book), meta.title))
    }

    /// Reads an EPUB file that is inside another one, and looks for it in the library.
    async fn look(
        &self,
        library: Uuid,
        from: &Embedded,
        data: &[u8],
        one: &Hidden,
        foreseen: &Foreseen,
    ) -> Result<Look, Problem> {
        let left = |code| Ok(Look::Done(Taken::left(code)));
        let file = match apart::read(Task::Hidden(one.index), data).await {
            Ok(file) => Content::from(file),
            Err(AppError::Rejected(..)) => return left(Code::EpubUnreadable),
            Err(e) => return Err(e.into()),
        };
        let content = file.clone();
        let sha = tokio::task::spawn_blocking(move || hex::encode(Sha256::digest(&content[..])));
        let sha = sha.await.map_err(|e| Problem::Other(e.into()))?;
        let known: Option<(Uuid, String, bool)> = sqlx::query_as(
            "SELECT b.id, b.title, b.deleted_at IS NOT NULL FROM book_formats f JOIN books b ON b.id = f.book_id \
             WHERE b.library_id = $1 AND $2 IN (f.sha256, f.original_sha256) \
             ORDER BY b.deleted_at NULLS FIRST LIMIT 1",
        )
        .bind(library)
        .bind(&sha)
        .fetch_optional(&self.pool)
        .await?;
        let known = match known {
            // It can be emptied: this may be the only one left.
            Some((book, title, true)) if !foreseen.books.contains_key(&sha) => {
                return Ok(Look::Done(Taken {
                    code: Code::EpubKnownTrash,
                    book: Some(book),
                    title: Some(title),
                }));
            }
            known => known.filter(|(.., in_trash)| !in_trash),
        };
        let (book, title) = known.map(|(book, title, _)| (book, title)).unzip();
        if let Some(title) = title.or_else(|| foreseen.books.get(&sha).cloned()) {
            let code = match one.stays {
                true => Code::EpubKnownKept,
                false => Code::EpubKnown,
            };
            return Ok(Look::Done(Taken {
                code,
                book,
                title: Some(title),
            }));
        }
        let (files, bytes): (i64, i64) = sqlx::query_as(
            "SELECT count(*), COALESCE(sum(COALESCE(original_size, file_size)), 0)::bigint \
             FROM book_formats WHERE embedded_root = $1",
        )
        .bind(from.root)
        .fetch_one(&self.pool)
        .await?;
        let files = files + foreseen.books.len() as i64;
        let bytes = bytes + foreseen.bytes + file.len() as i64;
        if from.depth > MAX_DEPTH || files >= MAX_FAMILY || bytes > MAX_FAMILY_BYTES {
            return left(Code::EpubLimit);
        }
        let name = one.name.rsplit('/').next().unwrap_or(&one.name);
        let name = log::short(name);
        let (format, meta) = match metadata::inspect("EPUB", &name, file.clone()).await {
            Ok(read) => read,
            Err(AppError::Rejected(..)) => return left(Code::EpubUnreadable),
            Err(e) => return Err(e.into()),
        };
        Ok(Look::New {
            file,
            sha,
            name,
            format,
            meta: Box::new(meta),
        })
    }

    /// Writes what a cleaning would do.
    async fn simulated(
        &self,
        job: &Job,
        result: &str,
        detail: Option<Value>,
        log: &Log,
        saved: i64,
    ) -> Result<()> {
        // Someone can have given it up in the meantime.
        sqlx::query(
            "UPDATE cleaning_files SET result = $3, detail = $4, log = $5, saved = $6, \
             looked_at = now(), number = nextval('clean_numbers') \
             WHERE book_id = $1 AND format = $2 AND result IS NULL AND EXISTS ( \
               SELECT FROM cleanings c WHERE c.library_id = cleaning_files.library_id \
               AND c.simulation AND (extract(epoch FROM c.started_at) * 1000000)::int8 = $7)",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(result)
        .bind(detail)
        .bind(Json(log))
        .bind(saved)
        .bind(job.started_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn tries(&self, job: &Job, tries: i16) -> Result<()> {
        if job.simulation {
            sqlx::query("UPDATE cleaning_files SET tries = $3 WHERE book_id = $1 AND format = $2")
                .bind(job.book_id)
                .bind(&job.format)
                .bind(tries)
                .execute(&self.pool)
                .await?;
            return Ok(());
        }
        sqlx::query(
            "UPDATE book_formats SET clean_tries = $4 \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .bind(tries)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Storage has a problem, not the file.
    async fn later(&mut self, job: &Job, error: anyhow::Error) -> Result<bool> {
        tracing::warn!(book = %job.book_id, error = %format!("{error:#}"), "file unavailable");
        self.unavailable.push(job.object_key.clone());
        // A simulation only looks once: it waits a little before it says so.
        if job.simulation && job.clean_tries + 1 < MAX_TRIES {
            self.postponed.push(job.object_key.clone());
            return Ok(true);
        }
        self.record(job, UNAVAILABLE, None, &Log::default()).await?;
        Ok(true)
    }

    async fn record(
        &self,
        job: &Job,
        result: &str,
        detail: Option<Value>,
        log: &Log,
    ) -> Result<()> {
        if job.simulation {
            return self.simulated(job, result, detail, log, 0).await;
        }
        if self.was_stopped(job).await? {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let before: Option<String> = sqlx::query_scalar(
            "SELECT clean_result FROM book_formats WHERE book_id = $1 AND format = $2",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
        // A file that storage could not give is tried again: this is not said each time.
        let news = job.asked || result != UNAVAILABLE || before.as_deref() != Some(UNAVAILABLE);
        sqlx::query(
            "UPDATE book_formats SET \
             clean_key = CASE WHEN $4 = 'unavailable' THEN clean_key ELSE object_key END, \
             clean_tries = 0, clean_result = $4, clean_detail = $5, clean_log = $6, \
             cleaned_at = CASE WHEN $7 THEN now() ELSE cleaned_at END, \
             clean_number = CASE WHEN $7 THEN nextval('clean_numbers') ELSE clean_number END \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .bind(result)
        .bind(detail)
        .bind(Json(log))
        .bind(news)
        .execute(&mut *tx)
        .await?;
        done(&mut tx, job, result, 0).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Whether the person who asked for it gave up in the meantime, even to ask for something else.
    async fn was_stopped(&self, job: &Job) -> Result<bool> {
        if !job.asked {
            return Ok(false);
        }
        let waits: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM cleaning_files q JOIN cleanings c USING (library_id) \
             WHERE q.book_id = $1 AND q.format = $2 AND q.result IS NULL \
             AND (extract(epoch FROM c.started_at) * 1000000)::int8 = $3)",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(job.started_at)
        .fetch_one(&self.pool)
        .await?;
        if !waits {
            self.tries(job, 0).await?;
        }
        Ok(!waits)
    }

    /// The next file. New books go first. Then what people asked for and the files that
    /// wait by themselves take turns, and so do libraries.
    async fn job(&mut self) -> Result<Option<Job>> {
        sqlx::query(
            "UPDATE cleanings c SET ended_at = now() WHERE ended_at IS NULL AND NOT EXISTS \
             (SELECT FROM cleaning_files q WHERE q.library_id = c.library_id AND q.result IS NULL)",
        )
        .execute(&self.pool)
        .await?;
        if let Some(job) = self.waiting(true).await? {
            return Ok(Some(job));
        }
        self.asked_next = !self.asked_next;
        if self.asked_next {
            match self.asked().await? {
                Some(job) => Ok(Some(job)),
                None => self.waiting(false).await,
            }
        } else {
            match self.waiting(false).await? {
                Some(job) => Ok(Some(job)),
                None => self.asked().await,
            }
        }
    }

    /// A file that was never looked at. Those in the trash too: they can come back.
    async fn waiting(&self, new: bool) -> Result<Option<Job>> {
        let job = sqlx::query_as(
            "SELECT f.book_id, f.format, f.object_key, f.clean_tries, false AS asked, \
             false AS simulation, NULL::int8 AS started_at \
             FROM book_formats f JOIN books b ON b.id = f.book_id \
             WHERE f.object_key IS NOT NULL AND f.clean_key IS DISTINCT FROM f.object_key \
             AND f.format IN ('EPUB', 'CBZ') AND f.object_key <> ALL($1) \
             AND (NOT $2 OR b.added_at > now() - interval '1 day') \
             ORDER BY b.added_at DESC, f.book_id LIMIT 1",
        )
        .bind(&self.unavailable)
        .bind(new)
        .fetch_optional(&self.pool)
        .await?;
        Ok(job)
    }

    async fn asked(&self) -> Result<Option<Job>> {
        let job = sqlx::query_as(
            "WITH turn AS ( \
               UPDATE cleanings SET worked_at = clock_timestamp() WHERE library_id = ( \
                 SELECT library_id FROM cleanings c WHERE ended_at IS NULL AND EXISTS ( \
                   SELECT FROM cleaning_files q JOIN book_formats f \
                   ON f.book_id = q.book_id AND f.format = q.format \
                   WHERE q.library_id = c.library_id AND q.result IS NULL \
                   AND f.object_key <> ALL($1)) \
                 ORDER BY worked_at NULLS FIRST, started_at LIMIT 1) \
               RETURNING library_id, simulation, \
               (extract(epoch FROM started_at) * 1000000)::int8 AS started_at) \
             SELECT f.book_id, f.format, f.object_key, true AS asked, turn.simulation, \
             turn.started_at, \
             CASE WHEN turn.simulation THEN q.tries ELSE f.clean_tries END AS clean_tries \
             FROM turn JOIN cleaning_files q ON q.library_id = turn.library_id \
             JOIN book_formats f ON f.book_id = q.book_id AND f.format = q.format \
             JOIN books b ON b.id = f.book_id \
             WHERE q.result IS NULL AND f.object_key IS NOT NULL AND f.object_key <> ALL($1) \
             ORDER BY b.added_at DESC, f.book_id, f.format LIMIT 1",
        )
        .bind(&self.postponed)
        .fetch_optional(&self.pool)
        .await?;
        Ok(job)
    }

    /// Puts the new file in the place of the original.
    async fn replace(
        &mut self,
        job: &Job,
        old: &[u8],
        new: Vec<u8>,
        log: &Log,
        taken_out: Option<Uuid>,
    ) -> Result<()> {
        let (key, size, sha) =
            match discarded::store(&self.pool, &self.store, &Content::from(new)).await {
                Ok(stored) => stored,
                Err(e) => {
                    self.later(job, e).await?;
                    return Ok(());
                }
            };
        // The original goes: the new one must be readable.
        let (store, name) = (self.store.clone(), key.clone());
        let read = tokio::task::spawn_blocking(move || store.digest(&name)).await?;
        if !read.is_ok_and(|read| read == (size, sha.clone())) {
            discarded::unused(&self.pool, &[&key]).await?;
            let why = anyhow::anyhow!("the new file cannot be read again");
            self.later(job, why).await?;
            return Ok(());
        }
        let saved = self
            .save(job, old, (&key, &sha, size), log, taken_out)
            .await;
        if !matches!(saved, Ok(true)) {
            // If this fails too, it is removed two days later.
            discarded::unused(&self.pool, &[&key]).await.ok();
        }
        saved?;
        Ok(())
    }

    /// Returns false if the original was replaced or deleted in the meantime.
    async fn save(
        &self,
        job: &Job,
        old: &[u8],
        (key, sha, size): (&str, &str, i64),
        log: &Log,
        taken_out: Option<Uuid>,
    ) -> Result<bool> {
        if self.was_stopped(job).await? {
            return Ok(false);
        }
        let original = hex::encode(Sha256::digest(old));
        let mut tx = self.pool.begin().await?;
        if let Some(library) = taken_out {
            // A book that went to the trash or to another library in the meantime keeps all of
            // its file.
            let is_here: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM books WHERE id = $1 AND library_id = $2 AND deleted_at IS NULL \
                 FOR SHARE",
            )
            .bind(job.book_id)
            .bind(library)
            .fetch_optional(&mut *tx)
            .await?;
            if is_here.is_none() {
                self.tries(job, job.clean_tries).await?;
                return Ok(false);
            }
        }
        // The text, the chapters, the cover and the number of pages are the same: this was checked.
        let changed = sqlx::query(
            "UPDATE book_formats SET object_key = $4, sha256 = $5, file_size = $6, \
             original_sha256 = COALESCE(original_sha256, $7), \
             original_size = COALESCE(original_size, $8), \
             clean_key = $4, clean_tries = 0, clean_result = 'cleaned', clean_detail = NULL, \
             clean_log = $9, cleaned_at = now(), clean_number = nextval('clean_numbers'), \
             text_key = CASE WHEN text_key = $3 THEN $4 ELSE text_key END, \
             scan_key = CASE WHEN scan_key = $3 THEN $4 ELSE scan_key END, \
             isbn_key = CASE WHEN isbn_key = $3 THEN $4 ELSE isbn_key END, \
             contents_key = CASE WHEN contents_key = $3 THEN $4 ELSE contents_key END, \
             cover_key = CASE WHEN cover_key = $3 THEN $4 ELSE cover_key END, \
             vectors_key = CASE WHEN vectors_key = $3 THEN $4 ELSE vectors_key END, \
             pages_key = CASE WHEN pages_key = $3 AND $10 THEN $4 ELSE pages_key END \
             WHERE book_id = $1 AND format = $2 AND object_key = $3",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.object_key)
        .bind(key)
        .bind(sha)
        .bind(size)
        .bind(original)
        .bind(old.len() as i64)
        .bind(Json(log))
        // A comic can have more pages, once its bitmaps are shown.
        .bind(job.format == "EPUB")
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() == 0 {
            return Ok(false);
        }
        sqlx::query(
            "INSERT INTO discarded_files (object_key, removable_at, size) \
             VALUES ($1, now() + interval '1 hour', $2) ON CONFLICT DO NOTHING",
        )
        .bind(&job.object_key)
        .bind(old.len() as i64)
        .execute(&mut *tx)
        .await?;
        discarded::kept(&mut tx, key).await?;
        done(&mut tx, job, "cleaned", old.len() as i64 - size).await?;
        tx.commit().await?;
        Ok(true)
    }
}

impl Taken {
    fn left(code: Code) -> Self {
        Self {
            code,
            book: None,
            title: None,
        }
    }

    fn new(one: &Hidden, book: Option<Uuid>, title: String) -> Self {
        let code = match one.stays {
            true => Code::EpubCopied,
            false => Code::EpubTaken,
        };
        Self {
            code,
            book,
            title: Some(title),
        }
    }

    /// The same, when the file that holds it stays as it is.
    fn as_kept(&self) -> Self {
        let code = match self.code {
            Code::EpubTaken => Code::EpubCopied,
            Code::EpubKnown => Code::EpubKnownKept,
            code => code,
        };
        Self {
            code,
            book: self.book,
            title: self.title.clone(),
        }
    }

    /// In the library: its file can go.
    fn is_found(&self) -> bool {
        self.title.is_some() && self.code != Code::EpubKnownTrash
    }

    fn decision(&self, one: &Hidden) -> Decision {
        let is_gone = matches!(self.code, Code::EpubTaken | Code::EpubKnown);
        Decision {
            code: self.code,
            file: log::short(&one.name),
            to: self.title.as_deref().map(log::short),
            before: is_gone.then_some(one.packed),
            after: is_gone.then_some(0),
            book: self.book,
        }
    }
}

/// Tells the cleaning that waits for this file, whoever it was looked at for.
async fn done(tx: &mut PgConnection, job: &Job, result: &str, saved: i64) -> Result<()> {
    sqlx::query(
        "UPDATE cleaning_files SET result = $3, saved = $4 \
         WHERE book_id = $1 AND format = $2 AND result IS NULL AND NOT EXISTS ( \
           SELECT FROM cleanings c WHERE c.library_id = cleaning_files.library_id \
           AND c.simulation)",
    )
    .bind(job.book_id)
    .bind(&job.format)
    .bind(result)
    .bind(saved)
    .execute(tx)
    .await?;
    Ok(())
}

/// Keeps a file for later, on the disk: many of them can wait at the same time.
async fn aside(file: Content) -> Result<Content, Problem> {
    const IN_MEMORY: u64 = 1 << 20;
    let kept = tokio::task::spawn_blocking(move || {
        let mut out = Builder::with_memory(file.len() as u64, IN_MEMORY);
        out.write_all(&file)?;
        out.finish()
    });
    let kept = kept.await.map_err(|e| Problem::Other(e.into()))?;
    kept.map_err(|e| Problem::Other(e.into()))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use image::ImageFormat;

    use super::*;
    use crate::discarded::{self, Keep};
    use crate::test_support::{image, zip, TestApp};

    async fn work(app: &TestApp) {
        let mut cleaner = Cleaner::new(app.pool.clone(), app.store.clone());
        while cleaner.next().await.unwrap() {}
    }

    fn comic(seed: u32) -> Vec<u8> {
        let page = image(ImageFormat::Png, 100 + seed, 80);
        zip(&[
            ("1.png", &page),
            ("Thumbs.db", &[7; 5000]),
            ("2.png", &page),
        ])
    }

    async fn column(app: &TestApp, book: Uuid, column: &str) -> Value {
        let query = format!("SELECT to_jsonb({column}) FROM book_formats WHERE book_id = $1");
        let value: Option<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
            .bind(book)
            .fetch_one(&app.pool)
            .await
            .unwrap();
        value.unwrap_or_default()
    }

    async fn the_grace_ends(app: &TestApp) {
        sqlx::query("UPDATE discarded_files SET removable_at = now()")
            .execute(&app.pool)
            .await
            .unwrap();
        discarded::remove(&app.pool, &app.store).await.unwrap();
    }

    #[sqlx::test]
    async fn files_take_less_space_and_stay_the_same_books(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let original = comic(0);
        assert_eq!(
            app.upload(&writer, library, "a.cbz", &original).await,
            StatusCode::OK
        );
        let list = app.get_json(&writer, "/books").await;
        let book: Uuid = list["books"][0]["id"].as_str().unwrap().parse().unwrap();
        let path = format!("/books/{book}");
        let page = format!("{path}/formats/CBZ/pages/1");
        let shown = app.get(&writer, &page).await.1;
        assert!(app.get_json(&writer, &path).await["formats"][0]["original_size"].is_null());
        sqlx::query(
            "UPDATE book_formats SET contents_key = object_key, cover_key = object_key, \
             text_key = 'older'",
        )
        .execute(&app.pool)
        .await
        .unwrap();
        let first = column(&app, book, "object_key").await;
        let first = first.as_str().unwrap().to_string();

        work(&app).await;
        let file = app.get_json(&writer, &path).await["formats"][0].clone();
        assert_eq!(file["original_size"], original.len());
        let (_, data) = app.get(&writer, &format!("{path}/formats/CBZ")).await;
        assert!(data.len() < original.len() && file["size"] == data.len());
        assert_eq!(
            column(&app, book, "sha256").await,
            hex::encode(Sha256::digest(&data))
        );
        assert_eq!(column(&app, book, "clean_result").await, "cleaned");
        let log = column(&app, book, "clean_log").await.to_string();
        assert!(
            log.contains("removed_junk") && log.contains("Thumbs.db"),
            "{log}"
        );
        assert!(super::super::images::same(
            &app.get(&writer, &page).await.1,
            &shown
        ));
        // What was read from the original is not read again.
        let key = column(&app, book, "object_key").await;
        assert_eq!(column(&app, book, "contents_key").await, key);
        assert_eq!(column(&app, book, "cover_key").await, key);
        assert_eq!(column(&app, book, "text_key").await, "older");

        // The original goes, but not from under those who are receiving it.
        discarded::remove(&app.pool, &app.store).await.unwrap();
        let export = Keep::new();
        the_grace_ends(&app).await;
        let before = app.stored_objects();
        assert!(app.store.load(&first).is_ok());
        drop(export);
        // Other tests can have an export running.
        for _ in 0..100 {
            the_grace_ends(&app).await;
            if app.stored_objects() < before {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(app.stored_objects(), before - 1);
        assert!(app.store.load(&first).is_err());

        // The original and the new file are both known.
        for data in [&original, &data] {
            let path = format!("/libraries/{library}/books");
            let (_, answer) = app.send_file(&writer, &path, "b.cbz", data).await;
            assert_eq!(answer["status"], "duplicate");
            let path = format!("/books/{book}/formats");
            let (_, answer) = app.send_file(&writer, &path, "b.cbz", data).await;
            assert_eq!(answer["status"], "unchanged");
        }

        // Another file is another story.
        let path = format!("/books/{book}/formats?replace=true");
        let other = zip(&[("1.png", &image(ImageFormat::Png, 9, 9))]);
        app.send_file(&writer, &path, "c.cbz", &other).await;
        for name in [
            "original_size",
            "original_sha256",
            "clean_result",
            "clean_log",
        ] {
            assert!(column(&app, book, name).await.is_null(), "{name}");
        }
        work(&app).await;
        assert!(!column(&app, book, "clean_result").await.is_null());
    }

    /// An EPUB with this title, that lists some of these other files.
    fn epub(title: &str, others: &[(&str, &[u8])], listed: bool) -> Vec<u8> {
        let names = others.iter().filter(|_| listed).enumerate();
        let items: String = names
            .map(|(i, (name, _))| {
                format!("<item id='o{i}' href='{name}' media-type='application/epub+zip'/>")
            })
            .collect();
        let package = format!(
            "<?xml version='1.0'?><package xmlns='http://www.idpf.org/2007/opf'>\
             <metadata xmlns:dc='http://purl.org/dc/elements/1.1/'><dc:title>{title}</dc:title>\
             <dc:creator>Ada {title}</dc:creator><dc:subject>Whales</dc:subject></metadata>\
             <manifest><item id='one' href='1.xhtml' media-type='application/xhtml+xml'/>{items}\
             </manifest><spine><itemref idref='one'/></spine></package>"
        );
        let page = format!("<html><body><p>Text of {title}</p></body></html>");
        let container = b"<container><rootfile full-path='book.opf'/></container>";
        let mut all: Vec<(&str, &[u8])> = vec![
            ("mimetype", b"application/epub+zip"),
            ("META-INF/container.xml", container),
            ("book.opf", package.as_bytes()),
            ("1.xhtml", page.as_bytes()),
        ];
        all.extend(others);
        zip(&all)
    }

    async fn titles(app: &TestApp, library: Uuid) -> Vec<String> {
        sqlx::query_scalar("SELECT title FROM books WHERE library_id = $1 ORDER BY title")
            .bind(library)
            .fetch_all(&app.pool)
            .await
            .unwrap()
    }

    async fn book_named(app: &TestApp, title: &str) -> Uuid {
        sqlx::query_scalar("SELECT id FROM books WHERE title = $1")
            .bind(title)
            .fetch_one(&app.pool)
            .await
            .unwrap()
    }

    /// The code and the book of the first decision about a file.
    async fn decision(app: &TestApp, title: &str) -> (String, Value) {
        let log = column(app, book_named(app, title).await, "clean_log").await;
        let first = log["decisions"][0].clone();
        (
            first["code"].as_str().unwrap().to_string(),
            first["book"].clone(),
        )
    }

    async fn look_again(app: &TestApp) {
        sqlx::query("UPDATE book_formats SET clean_key = NULL")
            .execute(&app.pool)
            .await
            .unwrap();
        work(app).await;
    }

    #[sqlx::test]
    async fn books_inside_others_are_taken_out_at_every_level(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        // Nine files, each in the next one. Every other one is listed.
        let mut file = epub("Level 9", &[], false);
        for level in (1..9).rev() {
            let inner = [("inner.epub", &file[..])];
            file = epub(&format!("Level {level}"), &inner, level % 2 == 0);
        }
        app.upload(&writer, library, "a.epub", &file).await;
        work(&app).await;
        let expected: Vec<String> = (1..10).map(|level| format!("Level {level}")).collect();
        assert_eq!(titles(&app, library).await, expected);
        for (level, title) in expected.iter().enumerate() {
            let path = format!("/books/{}", book_named(&app, title).await);
            let book = app.get_json(&writer, &path).await;
            assert_eq!(book["authors"], json!([format!("Ada {title}")]));
            let tags = match level {
                0 => json!(["Whales"]),
                _ => json!(["SYSTEM:Embedded", "Whales"]),
            };
            assert_eq!(book["tags"], tags, "{title}");
            let (_, data) = app.get(&writer, &format!("{path}/formats/EPUB")).await;
            let names = crate::archive::open_zip(&data[..]).unwrap();
            assert!(names.index_for_name("inner.epub").is_none(), "{title}");
        }
        let (code, book) = decision(&app, "Level 1").await;
        assert_eq!(code, "epub_taken");
        assert_eq!(book, json!(book_named(&app, "Level 2").await));

        // Nothing more the second time, nor when the first file comes back.
        look_again(&app).await;
        assert_eq!(titles(&app, library).await, expected);
        let path = format!("/libraries/{library}/books");
        let (_, answer) = app.send_file(&writer, &path, "b.epub", &file).await;
        assert_eq!(answer["status"], "duplicate");
    }

    #[sqlx::test]
    async fn a_book_that_the_library_has_is_not_added_again(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let inner = epub("Inner", &[], false);
        app.upload(&writer, library, "inner.epub", &inner).await;
        work(&app).await;
        let known = book_named(&app, "Inner").await;
        // Twice in the same file, which another library does not know.
        let outer = epub("Outer", &[("1.epub", &inner), ("2.epub", &inner)], true);
        app.upload(&writer, library, "outer.epub", &outer).await;
        work(&app).await;
        assert_eq!(titles(&app, library).await, ["Inner", "Outer"]);
        assert_eq!(
            decision(&app, "Outer").await,
            ("epub_known".to_string(), json!(known))
        );
        // The trash can be emptied: it then stays in the other file.
        app.post_json(&writer, &format!("/books/{known}/trash"), json!({}))
            .await;
        let last = epub("Last", &[("inner.epub", &inner)], true);
        app.upload(&writer, library, "last.epub", &last).await;
        work(&app).await;
        assert_eq!(titles(&app, library).await, ["Inner", "Last", "Outer"]);
        assert_eq!(
            decision(&app, "Last").await,
            ("epub_known_trash".to_string(), json!(known))
        );
        let path = format!("/books/{}", book_named(&app, "Last").await);
        let (_, data) = app.get(&writer, &format!("{path}/formats/EPUB")).await;
        let file = crate::archive::open_zip(&data[..]).unwrap();
        let mut names = file.file_names().map(Result::unwrap);
        assert!(names.any(|name| name.ends_with("inner.epub")));
    }

    #[sqlx::test]
    async fn a_book_in_the_trash_keeps_those_that_it_holds(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let inner = epub("Inner", &[], false);
        let outer = epub("Outer", &[("inner.epub", &inner)], false);
        app.upload(&writer, library, "outer.epub", &outer).await;
        let path = format!("/books/{}", book_named(&app, "Outer").await);
        app.post_json(&writer, &format!("{path}/trash"), json!({}))
            .await;
        work(&app).await;
        assert_eq!(titles(&app, library).await, ["Outer"]);
        assert_eq!(decision(&app, "Outer").await.0, "epub_in_trash");
        // Once it is back, they are taken out.
        let many = format!("/libraries/{library}/books/restore");
        let books = json!({ "books": [book_named(&app, "Outer").await] });
        app.post_json(&writer, &many, books).await;
        work(&app).await;
        assert_eq!(titles(&app, library).await, ["Inner", "Outer"]);
        assert_eq!(decision(&app, "Outer").await.0, "epub_taken");
    }

    /// Someone restores the book between the moment its file is read and the end of its cleaning.
    #[sqlx::test]
    async fn a_book_restored_meanwhile_gives_those_that_it_holds(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let inner = epub("Inner", &[], false);
        let outer = epub("Outer", &[("inner.epub", &inner)], false);
        app.upload(&writer, library, "outer.epub", &outer).await;
        let path = format!("/books/{}/trash", book_named(&app, "Outer").await);
        app.post_json(&writer, &path, json!({})).await;
        let restored = "CREATE FUNCTION restored() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
               UPDATE books SET deleted_at = NULL WHERE id = NEW.book_id; RETURN NEW; \
             END $$; \
             CREATE TRIGGER restored AFTER UPDATE OF clean_log ON book_formats \
             FOR EACH ROW EXECUTE FUNCTION restored()";
        sqlx::raw_sql(restored).execute(&app.pool).await.unwrap();
        work(&app).await;
        assert_eq!(titles(&app, library).await, ["Inner", "Outer"]);
        assert_eq!(decision(&app, "Outer").await.0, "epub_taken");
    }

    #[sqlx::test]
    async fn a_simulation_waits_for_a_storage_that_comes_back(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "admin", true).await;
        app.upload(&owner, library, "c.cbz", &comic(1)).await;
        let book: Uuid =
            sqlx::query_scalar("UPDATE book_formats SET clean_key = object_key RETURNING book_id")
                .fetch_one(&app.pool)
                .await
                .unwrap();
        let key = column(&app, book, "object_key").await;
        let key = key.as_str().unwrap();
        let file = app.store.load(key).unwrap();
        let path = format!("/libraries/{library}/cleaning");
        let result = || async {
            let result = sqlx::query_scalar("SELECT result FROM cleaning_files");
            let result: Option<String> = result.fetch_one(&app.pool).await.unwrap();
            result
        };
        for comes_back in [true, false] {
            app.post_json(&owner, &path, json!({ "simulation": true }))
                .await;
            app.store.delete(key).unwrap();
            // Each starts as after the time that it waits.
            work(&app).await;
            assert_eq!(result().await, None);
            work(&app).await;
            assert_eq!(result().await, None);
            if comes_back {
                app.store.store_as(key, &file).unwrap();
            }
            work(&app).await;
            let expected = if comes_back { "cleaned" } else { UNAVAILABLE };
            assert_eq!(result().await.as_deref(), Some(expected));
        }
    }

    #[test]
    fn a_file_that_stays_as_it_is_still_tells_the_books_that_it_gave() {
        let one = Hidden {
            index: 3,
            name: "inner.epub".to_string(),
            packed: 10,
            stays: false,
        };
        let given = Taken::new(&one, None, "Inner".to_string());
        assert_eq!(given.decision(&one).after, Some(0));
        let kept = given.as_kept().decision(&one);
        assert_eq!((kept.code, kept.after), (Code::EpubCopied, None));
        assert_eq!(kept.to.as_deref(), Some("Inner"));
    }

    #[sqlx::test]
    async fn what_cannot_become_a_book_stays_in_the_file(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let inner = epub("Inner", &[], false);
        let cut = &inner[..inner.len() / 2];
        let outer = epub("Outer", &[("cut.epub", cut), ("inner.epub", &inner)], true);
        app.upload(&writer, library, "outer.epub", &outer).await;
        work(&app).await;
        assert_eq!(titles(&app, library).await, ["Inner", "Outer"]);
        assert_eq!(decision(&app, "Outer").await.0, "epub_unreadable");
        let path = format!("/books/{}", book_named(&app, "Outer").await);
        let (_, data) = app.get(&writer, &format!("{path}/formats/EPUB")).await;
        let file = crate::archive::open_zip(&data[..]).unwrap();
        assert!(file.index_for_name("cut.epub").is_some());
        assert!(file.index_for_name("inner.epub").is_none());

        // Too many come from the same file: the next one stays too.
        let family = book_named(&app, "Outer").await;
        sqlx::query("UPDATE book_formats SET original_size = $2 WHERE embedded_root = $1")
            .bind(family)
            .bind(MAX_FAMILY_BYTES)
            .execute(&app.pool)
            .await
            .unwrap();
        let other = epub("Other", &[], false);
        let outer = epub("Outer again", &[("other.epub", &other)], true);
        let path = format!("{path}/formats?replace=true");
        app.send_file(&writer, &path, "outer.epub", &outer).await;
        work(&app).await;
        assert_eq!(titles(&app, library).await, ["Inner", "Outer"]);
        assert_eq!(decision(&app, "Outer").await.0, "epub_limit");
    }

    /// Everything that a cleaning can change.
    async fn state(app: &TestApp) -> Value {
        sqlx::query_scalar(
            "SELECT jsonb_build_object( \
             'files', (SELECT jsonb_agg(f ORDER BY f.book_id, f.format) FROM book_formats f), \
             'books', (SELECT jsonb_agg(b ORDER BY b.id) FROM books b), \
             'tags', (SELECT jsonb_agg(t ORDER BY t.id) FROM tags t), \
             'discarded', (SELECT count(*) FROM discarded_files))",
        )
        .fetch_one(&app.pool)
        .await
        .unwrap()
    }

    #[sqlx::test]
    async fn what_was_stopped_does_not_go_on_in_the_next_one(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "admin", true).await;
        app.upload(&owner, library, "c.cbz", &comic(1)).await;
        work(&app).await;
        let cleaner = Cleaner::new(app.pool.clone(), app.store.clone());
        let path = format!("/libraries/{library}/cleaning");
        let mut before: Option<Job> = None;
        for simulation in [false, true, false] {
            let asked = json!({ "simulation": simulation });
            app.post_json(&owner, &path, asked).await;
            let job = cleaner.asked().await.unwrap().unwrap();
            assert_eq!(job.simulation, simulation);
            assert!(!cleaner.was_stopped(&job).await.unwrap());
            // The file that was being worked on is only given up.
            if let Some(before) = before {
                assert!(cleaner.was_stopped(&before).await.unwrap());
                let log = Log::default();
                let said = cleaner.simulated(&before, "cleaned", None, &log, 1);
                said.await.unwrap();
                assert!(!cleaner.was_stopped(&job).await.unwrap());
            }
            before = Some(job);
            let stop = format!("{path}/stop");
            assert_eq!(app.post(&owner, &stop, json!({})).await, StatusCode::OK);
        }
        assert!(cleaner.was_stopped(&before.unwrap()).await.unwrap());
    }

    #[sqlx::test]
    async fn a_simulation_changes_nothing_and_says_what_is_done_then(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let owner = app.member(library, "admin", true).await;
        let deepest = epub("Deepest", &[], false);
        let inner = epub("Inner", &[("deepest.epub", &deepest)], true);
        let known = epub("Known", &[], false);
        app.upload(&owner, library, "known.epub", &known).await;
        work(&app).await;
        let others: [(&str, &[u8]); 5] = [
            ("a.epub", &inner),
            ("b.epub", &inner),
            ("cut.epub", &inner[..inner.len() / 2]),
            ("known.epub", &known),
            ("useless.bin", &[7; 3000]),
        ];
        app.upload(&owner, library, "o.epub", &epub("Outer", &others, true))
            .await;
        app.upload(&owner, library, "c.cbz", &comic(1)).await;
        // As if they had been looked at by a former version.
        sqlx::query("UPDATE book_formats SET clean_key = object_key")
            .execute(&app.pool)
            .await
            .unwrap();

        let (before, objects) = (state(&app).await, app.stored_objects());
        let path = format!("/libraries/{library}/cleaning");
        app.post_json(&owner, &path, json!({ "simulation": true }))
            .await;
        work(&app).await;
        assert_eq!(state(&app).await, before);
        assert_eq!(app.stored_objects(), objects);
        let said = app.get_json(&owner, &path).await["run"].clone();
        assert_eq!(
            (&said["simulation"], &said["waiting"]),
            (&json!(true), &json!(0))
        );
        let log = format!("{path}/log?whole=true");
        // The log of what was done does not have it.
        let real = app.get_json(&owner, &log).await["files"].to_string();
        assert!(real.contains("Known") && !real.contains("Outer"), "{real}");
        let found = app
            .get_json(&owner, &format!("{log}&simulation=true"))
            .await;
        let codes = |answer: &Value, title: &str| -> Vec<(String, String)> {
            let files = answer["files"].as_array().unwrap();
            let file = files.iter().find(|f| f["title"] == title).unwrap();
            let decisions = file["decisions"].as_array().unwrap().iter();
            decisions
                .map(|d| (d["file"].as_str().unwrap(), d["code"].as_str().unwrap()))
                .map(|(file, code)| (file.to_string(), code.to_string()))
                .collect()
        };
        let foreseen = codes(&found, "Outer");
        let expected = [
            ("a.epub", "epub_taken"),
            ("b.epub", "epub_known"),
            ("cut.epub", "epub_unreadable"),
            ("known.epub", "epub_known"),
            ("a.epub > deepest.epub", "epub_taken"),
            ("useless.bin", "removed_unused"),
        ];
        let expected = expected.map(|(file, code)| (file.to_string(), code.to_string()));
        assert_eq!(foreseen, expected);

        // The cleaning then does the same.
        app.post_json(&owner, &path, json!({})).await;
        work(&app).await;
        let done = app.get_json(&owner, &path).await["run"].clone();
        for name in ["files", "cleaned", "unchanged", "kept", "failed", "saved"] {
            assert_eq!(done[name], said[name], "{name}");
        }
        let mut real = codes(&app.get_json(&owner, &log).await, "Outer");
        real.insert(4, expected[4].clone());
        assert_eq!(real, foreseen);
        let all = ["Deepest", "Inner", "Known", "Outer"];
        let titles = titles(&app, library).await;
        assert!(all.iter().all(|title| titles.contains(&title.to_string())));
        // What was foreseen went with the next run.
        let found = app
            .get_json(&owner, &format!("{log}&simulation=true"))
            .await;
        assert_eq!(found["files"], json!([]));
    }

    /// The server stops, or the storage fails, once the book was added.
    #[sqlx::test]
    async fn a_failure_in_between_adds_nothing_twice(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", true).await;
        let inner = epub("Inner", &[], false);
        let outer = epub("Outer", &[("inner.epub", &inner)], true);
        app.upload(&writer, library, "outer.epub", &outer).await;
        let holder = book_named(&app, "Outer").await;
        let cleaner = Cleaner::new(app.pool.clone(), app.store.clone());
        let from = Embedded {
            holder,
            root: holder,
            depth: 1,
        };
        let (_, _, hidden) = crate::clean::clean("EPUB", &outer, &Kept::default());
        let taken = cleaner.take_out(library, &from, &outer, &hidden[0]).await;
        assert!(taken.is_ok_and(|taken| taken.code == Code::EpubTaken));
        assert_eq!(titles(&app, library).await, ["Inner", "Outer"]);
        work(&app).await;
        assert_eq!(titles(&app, library).await, ["Inner", "Outer"]);
        assert_eq!(decision(&app, "Outer").await.0, "epub_known");
        // Not from a book that left the library.
        let elsewhere = app.library().await;
        let moved = cleaner.take_out(elsewhere, &from, &outer, &hidden[0]).await;
        assert!(matches!(moved, Err(Problem::Moved)));
        assert!(titles(&app, elsewhere).await.is_empty());
    }

    #[sqlx::test]
    async fn new_books_come_first_and_the_trash_is_cleaned_too(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let mut books = Vec::new();
        for (age, deleted) in [(3, false), (1, true), (2, false)] {
            let book = app.book(library, "CBZ", &comic(age)).await;
            sqlx::query(
                "UPDATE books SET added_at = now() - $2 * interval '1 day', \
                 deleted_at = CASE WHEN $3 THEN now() END WHERE id = $1",
            )
            .bind(book)
            .bind(age as i32)
            .bind(deleted)
            .execute(&app.pool)
            .await
            .unwrap();
            books.push(book);
        }
        let mut cleaner = Cleaner::new(app.pool.clone(), app.store.clone());
        for book in [books[1], books[2], books[0]] {
            assert!(column(&app, book, "clean_result").await.is_null());
            assert!(cleaner.next().await.unwrap());
            assert_eq!(column(&app, book, "clean_result").await, "cleaned");
        }
        assert!(!cleaner.next().await.unwrap());
    }

    #[sqlx::test]
    async fn files_that_cannot_be_cleaned_stay_and_say_why(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let damaged = app.book(library, "EPUB", b"PK nothing").await;
        let fatal = app.book(library, "CBZ", &comic(1)).await;
        let lost = app.book(library, "CBZ", &comic(2)).await;
        let paper = app.book(library, "PDF", b"%PDF-1.4").await;
        sqlx::query("UPDATE book_formats SET clean_tries = 3 WHERE book_id = $1")
            .bind(fatal)
            .execute(&app.pool)
            .await
            .unwrap();
        let key = column(&app, lost, "object_key").await;
        let content = app.store.load(key.as_str().unwrap()).unwrap();
        app.store.delete(key.as_str().unwrap()).unwrap();
        let before = column(&app, damaged, "object_key").await;

        work(&app).await;
        assert_eq!(column(&app, damaged, "clean_result").await, "damaged");
        assert_eq!(column(&app, damaged, "object_key").await, before);
        assert_eq!(column(&app, fatal, "clean_result").await, "interrupted");
        for untouched in [lost, paper] {
            assert!(column(&app, untouched, "clean_key").await.is_null());
            assert_eq!(column(&app, untouched, "clean_tries").await, json!(0));
        }

        // It waited for the storage.
        let key = app.store.store(&content).unwrap();
        sqlx::query("UPDATE book_formats SET object_key = $2 WHERE book_id = $1")
            .bind(lost)
            .bind(key)
            .execute(&app.pool)
            .await
            .unwrap();
        work(&app).await;
        assert_eq!(column(&app, lost, "clean_result").await, "cleaned");
    }

    #[sqlx::test]
    async fn a_file_replaced_meanwhile_is_not_overwritten(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "CBZ", &comic(1)).await;
        let mut cleaner = Cleaner::new(app.pool.clone(), app.store.clone());
        let job = Job {
            book_id: book,
            format: "CBZ".to_string(),
            object_key: "the former one".to_string(),
            clean_tries: 0,
            asked: false,
            simulation: false,
            started_at: None,
        };
        let before = column(&app, book, "object_key").await;
        let new = b"new".to_vec();
        cleaner
            .replace(&job, b"old", new, &Log::default(), None)
            .await
            .unwrap();
        assert_eq!(column(&app, book, "object_key").await, before);
        app.remove_replaced().await;
        assert_eq!(app.stored_objects(), 1);

        // Too many originals wait: the disk could be full.
        sqlx::query("INSERT INTO discarded_files (object_key, size) VALUES ('x', $1)")
            .bind(MAX_WAITING + 1)
            .execute(&app.pool)
            .await
            .unwrap();
        assert!(!cleaner.next().await.unwrap());
    }

    #[sqlx::test]
    async fn a_new_file_that_cannot_be_recorded_is_removed(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "CBZ", &comic(1)).await;
        let before = column(&app, book, "object_key").await;
        let change = "UPDATE ON book_formats FOR EACH ROW WHEN (NEW.object_key <> OLD.object_key)";
        app.fail(change, "P0001", 1).await;
        let mut cleaner = Cleaner::new(app.pool.clone(), app.store.clone());
        assert!(cleaner.next().await.is_err());
        assert_eq!(column(&app, book, "object_key").await, before);
        // It was listed before it was stored.
        assert_eq!(app.stored_objects(), 2);
        app.remove_replaced().await;
        assert_eq!(app.stored_objects(), 1);

        assert!(cleaner.next().await.unwrap());
        assert_eq!(column(&app, book, "clean_result").await, "cleaned");
        let listed: Vec<Value> =
            sqlx::query_scalar("SELECT to_jsonb(object_key) FROM discarded_files")
                .fetch_all(&app.pool)
                .await
                .unwrap();
        assert_eq!(listed, [before]);
    }
}
