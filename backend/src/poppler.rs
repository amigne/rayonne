//! Reading PDFs with the tools of Poppler, each in a process of its own: a
//! damaged file cannot take the server down. Nothing is written to disk.

use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Why a PDF could not be read.
#[derive(Debug)]
pub enum PdfError {
    /// Poppler is not installed: not the fault of the file.
    NoTool,
    File(anyhow::Error),
}

/// Gives a PDF to a tool and returns up to `max` bytes of what it writes.
pub async fn run(
    tool: &str,
    arguments: &[&str],
    pdf: &[u8],
    max: u64,
    timeout: Duration,
) -> Result<Vec<u8>, PdfError> {
    let mut child = tokio::process::Command::new(tool)
        .args(arguments)
        .env_clear()
        .envs(std::env::vars_os().filter(|(name, _)| name == "PATH" || name == "LD_LIBRARY_PATH"))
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
            let _ = stdin.write_all(pdf).await;
            drop(stdin);
        };
        let (_, read) = tokio::join!(write, stdout.read_to_end(&mut output));
        read?;
        drop(stdout);
        Ok::<_, std::io::Error>((output, child.wait().await?))
    };
    let result = async {
        let (output, status) = tokio::time::timeout(timeout, work)
            .await
            .context("reading the PDF takes too long")??;
        if !status.success() && output.is_empty() {
            bail!("the PDF is damaged or protected ({status})");
        }
        Ok(output)
    };
    result.await.map_err(PdfError::File)
}
