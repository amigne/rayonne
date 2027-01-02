//! A whole file, for what cannot read one in pieces, such as archives and the tools for PDF.
//!
//! A small one is in memory. A large one is in a temporary file, that is read as if it were
//! in memory: the system keeps in memory the parts that are used, as long as there is room.
//! This file never has a name after it was opened, so that nothing is left of it when it is
//! closed, even if the server is killed.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::ops::Deref;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use axum::body::Bytes;

use crate::storage;

/// Largest file that is held in memory.
const MAX_IN_MEMORY: u64 = 64 << 20;
/// Room that temporary files leave on the disk.
const RESERVE: u64 = 256 << 20;
/// How often this is checked.
const CHECKED: u64 = 64 << 20;

#[derive(Clone)]
pub struct Content {
    bytes: Bytes,
    file: Option<Arc<File>>,
}

impl Content {
    /// The temporary file of a large content.
    pub fn file(&self) -> Option<&File> {
        self.file.as_deref()
    }
}

/// The same content, in a temporary file.
pub fn aside(content: Content) -> io::Result<Content> {
    if content.file.is_some() {
        return Ok(content);
    }
    let mut file = Builder::with_memory(content.len() as u64, 0);
    file.write_all(&content)?;
    file.finish()
}

impl Deref for Content {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl From<Vec<u8>> for Content {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            bytes: bytes.into(),
            file: None,
        }
    }
}

impl From<Bytes> for Content {
    fn from(bytes: Bytes) -> Self {
        Self { bytes, file: None }
    }
}

impl From<Content> for Bytes {
    fn from(content: Content) -> Self {
        content.bytes
    }
}

/// Receives a content. A program can write to it as to a file.
pub struct Builder {
    memory: Vec<u8>,
    file: Option<File>,
    size: u64,
    expected: u64,
    max_in_memory: u64,
}

impl Builder {
    /// `size` is what is expected, or zero.
    pub fn new(size: u64) -> Self {
        let memory = match size <= MAX_IN_MEMORY {
            true => Vec::with_capacity(size as usize),
            false => Vec::new(),
        };
        Self {
            memory,
            file: None,
            size: 0,
            expected: size,
            max_in_memory: MAX_IN_MEMORY,
        }
    }

    /// Same, for one that goes to a file sooner.
    pub fn with_memory(size: u64, max_in_memory: u64) -> Self {
        Self {
            max_in_memory,
            ..Self::new(if size > max_in_memory { u64::MAX } else { size })
        }
    }

    pub fn finish(self) -> io::Result<Content> {
        let Some(file) = self.file else {
            return Ok(self.memory.into());
        };
        // SAFETY: a mapping must not change while it is read. The file has no name and is
        // only open here, where nothing writes to it any more.
        let map = unsafe { memmap2::Mmap::map(&file)? };
        Ok(Content {
            bytes: Bytes::from_owner(map),
            file: Some(Arc::new(file)),
        })
    }
}

impl Write for Builder {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let size = self.size + bytes.len() as u64;
        if self.file.is_none() {
            if size.max(self.expected) <= self.max_in_memory {
                self.memory.extend_from_slice(bytes);
                self.size = size;
                return Ok(bytes.len());
            }
            ensure_room()?;
            let mut file = temporary()?;
            file.write_all(&self.memory)?;
            self.memory = Vec::new();
            self.file = Some(file);
        } else if size / CHECKED != self.size / CHECKED {
            ensure_room()?;
        }
        if let Some(file) = &mut self.file {
            file.write_all(bytes)?;
        }
        self.size = size;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Refuses to go on when the temporary folder is nearly full.
pub fn ensure_room() -> io::Result<()> {
    match storage::room(&std::env::temp_dir()) {
        Some(room) if room < RESERVE => Err(io::Error::new(
            io::ErrorKind::StorageFull,
            "no room left for temporary files",
        )),
        _ => Ok(()),
    }
}

/// A file without a name, that nobody else can open.
pub fn temporary() -> io::Result<File> {
    let path = std::env::temp_dir().join(format!("rayonne-{}", uuid::Uuid::new_v4().simple()));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    std::fs::remove_file(&path)?;
    Ok(file)
}

/// Names of the temporary files and folders that a sudden stop can leave.
pub const EXPORT: &str = "rayonne-export-";
pub const WEBDAV: &str = "rayonne-webdav-";

/// Removes what exports and imports left in the temporary folder when the server stopped
/// suddenly. Another server can use the same folder: only what is older than any of them.
pub fn clean_temporary(folder: &Path, before: SystemTime) -> io::Result<usize> {
    let mut removed = 0;
    for entry in std::fs::read_dir(folder)?.flatten() {
        let name = entry.file_name();
        let is_ours = name.to_str().is_some_and(|name| {
            let id = name.strip_prefix(EXPORT).or(name.strip_prefix(WEBDAV));
            // SQLite adds files next to its own.
            let id = id.and_then(|id| id.get(..36));
            id.is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        });
        // Not followed if it is a link.
        let Ok(about) = entry.metadata() else {
            continue;
        };
        if !is_ours || !about.modified().is_ok_and(|moment| moment < before) {
            continue;
        }
        let done = match about.is_dir() {
            true => std::fs::remove_dir_all(entry.path()),
            false => std::fs::remove_file(entry.path()),
        };
        // It can be someone else's, and does not hold the others.
        match done {
            Ok(()) => removed += 1,
            Err(e) => tracing::warn!(error = %e, "removing an old temporary file"),
        }
    }
    Ok(removed)
}

#[cfg(test)]
impl Content {
    /// A content in a temporary file, whatever its size.
    pub fn on_disk(bytes: &[u8]) -> Self {
        let mut content = Builder::new(0);
        content.max_in_memory = 0;
        content.write_all(bytes).unwrap();
        content.finish().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_content_is_the_same_on_the_disk() {
        let mut content = Builder::new(0);
        content.max_in_memory = 10;
        for part in [&b"0123"[..], b"456789", b"abc", b"", b"def"] {
            content.write_all(part).unwrap();
        }
        let content = content.finish().unwrap();
        assert!(content.file().is_some());
        assert_eq!(&content[..], b"0123456789abcdef");
        // It outlives the first that held it.
        let copy = content.clone();
        drop(content);
        assert_eq!(Bytes::from(copy), "0123456789abcdef");

        let mut small = Builder::new(3);
        small.write_all(b"abc").unwrap();
        let small = small.finish().unwrap();
        assert!(small.file().is_none() && &small[..] == b"abc");
    }

    #[test]
    fn what_a_sudden_stop_left_is_removed_later() {
        let folder = std::env::temp_dir().join(format!("rayonne-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        let id = uuid::Uuid::new_v4();
        let export = folder.join(format!("{EXPORT}{id}.db"));
        let import = folder.join(format!("{WEBDAV}{id}"));
        let others = [
            folder.join(format!("{EXPORT}of-someone.db")),
            folder.join("x"),
        ];
        std::fs::create_dir(&import).unwrap();
        std::fs::write(import.join("metadata.db"), b"x").unwrap();
        for file in others.iter().chain([&export]) {
            std::fs::write(file, b"x").unwrap();
        }
        let now = SystemTime::now();
        let hour = std::time::Duration::from_secs(3600);
        assert_eq!(clean_temporary(&folder, now - hour).unwrap(), 0);
        assert_eq!(clean_temporary(&folder, now + hour).unwrap(), 2);
        assert!(!export.exists() && !import.exists());
        assert!(others.iter().all(|file| file.exists()));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
