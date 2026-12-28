//! Reads files that people send in a process of its own: the server starts itself again
//! (`rayonne read-file`), with limits of memory and of processor time. A file made to take
//! hours, or all the memory, then only fails to be read.

use std::fs::File;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use axum::body::Bytes;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::archive::damaged;
use crate::comic::Comic;
use crate::error::{AppError, CODES};
use crate::poppler::{self, Input, PdfError};
use crate::{contents, isbn, metadata, text};

/// The command that reads one file.
const COMMAND: &str = "read-file";
/// Kilobytes of addresses beyond the file itself, and seconds of processor.
const LIMITS: &str = "ulimit -v \"$1\" 2>/dev/null; ulimit -t \"$2\"; shift 2; exec \"$@\"";
const MAX_MEMORY: usize = 2_000_000;
/// Far more than large files need on a small computer.
const MAX_SECONDS: &str = "120";
/// Others can use the processor too.
const TIMEOUT: Duration = Duration::from_secs(1800);
const MAX_ANSWER: u64 = 512 << 20;
/// The process ends with this code after it wrote a [`Refusal`].
const REFUSED: i32 = 3;

/// Whether this is the process that reads.
static IS_HERE: AtomicBool = AtomicBool::new(false);

/// What to read in a file.
#[derive(Clone, Copy, Debug)]
pub enum Task {
    /// Its metadata, for a format: a [`metadata::ExtractedMeta`].
    Metadata(&'static str),
    /// The passages of an EPUB.
    Text,
    /// The chapters of an EPUB.
    Chapters,
    /// What an EPUB or a comic says of its ISBN.
    Isbns { is_epub: bool },
    /// The content of an entry of a comic, as it is.
    Entry(usize),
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
    fn arguments(self) -> [String; 2] {
        let (name, detail) = match self {
            Self::Metadata(format) => ("metadata", format.to_string()),
            Self::Text => ("text", String::new()),
            Self::Chapters => ("chapters", String::new()),
            Self::Isbns { is_epub: true } => ("isbns", "EPUB".to_string()),
            Self::Isbns { is_epub: false } => ("isbns", "CBZ".to_string()),
            Self::Entry(entry) => ("entry", entry.to_string()),
        };
        [name.to_string(), detail]
    }

    fn parse(name: &str, detail: &str) -> Result<Self> {
        Ok(match name {
            "metadata" => {
                let format = metadata::supported(detail);
                Self::Metadata(format.map_err(|_| anyhow!("unknown format"))?)
            }
            "text" => Self::Text,
            "chapters" => Self::Chapters,
            "isbns" => Self::Isbns {
                is_epub: detail == "EPUB",
            },
            "entry" => Self::Entry(detail.parse().context("position of the entry")?),
            _ => bail!("unknown task"),
        })
    }

    fn work(self, file: Bytes) -> Result<Vec<u8>, Refusal> {
        fn json(answer: &impl Serialize) -> Result<Vec<u8>, Refusal> {
            serde_json::to_vec(answer).map_err(|e| anyhow::Error::from(e).into())
        }
        match self {
            Self::Metadata(format) => json(&metadata::of_archive(format, file)?),
            Self::Text => json(&text::epub(&file)?),
            Self::Chapters => json(&contents::epub(&file)?),
            Self::Isbns { is_epub } => json(&isbn::of_archive(is_epub, file)),
            Self::Entry(entry) => Ok(Comic::open(file)?.entry_here(entry)?),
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

/// Same, for an answer in JSON.
pub async fn read_json<T: DeserializeOwned>(
    task: Task,
    file: impl Into<Input<'_>>,
) -> Result<T, AppError> {
    let answer = read(task, file).await?;
    serde_json::from_slice(&answer).map_err(|_| damaged())
}

/// Same, for programs: the error tells what is wrong with the file.
pub async fn read_or_tell<T: DeserializeOwned>(
    task: Task,
    file: impl Into<Input<'_>>,
) -> Result<T> {
    let answer = ask(task, file.into())
        .await
        .map_err(|_| anyhow!("the file cannot be read"))?
        .map_err(|refusal| anyhow!(refusal.message))?;
    serde_json::from_slice(&answer).context("the answer is too long")
}

async fn ask(task: Task, file: Input<'_>) -> Result<Result<Vec<u8>, Refusal>, AppError> {
    if cfg!(test) {
        // The program of the tests is not the server.
        let file = match file {
            Input::Memory(bytes) => Bytes::copy_from_slice(bytes),
            Input::File(file) => map(file).map_err(|e| AppError::Internal(e.to_string()))?,
        };
        let work = tokio::task::spawn_blocking(move || task.work(file)).await;
        return Ok(work.unwrap_or_else(|e| Err(anyhow::Error::from(e).into())));
    }
    let size = match file {
        Input::Memory(bytes) => bytes.len(),
        Input::File(file) => file.metadata().map_or(0, |m| m.len() as usize),
    };
    // A copy of what comes through a pipe grows by doubling.
    let memory = (MAX_MEMORY + size / 1024 * 3).to_string();
    let server = program().map_err(|e| AppError::Internal(e.to_string()))?;
    let [name, detail] = task.arguments();
    let arguments = [
        "-c",
        LIMITS,
        "sh",
        &memory,
        MAX_SECONDS,
        &server,
        COMMAND,
        &name,
        &detail,
    ];
    match poppler::execute("sh", &arguments, file, MAX_ANSWER, TIMEOUT).await {
        Ok((answer, status)) if status.success() => Ok(Ok(answer)),
        Ok((answer, status)) if status.code() == Some(REFUSED) => {
            let refusal = serde_json::from_slice(&answer);
            Ok(Err(refusal.map_err(|_| damaged())?))
        }
        Ok((_, status)) => {
            tracing::warn!(?task, %status, "a file could not be read within the limits");
            Ok(Err(anyhow!(
                "reading the file takes too long or too much memory"
            )
            .into()))
        }
        Err(PdfError::File(e)) => Ok(Err(e.into())),
        Err(PdfError::NoTool) => Err(AppError::Internal("there is no shell".to_string())),
    }
}

/// Path of this program, even if another version has replaced it since.
fn program() -> std::io::Result<String> {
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
    let mut file = File::open("/dev/stdin").context("standard input")?;
    let about = file.metadata()?;
    let content = if about.is_file() && about.len() > 0 {
        map(&file)?
    } else {
        let mut content = Vec::new();
        file.read_to_end(&mut content)?;
        content.into()
    };
    let (answer, code) = match task.work(content) {
        Ok(answer) => (answer, 0),
        Err(refusal) => (serde_json::to_vec(&refusal)?, REFUSED),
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
            Task::Chapters,
            Task::Isbns { is_epub: true },
            Task::Isbns { is_epub: false },
            Task::Entry(12),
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
        assert_eq!(error.unwrap_err().to_string(), "not an EPUB");
    }

    #[tokio::test]
    async fn the_limits_stop_a_process() {
        let run = |memory: &'static str, seconds: &'static str, script: &'static str| async move {
            let arguments = ["-c", LIMITS, "sh", memory, seconds, "sh", "-c", script];
            let nothing: &[u8] = &[];
            let work = poppler::execute("sh", &arguments, nothing, 100, TIMEOUT).await;
            work.unwrap().1.success()
        };
        assert!(run("2000000", "120", "true").await);
        assert!(!run("2000000", "1", "while :; do :; done").await);
        assert!(!run("100", "120", "ls /").await);
    }
}
