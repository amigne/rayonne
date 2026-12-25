//! Import of Calibre libraries over WebDAV, such as from Nextcloud.
//!
//! Users have no access to the files of the server, so what is needed is downloaded to a
//! temporary folder, then imported like any folder (`CalibreLibrary::open`).
//!
//! How it works:
//! - credentials are given at each call, and never stored nor logged;
//! - HTTPS is required;
//! - only metadata.db, then the files and covers it mentions, are downloaded, and not
//!   the whole remote folder;
//! - remote files that are missing are skipped.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use reqwest::Url;
use serde::Deserialize;

use crate::calibre::CalibreLibrary;

/// How to connect, given by the user and never stored.
#[derive(Deserialize)]
pub struct WebDavSource {
    /// Base address of the WebDAV server (HTTPS), such as
    /// `https://cloud.example.org/remote.php/dav/files/alice`.
    pub url: String,
    pub username: String,
    pub password: String,
    /// Remote folder of the Calibre library, which contains metadata.db.
    pub remote_path: String,
}

/// Temporary folder, removed when it is dropped.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Result<Self> {
        let path = std::env::temp_dir().join(format!("rayonne-webdav-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).with_context(|| format!("creating {}", path.display()))?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Checks the base address: HTTPS, with a host.
fn base_url(source: &WebDavSource) -> Result<Url> {
    let url = Url::parse(source.url.trim_end_matches('/'))
        .map_err(|_| anyhow!("invalid WebDAV address"))?;
    if url.scheme() != "https" {
        return Err(anyhow!("WebDAV: only HTTPS is allowed"));
    }
    if url.host_str().is_none() {
        return Err(anyhow!("WebDAV: the host is missing"));
    }
    Ok(url)
}

/// Address of a file, with each part of its path encoded.
fn file_url(base: &Url, remote_path: &str, rel: &str) -> Result<Url> {
    let mut url = base.clone();
    {
        let mut segs = url
            .path_segments_mut()
            .map_err(|_| anyhow!("invalid WebDAV address"))?;
        for part in remote_path
            .split('/')
            .chain(rel.split('/'))
            .filter(|s| !s.is_empty())
        {
            segs.push(part);
        }
    }
    Ok(url)
}

/// Downloads a remote file. `Ok(None)` if there is none (404).
async fn get_optional(
    client: &reqwest::Client,
    url: Url,
    source: &WebDavSource,
) -> Result<Option<Vec<u8>>> {
    // Never log the whole address, which tells the names of folders, nor the credentials.
    let resp = client
        .get(url)
        .basic_auth(&source.username, Some(&source.password))
        .send()
        .await
        .map_err(|e| anyhow!("WebDAV: connection failed ({})", sanitize(&e)))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(anyhow!("WebDAV: credentials refused"));
    }
    if !resp.status().is_success() {
        return Err(anyhow!("WebDAV: answer {}", resp.status().as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| anyhow!("WebDAV: download interrupted ({})", sanitize(&e)))?;
    Ok(Some(bytes.to_vec()))
}

/// Error of reqwest without the address, which could contain credentials.
fn sanitize(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "timeout".to_string()
    } else if e.is_connect() {
        "cannot connect".to_string()
    } else {
        "network error".to_string()
    }
}

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("Rayonne")
        // A redirect could lead to plain HTTP or to an internal address.
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(60))
        .build()
        .context("WebDAV client")
}

/// Downloads metadata.db to a temporary folder and opens the library. This is enough
/// for the report that precedes an import.
pub async fn fetch_metadata(source: &WebDavSource) -> Result<(TempDir, CalibreLibrary)> {
    let base = base_url(source)?;
    let client = client()?;
    let tmp = TempDir::new()?;

    let db_url = file_url(&base, &source.remote_path, "metadata.db")?;
    let bytes = get_optional(&client, db_url, source)
        .await
        .context("downloading metadata.db")?
        .ok_or_else(|| anyhow!("there is no metadata.db in this remote folder"))?;
    std::fs::write(tmp.path().join("metadata.db"), &bytes).context("writing metadata.db")?;

    let lib = CalibreLibrary::open(tmp.path())
        .map_err(|e| anyhow!("reading the remote Calibre library: {e}"))?;
    Ok((tmp, lib))
}

/// Downloads the files and covers of the books to the temporary folder. Those that are
/// missing are skipped.
pub async fn fetch_referenced(
    source: &WebDavSource,
    tmp: &TempDir,
    lib: &CalibreLibrary,
) -> Result<()> {
    let base = base_url(source)?;
    let client = client()?;

    for book in &lib.books {
        let book_dir = tmp.path().join(&book.path);
        std::fs::create_dir_all(&book_dir)
            .with_context(|| format!("creating {}", book_dir.display()))?;

        for fmt in &book.formats {
            let name = format!("{}.{}", fmt.name, fmt.format.to_lowercase());
            let rel = format!("{}/{}", book.path, name);
            let url = file_url(&base, &source.remote_path, &rel)?;
            if let Some(bytes) = get_optional(&client, url, source).await? {
                std::fs::write(book_dir.join(&name), &bytes)
                    .with_context(|| format!("writing {name}"))?;
            }
        }

        if book.has_cover {
            let rel = format!("{}/cover.jpg", book.path);
            let url = file_url(&base, &source.remote_path, &rel)?;
            if let Some(bytes) = get_optional(&client, url, source).await? {
                std::fs::write(book_dir.join("cover.jpg"), &bytes).context("writing cover.jpg")?;
            }
        }
    }
    Ok(())
}
