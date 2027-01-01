//! Encrypted object storage.
//!
//! Objects have neutral names, unrelated to their content, and are encrypted
//! before they reach a backend (see [`crate::sealed`]). Two backends implement
//! [`ObjectStore`]: local disk ([`LocalStore`]) and S3 ([`crate::s3::S3Store`]).

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::PathBuf;
use std::time::SystemTime;

use anyhow::{anyhow, ensure, Context, Result};
use sha2::{Digest, Sha256};

use crate::content::{Builder, Content};
use crate::sealed::{self, Key, Plain, RecoveryPrivateKey, RecoveryPublicKey};

/// Encrypts a secret setting with the master key.
pub fn encrypt_value(master: &Key, plaintext: &[u8]) -> Result<Vec<u8>> {
    sealed::seal_v1(master, plaintext)
}

/// Decrypts a value made by [`encrypt_value`].
pub fn decrypt_value(master: &Key, blob: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    sealed::open(std::io::Cursor::new(blob.to_vec()), None, |head| {
        sealed::key_from_master(master, "", head)
    })?
    .read_to_end(&mut out)?;
    Ok(out)
}

/// Reads a master key in hexadecimal (64 characters → 32 bytes).
pub fn parse_master_key(hex_key: &str) -> Result<[u8; 32]> {
    let bytes = hex::decode(hex_key.trim()).context("master key: not hexadecimal")?;
    bytes
        .as_slice()
        .try_into()
        .map_err(|_| anyhow!("master key: 32 bytes (64 hexadecimal characters) expected"))
}

/// An object being read from a backend, and its size when known.
pub type Object = (Box<dyn Read + Send>, Option<u64>);

/// Storage backend. It only ever sees encrypted bytes.
pub trait ObjectStore: Send + Sync {
    /// Creates or replaces an object: readers see the old or the new one. Nothing is
    /// changed if its content cannot be read to the end.
    fn put(&self, key: &str, content: &mut dyn Read) -> Result<()>;
    fn get(&self, key: &str) -> Result<Object>;
    /// Reads some bytes of an object, and gives the size of the whole object.
    /// Stops early if the object ends before the range.
    fn get_range(&self, key: &str, range: Range<u64>) -> Result<(Box<dyn Read + Send>, u64)>;
    fn delete(&self, key: &str) -> Result<()>;
    /// Removes what transfers left when they were interrupted before a moment.
    fn clean(&self, before: SystemTime, is_named: &dyn Fn(&str) -> bool) -> Result<usize>;
    /// Free space in bytes, if it is limited and known.
    fn room(&self) -> Option<u64> {
        None
    }
}

/// Whether an object can have this name. A bucket can hold other things.
pub fn is_name(name: &str) -> bool {
    let is_digit = |c: u8| matches!(c, b'0'..=b'9' | b'a'..=b'f');
    name.len() == 32 && name.bytes().all(is_digit)
}

/// Free space of the disk of a folder.
pub fn room(folder: &std::path::Path) -> Option<u64> {
    let disk = nix::sys::statvfs::statvfs(folder).ok()?;
    #[allow(clippy::useless_conversion)] // not the same types everywhere
    let (blocks, size) = (
        u64::from(disk.blocks_available()),
        u64::from(disk.fragment_size()),
    );
    blocks.checked_mul(size)
}

/// Ends the name of an object that is being written.
const TEMPORARY: &str = ".tmp";

/// Some file systems, such as those of a network, cannot be asked to write a folder: they
/// do it in their own way, and this is not a failure of the file.
fn named(written: std::io::Result<()>) -> std::io::Result<()> {
    use nix::errno::Errno;
    let code = written.as_ref().err().and_then(|e| e.raw_os_error());
    match code.map(Errno::from_raw) {
        Some(Errno::EINVAL | Errno::EBADF | Errno::ENOSYS | Errno::ENOTTY | Errno::EOPNOTSUPP) => {
            Ok(())
        }
        _ => written,
    }
}

/// Storage on the local disk.
pub struct LocalStore {
    root: PathBuf,
}

impl LocalStore {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(Self { root })
    }

    fn path(&self, key: &str) -> PathBuf {
        self.root.join(key)
    }
}

impl ObjectStore for LocalStore {
    fn put(&self, key: &str, content: &mut dyn Read) -> Result<()> {
        // Never leave half an object behind, above all when replacing one.
        let temporary = self.path(&format!("{key}{TEMPORARY}"));
        let mut write = || {
            let mut file = fs::File::create(&temporary)?;
            let mut block = vec![0; 128 * 1024];
            loop {
                match content.read(&mut block)? {
                    0 => break,
                    size => file.write_all(&block[..size])?,
                }
            }
            file.sync_all()?;
            fs::rename(&temporary, self.path(key))?;
            // The new name too must survive a power cut.
            named(fs::File::open(&self.root)?.sync_all())
        };
        write()
            .inspect_err(|_| drop(fs::remove_file(&temporary)))
            .with_context(|| format!("writing the object {key}"))
    }

    fn get(&self, key: &str) -> Result<Object> {
        let open = || {
            let file = fs::File::open(self.path(key))?;
            let len = file.metadata()?.len();
            Ok::<_, std::io::Error>((file, len))
        };
        let (file, len) = open().with_context(|| format!("reading the object {key}"))?;
        Ok((Box::new(file), Some(len)))
    }

    fn get_range(&self, key: &str, range: Range<u64>) -> Result<(Box<dyn Read + Send>, u64)> {
        let open = || {
            let mut file = fs::File::open(self.path(key))?;
            let len = file.metadata()?.len();
            file.seek(SeekFrom::Start(range.start))?;
            Ok::<_, std::io::Error>((file.take(range.end - range.start), len))
        };
        let (part, len) = open().with_context(|| format!("reading the object {key}"))?;
        Ok((Box::new(part), len))
    }

    fn delete(&self, key: &str) -> Result<()> {
        match fs::remove_file(self.path(key)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("deleting the object {key}")),
        }
    }

    fn clean(&self, before: SystemTime, is_named: &dyn Fn(&str) -> bool) -> Result<usize> {
        let mut removed = 0;
        for entry in fs::read_dir(&self.root).context("reading the objects")? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().and_then(|name| name.strip_suffix(TEMPORARY));
            // It can be renamed or removed in the meantime.
            let written = entry.metadata().and_then(|data| data.modified());
            let name = name.filter(|name| is_name(name));
            if let Some(name) = name.filter(|_| written.is_ok_and(|written| written < before)) {
                if !self.path(name).exists() && is_named(name) {
                    // It may be all that is left of a file of a book.
                    tracing::warn!(name, "an unfinished file is that of a book: it is kept");
                    continue;
                }
                fs::remove_file(entry.path()).context("removing an unfinished object")?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    fn room(&self) -> Option<u64> {
        room(&self.root)
    }
}

/// Part of a decrypted object.
pub struct Part {
    pub plain: Plain,
    /// Size of the whole content.
    pub total: u64,
}

/// An object whose parts can be read, once its header was: each part then takes one request.
pub struct Pieces {
    name: String,
    key: Key,
    header: usize,
    object_len: u64,
    /// Size of the whole content.
    pub len: u64,
}

/// Encrypts and decrypts around a backend.
pub struct EncryptedStore {
    backend: Box<dyn ObjectStore>,
    master: Key,
    recovery: Option<RecoveryPublicKey>,
    /// Held by the one who removes the files that nothing uses any more.
    pub removing: tokio::sync::Mutex<()>,
}

/// Far more than an image of a cover.
const MAX_LOADED: u64 = 64 << 20;

impl EncryptedStore {
    /// New objects can be recovered offline when `recovery` is given.
    pub fn new(
        backend: Box<dyn ObjectStore>,
        master: Key,
        recovery: Option<RecoveryPublicKey>,
    ) -> Self {
        Self {
            backend,
            master,
            recovery,
            removing: Default::default(),
        }
    }

    /// Encrypts and stores `plaintext`; returns the neutral name of the object.
    pub fn store(&self, plaintext: &[u8]) -> Result<String> {
        let name = Self::new_name();
        self.store_as(&name, plaintext)?;
        Ok(name)
    }

    pub fn new_name() -> String {
        uuid::Uuid::new_v4().simple().to_string()
    }

    /// Same as [`store`](Self::store), under a name that is already known, so that the
    /// object can be found again if the server stops.
    pub fn store_as(&self, name: &str, plaintext: &[u8]) -> Result<()> {
        self.store_from(name, plaintext).map(|_| ())
    }

    /// Encrypts and stores a content while it is read. Returns its size and SHA-256.
    pub fn store_from(&self, name: &str, content: impl Read) -> Result<(i64, String)> {
        let mut content = Digested::new(content);
        let mut object = sealed::seal(&self.master, self.recovery.as_ref(), name, &mut content)?;
        self.backend.put(name, &mut object)?;
        Ok(content.finish())
    }

    /// Size and SHA-256 of what is stored, read again.
    pub fn digest(&self, name: &str) -> Result<(i64, String)> {
        let mut content = Digested::new(self.open(name)?);
        std::io::copy(&mut content, &mut std::io::sink())
            .with_context(|| format!("object {name}"))?;
        Ok(content.finish())
    }

    /// Removes what transfers left when they were interrupted before a moment.
    pub fn clean(&self, before: SystemTime, is_named: &dyn Fn(&str) -> bool) -> Result<usize> {
        self.backend.clean(before, is_named)
    }

    /// Whether new files can be read again if the master key is lost.
    pub fn is_recoverable(&self) -> bool {
        self.recovery.is_some()
    }

    pub fn room(&self) -> Option<u64> {
        self.backend.room()
    }

    /// Encrypts a short secret, that can only be read again for the same purpose.
    pub fn seal_secret(&self, purpose: &str, secret: &[u8]) -> Result<Vec<u8>> {
        sealed::seal_value(&self.master, purpose.as_bytes(), secret)
    }

    pub fn open_secret(&self, purpose: &str, sealed: &[u8]) -> Result<Vec<u8>> {
        sealed::open_value(&self.master, purpose.as_bytes(), sealed)
    }

    /// Whether the master key opens an object. An error tells that it could not be read.
    pub fn opens(&self, name: &str) -> Result<bool> {
        let (head, _) = self.head(name)?;
        Ok(sealed::key_from_master(&self.master, name, &head).is_ok())
    }

    /// Decrypts an object while it is read.
    pub fn open(&self, name: &str) -> Result<Plain> {
        let (object, len) = self.backend.get(name)?;
        sealed::open(object, len, |head| {
            sealed::key_from_master(&self.master, name, head)
        })
        .with_context(|| format!("object {name}"))
    }

    /// Decrypts only some bytes of an object. Returns nothing for objects
    /// encrypted in one piece (version 1), which can only be read whole.
    pub fn open_range(&self, name: &str, range: Range<u64>) -> Result<Option<Part>> {
        let Some(pieces) = self.pieces(name)? else {
            return Ok(None);
        };
        Ok(Some(Part {
            plain: self.piece(&pieces, range)?,
            total: pieces.len,
        }))
    }

    /// What it takes to read parts of an object, or nothing if it can only be read whole.
    pub fn pieces(&self, name: &str) -> Result<Option<Pieces>> {
        let read = || -> Result<Option<Pieces>> {
            let (head, object_len) = self.head(name)?;
            let Some(header) = sealed::header_len(&head) else {
                return Ok(None);
            };
            Ok(Some(Pieces {
                name: name.to_string(),
                key: sealed::key_from_master(&self.master, name, &head)?,
                header,
                object_len,
                len: sealed::Section::new(header, object_len, 0..0)?.len,
            }))
        };
        read().with_context(|| format!("object {name}"))
    }

    /// Decrypts a part of an object, which is cut at its end.
    pub fn piece(&self, pieces: &Pieces, range: Range<u64>) -> Result<Plain> {
        let read = || {
            let section = sealed::Section::new(pieces.header, pieces.object_len, range)?;
            let object: Box<dyn Read + Send> = if section.object.is_empty() {
                Box::new(std::io::empty())
            } else {
                let object = section.object.clone();
                self.backend.get_range(&pieces.name, object)?.0
            };
            section.open(pieces.key, object)
        };
        read().with_context(|| format!("object {}", pieces.name))
    }

    /// The first bytes of an object, and its size.
    fn head(&self, name: &str) -> Result<(Vec<u8>, u64)> {
        let mut head = Vec::new();
        let (mut start, len) = self.backend.get_range(name, 0..sealed::HEAD_LEN as u64)?;
        start.read_to_end(&mut head)?;
        Ok((head, len))
    }

    /// Decrypts a whole file, for what cannot read it in pieces. A large one is not in
    /// memory.
    pub fn whole(&self, name: &str) -> Result<Content> {
        let mut plain = self.open(name)?;
        let mut content = Builder::new(plain.len.unwrap_or(0));
        std::io::copy(&mut plain, &mut content)
            .and_then(|_| content.finish())
            .with_context(|| format!("object {name}"))
    }

    /// Decrypts a whole object in memory: only for what is small. The others are refused.
    pub fn load(&self, name: &str) -> Result<Vec<u8>> {
        let mut plain = self.open(name)?;
        // Not all storage tells it.
        let len = plain.len.unwrap_or(0);
        let mut out = Vec::with_capacity(len.min(MAX_LOADED) as usize);
        if len <= MAX_LOADED {
            (&mut plain)
                .take(MAX_LOADED + 1)
                .read_to_end(&mut out)
                .with_context(|| format!("object {name}"))?;
        }
        ensure!(
            len.max(out.len() as u64) <= MAX_LOADED,
            "object {name}: too large to be loaded"
        );
        Ok(out)
    }

    pub fn delete(&self, key: &str) -> Result<()> {
        self.backend.delete(key)
    }

    // The methods below replace objects, for the commands of `maintenance`.
    // They return false when there is nothing to do, so that an interrupted
    // command can be run again.

    /// Replaces the header of an object by one that `master` opens, and checks all the
    /// rest on the way. Nothing is changed if it is damaged.
    fn rewrap(
        &self,
        name: &str,
        (head, key): (Vec<u8>, Key),
        master: &Key,
        sha256: Option<&str>,
    ) -> Result<()> {
        ensure!(
            sealed::key_from_master(master, name, &head)? == key,
            "the new object does not match the old one; nothing was changed"
        );
        let (object, _) = self.backend.get(name)?;
        let mut object = sealed::Rewrapped::new(object, head, key, sha256)?;
        self.backend.put(name, &mut object)
    }

    /// Encrypts again an object of version 1, which has no chunks.
    fn seal_again(&self, name: &str, master: &Key) -> Result<()> {
        let mut object = sealed::seal(master, self.recovery.as_ref(), name, self.open(name)?)?;
        self.backend.put(name, &mut object)
    }

    /// Makes an object recoverable with the current recovery key.
    pub fn upgrade(&self, name: &str) -> Result<bool> {
        let recovery = self
            .recovery
            .as_ref()
            .ok_or_else(|| anyhow!("no recovery key"))?;
        let (head, _) = self.head(name)?;
        if sealed::header_len(&head).is_none() {
            self.seal_again(name, &self.master)?;
            return Ok(true);
        }
        let key = sealed::key_from_master(&self.master, name, &head)?;
        if sealed::is_for(&head, recovery) {
            return Ok(false);
        }
        let head = sealed::header(&self.master, Some(recovery), name, &key)?;
        self.rewrap(name, (head, key), &self.master, None)?;
        Ok(true)
    }

    /// Protects an object with another master key.
    pub fn change_master(&self, name: &str, new: &Key) -> Result<bool> {
        let (mut head, _) = self.head(name)?;
        if sealed::key_from_master(new, name, &head).is_ok() {
            return Ok(false);
        }
        let Some(header) = sealed::header_len(&head) else {
            self.seal_again(name, new)?;
            return Ok(true);
        };
        let key = sealed::key_from_master(&self.master, name, &head)?;
        head.truncate(header);
        sealed::set_master(&mut head, name, &key, new)?;
        self.rewrap(name, (head, key), new, None)?;
        Ok(true)
    }

    /// Protects an object with the master key of this store, when only the
    /// recovery key opens it. Anyone who knows the public key can make such an
    /// object, so the content is compared with its known SHA-256.
    pub fn recover(
        &self,
        name: &str,
        recovery: &RecoveryPrivateKey,
        sha256: Option<&str>,
    ) -> Result<bool> {
        let (mut head, _) = self.head(name)?;
        if sealed::key_from_master(&self.master, name, &head).is_ok() {
            return Ok(false);
        }
        let key = sealed::key_from_recovery(recovery, name, &head)?;
        head.truncate(sealed::header_len(&head).context("not an object made of chunks")?);
        sealed::set_master(&mut head, name, &key, &self.master)?;
        self.rewrap(name, (head, key), &self.master, sha256)?;
        Ok(true)
    }
}

/// Counts and digests what is read.
struct Digested<R> {
    content: R,
    size: i64,
    digest: Sha256,
}

impl<R: Read> Digested<R> {
    fn new(content: R) -> Self {
        Self {
            content,
            size: 0,
            digest: Sha256::new(),
        }
    }

    fn finish(self) -> (i64, String) {
        (self.size, hex::encode(self.digest.finalize()))
    }
}

impl<R: Read> Read for Digested<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let size = self.content.read(buf)?;
        self.digest.update(&buf[..size]);
        self.size += size as i64;
        Ok(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("rayonne-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn encrypted_store_roundtrip_and_ciphertext_on_disk() {
        let dir = temp_dir();
        let store = EncryptedStore::new(Box::new(LocalStore::new(&dir).unwrap()), [3u8; 32], None);
        let plaintext = b"Contenu EPUB factice";
        let key = store.store(plaintext).unwrap();

        // A neutral name: a uuid in hexadecimal (32 characters), without title nor
        // extension.
        assert_eq!(key.len(), 32);

        // What is on the disk is encrypted.
        let on_disk = fs::read(dir.join(&key)).unwrap();
        assert_ne!(on_disk, plaintext);

        // Reading decrypts it.
        assert_eq!(store.load(&key).unwrap(), plaintext);

        store.delete(&key).unwrap();
        assert!(store.load(&key).is_err());
        fs::remove_dir_all(&dir).ok();
    }

    /// Gives some bytes, then fails.
    struct Interrupted(usize);

    impl Read for Interrupted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let size = buf.len().min(self.0);
            self.0 -= size;
            match size {
                0 => Err(std::io::Error::other("the source is gone")),
                size => Ok(size),
            }
        }
    }

    #[test]
    fn an_interrupted_transfer_leaves_nothing() {
        let dir = temp_dir();
        let store = EncryptedStore::new(Box::new(LocalStore::new(&dir).unwrap()), [3; 32], None);
        let key = store.store(b"before").unwrap();
        assert!(store.store_from(&key, Interrupted(300_000)).is_err());
        assert_eq!(store.load(&key).unwrap(), b"before");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

        // When the server itself stopped.
        let left = dir.join(format!("{}.tmp", EncryptedStore::new_name()));
        fs::write(&left, b"half").unwrap();
        fs::write(dir.join("other.tmp"), b"not ours").unwrap();
        let hour = std::time::Duration::from_secs(3600);
        assert_eq!(
            store.clean(SystemTime::now() - hour, &|_| false).unwrap(),
            0
        );
        // The last copy of a file that a book has.
        assert_eq!(store.clean(SystemTime::now() + hour, &|_| true).unwrap(), 0);
        assert!(left.exists());
        assert_eq!(
            store.clean(SystemTime::now() + hour, &|_| false).unwrap(),
            1
        );
        assert!(!left.exists() && dir.join("other.tmp").exists());
        assert_eq!(store.load(&key).unwrap(), b"before");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn size_and_digest_are_those_of_the_content() {
        let dir = temp_dir();
        let store = EncryptedStore::new(Box::new(LocalStore::new(&dir).unwrap()), [3; 32], None);
        let content: Vec<u8> = (0..200_000).map(|i| (i / 7) as u8).collect();
        let name = EncryptedStore::new_name();
        let stored = store.store_from(&name, &content[..]).unwrap();
        assert_eq!(stored, (200_000, hex::encode(Sha256::digest(&content))));
        assert_eq!(store.digest(&name).unwrap(), stored);
        assert_eq!(&store.whole(&name).unwrap()[..], &content[..]);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn parse_master_key_ok_and_bad() {
        let hex = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        assert_eq!(parse_master_key(hex).unwrap().len(), 32);
        assert!(parse_master_key("tropcourt").is_err());
    }

    #[test]
    fn a_folder_that_cannot_be_flushed_is_no_failure() {
        use nix::errno::Errno;
        let failed = |code: Errno| named(Err(std::io::Error::from_raw_os_error(code as i32)));
        assert!(failed(Errno::EINVAL).is_ok() && failed(Errno::EOPNOTSUPP).is_ok());
        assert!(failed(Errno::EIO).is_err() && failed(Errno::ENOSPC).is_err());
        assert!(named(Ok(())).is_ok());
    }
}
