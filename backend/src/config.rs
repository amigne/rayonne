use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::calibre_dir::CalibreDir;

use crate::sealed::RecoveryPublicKey;

/// Configuration of the application, read from the environment.
#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub bind_addr: String,
    pub storage_dir: PathBuf,
    pub master_key: [u8; 32],
    /// Lets files be recovered offline if the master key is lost.
    pub recovery_key: Option<RecoveryPublicKey>,
    /// Largest size of the body of an upload, in bytes.
    pub max_upload_bytes: usize,
    /// Only folder usable for Calibre imports by server path.
    /// `None` disables them.
    pub calibre_dir: Option<CalibreDir>,
}

/// 200 MiB by default, which is plenty for EPUB, PDF, CBZ and CBR files.
pub const DEFAULT_MAX_UPLOAD_BYTES: usize = 200 * 1024 * 1024;

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let master_key = match std::env::var("RAYONNE_MASTER_KEY") {
            Ok(hex) => crate::storage::parse_master_key(&hex)?,
            Err(_) => {
                tracing::warn!(
                    "RAYONNE_MASTER_KEY is not set: using a new key for this run \
                     (the encrypted files will be lost at the next start); \
                     set it in production"
                );
                let mut k = [0u8; 32];
                rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut k);
                k
            }
        };

        Ok(Self {
            database_url: std::env::var("DATABASE_URL")
                .map_err(|_| anyhow::anyhow!("DATABASE_URL is not set"))?,
            bind_addr: std::env::var("RAYONNE_BIND").unwrap_or_else(|_| "0.0.0.0:8080".to_string()),
            storage_dir: std::env::var("RAYONNE_STORAGE_DIR")
                .unwrap_or_else(|_| "./data/objects".to_string())
                .into(),
            master_key,
            recovery_key: match std::env::var("RAYONNE_RECOVERY_PUBLIC_KEY") {
                Ok(text) if !text.trim().is_empty() => {
                    Some(RecoveryPublicKey::parse(&text).context("RAYONNE_RECOVERY_PUBLIC_KEY")?)
                }
                _ => None,
            },
            max_upload_bytes: match std::env::var("RAYONNE_MAX_UPLOAD_BYTES") {
                Ok(v) => v
                    .parse()
                    .map_err(|_| anyhow::anyhow!("invalid RAYONNE_MAX_UPLOAD_BYTES (in bytes)"))?,
                Err(_) => DEFAULT_MAX_UPLOAD_BYTES,
            },
            calibre_dir: match std::env::var("RAYONNE_CALIBRE_DIR") {
                Ok(dir) if !dir.trim().is_empty() => {
                    Some(CalibreDir::new(Path::new(dir.trim())).context("RAYONNE_CALIBRE_DIR")?)
                }
                _ => None,
            },
        })
    }
}
