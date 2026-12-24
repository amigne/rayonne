//! Source d'import Calibre via WebDAV (p. ex. Nextcloud).
//!
//! Les utilisateurs n'ayant pas accès au système de fichiers du serveur, cette
//! source télécharge le contenu Calibre nécessaire dans un dossier temporaire
//! local, puis réutilise tel quel le pipeline d'import basé sur un chemin
//! (`CalibreLibrary::open`).
//!
//! Choix de conception :
//! - les identifiants sont fournis à chaque appel et ne sont jamais persistés
//!   ni journalisés ;
//! - HTTPS obligatoire ;
//! - téléchargement ciblé (metadata.db, puis les formats et couvertures
//!   référencés) plutôt qu'un miroir complet du dossier distant ;
//! - les fichiers distants manquants sont tolérés (échecs partiels).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use reqwest::Url;
use serde::Deserialize;

use crate::calibre::CalibreLibrary;

/// Paramètres de connexion WebDAV fournis par l'utilisateur (jamais persistés).
#[derive(Deserialize)]
pub struct WebDavSource {
    /// URL de base du serveur WebDAV (HTTPS), p. ex.
    /// `https://cloud.exemple.org/remote.php/dav/files/alice`.
    pub url: String,
    pub username: String,
    pub password: String,
    /// Chemin distant du dossier de la bibliothèque Calibre (contenant metadata.db).
    pub remote_path: String,
}

/// Dossier temporaire supprimé automatiquement à la fin (RAII).
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Result<Self> {
        let path = std::env::temp_dir().join(format!("rayonne-webdav-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path)
            .with_context(|| format!("création de {}", path.display()))?;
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

/// Valide l'URL de base : HTTPS et hôte présent.
fn base_url(source: &WebDavSource) -> Result<Url> {
    let url =
        Url::parse(source.url.trim_end_matches('/')).map_err(|_| anyhow!("URL WebDAV invalide"))?;
    if url.scheme() != "https" {
        return Err(anyhow!("WebDAV : seul HTTPS est autorisé"));
    }
    if url.host_str().is_none() {
        return Err(anyhow!("WebDAV : hôte manquant"));
    }
    Ok(url)
}

/// Construit l'URL d'un fichier en encodant chaque segment de chemin.
fn file_url(base: &Url, remote_path: &str, rel: &str) -> Result<Url> {
    let mut url = base.clone();
    {
        let mut segs = url
            .path_segments_mut()
            .map_err(|_| anyhow!("URL WebDAV invalide"))?;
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

/// Télécharge un fichier distant. `Ok(None)` si absent (404).
async fn get_optional(
    client: &reqwest::Client,
    url: Url,
    source: &WebDavSource,
) -> Result<Option<Vec<u8>>> {
    // On ne journalise jamais l'URL complète (elle peut révéler l'arborescence) ni les identifiants.
    let resp = client
        .get(url)
        .basic_auth(&source.username, Some(&source.password))
        .send()
        .await
        .map_err(|e| anyhow!("WebDAV : échec de connexion ({})", sanitize(&e)))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(anyhow!("WebDAV : identifiants refusés"));
    }
    if !resp.status().is_success() {
        return Err(anyhow!("WebDAV : réponse {}", resp.status().as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| anyhow!("WebDAV : lecture interrompue ({})", sanitize(&e)))?;
    Ok(Some(bytes.to_vec()))
}

/// Message d'erreur reqwest expurgé de l'URL (qui pourrait contenir des identifiants).
fn sanitize(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "délai dépassé".to_string()
    } else if e.is_connect() {
        "connexion impossible".to_string()
    } else {
        "erreur réseau".to_string()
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
        .context("initialisation du client WebDAV")
}

/// Télécharge metadata.db dans un dossier temporaire et ouvre la bibliothèque.
/// Suffisant pour produire le rapport (dry-run) sans télécharger les fichiers.
pub async fn fetch_metadata(source: &WebDavSource) -> Result<(TempDir, CalibreLibrary)> {
    let base = base_url(source)?;
    let client = client()?;
    let tmp = TempDir::new()?;

    let db_url = file_url(&base, &source.remote_path, "metadata.db")?;
    let bytes = get_optional(&client, db_url, source)
        .await
        .context("téléchargement de metadata.db")?
        .ok_or_else(|| anyhow!("metadata.db introuvable au chemin distant indiqué"))?;
    std::fs::write(tmp.path().join("metadata.db"), &bytes).context("écriture de metadata.db")?;

    let lib = CalibreLibrary::open(tmp.path())
        .map_err(|e| anyhow!("lecture de la bibliothèque Calibre distante : {e}"))?;
    Ok((tmp, lib))
}

/// Télécharge, dans le dossier temporaire déjà ouvert, les fichiers de format et
/// couvertures référencés par les livres. Les fichiers absents sont ignorés.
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
            .with_context(|| format!("création de {}", book_dir.display()))?;

        for fmt in &book.formats {
            let name = format!("{}.{}", fmt.name, fmt.format.to_lowercase());
            let rel = format!("{}/{}", book.path, name);
            let url = file_url(&base, &source.remote_path, &rel)?;
            if let Some(bytes) = get_optional(&client, url, source).await? {
                std::fs::write(book_dir.join(&name), &bytes)
                    .with_context(|| format!("écriture de {name}"))?;
            }
        }

        if book.has_cover {
            let rel = format!("{}/cover.jpg", book.path);
            let url = file_url(&base, &source.remote_path, &rel)?;
            if let Some(bytes) = get_optional(&client, url, source).await? {
                std::fs::write(book_dir.join("cover.jpg"), &bytes)
                    .context("écriture de cover.jpg")?;
            }
        }
    }
    Ok(())
}
