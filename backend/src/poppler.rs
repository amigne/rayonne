//! Reading PDFs with the tools of Poppler, JPEG images with `jpegtran`, and scans with
//! Tesseract, each in a process of its own: a damaged file cannot take the server down.
//! Nothing is written to disk.

use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use anyhow::anyhow;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// What these tools need to know of the environment.
const KEPT: [&str; 3] = ["PATH", "LD_LIBRARY_PATH", "TESSDATA_PREFIX"];

/// Why a file could not be read.
#[derive(Debug)]
pub enum PdfError {
    /// The tool is not installed: not the fault of the file.
    NoTool,
    File(anyhow::Error),
}

/// Gives a PDF to a tool and returns up to `max` bytes of what it writes, even if the
/// tool then complains.
pub async fn run(
    tool: &str,
    arguments: &[&str],
    pdf: &[u8],
    max: u64,
    timeout: Duration,
) -> Result<Vec<u8>, PdfError> {
    let (output, status) = execute(tool, arguments, pdf, max, timeout).await?;
    if !status.success() && output.is_empty() {
        let problem = anyhow!("the PDF is damaged or protected ({status})");
        return Err(PdfError::File(problem));
    }
    Ok(output)
}

/// As `run`, but the tool must have nothing to complain about.
pub async fn run_whole(
    tool: &str,
    arguments: &[&str],
    file: &[u8],
    max: u64,
    timeout: Duration,
) -> Result<Vec<u8>, PdfError> {
    let (output, status) = execute(tool, arguments, file, max, timeout).await?;
    if !status.success() || output.is_empty() {
        return Err(PdfError::File(anyhow!(
            "{tool} refused the file ({status})"
        )));
    }
    Ok(output)
}

pub async fn execute(
    tool: &str,
    arguments: &[&str],
    file: &[u8],
    max: u64,
    timeout: Duration,
) -> Result<(Vec<u8>, ExitStatus), PdfError> {
    let mut child = tokio::process::Command::new(tool)
        .args(arguments)
        .env_clear()
        .envs(std::env::vars_os().filter(|(name, _)| KEPT.iter().any(|kept| name == kept)))
        // Tesseract would use all the processors for one page.
        .env("OMP_THREAD_LIMIT", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => PdfError::NoTool,
            _ => PdfError::File(e.into()),
        })?;
    let mut stdin = child.stdin.take().expect("piped");
    let stdout = child.stdout.take().expect("piped");
    let work = async {
        let mut output = Vec::new();
        let mut stdout = stdout.take(max);
        let write = async {
            // An error here means that the tool gave up; its status says so.
            let _ = stdin.write_all(file).await;
            drop(stdin);
        };
        let (_, read) = tokio::join!(write, stdout.read_to_end(&mut output));
        read?;
        drop(stdout);
        Ok::<_, std::io::Error>((output, child.wait().await?))
    };
    match tokio::time::timeout(timeout, work).await {
        Ok(Ok(done)) => Ok(done),
        Ok(Err(e)) => Err(PdfError::File(e.into())),
        Err(_) => Err(PdfError::File(anyhow!("reading the file takes too long"))),
    }
}
