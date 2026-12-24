use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::calibre_dir::CalibreDir;

use crate::sealed::RecoveryPublicKey;

/// Configuration de l'application, lue depuis l'environnement.
#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub bind_addr: String,
    pub storage_dir: PathBuf,
    pub master_key: [u8; 32],
    /// Lets files be recovered offline if the master key is lost.
    pub recovery_key: Option<RecoveryPublicKey>,
    /// Taille maximale du corps d'une requête d'upload de livre, en octets.
    pub max_upload_bytes: usize,
    /// Only folder usable for Calibre imports and exports by server path.
    /// `None` disables them.
    pub calibre_dir: Option<CalibreDir>,
}

/// Valeur par défaut : 200 Mo (confortable pour EPUB/PDF et bandes dessinées CBZ/CBR).
pub const DEFAULT_MAX_UPLOAD_BYTES: usize = 200 * 1024 * 1024;

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let master_key = match std::env::var("RAYONNE_MASTER_KEY") {
            Ok(hex) => crate::storage::parse_master_key(&hex)?,
            Err(_) => {
                tracing::warn!(
                    "RAYONNE_MASTER_KEY absente : clé maîtresse éphémère générée \
                     (les fichiers chiffrés ne survivront pas à un redémarrage) ; \
                     définissez RAYONNE_MASTER_KEY en production."
                );
                let mut k = [0u8; 32];
                rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut k);
                k
            }
        };

        Ok(Self {
            database_url: std::env::var("DATABASE_URL")
                .map_err(|_| anyhow::anyhow!("variable DATABASE_URL manquante"))?,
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
                    .map_err(|_| anyhow::anyhow!("RAYONNE_MAX_UPLOAD_BYTES invalide (octets)"))?,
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
