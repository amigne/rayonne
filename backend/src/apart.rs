//! Reads files that people send in a process of its own: the server starts itself again
//! (`rayonne read-file`), with limits of memory and of processor time. A file made to take
//! hours, or all the memory, then only fails to be read.

use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::process::{parent_id, ExitStatusExt};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use axum::body::Bytes;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Semaphore;

use crate::archive::{damaged, MAX_UNPACKED_BYTES};
use crate::comic::Comic;
use crate::content::{Builder, Content};
use crate::cover::Flaw;
use crate::error::{AppError, CODES};
use crate::kindle::Kindle;
use crate::periodicals::clues;
use crate::poppler::{self, Input, PdfError};
use crate::scans::pages;
use crate::{clean, contents, cover, inside, isbn, metadata, text};

/// The command that reads one file.
const COMMAND: &str = "read-file";
/// Kilobytes of addresses beyond the file itself, and seconds of processor. A process that
/// goes beyond them ends with another signal than SIGKILL, which comes from elsewhere: from
/// the system, when no memory is left, which then stops it before the server.
const LIMITS: &str = "{ echo 1000 >/proc/self/oom_score_adj; } 2>/dev/null; ulimit -c 0; ulimit -v \"$1\" 2>/dev/null; ulimit -t $(($2 + 5)); ulimit -S -t \"$2\"; shift 2; exec \"$@\"";
const MAX_MEMORY: usize = 2_000_000;
/// Large images are compared, and compressed in several ways at once.
const MAX_MEMORY_TO_CLEAN: usize = 4_000_000;
/// Far more than large files need on a small computer.
const MAX_SECONDS: &str = "120";
/// A page takes one of the few places of all who read.
const MAX_SECONDS_OF_PAGE: &str = "20";
/// Each of the images of a comic can take a while: only the time that passes counts.
const MAX_SECONDS_TO_CLEAN: &str = "86400";
/// Others can use the processor too.
const TIMEOUT: Duration = Duration::from_secs(1800);
const TIMEOUT_TO_CLEAN: Duration = Duration::from_secs(6 * 3600);
const MAX_ANSWER: u64 = 512 << 20;
/// Of the passages of a book, with the place of each: well above the text that is read.
const MAX_ANSWER_OF_TEXT: u64 = 160 << 20;
/// What was decided comes with the file.
const MAX_CLEANED: u64 = clean::MAX_FILE + (64 << 20);
const MAX_REFUSAL: usize = 64 << 10;
/// The process ends with this code after it wrote a [`Refusal`].
const REFUSED: i32 = 3;
const SIGKILL: i32 = 9;

/// Processes at the same time, whoever asks: each can take much memory. Files that people add
/// can keep theirs for minutes, so those who read have others.
static PLACES: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(processors().max(3)));
static PLACES_OF_PAGES: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(processors().max(2)));

fn processors() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}
/// Far longer than most files take.
const PATIENCE: Duration = Duration::from_secs(120);
/// Between two looks at the server, which can stop without a word to its processes.
const LOOK: Duration = Duration::from_secs(5);

/// Whether this is the process that reads.
static IS_HERE: AtomicBool = AtomicBool::new(false);

/// What to read in a file.
#[derive(Clone, Debug)]
pub enum Task {
    /// Its metadata, for a format: a [`metadata::ExtractedMeta`].
    Metadata(&'static str),
    /// The passages of an EPUB.
    Text,
    /// The version for reading of a file for Kindle: an EPUB.
    Kindle,
    /// The chapters of an EPUB.
    Chapters,
    /// What an EPUB or a comic says of its ISBN.
    Isbns { is_epub: bool },
    /// What an EPUB says of itself as an issue: a [`clues::Declared`].
    Declared,
    /// The pictures of an EPUB that are at these places, with their longest side.
    Pictures(Vec<(i32, i32)>),
    /// The pictures of an EPUB that are pages to read: a list of [`pages::Found`].
    Pages,
    /// The file made smaller, for a format, as [`clean::pack`] gives it, and the EPUB files inside
    /// that must stay there.
    Clean(&'static str, clean::Kept),
    /// The EPUB file at this place in another one.
    Hidden(usize),
    /// Whether a comic says that it is a manga.
    Manga,
    /// How many pages a comic has.
    Count,
    /// The content of an entry of a comic, as it is.
    Entry(usize),
    /// The colour of a cover, if it can be read.
    Color,
    /// What is wrong with a cover, if something is.
    Flaw,
    /// The images of an EPUB or a comic that can be its cover, as [`inside::of_archive`] gives them.
    Inside(&'static str),
    /// The cover made from an image, or nothing if it cannot be read.
    Cover,
}

/// Why a file was not read, from one process to the other.
#[derive(Serialize, Deserialize)]
struct Refusal {
    code: Option<String>,
    message: String,
}

impl From<AppError> for Refusal {
    fn from(error: AppError) -> Self {
        let (code, message) = match error {
            AppError::Rejected(code, message) => (Some(code.to_string()), message),
            other => (None, format!("{other:?}")),
        };
        Self { code, message }
    }
}

impl From<anyhow::Error> for Refusal {
    fn from(error: anyhow::Error) -> Self {
        Self {
            code: None,
            message: format!("{error:#}"),
        }
    }
}

impl From<Refusal> for AppError {
    fn from(refusal: Refusal) -> Self {
        let code = CODES.iter().find(|c| Some(**c) == refusal.code.as_deref());
        match code {
            Some(code) => AppError::Rejected(code, refusal.message),
            None => damaged(),
        }
    }
}

impl Task {
    /// Where it waits for its turn.
    fn places(&self) -> &'static Semaphore {
        match self {
            Self::Entry(_) | Self::Count => &PLACES_OF_PAGES,
            _ => &PLACES,
        }
    }

    fn arguments(&self) -> [String; 2] {
        let (name, detail) = match self {
            Self::Metadata(format) => ("metadata", format.to_string()),
            Self::Text => ("text", String::new()),
            Self::Kindle => ("kindle", String::new()),
            Self::Chapters => ("chapters", String::new()),
            Self::Isbns { is_epub: true } => ("isbns", "EPUB".to_string()),
            Self::Isbns { is_epub: false } => ("isbns", "CBZ".to_string()),
            Self::Declared => ("declared", String::new()),
            Self::Pictures(wanted) => ("pictures", json!(wanted).to_string()),
            Self::Pages => ("pages", String::new()),
            Self::Manga => ("manga", String::new()),
            Self::Count => ("count", String::new()),
            Self::Clean(format, kept) => ("clean", json!((format, kept)).to_string()),
            Self::Hidden(index) => ("hidden", index.to_string()),
            Self::Entry(entry) => ("entry", entry.to_string()),
            Self::Color => ("color", String::new()),
            Self::Flaw => ("flaw", String::new()),
            Self::Cover => ("cover", String::new()),
            Self::Inside(format) => ("inside", format.to_string()),
        };
        [name.to_string(), detail]
    }

    fn parse(name: &str, detail: &str) -> Result<Self> {
        let supported =
            |format: &str| metadata::supported(format).map_err(|_| anyhow!("unknown format"));
        let format = || supported(detail);
        Ok(match name {
            "metadata" => Self::Metadata(format()?),
            "clean" => {
                let (format, kept): (String, _) = serde_json::from_str(detail)?;
                Self::Clean(supported(&format)?, kept)
            }
            "hidden" => Self::Hidden(detail.parse().context("place of the file")?),
            "pages" => Self::Pages,
            "manga" => Self::Manga,
            "count" => Self::Count,
            "text" => Self::Text,
            "kindle" => Self::Kindle,
            "chapters" => Self::Chapters,
            "isbns" => Self::Isbns {
                is_epub: detail == "EPUB",
            },
            "declared" => Self::Declared,
            "pictures" => Self::Pictures(serde_json::from_str(detail).context("places")?),
            "entry" => Self::Entry(detail.parse().context("position of the entry")?),
            "color" => Self::Color,
            "flaw" => Self::Flaw,
            "cover" => Self::Cover,
            "inside" => Self::Inside(format()?),
            _ => bail!("unknown task"),
        })
    }

    fn work(self, file: Bytes) -> Result<Content, Refusal> {
        fn json(answer: &impl Serialize) -> Result<Content, Refusal> {
            let answer = serde_json::to_vec(answer).map_err(anyhow::Error::from)?;
            Ok(answer.into())
        }
        match self {
            Self::Metadata(format) => json(&metadata::of_archive(format, file)?),
            Self::Text => json(&text::epub(&file)?),
            Self::Kindle => Ok(Kindle::open(&file)?.to_epub()?.into()),
            Self::Chapters => json(&contents::epub(&file)?),
            Self::Isbns { is_epub } => json(&isbn::of_archive(is_epub, file)),
            Self::Declared => json(&clues::of_epub(&file)),
            Self::Pictures(wanted) => {
                let drawn = pages::draw_epub(&file, &wanted)?.into_iter();
                let drawn = drawn.map(|image| match image {
                    Ok(image) => Ok(hex::encode(image)),
                    Err(e) => Err(format!("{e:#}")),
                });
                json(&drawn.collect::<Vec<Drawn>>())
            }
            Self::Pages => json(&pages::of_epub(&file)?),
            Self::Hidden(index) => Ok(clean::hidden(&file, index)?.into()),
            Self::Clean(format, kept) => {
                let cleaning = clean::clean(format, &file, &kept);
                Ok(clean::pack(cleaning).map_err(anyhow::Error::from)?.into())
            }
            Self::Manga => json(&metadata::is_manga(file)),
            Self::Count => json(&Comic::open(file)?.page_count()),
            Self::Entry(entry) => Ok(Comic::open(file)?.entry_here(entry)?),
            Self::Color => json(&cover::color(&file)),
            Self::Flaw => json(&cover::flaw(&file)),
            Self::Cover => Ok(cover::from_image(&file).unwrap_or_default().into()),
            Self::Inside(format) => json(&inside::of_archive(format, file)?),
        }
    }
}

/// Whether what is costly may be done in this process.
pub fn is_here() -> bool {
    cfg!(test) || IS_HERE.load(Ordering::Relaxed)
}

/// Reads a file, and gives the answer as it is written.
pub async fn read(task: Task, file: impl Into<Input<'_>>) -> Result<Vec<u8>, AppError> {
    ask(task, file.into()).await?.map_err(AppError::from)
}

/// Takes an entry out of a comic, which can be too large for the memory.
pub async fn entry(entry: usize, file: Input<'_>, max_in_memory: u64) -> Result<Content, AppError> {
    let mut answer = Builder::with_memory(0, max_in_memory);
    let asked = ask_into(Task::Entry(entry), file, &mut answer).await?;
    asked.map_err(AppError::from)?;
    Ok(answer.finish().map_err(anyhow::Error::from)?)
}

/// The version for reading of a file for Kindle.
pub async fn kindle_to_epub(file: Input<'_>) -> Result<Content, AppError> {
    let mut answer = Builder::with_memory(0, 16 << 20);
    let asked = ask_into(Task::Kindle, file, &mut answer).await?;
    asked.map_err(AppError::from)?;
    Ok(answer.finish().map_err(anyhow::Error::from)?)
}

/// Same, for an answer in JSON.
pub async fn read_json<T: DeserializeOwned>(
    task: Task,
    file: impl Into<Input<'_>>,
) -> Result<T, AppError> {
    let answer = read(task, file).await?;
    serde_json::from_slice(&answer).map_err(|_| damaged())
}

/// Same, for programs: the inner error tells what is wrong with the file, and the outer one
/// that it could not be read for now.
pub async fn read_or_tell<T: DeserializeOwned>(
    task: Task,
    file: impl Into<Input<'_>>,
) -> Result<Result<T>, AppError> {
    let answer = ask(task, file.into()).await?;
    let answer = answer.map_err(|refusal| anyhow!(refusal.message));
    Ok(answer.and_then(|answer| serde_json::from_slice(&answer).context("the answer is too long")))
}

/// An image in hexadecimal digits, or why there is none.
type Drawn = Result<String, String>;

/// The pictures of an EPUB, as [`pages::draw_epub`] gives them. The error is one of the system
/// when it does not come from the file.
pub async fn pictures(
    file: impl Into<Input<'_>>,
    wanted: Vec<(i32, i32)>,
) -> Result<Vec<Result<Vec<u8>>>> {
    let drawn: Result<Vec<Drawn>> = read_or_tell(Task::Pictures(wanted), file)
        .await
        .map_err(|e| std::io::Error::other(format!("{e:?}")))?;
    let read = |image: Drawn| Ok(hex::decode(image.map_err(anyhow::Error::msg)?)?);
    Ok(drawn?.into_iter().map(read).collect())
}

/// The colour of a cover, or `None` if it cannot be read, whatever happens to the process.
pub async fn color(image: &[u8]) -> Result<Option<[u8; 3]>, AppError> {
    let color: Result<Option<[u8; 3]>> = read_or_tell(Task::Color, image).await?;
    Ok(color.unwrap_or_default())
}

/// What is wrong with a cover, if something is.
pub async fn flaw(image: &[u8]) -> Result<Option<Flaw>, AppError> {
    let flaw: Result<Option<Flaw>> = read_or_tell(Task::Flaw, image).await?;
    Ok(flaw.unwrap_or(Some(Flaw::Unreadable)))
}

/// The cover made from an image, or `None` if it cannot be read.
pub async fn cover(image: &[u8]) -> Result<Option<Vec<u8>>, AppError> {
    let cover = ask(Task::Cover, image.into()).await?.unwrap_or_default();
    Ok(Some(cover).filter(|cover| !cover.is_empty()))
}

/// A file made smaller, or why it stays as it is, and what was decided. The error tells that
/// this could not be done for now.
pub async fn clean(
    format: &'static str,
    file: impl Into<Input<'_>>,
    kept: clean::Kept,
) -> Result<clean::Cleaning, AppError> {
    let answer = ask(Task::Clean(format, kept), file.into()).await?.ok();
    Ok(answer.and_then(clean::unpack).unwrap_or_else(|| {
        let left = clean::Outcome::Left(clean::Reason::Failed);
        (left, Default::default(), Vec::new())
    }))
}

async fn ask(task: Task, file: Input<'_>) -> Result<Result<Vec<u8>, Refusal>, AppError> {
    let mut answer = Vec::new();
    let asked = ask_into(task, file, &mut answer).await?;
    Ok(asked.map(|()| answer))
}

/// Keeps the start of what goes through it: a refusal is short.
struct Start<'a> {
    to: &'a mut (dyn Write + Send),
    start: Vec<u8>,
}

impl Write for Start<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let size = self.to.write(bytes)?;
        let kept = MAX_REFUSAL.saturating_sub(self.start.len()).min(size);
        self.start.extend_from_slice(&bytes[..kept]);
        Ok(size)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.to.flush()
    }
}

/// What is written to `answer` is only the answer if it was not refused.
async fn ask_into(
    task: Task,
    file: Input<'_>,
    answer: &mut (dyn Write + Send),
) -> Result<Result<(), Refusal>, AppError> {
    if cfg!(test) {
        // The program of the tests is not the server.
        let file = match file {
            Input::Memory(bytes) => Bytes::copy_from_slice(bytes),
            Input::File(file) => map(file).map_err(|e| AppError::Internal(e.to_string()))?,
        };
        let work = tokio::task::spawn_blocking(move || task.work(file)).await;
        let work = work.unwrap_or_else(|e| Err(anyhow::Error::from(e).into()));
        let written = work.map(|content| answer.write_all(&content));
        return Ok(match written {
            Ok(written) => Ok(written.map_err(anyhow::Error::from)?),
            Err(refusal) => Err(refusal),
        });
    }
    let size = match file {
        // The copy of what comes through a pipe grows by doubling.
        Input::Memory(bytes) => bytes.len() * 3,
        Input::File(file) => file.metadata().map_or(0, |m| m.len() as usize),
    };
    let (memory, seconds, max, timeout) = match &task {
        // Nothing larger is sent.
        Task::Entry(_) => (
            MAX_MEMORY,
            MAX_SECONDS_OF_PAGE,
            u64::from(crate::comic::MAX_SENT_MIB) << 20,
            TIMEOUT,
        ),
        Task::Count => (MAX_MEMORY, MAX_SECONDS_OF_PAGE, MAX_ANSWER, TIMEOUT),
        Task::Clean(..) => (
            MAX_MEMORY_TO_CLEAN,
            MAX_SECONDS_TO_CLEAN,
            MAX_CLEANED,
            TIMEOUT_TO_CLEAN,
        ),
        Task::Text => (MAX_MEMORY, MAX_SECONDS, MAX_ANSWER_OF_TEXT, TIMEOUT),
        Task::Kindle => (MAX_MEMORY, MAX_SECONDS, MAX_UNPACKED_BYTES, TIMEOUT),
        _ => (MAX_MEMORY, MAX_SECONDS, MAX_ANSWER, TIMEOUT),
    };
    let _place = match &task {
        // One at a time, for hours.
        Task::Clean(..) => None,
        task => {
            let place = tokio::time::timeout(PATIENCE, task.places().acquire()).await;
            let place = place.map_err(|_| AppError::TooFast(5))?;
            Some(place.map_err(anyhow::Error::from)?)
        }
    };
    let memory = (memory + size / 1024).to_string();
    let server = program().map_err(|e| AppError::Internal(e.to_string()))?;
    let [name, detail] = task.arguments();
    let arguments = [
        "-c", LIMITS, "sh", &memory, seconds, &server, COMMAND, &name, &detail,
    ];
    let mut answer = Start {
        to: answer,
        start: Vec::new(),
    };
    match poppler::execute_into("sh", &arguments, file, max, timeout, &mut answer).await {
        Ok(status) if status.success() => Ok(Ok(())),
        Ok(status) if status.code() == Some(REFUSED) => {
            let refusal = serde_json::from_slice(&answer.start);
            Ok(Err(refusal.map_err(|_| damaged())?))
        }
        // The system had no memory left, or is being stopped.
        Ok(status) if status.signal() == Some(SIGKILL) => {
            Err(AppError::Internal("the process was killed".to_string()))
        }
        // The shell could not start this program.
        Ok(status) if matches!(status.code(), Some(126 | 127)) => Err(AppError::Internal(format!(
            "the process did not start: {status}"
        ))),
        Ok(status) => {
            tracing::warn!(?task, %status, "a file could not be read within the limits");
            Ok(Err(anyhow!(
                "reading the file takes too long or too much memory"
            )
            .into()))
        }
        Err(PdfError::File(e)) if e.is::<std::io::Error>() => Err(AppError::Internal(format!(
            "the process did not start: {e}"
        ))),
        Err(PdfError::File(e)) => Ok(Err(e.into())),
        Err(PdfError::NoTool) => Err(AppError::Internal("there is no shell".to_string())),
    }
}

/// Path of this program, even if another version has replaced it since.
pub fn program() -> std::io::Result<String> {
    let path = std::env::current_exe()?;
    Ok(match path.exists() {
        true => path.to_string_lossy().into_owned(),
        false => format!("/proc/{}/exe", std::process::id()),
    })
}

fn map(file: &File) -> std::io::Result<Bytes> {
    // SAFETY: this is the temporary file of a `Content`, where nothing writes any more.
    let map = unsafe { memmap2::Mmap::map(file)? };
    Ok(Bytes::from_owner(map))
}

/// The command line of the server: true if it was for this module.
pub fn run(arguments: &[String]) -> Result<bool> {
    let [name, arguments @ ..] = arguments else {
        return Ok(false);
    };
    if name != COMMAND {
        return Ok(false);
    }
    let [name, detail] = arguments else {
        bail!("usage: rayonne {COMMAND} TASK DETAIL < FILE");
    };
    let task = Task::parse(name, detail)?;
    IS_HERE.store(true, Ordering::Relaxed);
    let server = parent_id();
    std::thread::spawn(move || {
        while parent_id() == server {
            std::thread::sleep(LOOK);
        }
        // Nobody waits for the answer any more.
        std::process::exit(1);
    });
    let mut file = File::open("/dev/stdin").context("standard input")?;
    let about = file.metadata()?;
    let content = if about.is_file() && about.len() > 0 {
        map(&file)?
    } else {
        let mut content = Vec::new();
        file.read_to_end(&mut content)?;
        content.into()
    };
    // For `jpegtran`, that the cleaner waits for.
    let runtime = match task {
        Task::Clean(..) => {
            let mut runtime = tokio::runtime::Builder::new_multi_thread();
            Some(runtime.worker_threads(1).enable_all().build()?)
        }
        _ => None,
    };
    let _entered = runtime.as_ref().map(|runtime| runtime.enter());
    let (answer, code) = match task.work(content) {
        Ok(answer) => (answer, 0),
        Err(refusal) => (serde_json::to_vec(&refusal)?.into(), REFUSED),
    };
    let mut out = std::io::stdout().lock();
    out.write_all(&answer)?;
    out.flush()?;
    if code != 0 {
        std::process::exit(code);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_is_told_from_one_process_to_the_other() {
        for task in [
            Task::Metadata("EPUB"),
            Task::Text,
            Task::Kindle,
            Task::Chapters,
            Task::Isbns { is_epub: true },
            Task::Isbns { is_epub: false },
            Task::Declared,
            Task::Pictures(vec![(1, 2000), (3, 1500)]),
            Task::Pages,
            Task::Count,
            Task::Clean("CBZ", clean::Kept::default()),
            Task::Hidden(7),
            Task::Entry(12),
            Task::Color,
            Task::Flaw,
            Task::Cover,
        ] {
            let [name, detail] = task.arguments();
            let read = Task::parse(&name, &detail).unwrap();
            assert_eq!(format!("{task:?}"), format!("{read:?}"));
        }
        for (name, detail) in [("other", ""), ("metadata", "EXE"), ("entry", "-1")] {
            assert!(Task::parse(name, detail).is_err());
        }
    }

    #[test]
    fn those_who_read_do_not_wait_behind_added_files() {
        let added = Task::Metadata("EPUB").places();
        for task in [Task::Entry(0), Task::Count] {
            assert!(!std::ptr::eq(task.places(), added));
        }
    }

    #[test]
    fn only_its_own_command_is_taken() {
        let run = |arguments: &[&str]| {
            let arguments: Vec<String> = arguments.iter().map(|a| a.to_string()).collect();
            run(&arguments)
        };
        assert!(!run(&[]).unwrap());
        assert!(!run(&["worker"]).unwrap());
        assert!(run(&[COMMAND]).is_err());
        assert!(run(&[COMMAND, "other", ""]).is_err());
    }

    #[tokio::test]
    async fn what_is_wrong_is_told_with_its_code() {
        let error = read(Task::Entry(0), &b"PK, but not an archive".to_vec()).await;
        assert!(matches!(error, Err(AppError::Rejected(..))));
        let known = Refusal::from(AppError::Rejected("no_images", "none".to_string()));
        let known = serde_json::from_slice::<Refusal>(&serde_json::to_vec(&known).unwrap());
        let known = AppError::from(known.unwrap());
        assert!(matches!(known, AppError::Rejected("no_images", message) if message == "none"));

        let error = read_or_tell::<Vec<text::Passage>>(Task::Text, &b"no".to_vec()).await;
        assert_eq!(error.unwrap().unwrap_err().to_string(), "not an EPUB");
    }

    #[tokio::test]
    async fn the_limits_stop_a_process() {
        let run = |memory: &'static str, seconds: &'static str, script: &'static str| async move {
            let arguments = ["-c", LIMITS, "sh", memory, seconds, "sh", "-c", script];
            let nothing: &[u8] = &[];
            let work = poppler::execute("sh", &arguments, nothing, 100, TIMEOUT).await;
            let status = work.unwrap().1;
            (status.success(), status.signal() == Some(SIGKILL))
        };
        assert_eq!(run("2000000", "120", "true").await, (true, false));
        let endless = run("2000000", "1", "while :; do :; done").await;
        assert_eq!(endless, (false, false));
        assert_eq!(run("100", "120", "ls /").await, (false, false));
        assert_eq!(run("2000000", "120", "kill -9 $$").await, (false, true));
    }
}
