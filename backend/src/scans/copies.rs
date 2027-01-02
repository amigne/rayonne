//! Makes the version of a scanned PDF whose text can be selected, when someone asks for it:
//! the same file, with the recognised words, invisible, over its pages. The original stays.

use std::collections::HashSet;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, ensure, Context, Result};
use nix::fcntl::{fcntl, FcntlArg};
use nix::sys::memfd::{memfd_create, MFdFlags};
use serde_json::{json, Value};
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

use super::layer::{self, Page};
use super::tesseract::Reading;
use super::{second, MIN_CONFIDENCE};
use crate::content::{Builder, Content};
use crate::discarded;
use crate::poppler::{self, Input, PdfError};
use crate::storage::EncryptedStore;

pub const TOOL: &str = "qpdf";
const POLL: Duration = Duration::from_secs(5);
const LOOK_AGAIN: Duration = Duration::from_secs(600);
const TIMEOUT: Duration = Duration::from_secs(900);
const MAX_TRIES: i16 = 3;
/// Largest original.
const MAX_BYTES: usize = 512 << 20;
/// Kilobytes and seconds of processor. The soft limit tells a file that takes too long from a
/// process that the system stops.
pub(super) const LIMITS: &str = "{ echo 1000 >/proc/self/oom_score_adj; } 2>/dev/null; \
     ulimit -c 0; ulimit -v 4000000 2>/dev/null; \
     ulimit -t 605; ulimit -S -t 600; exec nice -n 10 \"$@\"";
/// Pages that are compared, and the longest side of their images.
const COMPARED: usize = 4;
const SIDE: i32 = 800;

/// Whether a file `f` with the scans `s` can have a copy, in SQL.
const POSSIBLE: &str = "(s.format = 'PDF' AND s.state = 'done' AND f.scan_key = f.object_key \
     AND EXISTS (SELECT FROM scan_pages p WHERE p.book_id = s.book_id AND p.format = s.format \
       AND p.words IS NOT NULL AND p.confidence >= 50))";

/// Why a file has no copy.
#[derive(Debug)]
enum Problem {
    /// Its signature would no longer be valid.
    Signed,
    Protected,
    TooLarge,
    /// Storage has a problem, not the file.
    Unavailable(anyhow::Error),
    /// The system stopped a tool, for want of memory for instance. It may be because of the
    /// file: this counts as a try.
    Stopped(anyhow::Error),
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for Problem {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

impl From<PdfError> for Problem {
    fn from(error: PdfError) -> Self {
        let is_passing = error.is_passing();
        let error = match error {
            PdfError::NoTool => anyhow!("a tool is not installed"),
            PdfError::File(error) => error,
        };
        match is_passing {
            true => Self::Stopped(error),
            false => Self::Failed(error),
        }
    }
}

#[derive(sqlx::FromRow)]
struct Job {
    book_id: Uuid,
    format: String,
    source: String,
    changes: i64,
    tries: i16,
}

pub struct Copier {
    pool: PgPool,
    store: Arc<EncryptedStore>,
    /// Originals that storage could not give, or whose copy it could not take, for now.
    unavailable: Mutex<Vec<String>>,
}

impl Copier {
    pub fn new(pool: PgPool, store: Arc<EncryptedStore>) -> Self {
        Self {
            pool,
            store,
            unavailable: Mutex::default(),
        }
    }

    /// Runs for as long as the server.
    pub async fn run(self) {
        let mut looked: Option<tokio::time::Instant> = None;
        loop {
            if looked.is_none_or(|at| at.elapsed() > LOOK_AGAIN) {
                looked = Some(tokio::time::Instant::now());
                self.unavailable.lock().unwrap().clear();
                if let Err(e) = self.look_for_tool().await {
                    tracing::warn!(error = %format!("{e:#}"), "looking for qpdf");
                }
            }
            match self.next().await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => tracing::error!(error = %format!("{e:#}"), "adding text to scans"),
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Tells the server whether copies can be made.
    pub async fn look_for_tool(&self) -> Result<()> {
        let output = tokio::process::Command::new(TOOL).arg("--version").output();
        let version = output.await.ok().filter(|o| o.status.success()).map(|o| {
            let text = String::from_utf8_lossy(&o.stdout).into_owned();
            let version = text.split_whitespace().nth(2);
            version.unwrap_or_default().to_string()
        });
        let version = version.filter(|version| is_recent(version));
        let query = match version.is_some() {
            true => {
                "INSERT INTO ocr_engines (name, version, languages) VALUES ($1, $2, '{}') \
                 ON CONFLICT (name) DO UPDATE SET version = $2"
            }
            false => "DELETE FROM ocr_engines WHERE name = $1 AND $2::text IS NULL",
        };
        sqlx::query(query)
            .bind(TOOL)
            .bind(version)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Makes one copy. Returns false if none waits.
    pub async fn next(&self) -> Result<bool> {
        // The original was replaced: someone can ask again.
        sqlx::query(
            "DELETE FROM scan_copies c USING book_formats f \
             WHERE f.book_id = c.book_id AND f.format = c.format \
             AND c.source_key IS DISTINCT FROM f.object_key AND c.state <> 'waiting'",
        )
        .execute(&self.pool)
        .await?;
        let unavailable = self.unavailable.lock().unwrap().clone();
        // First those that someone waits for. When the text changed, the former copy is
        // there until no page waits for a second reading.
        let job: Option<Job> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT c.book_id, c.format, f.object_key AS source, s.changes, c.tries \
             FROM scan_copies c JOIN scans s ON s.book_id = c.book_id AND s.format = c.format \
             JOIN book_formats f ON f.book_id = c.book_id AND f.format = c.format \
             JOIN books b ON b.id = c.book_id \
             WHERE b.deleted_at IS NULL AND {POSSIBLE} AND f.object_key <> ALL($1) \
             AND EXISTS (SELECT FROM ocr_engines WHERE name = 'qpdf') \
             AND (c.state = 'waiting' OR c.state = 'ready' AND c.made_from <> s.changes \
               AND NOT EXISTS (SELECT FROM scan_pages p WHERE p.book_id = c.book_id \
                 AND p.format = c.format AND {})) \
             ORDER BY c.state DESC, c.queued_at LIMIT 1",
            second::AWAITED,
        )))
        .bind(unavailable)
        .fetch_optional(&self.pool)
        .await?;
        let Some(job) = job else {
            return Ok(false);
        };
        // Before the work, in case the process does not survive it.
        sqlx::query("UPDATE scan_copies SET tries = tries + 1 WHERE book_id = $1 AND format = $2")
            .bind(job.book_id)
            .bind(&job.format)
            .execute(&self.pool)
            .await?;
        let made = match job.tries {
            tries if tries >= MAX_TRIES => Err(Problem::Failed(anyhow!("tried too many times"))),
            _ => match self.make(&job).await {
                Ok(file) => self.stored(file).await,
                Err(problem) => Err(problem),
            },
        };
        match made {
            Ok(file) => self.keep(&job, file).await?,
            Err(Problem::Unavailable(e)) => {
                tracing::warn!(book = %job.book_id, error = %format!("{e:#}"), "storage unavailable");
                self.unavailable.lock().unwrap().push(job.source);
                // This was not a try.
                sqlx::query(
                    "UPDATE scan_copies SET tries = tries - 1 \
                     WHERE book_id = $1 AND format = $2 AND tries > 0",
                )
                .bind(job.book_id)
                .bind(&job.format)
                .execute(&self.pool)
                .await?;
            }
            Err(Problem::Stopped(e)) => {
                tracing::warn!(book = %job.book_id, error = %format!("{e:#}"), "no text added for now");
                self.unavailable.lock().unwrap().push(job.source);
            }
            Err(problem) => {
                let reason = match problem {
                    Problem::Signed => "signed",
                    Problem::Protected => "protected",
                    Problem::TooLarge => "too_large",
                    Problem::Failed(e) | Problem::Unavailable(e) | Problem::Stopped(e) => {
                        #[cfg(test)]
                        eprintln!("{e:#}");
                        tracing::warn!(book = %job.book_id, error = %format!("{e:#}"), "no PDF with text");
                        "failed"
                    }
                };
                // A copy of this very file stays, even if its text is a little older.
                sqlx::query(
                    "UPDATE scan_copies c SET made_from = $5, tries = 0, \
                     state = CASE WHEN has_copy THEN 'ready' ELSE 'refused' END, \
                     reason = CASE WHEN has_copy THEN NULL ELSE $3 END, \
                     source_key = $4, object_key = CASE WHEN has_copy THEN c.object_key END, \
                     size = CASE WHEN has_copy THEN c.size ELSE 0 END \
                     FROM (SELECT object_key IS NOT NULL AND source_key = $4 AS has_copy \
                       FROM scan_copies WHERE book_id = $1 AND format = $2) known \
                     WHERE book_id = $1 AND format = $2",
                )
                .bind(job.book_id)
                .bind(&job.format)
                .bind(reason)
                .bind(&job.source)
                .bind(job.changes)
                .execute(&self.pool)
                .await?;
            }
        }
        Ok(true)
    }

    async fn make(&self, job: &Job) -> Result<Content, Problem> {
        let (store, key) = (self.store.clone(), job.source.clone());
        let original = tokio::task::spawn_blocking(move || store.whole(&key))
            .await
            .map_err(|e| anyhow!(e))?
            .map_err(Problem::Unavailable)?;
        let readings: Vec<(i32, Json<Reading>)> = sqlx::query_as(
            "SELECT page, words FROM scan_pages WHERE book_id = $1 AND format = $2 \
             AND words IS NOT NULL AND confidence >= $3 ORDER BY page",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(MIN_CONFIDENCE)
        .fetch_all(&self.pool)
        .await
        .context("words of the pages")?;
        add_text(&original, readings.into_iter().map(|(page, r)| (page, r.0))).await
    }

    /// Name and size of the copy in storage.
    async fn stored(&self, file: Content) -> Result<(String, i64), Problem> {
        let stored = discarded::store(&self.pool, &self.store, &file).await;
        let (key, size, _) = stored.map_err(Problem::Unavailable)?;
        Ok((key, size))
    }

    async fn keep(&self, job: &Job, (key, size): (String, i64)) -> Result<()> {
        let kept = self.keep_if_same(job, &key, size).await;
        if !matches!(kept, Ok(true)) {
            // If this fails too, it is removed two days later.
            discarded::unused(&self.pool, &[&key]).await.ok();
        }
        kept?;
        Ok(())
    }

    /// Returns false if the original was replaced or deleted in the meantime.
    async fn keep_if_same(&self, job: &Job, key: &str, size: i64) -> sqlx::Result<bool> {
        let mut tx = self.pool.begin().await?;
        let kept = sqlx::query(
            "UPDATE scan_copies c SET state = 'ready', reason = NULL, source_key = $3, \
             made_from = $4, object_key = $5, size = $6, tries = 0 \
             FROM book_formats f WHERE f.book_id = c.book_id AND f.format = c.format \
             AND f.object_key = $3 AND c.book_id = $1 AND c.format = $2",
        )
        .bind(job.book_id)
        .bind(&job.format)
        .bind(&job.source)
        .bind(job.changes)
        .bind(key)
        .bind(size)
        .execute(&mut *tx)
        .await?;
        if kept.rows_affected() == 0 {
            return Ok(false);
        }
        discarded::kept(&mut tx, key).await?;
        tx.commit().await?;
        Ok(true)
    }
}

/// The first one that takes changes in JSON is 11.
fn is_recent(version: &str) -> bool {
    let major = version.split('.').next();
    major.and_then(|major| major.parse().ok()) >= Some(11)
}

/// The same PDF with these words over its pages, once it was checked.
async fn add_text(
    original: &Content,
    readings: impl Iterator<Item = (i32, Reading)>,
) -> Result<Content, Problem> {
    if original.len() > MAX_BYTES {
        return Err(Problem::TooLarge);
    }
    // What a signature covers is always written as it is.
    let file = original.clone();
    let signed = tokio::task::spawn_blocking(move || is_signed(&file)).await;
    if signed.context("looking for a signature")? {
        return Err(Problem::Signed);
    }
    let input = named(original)?;
    // 2: it is not, or cannot be read, which the next command tells.
    if qpdf(&["--is-encrypted", &input.path]).await?.0 == Some(0) {
        return Err(Problem::Protected);
    }
    let pages = Page::all(&info(original).await?);
    let mut words = Vec::new();
    for (page, reading) in readings {
        let number = page as usize;
        let place = pages.get(number.wrapping_sub(1));
        words.push((number, *place.context("the file has fewer pages")?, reading));
    }
    if words.is_empty() {
        return Err(anyhow!("no page has a text").into());
    }
    let keys = [
        "--json=2",
        "--json-key=pages",
        "--json-key=qpdf",
        "--json-stream-data=none",
    ];
    // They take much more room in memory once they are read.
    let (status, objects) =
        qpdf_within(MAX_OBJECTS_BYTES, &[&keys[..], &[&input.path]].concat()).await?;
    ensure_done(status)?;
    let objects = serde_json::from_slice(&objects).context("objects of the file")?;
    let change = layer::change(&objects, &words)?.ok_or(Problem::TooLarge)?;
    let change = memory(change.to_string().as_bytes())?;
    let update = format!("--update-from-json={}", change.path);
    // Far more than any layer of text adds.
    let most = 2 * original.len() as u64 + (64 << 20);
    // In a temporary file if it is large.
    let mut made = Builder::new(original.len() as u64);
    let status = qpdf_into(most, &[&input.path, &update, "-"], &mut made).await?;
    ensure_done(status)?;
    let made = made.finish().context("temporary file")?;
    let read: Vec<i32> = words.iter().map(|(page, ..)| *page as i32).collect();
    // Before the new file is compared, which takes memory too.
    drop((input, change, objects, words));
    check(original, &made, &pages, &read).await?;
    Ok(made)
}

/// 3: something was repaired, or looks odd.
fn ensure_done(status: Option<i32>) -> Result<()> {
    ensure!(matches!(status, Some(0 | 3)), "qpdf failed: {status:?}");
    Ok(())
}

/// A signed file says which of its bytes are.
fn is_signed(file: &[u8]) -> bool {
    const RANGE: &[u8] = b"/ByteRange";
    file.windows(RANGE.len()).enumerate().any(|(i, near)| {
        let next = || {
            file[i + RANGE.len()..]
                .iter()
                .find(|c| !c.is_ascii_whitespace())
        };
        near == RANGE && next() == Some(&b'[')
    })
}

async fn info(file: impl Into<Input<'_>>) -> Result<String, PdfError> {
    let arguments = ["-box", "-f", "1", "-l", "20000", "-"];
    let output = poppler::run("pdfinfo", &arguments, file, 64 << 20, TIMEOUT).await?;
    Ok(String::from_utf8_lossy(&output).into_owned())
}

/// Whether the new file has the same pages, that look the same, and their text.
async fn check(
    original: &Content,
    made: &Content,
    pages: &[Page],
    read: &[i32],
) -> Result<(), Problem> {
    if Page::all(&info(made).await?) != pages {
        return Err(anyhow!("the pages are not the same").into());
    }
    let mut compared: Vec<i32> = (0..COMPARED)
        .map(|i| read[i * (read.len() - 1) / (COMPARED - 1)])
        .collect();
    // And one that has nothing new.
    let known: HashSet<i32> = read.iter().copied().collect();
    compared.extend((1..=pages.len() as i32).find(|page| !known.contains(page)));
    compared.dedup();
    for page in compared {
        let before = super::pages::draw(original, page, SIDE).await?;
        let after = super::pages::draw(made, page, SIDE).await?;
        if before != after {
            return Err(anyhow!("page {page} does not look the same").into());
        }
    }
    let number = read[0].to_string();
    let arguments = ["-q", "-f", &number, "-l", &number, "-", "-"];
    let text = poppler::run("pdftotext", &arguments, made, 64 << 20, TIMEOUT).await?;
    let has_text = String::from_utf8_lossy(&text)
        .chars()
        .any(char::is_alphanumeric);
    if !has_text {
        return Err(anyhow!("the text is not in the new file").into());
    }
    Ok(())
}

/// A file in memory, for the programs that open one by its name.
struct Memory {
    path: String,
    _file: std::fs::File,
}

/// Same, without another copy of what is already in a file.
fn named(content: &Content) -> Result<Memory> {
    let Some(file) = content.file() else {
        return memory(content);
    };
    // As below, the programs that are started get it.
    let copy = fcntl(file, FcntlArg::F_DUPFD(3)).context("temporary file")?;
    // SAFETY: this descriptor was just made, and nothing else has it.
    let file = unsafe { std::fs::File::from_raw_fd(copy) };
    let path = format!("/dev/fd/{}", file.as_raw_fd());
    Ok(Memory { path, _file: file })
}

fn memory(content: &[u8]) -> Result<Memory> {
    // The programs that are started get it. They may not open the files of this process, which
    // some systems protect, even from its own children.
    let file = memfd_create(c"rayonne", MFdFlags::empty()).context("file in memory")?;
    let mut file = std::fs::File::from(file);
    file.write_all(content).context("file in memory")?;
    let path = format!("/dev/fd/{}", file.as_raw_fd());
    Ok(Memory { path, _file: file })
}

const MAX_OBJECTS_BYTES: u64 = 48 << 20;

/// Runs qpdf for a question. Returns its status and what it writes.
async fn qpdf(arguments: &[&str]) -> Result<(Option<i32>, Vec<u8>), PdfError> {
    qpdf_within(1 << 20, arguments).await
}

async fn qpdf_within(max: u64, arguments: &[&str]) -> Result<(Option<i32>, Vec<u8>), PdfError> {
    let mut output = Vec::new();
    let status = qpdf_into(max, arguments, &mut output).await?;
    Ok((status, output))
}

async fn qpdf_into(
    max: u64,
    arguments: &[&str],
    output: &mut (dyn Write + Send),
) -> Result<Option<i32>, PdfError> {
    let arguments = [&["-c", LIMITS, "sh", TOOL], arguments].concat();
    let status = poppler::execute_into("sh", &arguments, &[][..], max, TIMEOUT, output).await?;
    let stopped = PdfError::from_status(status, format!("qpdf was stopped ({status})"));
    match stopped.is_passing() {
        true => Err(stopped),
        false => Ok(status.code()),
    }
}

/// What the page of a book says of its copy. Null if it cannot have one.
pub async fn describe(pool: &PgPool, book: Uuid) -> sqlx::Result<Value> {
    #[derive(sqlx::FromRow)]
    struct Copy {
        state: Option<String>,
        reason: Option<String>,
        size: Option<i64>,
    }
    let copy: Option<Copy> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT c.state, c.reason, c.size FROM scans s \
         JOIN book_formats f ON f.book_id = s.book_id AND f.format = s.format \
         JOIN books b ON b.id = s.book_id \
         LEFT JOIN scan_copies c ON c.book_id = s.book_id AND c.format = s.format \
           AND (c.state = 'waiting' OR c.source_key = f.object_key) \
         WHERE s.book_id = $1 AND b.kind NOT IN ('comic', 'manga') AND {POSSIBLE} \
         AND (c.state IS NOT NULL OR EXISTS (SELECT FROM ocr_engines WHERE name = 'qpdf'))"
    )))
    .bind(book)
    .fetch_optional(pool)
    .await?;
    Ok(copy.map_or(Value::Null, |copy| {
        json!({
            // `none` until someone asks for it.
            "state": copy.state.as_deref().unwrap_or("none"),
            "reason": copy.reason,
            "size": copy.size.unwrap_or_default(),
        })
    }))
}

/// Asks for the copy of a book. Returns false if it cannot have one.
pub async fn ask(pool: &PgPool, book: Uuid) -> sqlx::Result<bool> {
    let asked = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO scan_copies (book_id, format) SELECT s.book_id, s.format FROM scans s \
         JOIN book_formats f ON f.book_id = s.book_id AND f.format = s.format \
         JOIN books b ON b.id = s.book_id \
         WHERE s.book_id = $1 AND b.kind NOT IN ('comic', 'manga') AND {POSSIBLE} \
         AND EXISTS (SELECT FROM ocr_engines WHERE name = 'qpdf') \
         ON CONFLICT (book_id, format) DO UPDATE \
         SET state = CASE WHEN scan_copies.state = 'ready' THEN 'ready' ELSE 'waiting' END"
    )))
    .bind(book)
    .execute(pool)
    .await?;
    Ok(asked.rows_affected() > 0)
}

/// Where the copy of a book is stored, if it is ready.
pub async fn stored(pool: &PgPool, book: Uuid) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT c.object_key FROM scan_copies c JOIN book_formats f \
         ON f.book_id = c.book_id AND f.format = c.format AND f.object_key = c.source_key \
         WHERE c.book_id = $1 AND c.format = 'PDF' AND c.state = 'ready'",
    )
    .bind(book)
    .fetch_optional(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_versions_are_as_good_as_none() {
        assert!(is_recent("11.0.0") && is_recent("12.2.0"));
        assert!(!is_recent("10.6.3") && !is_recent(""));
    }

    #[test]
    fn a_signed_file_is_known() {
        assert!(is_signed(b"<</Type/Sig/ByteRange [0 1 2 3]>>"));
        assert!(is_signed(b"/ByteRange[0"));
        assert!(!is_signed(b"/ByteRange") && !is_signed(b"about /ByteRange here ["));
    }

    #[test]
    fn a_tool_that_the_system_stopped_is_no_failure_of_the_file() {
        let stopped = std::io::Error::other("stopped");
        let problem = Problem::from(PdfError::File(stopped.into()));
        assert!(matches!(problem, Problem::Stopped(_)));
        let problem = Problem::from(PdfError::File(anyhow!("damaged")));
        assert!(matches!(problem, Problem::Failed(_)));
    }

    #[test]
    fn too_much_processor_time_is_not_told_as_a_stop_by_the_system() {
        let limit = |kind: &str| {
            let ask = format!("ulimit -{kind} -t");
            let mut sh = std::process::Command::new("sh");
            let output = sh.args(["-c", LIMITS, "sh", "sh", "-c", &ask]).output();
            let output = String::from_utf8(output.unwrap().stdout).unwrap();
            output.trim().parse::<u32>().unwrap()
        };
        assert!(limit("S") < limit("H"));
    }
}
