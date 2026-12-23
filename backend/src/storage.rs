//! Stockage objet chiffré.
//!
//! Chaque fichier est chiffré avec une clé par fichier (DEK) en AES-256-GCM ;
//! la DEK est elle-même enveloppée (AES-256-GCM) par la clé maîtresse (KEK).
//! Les objets portent des noms neutres, sans lien avec leur contenu.
//! Deux dorsaux implémentent [`ObjectStore`] : local sur disque ([`LocalStore`])
//! et S3-compatible ([`crate::s3::S3Store`]).
#![allow(dead_code)] // câblé par l'import Calibre (étape suivante du Lot 1)

use std::fs;
use std::path::PathBuf;

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, Key, KeyInit, Nonce};
use anyhow::{anyhow, Context, Result};
use rand::RngCore;

const VERSION: u8 = 1;
const NONCE_LEN: usize = 12;
const DEK_LEN: usize = 32;
const WRAPPED_DEK_LEN: usize = DEK_LEN + 16; // DEK + étiquette GCM
const HEADER_LEN: usize = 1 + NONCE_LEN + WRAPPED_DEK_LEN + NONCE_LEN;

fn random_bytes(buf: &mut [u8]) {
    rand::rngs::OsRng.fill_bytes(buf);
}

fn gcm_encrypt(key: &[u8; 32], nonce: &[u8; NONCE_LEN], plaintext: &[u8]) -> Result<Vec<u8>> {
    Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key))
        .encrypt(Nonce::from_slice(nonce), plaintext)
        .map_err(|_| anyhow!("échec du chiffrement"))
}

fn gcm_decrypt(key: &[u8; 32], nonce: &[u8; NONCE_LEN], ciphertext: &[u8]) -> Result<Vec<u8>> {
    Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key))
        .decrypt(Nonce::from_slice(nonce), ciphertext)
        .map_err(|_| anyhow!("échec du déchiffrement (clé invalide ou données altérées)"))
}

/// Chiffre `plaintext` en enveloppant une DEK par fichier avec la clé maîtresse.
/// Format : [version][nonce_env(12)][DEK_enveloppée(48)][nonce_fichier(12)][texte_chiffré].
fn seal(master: &[u8; 32], plaintext: &[u8]) -> Result<Vec<u8>> {
    let mut dek = [0u8; DEK_LEN];
    random_bytes(&mut dek);
    let mut wrap_nonce = [0u8; NONCE_LEN];
    random_bytes(&mut wrap_nonce);
    let wrapped = gcm_encrypt(master, &wrap_nonce, &dek)?;

    let mut file_nonce = [0u8; NONCE_LEN];
    random_bytes(&mut file_nonce);
    let ciphertext = gcm_encrypt(&dek, &file_nonce, plaintext)?;

    let mut out = Vec::with_capacity(HEADER_LEN + ciphertext.len());
    out.push(VERSION);
    out.extend_from_slice(&wrap_nonce);
    out.extend_from_slice(&wrapped);
    out.extend_from_slice(&file_nonce);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

fn open(master: &[u8; 32], blob: &[u8]) -> Result<Vec<u8>> {
    if blob.len() < HEADER_LEN || blob[0] != VERSION {
        return Err(anyhow!("objet chiffré invalide"));
    }
    let wrap_nonce: [u8; NONCE_LEN] = blob[1..1 + NONCE_LEN].try_into().unwrap();
    let wrapped = &blob[1 + NONCE_LEN..1 + NONCE_LEN + WRAPPED_DEK_LEN];
    let file_nonce: [u8; NONCE_LEN] = blob[1 + NONCE_LEN + WRAPPED_DEK_LEN..HEADER_LEN]
        .try_into()
        .unwrap();
    let ciphertext = &blob[HEADER_LEN..];

    let dek_vec = gcm_decrypt(master, &wrap_nonce, wrapped)?;
    let dek: [u8; DEK_LEN] = dek_vec
        .as_slice()
        .try_into()
        .map_err(|_| anyhow!("DEK de taille inattendue"))?;
    gcm_decrypt(&dek, &file_nonce, ciphertext)
}

/// Chiffre une valeur arbitraire (secret de réglage) avec la clé maîtresse,
/// au même format scellé que les objets. Renvoie le blob chiffré.
pub fn encrypt_value(master: &[u8; 32], plaintext: &[u8]) -> Result<Vec<u8>> {
    seal(master, plaintext)
}

/// Déchiffre une valeur produite par [`encrypt_value`].
pub fn decrypt_value(master: &[u8; 32], blob: &[u8]) -> Result<Vec<u8>> {
    open(master, blob)
}

/// Analyse une clé maîtresse en hexadécimal (64 caractères → 32 octets).
pub fn parse_master_key(hex_key: &str) -> Result<[u8; 32]> {
    let bytes = hex::decode(hex_key.trim()).context("clé maîtresse : hexadécimal invalide")?;
    bytes
        .as_slice()
        .try_into()
        .map_err(|_| anyhow!("clé maîtresse : 32 octets (64 caractères hex) attendus"))
}

/// Dorsal de stockage objet. Il reçoit et rend des octets déjà chiffrés.
pub trait ObjectStore: Send + Sync {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<()>;
    fn get(&self, key: &str) -> Result<Vec<u8>>;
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
        fs::write(self.path(key), bytes).with_context(|| format!("écriture de l'objet {key}"))
    }

    fn get(&self, key: &str) -> Result<Vec<u8>> {
        fs::read(self.path(key)).with_context(|| format!("lecture de l'objet {key}"))
    }

    fn delete(&self, key: &str) -> Result<()> {
        match fs::remove_file(self.path(key)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("suppression de l'objet {key}")),
        }
    }
}

/// Stockage chiffré : chiffre/déchiffre de façon transparente autour d'un dorsal.
pub struct EncryptedStore {
    backend: Box<dyn ObjectStore>,
    master: [u8; 32],
}

impl EncryptedStore {
    pub fn new(backend: Box<dyn ObjectStore>, master: [u8; 32]) -> Self {
        Self { backend, master }
    }

    /// Nom d'objet neutre (sans lien avec le contenu).
    fn new_object_key() -> String {
        uuid::Uuid::new_v4().simple().to_string()
    }

    /// Chiffre et stocke `plaintext` ; renvoie le nom d'objet neutre.
    pub fn store(&self, plaintext: &[u8]) -> Result<String> {
        let key = Self::new_object_key();
        let blob = seal(&self.master, plaintext)?;
        self.backend.put(&key, &blob)?;
        Ok(key)
    }

    /// Récupère et déchiffre l'objet `key`.
    pub fn load(&self, key: &str) -> Result<Vec<u8>> {
        let blob = self.backend.get(key)?;
        open(&self.master, &blob)
    }

    pub fn delete(&self, key: &str) -> Result<()> {
        self.backend.delete(key)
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
    fn seal_open_roundtrip() {
        let master = [7u8; 32];
        let msg = b"Le Comte de Monte-Cristo";
        let blob = seal(&master, msg).unwrap();
        assert_ne!(&blob[..], &msg[..], "le contenu doit être chiffré");
        assert_eq!(open(&master, &blob).unwrap(), msg);
    }

    #[test]
    fn wrong_master_key_fails() {
        let blob = seal(&[1u8; 32], b"secret").unwrap();
        assert!(open(&[2u8; 32], &blob).is_err());
    }

    #[test]
    fn tampered_blob_fails() {
        let master = [9u8; 32];
        let mut blob = seal(&master, b"contenu").unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 0xff;
        assert!(open(&master, &blob).is_err());
    }

    #[test]
    fn encrypted_store_roundtrip_and_ciphertext_on_disk() {
        let dir = temp_dir();
        let store = EncryptedStore::new(Box::new(LocalStore::new(&dir).unwrap()), [3u8; 32]);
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
