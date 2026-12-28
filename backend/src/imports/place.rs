//! Where the files of a Calibre library come from.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use reqwest::header::{
    HeaderMap, ACCEPT_ENCODING, CONTENT_RANGE, ETAG, IF_RANGE, RANGE, RETRY_AFTER,
};
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde::{Deserialize, Serialize};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;

use crate::error::AppError;
use crate::storage;
use crate::webdav::{self, WebDavSource};

const CATALOGUE: &str = "metadata.db";

pub enum Place {
    Folder(PathBuf),
    WebDav(Remote),
}

pub struct Remote {
    client: Client,
    base: Url,
    source: WebDavSource,
}

#[derive(Debug, PartialEq)]
pub enum Got {
    /// The whole file.
    File,
    Missing,
    TooLarge,
}

/// Bytes to write before looking again whether the disk has room.
const ROOM_EACH: u64 = 16 << 20;

/// Checks that this much more leaves the reserve free on the disk of a file.
fn has_room(file: &Path, reserve: u64, more: u64) -> std::io::Result<()> {
    let room = file.parent().and_then(storage::room);
    match room.is_none_or(|room| room >= reserve.saturating_add(more)) {
        true => Ok(()),
        false => Err(ErrorKind::StorageFull.into()),
    }
}

/// Why a file did not come. It may next time.
#[derive(Debug)]
pub enum Trouble {
    /// The source does not answer, or with an error.
    Unreachable,
    /// It stopped in the middle. What came is kept, if the rest can be asked for.
    Cut,
    Refused,
    /// The source asks to wait, for this many seconds if it says so.
    Limited(Option<u64>),
    NoLibrary,
    /// Only this file is concerned.
    Unreadable,
    /// The temporary folder.
    Local(std::io::Error),
}

/// What has to be known of a file to ask for the rest of it.
#[derive(Serialize, Deserialize)]
struct Beginning {
    path: String,
    /// Changes with the content.
    tag: String,
    size: u64,
}

impl Place {
    /// Checks where the address leads, each time.
    pub async fn web_dav(
        base: Url,
        source: WebDavSource,
        local_hosts: &[String],
    ) -> Result<Self, AppError> {
        let client = webdav::connect(&base, local_hosts).await?;
        Ok(Self::WebDav(Remote {
            client,
            base,
            source,
        }))
    }

    /// Writes a file of the library to `to`, or the rest of it, and leaves `reserve` bytes
    /// free. `came` follows its size.
    pub async fn get(
        &self,
        path: &str,
        to: &Path,
        limit: u64,
        reserve: u64,
        came: &AtomicU64,
    ) -> Result<Got, Trouble> {
        let got = match self {
            Self::Folder(root) => copy(root, path, to, limit, reserve, came).await,
            Self::WebDav(remote) => remote.get(path, to, limit, reserve, came).await,
        };
        if matches!(got, Err(Trouble::Local(_)) | Ok(Got::TooLarge)) {
            // What came would only take the room that is missing.
            for file in [to.to_path_buf(), to.with_extension("json")] {
                std::fs::remove_file(file)
                    .or_else(ignore_missing)
                    .map_err(Trouble::Local)?;
            }
        }
        got
    }

    /// Whether the library is there: otherwise, the trouble is not that of one file.
    pub async fn check(&self) -> Result<(), Trouble> {
        match self {
            Self::Folder(root) => match tokio::fs::metadata(root.join(CATALOGUE)).await {
                Ok(_) => Ok(()),
                Err(_) => Err(Trouble::NoLibrary),
            },
            Self::WebDav(remote) => {
                let request = remote.request(CATALOGUE).header(RANGE, "bytes=0-0");
                let answer = request.send().await.map_err(|_| Trouble::Unreachable)?;
                match status(answer.status(), answer.headers())? {
                    true => Ok(()),
                    false => Err(Trouble::NoLibrary),
                }
            }
        }
    }
}

async fn copy(
    root: &Path,
    path: &str,
    to: &Path,
    limit: u64,
    reserve: u64,
    came: &AtomicU64,
) -> Result<Got, Trouble> {
    let find = async || {
        let (root, from) = (root.canonicalize()?, root.join(path).canonicalize()?);
        // A link could lead anywhere.
        if !from.starts_with(root) {
            return Err(ErrorKind::NotFound.into());
        }
        let size = tokio::fs::metadata(&from).await?.len();
        Ok::<_, std::io::Error>((from, size))
    };
    let (from, size) = match find().await {
        Ok(found) => found,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Got::Missing),
        Err(_) => return Err(Trouble::Unreadable),
    };
    if size > limit {
        return Ok(Got::TooLarge);
    }
    has_room(to, reserve, size).map_err(Trouble::Local)?;
    let mut from = File::open(from).await.map_err(|_| Trouble::Unreadable)?;
    let mut file = File::create(to).await.map_err(Trouble::Local)?;
    // Both can fail: only a full disk is not about this file.
    tokio::io::copy(&mut from, &mut file)
        .await
        .map_err(|e| match e.kind() {
            ErrorKind::StorageFull => Trouble::Local(e),
            _ => Trouble::Unreadable,
        })?;
    file.flush().await.map_err(Trouble::Local)?;
    came.store(size, Ordering::Relaxed);
    Ok(Got::File)
}

/// Whether there is something. The others are troubles.
fn status(status: StatusCode, headers: &HeaderMap) -> Result<bool, Trouble> {
    match status {
        StatusCode::NOT_FOUND | StatusCode::GONE => Ok(false),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Trouble::Refused),
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
            Err(Trouble::Limited(retry_after(headers)))
        }
        status if status.is_success() => Ok(true),
        _ => Err(Trouble::Unreachable),
    }
}

/// In seconds. It can also be a date.
fn retry_after(headers: &HeaderMap) -> Option<u64> {
    let text = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    text.parse().ok().or_else(|| {
        let date = httpdate::parse_http_date(text).ok()?;
        Some(date.duration_since(SystemTime::now()).ok()?.as_secs())
    })
}

/// First byte and whole size, from `bytes 5-9/10`.
fn range(headers: &HeaderMap) -> Option<(u64, u64)> {
    let text = headers.get(CONTENT_RANGE)?.to_str().ok()?;
    let (part, size) = text.strip_prefix("bytes ")?.split_once('/')?;
    Some((part.split_once('-')?.0.parse().ok()?, size.parse().ok()?))
}

/// Weak ones do not promise that each byte is the same.
fn strong_tag(headers: &HeaderMap) -> Option<String> {
    let tag = headers.get(ETAG)?.to_str().ok()?;
    tag.starts_with('"').then(|| tag.to_string())
}

impl Remote {
    fn request(&self, path: &str) -> RequestBuilder {
        // Never log the address, which tells the names of folders, nor the credentials.
        self.client
            .get(webdav::file_url(&self.base, &self.source.remote_path, path))
            .basic_auth(&self.source.username, Some(&self.source.password))
            // The sizes and the ranges are those of the file.
            .header(ACCEPT_ENCODING, "identity")
    }

    async fn get(
        &self,
        path: &str,
        to: &Path,
        limit: u64,
        reserve: u64,
        came: &AtomicU64,
    ) -> Result<Got, Trouble> {
        let note = to.with_extension("json");
        let local = Trouble::Local;
        let beginning = std::fs::read(&note).ok();
        let beginning = beginning.and_then(|text| serde_json::from_slice(&text).ok());
        let beginning = beginning.filter(|b: &Beginning| b.path == path);
        let have = match &beginning {
            Some(b) => std::fs::metadata(to).map_or(0, |file| file.len().min(b.size)),
            None => 0,
        };

        let mut request = self.request(path);
        if let Some(beginning) = beginning.as_ref().filter(|_| have > 0) {
            request = request
                .header(RANGE, format!("bytes={have}-"))
                .header(IF_RANGE, &beginning.tag);
        }
        let mut answer = request.send().await.map_err(|_| Trouble::Unreachable)?;
        let forget = || std::fs::remove_file(&note).or_else(ignore_missing);
        if answer.status() == StatusCode::RANGE_NOT_SATISFIABLE {
            forget().map_err(local)?;
            return Err(Trouble::Cut);
        }
        if !status(answer.status(), answer.headers())? {
            return Ok(Got::Missing);
        }

        let tag = strong_tag(answer.headers());
        let goes_on = answer.status() == StatusCode::PARTIAL_CONTENT;
        let mut size = 0;
        if goes_on {
            let same = beginning.as_ref().is_some_and(|b| {
                range(answer.headers()) == Some((have, b.size))
                    && tag.as_ref().is_none_or(|tag| *tag == b.tag)
            });
            if !same {
                forget().map_err(local)?;
                return Err(Trouble::Cut);
            }
            size = have;
        }
        let whole = answer.content_length().map(|rest| size + rest);
        if whole.is_some_and(|whole| whole > limit) {
            return Ok(Got::TooLarge);
        }
        has_room(to, reserve, whole.map_or(0, |whole| whole - size)).map_err(local)?;

        let mut file = match goes_on {
            true => File::options().append(true).open(to).await,
            false => {
                forget().map_err(local)?;
                File::create(to).await
            }
        }
        .map_err(local)?;
        if let (false, Some(tag), Some(size)) = (goes_on, tag, whole) {
            let path = path.to_string();
            let text = serde_json::to_vec(&Beginning { path, tag, size }).unwrap_or_default();
            std::fs::write(&note, text).map_err(local)?;
        }
        came.store(size, Ordering::Relaxed);
        let mut checked = size;
        loop {
            // The announced size may be missing or wrong.
            let piece = match answer.chunk().await {
                Ok(Some(piece)) => piece,
                Ok(None) => break,
                Err(_) => {
                    file.flush().await.map_err(local)?;
                    return Err(Trouble::Cut);
                }
            };
            size += piece.len() as u64;
            if size > limit {
                forget().map_err(local)?;
                return Ok(Got::TooLarge);
            }
            if size - checked >= ROOM_EACH {
                has_room(to, reserve, 0).map_err(local)?;
                checked = size;
            }
            file.write_all(&piece).await.map_err(local)?;
            came.store(size, Ordering::Relaxed);
        }
        file.flush().await.map_err(local)?;
        if whole.is_some_and(|whole| whole != size) {
            return Err(Trouble::Cut);
        }
        forget().map_err(local)?;
        Ok(Got::File)
    }
}

fn ignore_missing(e: std::io::Error) -> std::io::Result<()> {
    match e.kind() {
        ErrorKind::NotFound => Ok(()),
        _ => Err(e),
    }
}
