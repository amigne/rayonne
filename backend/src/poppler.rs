//! Reading PDFs with the tools of Poppler, JPEG images with `jpegtran`, and scans with
//! Tesseract, each in a process of its own: a damaged file cannot take the server down.

use std::fs::File;
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use anyhow::anyhow;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::content::Content;

/// What these tools need to know of the environment.
const KEPT: [&str; 3] = ["PATH", "LD_LIBRARY_PATH", "TESSDATA_PREFIX"];

/// Kilobytes. A few images of a small file can ask for much more. When no memory is left, the
/// system stops these tools before the server.
const LIMITS: &str = "{ echo 1000 >/proc/self/oom_score_adj; } 2>/dev/null; ulimit -c 0; ulimit -v 2000000 2>/dev/null; exec \"$@\"";
/// What the shell answers when it does not find a program, and when it cannot start it.
const NOT_FOUND: i32 = 127;
const NOT_STARTED: i32 = 126;
const SIGKILL: i32 = 9;

/// A file given to a tool.
#[derive(Clone, Copy)]
pub enum Input<'a> {
    Memory(&'a [u8]),
    /// The tool opens it, so that it does not hold all of it in memory: its first
    /// argument `-` becomes the path of the file.
    File(&'a File),
}

impl<'a> From<&'a Content> for Input<'a> {
    fn from(content: &'a Content) -> Self {
        content.file().map_or(Self::Memory(content), Self::File)
    }
}

impl<'a> From<&'a [u8]> for Input<'a> {
    fn from(bytes: &'a [u8]) -> Self {
        Self::Memory(bytes)
    }
}

impl<'a> From<&'a Vec<u8>> for Input<'a> {
    fn from(bytes: &'a Vec<u8>) -> Self {
        Self::Memory(bytes)
    }
}

/// Why a file could not be read.
#[derive(Debug)]
pub enum PdfError {
    /// The tool is not installed: not the fault of the file.
    NoTool,
    /// Also when the system is the cause: see [`PdfError::is_passing`].
    File(anyhow::Error),
}

impl PdfError {
    /// Whether it may well work later: the fault is that of the system, not of the file.
    pub fn is_passing(&self) -> bool {
        match self {
            Self::NoTool => true,
            Self::File(e) => e.is::<std::io::Error>(),
        }
    }

    /// Why a tool failed, from how it ended.
    pub fn from_status(status: ExitStatus, problem: String) -> Self {
        // Without memory, the system stops it.
        let is_system = matches!(status.code(), Some(NOT_FOUND | NOT_STARTED))
            || status.signal() == Some(SIGKILL);
        Self::File(match is_system {
            true => std::io::Error::other(problem).into(),
            false => anyhow!(problem),
        })
    }
}

/// Gives a PDF to a tool and returns up to `max` bytes of what it writes, even if the
/// tool then complains. What it wrote before the system stopped it is cut: it is not kept.
pub async fn run(
    tool: &str,
    arguments: &[&str],
    pdf: impl Into<Input<'_>>,
    max: u64,
    timeout: Duration,
) -> Result<Vec<u8>, PdfError> {
    let (output, status) = execute(tool, arguments, pdf, max, timeout).await?;
    if !status.success() {
        let problem = format!("the PDF is damaged or protected ({status})");
        let error = PdfError::from_status(status, problem);
        if output.is_empty() || error.is_passing() {
            return Err(error);
        }
    }
    Ok(output)
}

/// As `run`, but the tool must have nothing to complain about.
pub async fn run_whole(
    tool: &str,
    arguments: &[&str],
    file: impl Into<Input<'_>>,
    max: u64,
    timeout: Duration,
) -> Result<Vec<u8>, PdfError> {
    let (output, status) = execute(tool, arguments, file, max, timeout).await?;
    if !status.success() || output.is_empty() {
        let problem = format!("{tool} refused the file ({status})");
        return Err(PdfError::from_status(status, problem));
    }
    Ok(output)
}

pub async fn execute(
    tool: &str,
    arguments: &[&str],
    file: impl Into<Input<'_>>,
    max: u64,
    timeout: Duration,
) -> Result<(Vec<u8>, ExitStatus), PdfError> {
    let mut output = Vec::new();
    let status = execute_into(tool, arguments, file, max, timeout, &mut output).await?;
    Ok((output, status))
}

/// Same, for an output that can be too large for the memory.
pub async fn execute_into(
    tool: &str,
    arguments: &[&str],
    file: impl Into<Input<'_>>,
    max: u64,
    timeout: Duration,
    output: &mut (dyn std::io::Write + Send),
) -> Result<ExitStatus, PdfError> {
    let mut arguments = arguments.to_vec();
    let (stdin, bytes): (Stdio, &[u8]) = match file.into() {
        Input::Memory(bytes) => (Stdio::piped(), bytes),
        Input::File(file) => {
            if let Some(name) = arguments.iter_mut().find(|name| **name == "-") {
                *name = "/dev/stdin";
            }
            let file = file.try_clone().map_err(|e| PdfError::File(e.into()))?;
            (file.into(), &[])
        }
    };
    // Those that start with a shell set their own limits.
    let has_limits = tool == "sh";
    let limits: &[&str] = if has_limits {
        &[]
    } else {
        &["-c", LIMITS, "sh", tool]
    };
    let mut child = tokio::process::Command::new("sh")
        .args(limits)
        .args(arguments)
        .env_clear()
        .envs(std::env::vars_os().filter(|(name, _)| KEPT.iter().any(|kept| name == kept)))
        // Tesseract would use all the processors for one page.
        .env("OMP_THREAD_LIMIT", "1")
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => PdfError::NoTool,
            _ => PdfError::File(e.into()),
        })?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().expect("piped");
    let work = async {
        let mut stdout = stdout.take(max);
        let write = async {
            // An error here means that the tool gave up; its status says so.
            if let Some(mut stdin) = stdin {
                let _ = stdin.write_all(bytes).await;
            }
        };
        let read = async {
            let mut block = vec![0; 64 * 1024];
            loop {
                match stdout.read(&mut block).await? {
                    0 => return Ok::<_, std::io::Error>(()),
                    size => output.write_all(&block[..size])?,
                }
            }
        };
        let (_, read) = tokio::join!(write, read);
        read?;
        drop(stdout);
        child.wait().await
    };
    match tokio::time::timeout(timeout, work).await {
        Ok(Ok(status)) if !has_limits && status.code() == Some(NOT_FOUND) => Err(PdfError::NoTool),
        Ok(Ok(done)) => Ok(done),
        Ok(Err(e)) => Err(PdfError::File(e.into())),
        Err(_) => Err(PdfError::File(anyhow!("reading the file takes too long"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::pdf;

    #[tokio::test]
    async fn a_missing_tool_is_not_the_fault_of_the_file() {
        let time = Duration::from_secs(60);
        let found = run("rayonne-no-such-tool", &["-"], &[][..], 1 << 20, time).await;
        assert!(matches!(found, Err(PdfError::NoTool)), "{found:?}");
    }

    #[tokio::test]
    async fn what_the_system_does_is_not_the_fault_of_the_file() {
        for (script, is_passing) in [
            ("kill -KILL $$", true),
            ("exec /no/such/tool", true),
            ("exec /", true),
            ("ulimit -c 0; kill -XCPU $$", false),
            ("exit 1", false),
        ] {
            let time = Duration::from_secs(60);
            let run = run_whole("sh", &["-c", script], &[][..], 1 << 20, time).await;
            assert_eq!(run.unwrap_err().is_passing(), is_passing, "{script}");
        }
    }

    #[tokio::test]
    async fn what_was_written_before_the_system_stopped_a_tool_is_not_kept() {
        let time = Duration::from_secs(60);
        for (end, is_kept) in [("kill -KILL $$", false), ("exit 1", true)] {
            let script = format!("echo start; {end}");
            let run = run("sh", &["-c", &script], &[][..], 1 << 20, time).await;
            match run {
                Ok(output) => assert!(is_kept && output == b"start\n"),
                Err(error) => assert!(!is_kept && error.is_passing()),
            }
        }
    }

    #[tokio::test]
    async fn tools_cannot_take_all_the_memory() {
        let time = Duration::from_secs(60);
        // It keeps in memory the line that it reads, which has no end.
        let arguments = ["-c", "head -c 3000000000 /dev/zero | tail -n 1 | wc -c"];
        let (output, _) = execute("bash", &arguments, &[][..], 1 << 20, time)
            .await
            .unwrap();
        assert_ne!(String::from_utf8_lossy(&output).trim(), "3000000000");
    }

    #[tokio::test]
    async fn tools_read_a_large_file_from_the_disk() {
        let file = pdf(&["The Count of Monte Cristo", "Second page"]);
        let large = Content::on_disk(&file);
        for (tool, arguments) in [
            ("pdfinfo", &["-"][..]),
            ("pdftotext", &["-q", "-", "-"]),
            ("pdftoppm", &["-q", "-gray", "-scale-to", "50", "-"]),
            (
                "sh",
                &["-c", "exec \"$@\"", "sh", "pdftotext", "-q", "-", "-"],
            ),
        ] {
            let time = Duration::from_secs(60);
            let small = run(tool, arguments, &file, 1 << 20, time).await.unwrap();
            // Several can read it at the same time.
            let (one, two) = tokio::join!(
                run(tool, arguments, &large, 1 << 20, time),
                run(tool, arguments, &large, 1 << 20, time),
            );
            // `pdfinfo` only knows the size of a file that it opens.
            let shown = |output: Vec<u8>| -> Vec<String> {
                let output = String::from_utf8_lossy(&output).into_owned();
                let lines = output.lines().filter(|line| !line.starts_with("File size"));
                lines.map(str::to_string).collect()
            };
            let small = shown(small);
            assert!(small.len() > 1, "{tool}");
            assert_eq!(shown(one.unwrap()), small);
            assert_eq!(shown(two.unwrap()), small);
        }
    }
}
