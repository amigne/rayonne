//! Format of encrypted objects, specified in `docs/encryption.md`.
//!
//! Each object has its own random key. Version 1 wraps that key with the master
//! key only and encrypts the content in one piece. Version 2 also wraps it for
//! the offline recovery key, and encrypts the content in chunks. Version 3 has the same
//! chunks without a recovery key.

use std::io::{self, BufRead, BufReader, Cursor, Read};
use std::ops::Range;

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use rand::RngCore;
use sha2::{Digest, Sha256};
use x_wing::{
    Ciphertext, Decapsulate, DecapsulationKey, Decapsulator, Encapsulate, EncapsulationKey,
    KeyExport,
};

pub type Key = [u8; 32];

const V1: u8 = 1;
const V2: u8 = 2;
const V3: u8 = 3;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const WRAPPED_LEN: usize = 32 + TAG_LEN;
/// Nonce and object key wrapped with the master key.
const MASTER_LEN: usize = NONCE_LEN + WRAPPED_LEN;
const V1_HEADER_LEN: usize = 1 + MASTER_LEN + NONCE_LEN;

const KEY_ID_LEN: usize = 8;
/// Recovery key identifier, X-Wing ciphertext and wrapped object key.
const RECOVERY_LEN: usize = KEY_ID_LEN + x_wing::CIPHERTEXT_SIZE + WRAPPED_LEN;
const V2_HEADER_LEN: usize = 1 + RECOVERY_LEN + MASTER_LEN;
const V3_HEADER_LEN: usize = 1 + MASTER_LEN;
/// Enough bytes of any object to find its key.
pub const HEAD_LEN: usize = V2_HEADER_LEN;
pub const CHUNK_LEN: usize = 64 * 1024;

const MASTER_LABEL: &[u8] = b"rayonne object v2 master";
const MASTER_LABEL_V3: &[u8] = b"rayonne object v3 master";
const RECOVERY_LABEL: &[u8] = b"rayonne object v2 recovery";

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes
}

fn encrypt(key: &Key, nonce: &[u8; NONCE_LEN], aad: &[u8], msg: &[u8]) -> Result<Vec<u8>> {
    Aes256Gcm::new(key.into())
        .encrypt(Nonce::from_slice(nonce), Payload { msg, aad })
        .map_err(|_| anyhow!("encryption failed"))
}

fn decrypt(key: &Key, nonce: &[u8], aad: &[u8], msg: &[u8]) -> Result<Vec<u8>> {
    Aes256Gcm::new(key.into())
        .decrypt(Nonce::from_slice(nonce), Payload { msg, aad })
        .map_err(|_| anyhow!("wrong key or altered data"))
}

fn as_key(bytes: Vec<u8>) -> Result<Key> {
    bytes.try_into().map_err(|_| anyhow!("unexpected key size"))
}

// ----- Recovery key -----------------------------------------------------

/// The part of the recovery key the server knows: it can only encrypt.
#[derive(Clone, Debug)]
pub struct RecoveryPublicKey {
    key: EncapsulationKey,
    id: [u8; KEY_ID_LEN],
}

impl RecoveryPublicKey {
    fn new(key: EncapsulationKey) -> Self {
        let digest = Sha256::digest(key.to_bytes());
        let id = digest[..KEY_ID_LEN].try_into().unwrap();
        Self { key, id }
    }

    pub fn parse(text: &str) -> Result<Self> {
        let bytes = BASE64.decode(text.trim()).context("not valid base64")?;
        let key = EncapsulationKey::try_from(bytes.as_slice())
            .map_err(|_| anyhow!("not a recovery public key"))?;
        Ok(Self::new(key))
    }

    pub fn encode(&self) -> String {
        BASE64.encode(self.key.to_bytes())
    }

    /// Short identifier, to tell recovery keys apart.
    pub fn id(&self) -> String {
        hex::encode(self.id)
    }
}

/// The offline part of the recovery key. Never store it on the server.
pub struct RecoveryPrivateKey(DecapsulationKey);

impl RecoveryPrivateKey {
    pub fn generate() -> Self {
        Self(random::<32>().into())
    }

    /// Reads 64 hexadecimal characters; spaces and line breaks are ignored.
    pub fn parse(text: &str) -> Result<Self> {
        let digits: String = text.split_whitespace().collect();
        let bytes = hex::decode(digits).context("not valid hexadecimal")?;
        let bytes = as_key(bytes).context("64 hexadecimal characters expected")?;
        Ok(Self(bytes.into()))
    }

    pub fn encode(&self) -> String {
        hex::encode(self.0.as_bytes())
    }

    pub fn public(&self) -> RecoveryPublicKey {
        RecoveryPublicKey::new(self.0.encapsulation_key().clone())
    }
}

/// Wraps an object key for the recovery key. The shared secret is used once, so
/// the nonce can be constant.
fn recovery_section(recovery: &RecoveryPublicKey, name: &str, key: &Key) -> Result<Vec<u8>> {
    let (ciphertext, secret) = recovery.key.encapsulate();
    let aad = [RECOVERY_LABEL, name.as_bytes()].concat();
    let wrapped = encrypt(&secret.into(), &[0; NONCE_LEN], &aad, key)?;
    Ok([&recovery.id[..], &ciphertext[..], &wrapped].concat())
}

// ----- Short values -----------------------------------------------------

/// Encrypts a short value: random nonce, then ciphertext and tag.
pub fn seal_value(key: &Key, aad: &[u8], value: &[u8]) -> Result<Vec<u8>> {
    let nonce = random();
    let sealed = encrypt(key, &nonce, aad, value)?;
    Ok([&nonce[..], &sealed].concat())
}

pub fn open_value(key: &Key, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
    ensure!(sealed.len() > NONCE_LEN + TAG_LEN, "too short");
    let (nonce, sealed) = sealed.split_at(NONCE_LEN);
    decrypt(key, nonce, aad, sealed)
}

// ----- Object keys ------------------------------------------------------

/// Where the master key section is, and what it authenticates besides the key:
/// the name of the object, and its recovery section for version 2.
fn master_section(object: &[u8], name: &str) -> Result<(Range<usize>, Vec<u8>)> {
    match object.first() {
        Some(&V1) if object.len() >= V1_HEADER_LEN => Ok((1..1 + MASTER_LEN, Vec::new())),
        Some(&V2) if object.len() >= V2_HEADER_LEN => {
            let recovery = &object[1..1 + RECOVERY_LEN];
            Ok((
                1 + RECOVERY_LEN..V2_HEADER_LEN,
                [MASTER_LABEL, name.as_bytes(), recovery].concat(),
            ))
        }
        Some(&V3) if object.len() >= V3_HEADER_LEN => Ok((
            1..V3_HEADER_LEN,
            [MASTER_LABEL_V3, name.as_bytes()].concat(),
        )),
        _ => bail!("not an encrypted object"),
    }
}

/// Where the chunks start, for the versions that have some.
pub fn header_len(object: &[u8]) -> Option<usize> {
    match version(object)? {
        V2 => Some(V2_HEADER_LEN),
        V3 => Some(V3_HEADER_LEN),
        _ => None,
    }
}

fn wrap_for_master(master: &Key, aad: &[u8], key: &Key) -> Result<Vec<u8>> {
    seal_value(master, aad, key)
}

/// Returns the key of an object, from its header.
pub fn key_from_master(master: &Key, name: &str, object: &[u8]) -> Result<Key> {
    let (section, aad) = master_section(object, name)?;
    let (nonce, wrapped) = object[section].split_at(NONCE_LEN);
    as_key(decrypt(master, nonce, &aad, wrapped)?)
}

/// Same as [`key_from_master`], with the recovery key.
pub fn key_from_recovery(recovery: &RecoveryPrivateKey, name: &str, object: &[u8]) -> Result<Key> {
    ensure!(
        !matches!(version(object), Some(V1 | V3)),
        "stored before a recovery key was set up: only the lost master key opens it"
    );
    master_section(object, name)?;
    let section = &object[1..1 + RECOVERY_LEN];
    let (id, rest) = section.split_at(KEY_ID_LEN);
    ensure!(
        id == recovery.public().id,
        "encrypted for another recovery key ({})",
        hex::encode(id)
    );
    let (ciphertext, wrapped) = rest.split_at(x_wing::CIPHERTEXT_SIZE);
    let ciphertext = Ciphertext::try_from(ciphertext).context("X-Wing ciphertext")?;
    let secret = recovery.0.decapsulate(&ciphertext);
    let aad = [RECOVERY_LABEL, name.as_bytes()].concat();
    as_key(decrypt(&secret.into(), &[0; NONCE_LEN], &aad, wrapped)?)
}

/// Wraps the key of an object with another master key, in place.
pub fn set_master(object: &mut [u8], name: &str, key: &Key, master: &Key) -> Result<()> {
    let (section, aad) = master_section(object, name)?;
    let wrapped = wrap_for_master(master, &aad, key)?;
    object[section].copy_from_slice(&wrapped);
    Ok(())
}

/// The start of an object made of chunks, which are the same with a recovery key
/// (version 2) and without (version 3): one becomes the other with a new header.
pub fn header(
    master: &Key,
    recovery: Option<&RecoveryPublicKey>,
    name: &str,
    key: &Key,
) -> Result<Vec<u8>> {
    let mut head = match recovery {
        Some(recovery) => [&[V2][..], &recovery_section(recovery, name, key)?].concat(),
        None => vec![V3],
    };
    head.resize(head.len() + MASTER_LEN, 0);
    set_master(&mut head, name, key, master)?;
    Ok(head)
}

pub fn version(object: &[u8]) -> Option<u8> {
    object.first().copied()
}

/// Tells whether an object can be opened with this recovery key.
pub fn is_for(object: &[u8], recovery: &RecoveryPublicKey) -> bool {
    version(object) == Some(V2) && object.get(1..1 + KEY_ID_LEN) == Some(&recovery.id[..])
}

// ----- Content ----------------------------------------------------------

/// Encrypts in version 1, in one piece. Only for short values kept in the database.
pub fn seal_v1(master: &Key, plaintext: &[u8]) -> Result<Vec<u8>> {
    let key = random();
    let nonce = random();
    let wrapped = wrap_for_master(master, &[], &key)?;
    let content = encrypt(&key, &nonce, &[], plaintext)?;
    Ok([&[V1][..], &wrapped, &nonce, &content].concat())
}

/// Encrypts a content in chunks while it is read: in version 2 with a recovery key, in
/// version 3 without.
pub fn seal<R: Read>(
    master: &Key,
    recovery: Option<&RecoveryPublicKey>,
    name: &str,
    content: R,
) -> Result<Sealing<R>> {
    let key = random();
    Ok(Sealing {
        content: BufReader::with_capacity(CHUNK_LEN, content),
        ready: Cursor::new(header(master, recovery, name, &key)?),
        key,
        position: 0,
        finished: false,
    })
}

/// An object made as it is read.
pub struct Sealing<R> {
    content: BufReader<R>,
    key: Key,
    position: u64,
    ready: Cursor<Vec<u8>>,
    finished: bool,
}

impl<R: Read> Read for Sealing<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.finished && self.ready.position() == self.ready.get_ref().len() as u64 {
            let mut chunk = Vec::with_capacity(CHUNK_LEN);
            (&mut self.content)
                .take(CHUNK_LEN as u64)
                .read_to_end(&mut chunk)?;
            let last = self.content.fill_buf()?.is_empty();
            let nonce = chunk_nonce(self.position, last);
            let sealed = encrypt(&self.key, &nonce, &[], &chunk).map_err(io::Error::other)?;
            self.ready = Cursor::new(sealed);
            self.position += 1;
            self.finished = last;
        }
        self.ready.read(buf)
    }
}

/// The position makes reordered chunks fail, the last byte truncated objects.
fn chunk_nonce(position: u64, last: bool) -> [u8; NONCE_LEN] {
    let mut nonce = [0; NONCE_LEN];
    nonce[3..11].copy_from_slice(&position.to_be_bytes());
    nonce[11] = last.into();
    nonce
}

/// Decrypted content, read as it is needed. An error while reading means that
/// what was read so far must not be used as a complete file.
pub struct Plain {
    /// Size of the content, when the size of the object is known.
    pub len: Option<u64>,
    reader: Box<dyn Read + Send>,
}

impl Read for Plain {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

/// Opens an object of `len` bytes. `unwrap` returns its key, given its header.
pub fn open(
    mut object: impl Read + Send + 'static,
    len: Option<u64>,
    unwrap: impl FnOnce(&[u8]) -> Result<Key>,
) -> Result<Plain> {
    let mut head = vec![0];
    object.read_exact(&mut head).context("empty object")?;
    match head[0] {
        V1 => {
            object.read_to_end(&mut head)?;
            let key = unwrap(&head)?;
            let (nonce, content) = head[1 + MASTER_LEN..].split_at(NONCE_LEN);
            let plaintext = decrypt(&key, nonce, &[], content)?;
            Ok(Plain {
                len: Some(plaintext.len() as u64),
                reader: Box::new(Cursor::new(plaintext)),
            })
        }
        V2 | V3 => {
            let header = header_len(&head).context("not an encrypted object")?;
            head.resize(header, 0);
            object
                .read_exact(&mut head[1..])
                .context("truncated object")?;
            let key = unwrap(&head)?;
            Ok(Plain {
                len: len
                    .and_then(|len| content_len(header, len))
                    .map(|(len, _)| len),
                reader: Box::new(ChunkReader::new(object, key)),
            })
        }
        _ => bail!("not an encrypted object"),
    }
}

/// Size of the content of an object of `len` bytes made of chunks, and their number.
fn content_len(header: usize, len: u64) -> Option<(u64, u64)> {
    let sealed = len.checked_sub(header as u64)?;
    let chunks = sealed.div_ceil((CHUNK_LEN + TAG_LEN) as u64);
    Some((sealed.checked_sub(chunks * TAG_LEN as u64)?, chunks))
}

/// Part of the content of an object made of chunks.
pub struct Section {
    /// Size of the whole content.
    pub len: u64,
    /// The bytes of the object to read for this part.
    pub object: Range<u64>,
    wanted: Range<u64>,
    chunks: u64,
}

impl Section {
    /// Finds the bytes `wanted` of the content, in an object of `object_len`
    /// bytes whose chunks start at `header`. `wanted` is cut at the end of the content, and can be empty.
    pub fn new(header: usize, object_len: u64, wanted: Range<u64>) -> Result<Self> {
        const PLAIN: u64 = CHUNK_LEN as u64;
        const SEALED: u64 = (CHUNK_LEN + TAG_LEN) as u64;

        let (len, chunks) = content_len(header, object_len).context("truncated object")?;
        let wanted = wanted.start.min(len)..wanted.end.min(len);
        let header = header as u64;
        let start = header + wanted.start / PLAIN * SEALED;
        let end = (header + wanted.end.div_ceil(PLAIN) * SEALED).min(object_len);
        Ok(Self {
            len,
            object: start..end.max(start),
            wanted,
            chunks,
        })
    }

    /// Decrypts this part. `object` gives the bytes `self.object`. Each chunk is
    /// checked, with its position, but nothing is known of the others.
    pub fn open(&self, key: Key, object: impl Read + Send + 'static) -> Result<Plain> {
        let len = self.wanted.end.saturating_sub(self.wanted.start);
        let mut content = ChunkReader {
            position: self.wanted.start / CHUNK_LEN as u64,
            chunks: Some(self.chunks),
            finished: len == 0,
            ..ChunkReader::new(object, key)
        };
        let skipped = self.wanted.start % CHUNK_LEN as u64;
        if len > 0 {
            io::copy(&mut (&mut content).take(skipped), &mut io::sink())?;
        }
        Ok(Plain {
            len: Some(len),
            reader: Box::new(content.take(len)),
        })
    }
}

struct ChunkReader<R> {
    object: BufReader<R>,
    key: Key,
    position: u64,
    /// Number of chunks, when `object` stops before the last one.
    chunks: Option<u64>,
    chunk: Cursor<Vec<u8>>,
    finished: bool,
}

impl<R: Read> ChunkReader<R> {
    fn new(object: R, key: Key) -> Self {
        Self {
            object: BufReader::with_capacity(CHUNK_LEN, object),
            key,
            position: 0,
            chunks: None,
            chunk: Cursor::default(),
            finished: false,
        }
    }

    /// The next chunk as it is stored, once it was checked, and its content.
    fn next(&mut self) -> io::Result<(Vec<u8>, Vec<u8>)> {
        let mut sealed = Vec::with_capacity(CHUNK_LEN + TAG_LEN);
        (&mut self.object)
            .take((CHUNK_LEN + TAG_LEN) as u64)
            .read_to_end(&mut sealed)?;
        let last = match self.chunks {
            Some(chunks) => self.position + 1 == chunks,
            None => self.object.fill_buf()?.is_empty(),
        };
        let nonce = chunk_nonce(self.position, last);
        let chunk = decrypt(&self.key, &nonce, &[], &sealed).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "altered or truncated object")
        })?;
        self.position += 1;
        self.finished = last;
        Ok((sealed, chunk))
    }
}

impl<R: Read> Read for ChunkReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.finished && self.chunk.position() == self.chunk.get_ref().len() as u64 {
            self.chunk = Cursor::new(self.next()?.1);
        }
        self.chunk.read(buf)
    }
}

/// An object made of chunks, with another header. Everything is checked while it is read:
/// an error means that what was read so far must not be kept.
pub struct Rewrapped<R> {
    chunks: ChunkReader<R>,
    ready: Cursor<Vec<u8>>,
    digest: Sha256,
    /// What the SHA-256 of the content must be, in hexadecimal.
    expected: Option<String>,
}

impl<R: Read> Rewrapped<R> {
    pub fn new(mut object: R, head: Vec<u8>, key: Key, expected: Option<&str>) -> Result<Self> {
        let mut version = [0];
        object.read_exact(&mut version).context("empty object")?;
        let old = header_len(&version).context("not an object made of chunks")? as u64 - 1;
        let skipped = io::copy(&mut (&mut object).take(old), &mut io::sink())?;
        ensure!(skipped == old, "truncated object");
        Ok(Self {
            chunks: ChunkReader::new(object, key),
            ready: Cursor::new(head),
            digest: Sha256::new(),
            expected: expected.map(str::to_lowercase),
        })
    }
}

impl<R: Read> Read for Rewrapped<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.ready.position() == self.ready.get_ref().len() as u64 && !self.chunks.finished {
            let (sealed, chunk) = self.chunks.next()?;
            self.digest.update(&chunk);
            let digest = || hex::encode(self.digest.clone().finalize());
            if self.chunks.finished && self.expected.as_ref().is_some_and(|e| *e != digest()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the content is not the one recorded in the database",
                ));
            }
            self.ready = Cursor::new(sealed);
        }
        self.ready.read(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASTER: Key = [7; 32];
    const NAME: &str = "0123456789abcdef";

    fn recovery() -> RecoveryPrivateKey {
        RecoveryPrivateKey([9; 32].into())
    }

    fn read(object: &[u8], unwrap: impl FnOnce(&[u8]) -> Result<Key>) -> Result<Vec<u8>> {
        let len = object.len() as u64;
        let mut plain = open(Cursor::new(object.to_vec()), Some(len), unwrap)?;
        let mut out = Vec::new();
        plain.read_to_end(&mut out)?;
        assert_eq!(plain.len, Some(out.len() as u64));
        Ok(out)
    }

    fn with_master(object: &[u8]) -> Result<Vec<u8>> {
        read(object, |head| key_from_master(&MASTER, NAME, head))
    }

    fn with_recovery(object: &[u8]) -> Result<Vec<u8>> {
        read(object, |head| key_from_recovery(&recovery(), NAME, head))
    }

    fn content(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i / 251) as u8 ^ i as u8).collect()
    }

    fn seal_with(recovery: Option<&RecoveryPublicKey>, content: &[u8]) -> Vec<u8> {
        let mut object = Vec::new();
        // Some sources give little at a time.
        let slow = content
            .chunks(9_999)
            .fold(Box::new(io::empty()) as Box<dyn Read>, |before, part| {
                Box::new(before.chain(part.to_vec().leak() as &[u8]))
            });
        let mut sealing = seal(&MASTER, recovery, NAME, slow).unwrap();
        sealing.read_to_end(&mut object).unwrap();
        object
    }

    fn sealed(len: usize) -> Vec<u8> {
        seal_with(Some(&recovery().public()), &content(len))
    }

    /// In version 3.
    fn sealed_alone(len: usize) -> Vec<u8> {
        seal_with(None, &content(len))
    }

    #[test]
    fn both_keys_open_any_size() {
        for len in [0, 1, CHUNK_LEN - 1, CHUNK_LEN, CHUNK_LEN + 1, 3 * CHUNK_LEN] {
            let object = sealed(len);
            assert_eq!(with_master(&object).unwrap(), content(len), "{len}");
            assert_eq!(with_recovery(&object).unwrap(), content(len), "{len}");
            let object = sealed_alone(len);
            assert_eq!(object[0], V3);
            assert_eq!(with_master(&object).unwrap(), content(len), "{len}");
            let error = with_recovery(&object).unwrap_err().to_string();
            assert!(error.contains("before a recovery key"), "{error}");
        }
    }

    #[test]
    fn any_part_can_be_read_alone() {
        let len = 2 * CHUNK_LEN + 10;
        for object in [sealed(len), sealed_alone(len)] {
            parts(len, &object);
        }
    }

    fn parts(len: usize, object: &[u8]) {
        let header = header_len(object).unwrap();
        let all = content(len);
        let part = |object: &[u8], wanted: Range<usize>| -> Result<(Vec<u8>, usize)> {
            let section = Section::new(
                header,
                object.len() as u64,
                wanted.start as u64..wanted.end as u64,
            )?;
            let bytes = object[section.object.start as usize..section.object.end as usize].to_vec();
            let read = bytes.len();
            let key = key_from_master(&MASTER, NAME, object)?;
            let mut out = Vec::new();
            section
                .open(key, Cursor::new(bytes))?
                .read_to_end(&mut out)?;
            Ok((out, read))
        };
        let edges = [
            0,
            1,
            CHUNK_LEN - 1,
            CHUNK_LEN,
            CHUNK_LEN + 1,
            2 * CHUNK_LEN,
            len - 1,
            len,
        ];
        for start in edges {
            for end in edges.into_iter().filter(|end| *end >= start) {
                let (out, _) = part(object, start..end).unwrap();
                assert_eq!(out, all[start..end], "{start}..{end}");
            }
        }
        assert_eq!(part(object, len - 1..len + 99).unwrap().0, all[len - 1..]);
        assert_eq!(part(object, len + 5..len + 9).unwrap().0, b"");
        // Only the chunks needed are read.
        assert_eq!(part(object, 5..9).unwrap().1, CHUNK_LEN + TAG_LEN);

        let mut altered = object.to_vec();
        altered[header + CHUNK_LEN + TAG_LEN] ^= 1;
        assert!(part(&altered, 5..9).is_ok());
        assert!(part(&altered, CHUNK_LEN..CHUNK_LEN + 1).is_err());
        // The end of a truncated object is not taken for the last chunk.
        let truncated = &object[..header + 2 * (CHUNK_LEN + TAG_LEN)];
        assert!(part(truncated, CHUNK_LEN..CHUNK_LEN + 1).is_err());
    }

    /// These objects were made from the specification by another program, with
    /// OpenSSL. If this test fails, files already stored can no longer be read.
    #[test]
    fn the_format_does_not_change() {
        let text = b"The Count of Monte Cristo";
        let v1 = include_bytes!("../testdata/object-v1.bin");
        assert_eq!(with_master(v1).unwrap(), text);
        let v2 = include_bytes!("../testdata/object-v2.bin");
        assert_eq!(with_master(v2).unwrap(), text);
        assert_eq!(with_recovery(v2).unwrap(), text);
        let v3 = include_bytes!("../testdata/object-v3.bin");
        assert_eq!(with_master(v3).unwrap(), text);
    }

    #[test]
    fn a_recovery_key_added_later_only_changes_the_header() {
        let object = sealed_alone(CHUNK_LEN + 5);
        let key = key_from_master(&MASTER, NAME, &object).unwrap();
        let head = header(&MASTER, Some(&recovery().public()), NAME, &key).unwrap();
        let upgraded = [&head, &object[V3_HEADER_LEN..]].concat();
        assert_eq!(with_master(&upgraded).unwrap(), content(CHUNK_LEN + 5));
        assert_eq!(with_recovery(&upgraded).unwrap(), content(CHUNK_LEN + 5));
    }

    #[test]
    fn other_keys_and_names_are_refused() {
        let alone = sealed_alone(10);
        assert!(read(&alone, |h| key_from_master(&[8; 32], NAME, h)).is_err());
        assert!(read(&alone, |h| key_from_master(&MASTER, "other", h)).is_err());
        let object = sealed(10);
        assert!(read(&object, |h| key_from_master(&[8; 32], NAME, h)).is_err());
        assert!(read(&object, |h| key_from_master(&MASTER, "other", h)).is_err());
        assert!(read(&object, |h| key_from_recovery(&recovery(), "other", h)).is_err());
        let other = RecoveryPrivateKey::generate();
        assert!(read(&object, |h| key_from_recovery(&other, NAME, h)).is_err());
    }

    #[test]
    fn any_altered_byte_is_detected() {
        for object in [sealed(20), sealed_alone(20)] {
            for i in 0..object.len() {
                let mut altered = object.clone();
                altered[i] ^= 1;
                assert!(with_master(&altered).is_err(), "byte {i}");
            }
        }
    }

    #[test]
    fn truncated_reordered_or_extended_content_is_detected() {
        for object in [sealed(3 * CHUNK_LEN), sealed_alone(3 * CHUNK_LEN)] {
            cut(&object);
        }
    }

    fn cut(object: &[u8]) {
        let header = header_len(object).unwrap();
        let (head, body) = object.split_at(header);
        let chunks: Vec<&[u8]> = body.chunks(CHUNK_LEN + TAG_LEN).collect();
        assert_eq!(chunks.len(), 3);
        let build = |order: &[usize]| {
            let mut out = head.to_vec();
            order.iter().for_each(|&i| out.extend(chunks[i]));
            out
        };
        assert!(with_master(&build(&[0, 1, 2])).is_ok());
        for order in [
            &[][..],
            &[0],
            &[0, 1],
            &[2],
            &[1, 0, 2],
            &[0, 0, 2],
            &[0, 1, 1, 2],
            &[0, 1, 2, 2],
        ] {
            assert!(with_master(&build(order)).is_err(), "{order:?}");
        }
        for len in [0, 1, 60, 100, header, object.len() - 1] {
            assert!(with_master(&object[..len]).is_err(), "{len} bytes");
        }
        let mut longer = object.to_vec();
        longer.push(0);
        assert!(with_master(&longer).is_err());
    }

    #[test]
    fn version_1_is_still_read() {
        let object = seal_v1(&MASTER, b"old").unwrap();
        assert_eq!(with_master(&object).unwrap(), b"old");
        let error = with_recovery(&object).unwrap_err().to_string();
        assert!(error.contains("before a recovery key"), "{error}");
        for i in 0..object.len() {
            let mut altered = object.clone();
            altered[i] ^= 1;
            assert!(with_master(&altered).is_err(), "byte {i}");
            assert!(with_master(&object[..i]).is_err(), "{i} bytes");
        }
    }

    #[test]
    fn recovery_keys_can_be_written_down() {
        let key = RecoveryPrivateKey::generate();
        let spaced = format!(" {}\n{} ", &key.encode()[..20], &key.encode()[20..]);
        let read = RecoveryPrivateKey::parse(&spaced).unwrap();
        assert_eq!(read.public().id(), key.public().id());
        let public = RecoveryPublicKey::parse(&key.public().encode()).unwrap();
        assert_eq!(public.id(), key.public().id());
        assert!(RecoveryPrivateKey::parse("abcd").is_err());
        assert!(RecoveryPublicKey::parse(&key.encode()).is_err());
    }
}
