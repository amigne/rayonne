use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Context;
use axum::http::HeaderValue;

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
    pub programs: Programs,
}

/// What other programs may do with the API.
#[derive(Clone, Debug)]
pub struct Programs {
    /// Requests of each token in a minute, 0 for no limit.
    pub per_minute: u32,
    /// Websites whose pages may use the API, such as `https://example.org`.
    pub origins: Vec<HeaderValue>,
    /// Where users find the server, such as `https://books.example.org`. Without it, the
    /// address that each request was sent to.
    pub address: Option<String>,
    /// Documents of assistants, by their address, that are not asked for. Only for tests:
    /// the server never gets a document from the computer that it runs on.
    pub assistants: HashMap<String, String>,
}

impl Default for Programs {
    fn default() -> Self {
        Self {
            per_minute: 600,
            origins: Vec::new(),
            address: None,
            assistants: HashMap::new(),
        }
    }
}

impl Programs {
    fn from_env() -> anyhow::Result<Self> {
        let set = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let mut programs = Self::default();
        if let Some(rate) = set("RAYONNE_API_RATE") {
            let rate = rate.trim().parse();
            programs.per_minute = rate.context("invalid RAYONNE_API_RATE (requests a minute)")?;
        }
        if let Some(list) = set("RAYONNE_API_ORIGINS") {
            programs.origins = origins(&list).context("invalid RAYONNE_API_ORIGINS")?;
        }
        if let Some(address) = set("RAYONNE_PUBLIC_URL") {
            let read = origins(&address).context("invalid RAYONNE_PUBLIC_URL")?;
            let [address] = &read[..] else {
                anyhow::bail!("invalid RAYONNE_PUBLIC_URL: one address is expected");
            };
            programs.address = Some(address.to_str()?.to_string());
        }
        // Not in the program that people run.
        #[cfg(debug_assertions)]
        if let Some(documents) = set("RAYONNE_TEST_ASSISTANTS") {
            programs.assistants = serde_json::from_str(&documents)?;
        }
        Ok(programs)
    }
}

/// Reads addresses separated by commas, written as browsers send them.
fn origins(list: &str) -> anyhow::Result<Vec<HeaderValue>> {
    let origin = |text: &str| {
        let url = reqwest::Url::parse(text).with_context(|| text.to_string())?;
        let origin = url.origin();
        // `*` would let any page use a token that it got hold of.
        anyhow::ensure!(
            origin.is_tuple() && matches!(url.path(), "" | "/") && url.query().is_none(),
            "{text}: expected an address such as https://example.org"
        );
        Ok(HeaderValue::from_str(&origin.ascii_serialization())?)
    };
    let list = list.split(',').map(str::trim).filter(|t| !t.is_empty());
    list.map(origin).collect()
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
                Ok(v) if !v.trim().is_empty() => v
                    .trim()
                    .parse()
                    .map_err(|_| anyhow::anyhow!("invalid RAYONNE_MAX_UPLOAD_BYTES (in bytes)"))?,
                _ => DEFAULT_MAX_UPLOAD_BYTES,
            },
            calibre_dir: match std::env::var("RAYONNE_CALIBRE_DIR") {
                Ok(dir) if !dir.trim().is_empty() => {
                    Some(CalibreDir::new(Path::new(dir.trim())).context("RAYONNE_CALIBRE_DIR")?)
                }
                _ => None,
            },
            programs: Programs::from_env()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::origins;

    #[test]
    fn only_addresses_of_websites_are_origins() {
        let read = origins(" https://Example.org/, http://localhost:3000 ,").unwrap();
        assert_eq!(read, ["https://example.org", "http://localhost:3000"]);
        for wrong in [
            "*",
            "example.org",
            "https://example.org/page",
            "file:///x",
            "null",
        ] {
            assert!(origins(wrong).is_err(), "{wrong}");
        }
    }
}
