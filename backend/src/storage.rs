//! Encrypted object storage.
//!
//! Objects have neutral names, unrelated to their content, and are encrypted
//! before they reach a backend (see [`crate::sealed`]). Two backends implement
//! [`ObjectStore`]: local disk ([`LocalStore`]) and S3 ([`crate::s3::S3Store`]).

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::PathBuf;

use anyhow::{anyhow, ensure, Context, Result};
use sha2::{Digest, Sha256};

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

/// Analyse une clé maîtresse en hexadécimal (64 caractères → 32 octets).
pub fn parse_master_key(hex_key: &str) -> Result<[u8; 32]> {
    let bytes = hex::decode(hex_key.trim()).context("clé maîtresse : hexadécimal invalide")?;
    bytes
        .as_slice()
        .try_into()
        .map_err(|_| anyhow!("clé maîtresse : 32 octets (64 caractères hex) attendus"))
}

/// An object being read from a backend, and its size when known.
pub type Object = (Box<dyn Read + Send>, Option<u64>);

/// Storage backend. It only ever sees encrypted bytes.
pub trait ObjectStore: Send + Sync {
    /// Creates or replaces an object: readers see the old or the new one.
    fn put(&self, key: &str, bytes: &[u8]) -> Result<()>;
    fn get(&self, key: &str) -> Result<Object>;
    /// Reads some bytes of an object, and gives the size of the whole object.
    /// Stops early if the object ends before the range.
    fn get_range(&self, key: &str, range: Range<u64>) -> Result<(Box<dyn Read + Send>, u64)>;
    fn delete(&self, key: &str) -> Result<()>;
}

/// Dorsal local sur disque (développement).
pub struct LocalStore {
    root: PathBuf,
}

impl LocalStore {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root).with_context(|| format!("création de {}", root.display()))?;
        Ok(Self { root })
    }

    fn path(&self, key: &str) -> PathBuf {
        self.root.join(key)
    }
}

impl ObjectStore for LocalStore {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<()> {
        // Never leave half an object behind, above all when replacing one.
        let temporary = self.path(&format!("{key}.tmp"));
        let write = || {
            let mut file = fs::File::create(&temporary)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            fs::rename(&temporary, self.path(key))
        };
        write()
            .inspect_err(|_| drop(fs::remove_file(&temporary)))
            .with_context(|| format!("écriture de l'objet {key}"))
    }

    fn get(&self, key: &str) -> Result<Object> {
        let open = || {
            let file = fs::File::open(self.path(key))?;
            let len = file.metadata()?.len();
            Ok::<_, std::io::Error>((file, len))
        };
        let (file, len) = open().with_context(|| format!("lecture de l'objet {key}"))?;
        Ok((Box::new(file), Some(len)))
    }

    fn get_range(&self, key: &str, range: Range<u64>) -> Result<(Box<dyn Read + Send>, u64)> {
        let open = || {
            let mut file = fs::File::open(self.path(key))?;
            let len = file.metadata()?.len();
            file.seek(SeekFrom::Start(range.start))?;
            Ok::<_, std::io::Error>((file.take(range.end - range.start), len))
        };
        let (part, len) = open().with_context(|| format!("lecture de l'objet {key}"))?;
        Ok((Box::new(part), len))
    }

    fn delete(&self, key: &str) -> Result<()> {
        match fs::remove_file(self.path(key)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("suppression de l'objet {key}")),
        }
    }
}

/// Part of a decrypted object.
pub struct Part {
    pub plain: Plain,
    /// Size of the whole content.
    pub total: u64,
}

/// Encrypts and decrypts around a backend.
pub struct EncryptedStore {
    backend: Box<dyn ObjectStore>,
    master: Key,
    recovery: Option<RecoveryPublicKey>,
}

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
        }
    }

    /// Encrypts and stores `plaintext`; returns the neutral name of the object.
    pub fn store(&self, plaintext: &[u8]) -> Result<String> {
        let name = uuid::Uuid::new_v4().simple().to_string();
        let object = match &self.recovery {
            Some(recovery) => sealed::seal_v2(&self.master, recovery, &name, plaintext)?,
            None => sealed::seal_v1(&self.master, plaintext)?,
        };
        self.backend.put(&name, &object)?;
        Ok(name)
    }

    /// Decrypts an object while it is read.
    pub fn open(&self, name: &str) -> Result<Plain> {
        let (object, len) = self.backend.get(name)?;
        sealed::open(object, len, |head| {
            sealed::key_from_master(&self.master, name, head)
        })
        .with_context(|| format!("objet {name}"))
    }

    /// Decrypts only some bytes of an object. Returns nothing for objects
    /// encrypted in one piece (version 1), which can only be read whole.
    pub fn open_range(&self, name: &str, range: Range<u64>) -> Result<Option<Part>> {
        let read = || -> Result<Option<Part>> {
            let mut head = Vec::new();
            let (mut start, len) = self
                .backend
                .get_range(name, 0..sealed::V2_HEADER_LEN as u64)?;
            start.read_to_end(&mut head)?;
            if sealed::version(&head) != Some(2) {
                return Ok(None);
            }
            let key = sealed::key_from_master(&self.master, name, &head)?;
            let section = sealed::Section::new(len, range)?;
            let object: Box<dyn Read + Send> = if section.object.is_empty() {
                Box::new(std::io::empty())
            } else {
                self.backend.get_range(name, section.object.clone())?.0
            };
            Ok(Some(Part {
                plain: section.open(key, object)?,
                total: section.len,
            }))
        };
        read().with_context(|| format!("objet {name}"))
    }

    /// Decrypts a whole object in memory.
    pub fn load(&self, name: &str) -> Result<Vec<u8>> {
        let mut plain = self.open(name)?;
        let mut out = Vec::with_capacity(plain.len.unwrap_or(0) as usize);
        plain
            .read_to_end(&mut out)
            .with_context(|| format!("objet {name}"))?;
        Ok(out)
    }

    pub fn delete(&self, key: &str) -> Result<()> {
        self.backend.delete(key)
    }

    // The methods below replace objects, for the commands of `maintenance`.
    // They return false when there is nothing to do, so that an interrupted
    // command can be run again.

    fn raw(&self, name: &str) -> Result<Vec<u8>> {
        let mut object = Vec::new();
        self.backend.get(name)?.0.read_to_end(&mut object)?;
        Ok(object)
    }

    /// Replaces an object, after checking that `master` opens the new one.
    fn replace(&self, name: &str, object: Vec<u8>, master: &Key, content: &[u8]) -> Result<()> {
        ensure!(
            read_all(&object, |head| sealed::key_from_master(master, name, head))? == content,
            "the new object does not match the old one; nothing was changed"
        );
        self.backend.put(name, &object)
    }

    /// Makes an object recoverable with the current recovery key.
    pub fn upgrade(&self, name: &str) -> Result<bool> {
        let recovery = self
            .recovery
            .as_ref()
            .ok_or_else(|| anyhow!("no recovery key"))?;
        let mut object = self.raw(name)?;
        let key = sealed::key_from_master(&self.master, name, &object)?;
        if sealed::is_for(&object, recovery) {
            return Ok(false);
        }
        let content = read_all(&object, |_| Ok(key))?;
        if sealed::version(&object) == Some(1) {
            object = sealed::seal_v2(&self.master, recovery, name, &content)?;
        } else {
            sealed::set_recovery(&mut object, name, &key, &self.master, recovery)?;
        }
        self.replace(name, object, &self.master, &content)?;
        Ok(true)
    }

    /// Protects an object with another master key.
    pub fn change_master(&self, name: &str, new: &Key) -> Result<bool> {
        let mut object = self.raw(name)?;
        if sealed::key_from_master(new, name, &object).is_ok() {
            return Ok(false);
        }
        let key = sealed::key_from_master(&self.master, name, &object)?;
        let content = read_all(&object, |_| Ok(key))?;
        sealed::set_master(&mut object, name, &key, new)?;
        self.replace(name, object, new, &content)?;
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
        let mut object = self.raw(name)?;
        if sealed::key_from_master(&self.master, name, &object).is_ok() {
            return Ok(false);
        }
        let key = sealed::key_from_recovery(recovery, name, &object)?;
        let content = read_all(&object, |_| Ok(key))?;
        if let Some(expected) = sha256 {
            ensure!(
                hex::encode(Sha256::digest(&content)).eq_ignore_ascii_case(expected),
                "the content is not the one recorded in the database"
            );
        }
        sealed::set_master(&mut object, name, &key, &self.master)?;
        self.replace(name, object, &self.master, &content)?;
        Ok(true)
    }
}

fn read_all(object: &[u8], unwrap: impl FnOnce(&[u8]) -> Result<Key>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    sealed::open(std::io::Cursor::new(object.to_vec()), None, unwrap)?.read_to_end(&mut out)?;
    Ok(out)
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

        // Nom d'objet neutre : hexadécimal d'un uuid (32 caractères), sans titre ni extension.
        assert_eq!(key.len(), 32);

        // Les octets sur disque sont chiffrés (différents du clair).
        let on_disk = fs::read(dir.join(&key)).unwrap();
        assert_ne!(on_disk, plaintext);

        // La relecture déchiffre à l'identique.
        assert_eq!(store.load(&key).unwrap(), plaintext);

        store.delete(&key).unwrap();
        assert!(store.load(&key).is_err());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn parse_master_key_ok_and_bad() {
        let hex = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        assert_eq!(parse_master_key(hex).unwrap().len(), 32);
        assert!(parse_master_key("tropcourt").is_err());
    }
}
