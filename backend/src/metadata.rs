//! Extraction de métadonnées depuis un fichier téléversé.
//!
//! EPUB : lecture du conteneur OPF (titre, auteurs, langue, éditeur,
//! description, identifiants, couverture). Autres formats : titre déduit du
//! nom de fichier (l'extraction fine viendra plus tard, p. ex. PDF/XMP).
#![allow(dead_code)]

use std::io::{Cursor, Read};

use anyhow::{anyhow, ensure, Result};

const OPF_NS: &str = "http://www.idpf.org/2007/opf";

pub struct ExtractedCover {
    pub mime: String,
    pub data: Vec<u8>,
}

pub struct ExtractedMeta {
    pub title: String,
    pub authors: Vec<String>,
    pub language: Option<String>,
    pub publisher: Option<String>,
    pub description: Option<String>,
    pub identifiers: Vec<(String, String)>,
    pub cover: Option<ExtractedCover>,
}

impl ExtractedMeta {
    fn basic(title: String) -> Self {
        ExtractedMeta {
            title,
            authors: Vec::new(),
            language: None,
            publisher: None,
            description: None,
            identifiers: Vec::new(),
            cover: None,
        }
    }
}

/// Métadonnées extraites selon le format, avec repli sur le nom de fichier.
pub fn extract(format: &str, filename: &str, bytes: &[u8]) -> ExtractedMeta {
    let fallback = title_from_filename(filename);
    match format.to_uppercase().as_str() {
        "EPUB" => extract_epub(bytes).unwrap_or_else(|_| ExtractedMeta::basic(fallback)),
        _ => ExtractedMeta::basic(fallback),
    }
}

fn title_from_filename(filename: &str) -> String {
    let stem = filename.rsplit('/').next().unwrap_or(filename);
    let stem = stem.rsplit_once('.').map(|(s, _)| s).unwrap_or(stem);
    let cleaned = stem.replace(['_', '.'], " ");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Sans titre".to_string()
    } else {
        trimmed.to_string()
    }
}

fn node_text(n: roxmltree::Node) -> String {
    // On ne ramasse que les nœuds texte : sur roxmltree, `text()` renvoie aussi
    // le texte d'un élément (son premier enfant), ce qui doublerait le contenu.
    n.descendants()
        .filter(|d| d.is_text())
        .filter_map(|d| d.text())
        .collect::<String>()
        .trim()
        .to_string()
}

fn non_empty(s: String) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

type Zip<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

/// Largest entry read for metadata.
const MAX_ENTRY_BYTES: u64 = 64 << 20;

/// Reads one entry of an archive, up to `max` bytes once decompressed.
pub fn zip_entry(zip: &mut Zip, name: &str, max: u64) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    zip.by_name(name)?.take(max + 1).read_to_end(&mut buf)?;
    ensure!(buf.len() as u64 <= max, "{name} is too large");
    Ok(buf)
}

/// Finds the package document (OPF) of an EPUB. Returns its folder and content.
pub fn open_package(zip: &mut Zip) -> Result<(String, String)> {
    let container = zip_entry(zip, "META-INF/container.xml", MAX_ENTRY_BYTES)?;
    let container = String::from_utf8(container)?;
    let opf_path = {
        let doc = roxmltree::Document::parse(&container)?;
        doc.descendants()
            .find(|n| n.has_tag_name("rootfile"))
            .and_then(|n| n.attribute("full-path"))
            .ok_or_else(|| anyhow!("rootfile introuvable dans container.xml"))?
            .to_string()
    };
    let opf_dir = opf_path
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default();
    let opf = String::from_utf8(zip_entry(zip, &opf_path, MAX_ENTRY_BYTES)?)?;
    Ok((opf_dir, opf))
}

fn extract_epub(bytes: &[u8]) -> Result<ExtractedMeta> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;

    // 1. Localiser et lire le fichier OPF.
    let (opf_dir, opf) = open_package(&mut zip)?;

    // 2. Lire ses métadonnées.
    let doc = roxmltree::Document::parse(&opf)?;

    let mut title = String::new();
    let mut authors = Vec::new();
    let mut language = None;
    let mut publisher = None;
    let mut description = None;
    let mut identifiers = Vec::new();
    let mut cover_id: Option<String> = None;

    for n in doc.descendants().filter(|n| n.is_element()) {
        match n.tag_name().name() {
            "title" if title.is_empty() => title = node_text(n),
            "creator" => {
                let t = node_text(n);
                if !t.is_empty() {
                    authors.push(t);
                }
            }
            "language" if language.is_none() => language = non_empty(node_text(n)),
            "publisher" if publisher.is_none() => publisher = non_empty(node_text(n)),
            "description" if description.is_none() => description = non_empty(node_text(n)),
            "identifier" => {
                let val = node_text(n);
                if !val.is_empty() {
                    let scheme = n
                        .attribute((OPF_NS, "scheme"))
                        .or_else(|| n.attribute("scheme"))
                        .unwrap_or("unknown")
                        .to_lowercase();
                    identifiers.push((scheme, val));
                }
            }
            "meta" if n.attribute("name") == Some("cover") => {
                cover_id = n.attribute("content").map(|s| s.to_string());
            }
            _ => {}
        }
    }

    // 3. Résoudre la couverture via le manifeste.
    let cover_href = cover_id.and_then(|cid| {
        doc.descendants()
            .find(|n| n.has_tag_name("item") && n.attribute("id") == Some(cid.as_str()))
            .and_then(|item| {
                item.attribute("href").map(|href| {
                    (
                        href.to_string(),
                        item.attribute("media-type")
                            .unwrap_or("image/jpeg")
                            .to_string(),
                    )
                })
            })
    });

    let cover = cover_href.and_then(|(href, mime)| {
        let path = if opf_dir.is_empty() {
            href
        } else {
            format!("{opf_dir}/{href}")
        };
        zip_entry(&mut zip, &path, MAX_ENTRY_BYTES)
            .ok()
            .map(|data| ExtractedCover { mime, data })
    });

    if title.is_empty() {
        return Err(anyhow!("titre absent du OPF"));
    }

    Ok(ExtractedMeta {
        title,
        authors,
        language,
        publisher,
        description,
        identifiers,
        cover,
    })
}
