//! Gathers what a document says of itself: the names of its files, their metadata and
//! their first pages. Nothing of it is sent anywhere, except its ISSN and its name.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use roxmltree::Node;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::reading::{barcodes, issn, issns, read, Reading};
use crate::apart::{self, Task};
use crate::kind::Kind;
use crate::metadata::{self, node_text};
use crate::poppler;
use crate::reading_copies::{JOIN, KEY};
use crate::sources::plain;
use crate::storage::EncryptedStore;
use crate::text::visible_chars;
use crate::xml;

/// The page with the publisher and the ISSN is one of the first ones.
const PAGES: &str = "3";
/// Passages of an EPUB, which has no pages.
const PASSAGES: i64 = 8;
const MAX_TEXT_BYTES: u64 = 1 << 20;
const TIMEOUT: Duration = Duration::from_secs(60);
/// Longer lines are sentences.
const MAX_LINE_CHARS: usize = 160;
/// Lines of a page that are looked at.
const MAX_LINES: usize = 400;

/// Where a value was read.
pub const FILE_NAME: &str = "file_name";
pub const TITLE: &str = "title";
pub const METADATA: &str = "metadata";
pub const FIRST_PAGE: &str = "first_page";

/// What the metadata of a file say of an issue, in the words of their format.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Declared {
    pub kind: Option<Kind>,
    pub publication: Option<String>,
    pub issn: Option<String>,
    pub number: Option<String>,
    pub date: Option<String>,
    title: Option<String>,
    /// It is one article of a magazine.
    is_article: bool,
}

#[derive(Debug, Default)]
pub struct Clues {
    /// The readings of the names of the files, then of the title, with their origin.
    pub names: Vec<(&'static str, Reading)>,
    pub declared: Declared,
    pub issns: Vec<String>,
    /// One of them is in a barcode: books have another kind.
    pub has_barcode: bool,
    /// The lines of the first page that tell the date or the number.
    pub page: Vec<Reading>,
    /// All its lines, as [`plain`] makes them.
    lines: HashSet<String>,
    /// One article of a magazine is not an issue of it.
    pub is_article: bool,
    /// For the AI: neither the text nor what identifies someone.
    pub about: Value,
}

impl Clues {
    pub fn shows(&self, name: &str) -> bool {
        self.lines.contains(&plain(name))
    }
}

pub async fn gather(
    pool: &PgPool,
    store: &Arc<EncryptedStore>,
    book: Uuid,
) -> anyhow::Result<Clues> {
    let files: Vec<(String, String, Option<String>, bool)> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT f.format, f.original_name, {KEY}, \
             f.format IN ('PDF', 'EPUB') OR r.object_key IS NOT NULL \
             FROM book_formats f {JOIN} WHERE f.book_id = $1 \
             ORDER BY array_position(ARRAY['PDF', 'EPUB'], f.format) NULLS LAST, f.format"
        )))
        .bind(book)
        .fetch_all(pool)
        .await?;
    let title: Option<String> =
        sqlx::query_scalar("SELECT title FROM books WHERE id = $1 AND NOT title_built")
            .bind(book)
            .fetch_optional(pool)
            .await?;
    let mut clues = Clues::default();
    let mut text = String::new();
    let mut first = String::new();
    for (format, _, key, has_text) in &files {
        let (true, Some(key)) = (*has_text, key) else {
            continue;
        };
        let (from, key) = (store.clone(), key.clone());
        let bytes = match tokio::task::spawn_blocking(move || from.whole(&key)).await? {
            Ok(bytes) => bytes,
            Err(e) => {
                tracing::warn!(%book, error = %format!("{e:#}"), "file unavailable");
                continue;
            }
        };
        if format == "PDF" {
            let run = |tool: &'static str, arguments: Vec<&'static str>| {
                let bytes = &bytes;
                async move {
                    let output =
                        poppler::run(tool, &arguments, bytes, MAX_TEXT_BYTES, TIMEOUT).await;
                    String::from_utf8_lossy(&output.unwrap_or_default()).into_owned()
                }
            };
            let (xmp, pages) = tokio::join!(
                run("pdfinfo", vec!["-meta", "-"]),
                run(
                    "pdftotext",
                    vec!["-q", "-enc", "UTF-8", "-l", PAGES, "-", "-"]
                ),
            );
            clues.declared = of_xmp(&xmp);
            first = pages.split('\u{c}').next().unwrap_or_default().to_string();
            text = pages;
            if visible_chars(&first) < 50 {
                // Its first pages can be scans.
                let read: Vec<(bool, String)> = sqlx::query_as(
                    "SELECT (location->>'page')::int = 1, content FROM passages \
                     WHERE book_id = $1 AND format = 'PDF' AND recognised \
                     AND (location->>'page')::int <= $2::int ORDER BY position",
                )
                .bind(book)
                .bind(PAGES)
                .fetch_all(pool)
                .await?;
                for (is_first, content) in read {
                    let page = format!("{content}\n");
                    text.push_str(&page);
                    if is_first {
                        first.push_str(&page);
                    }
                }
            }
        } else {
            let declared = apart::read_or_tell(Task::Declared, &bytes).await;
            clues.declared = declared
                .map_err(|e| std::io::Error::other(format!("{e:?}")))?
                .unwrap_or_default();
            let passages: Vec<String> = sqlx::query_scalar(
                "SELECT content FROM passages WHERE book_id = $1 AND format = $3 \
                 ORDER BY position LIMIT $2",
            )
            .bind(book)
            .bind(PASSAGES)
            .bind(format)
            .fetch_all(pool)
            .await?;
            first = passages
                .iter()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            text = passages.join("\n");
        }
        break;
    }

    let mut texts: Vec<(&'static str, String)> = Vec::new();
    for (_, name, ..) in &files {
        let stem = name.rsplit_once('.').map_or(&**name, |(stem, _)| stem);
        texts.push((FILE_NAME, stem.to_string()));
    }
    texts.extend(title.map(|title| (TITLE, title)));
    texts.extend(clues.declared.title.clone().map(|title| (METADATA, title)));
    for (_, text) in &mut texts {
        cut(text);
    }
    let mut seen = HashSet::new();
    texts.retain(|(_, text)| seen.insert(text.clone()));
    clues.names = texts
        .iter()
        .map(|(from, text)| (*from, read(text)))
        .collect();

    for text in [
        &mut clues.declared.publication,
        &mut clues.declared.number,
        &mut clues.declared.date,
    ] {
        text.as_mut().map(cut);
    }
    clues.issns = clues.declared.issn.iter().cloned().collect();
    let printed = barcodes(&text);
    clues.has_barcode = !printed.is_empty();
    for found in printed.into_iter().chain(issns(&text)) {
        if !clues.issns.contains(&found) {
            clues.issns.push(found);
        }
    }
    for line in first
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(MAX_LINES)
    {
        clues.lines.insert(plain(line));
        if line.chars().count() <= MAX_LINE_CHARS {
            clues.page.extend(Some(read(line)).filter(is_heading));
        }
    }
    let lower = first.to_lowercase();
    clues.is_article =
        clues.declared.is_article || lower.contains("doi.org/") || lower.contains("doi:");
    clues.about = json!({
        "names": texts.iter().map(|(_, text)| text).collect::<Vec<_>>(),
        "publication": clues.declared.publication,
        "number": clues.declared.number,
        "date": clues.declared.date,
    });
    Ok(clues)
}

/// Names are given whole to the AI, and files can have any.
fn cut(text: &mut String) {
    if let Some((end, _)) = text.char_indices().nth(500) {
        text.truncate(end);
    }
}

/// Whether a line is about the issue: articles have dates too, but in sentences.
fn is_heading(line: &Reading) -> bool {
    let date = line.date.as_ref().is_some_and(|date| !date.unsure);
    match (date, line.number.is_some()) {
        (true, true) => true,
        (true, false) => line.has_price || line.words <= 2,
        (false, true) => line.has_price || line.words <= 1,
        (false, false) => false,
    }
}

/// The words of the publishers of magazines, in the metadata of a PDF.
fn of_xmp(xmp: &str) -> Declared {
    let mut declared = Declared::default();
    let Ok(document) = xml::parse(xmp.trim()) else {
        return declared;
    };
    let is_prism = |space: Option<&str>| space.is_some_and(|s| s.contains("prismstandard.org"));
    for node in document.descendants().filter(Node::is_element) {
        if is_prism(node.tag_name().namespace()) {
            declared.set(node.tag_name().name(), &node_text(node));
        }
        for attribute in node.attributes().filter(|a| is_prism(a.namespace())) {
            declared.set(attribute.name(), attribute.value());
        }
    }
    declared
}

/// Those of Calibre, whose recipes make EPUBs of the news, or an ISSN.
pub fn of_epub(bytes: &[u8]) -> Declared {
    let mut declared = Declared::default();
    let package = metadata::package(bytes).unwrap_or_default();
    let Ok(package) = xml::parse(&package) else {
        return declared;
    };
    // Of the last element whose text was read: one inside it would give the same again.
    let mut end = 0;
    for node in package.descendants().filter(Node::is_element) {
        if matches!(node.tag_name().name(), "title" | "identifier") {
            if node.range().start < end {
                continue;
            }
            end = node.range().end;
        }
        match node.tag_name().name() {
            "title" if declared.title.is_none() => declared.title = Some(node_text(node)),
            "identifier" => {
                let mut scheme = node.attributes().filter(|a| a.name() == "scheme");
                let named = scheme.any(|a| a.value().eq_ignore_ascii_case("issn"));
                let text = node_text(node);
                let found = issns(&text).into_iter().next();
                let bare = named.then(|| issn(text.trim())).flatten();
                declared.issn = declared.issn.take().or(found).or(bare);
            }
            "meta" if node.attribute("name") == Some("calibre:publication_type") => {
                // "periodical:newspaper:Le Monde"
                let mut parts = node.attribute("content").unwrap_or_default().splitn(3, ':');
                if parts.next() == Some("periodical") {
                    let kind = parts.next().and_then(Kind::from_name);
                    declared.kind = kind.filter(|kind| kind.is_periodical());
                    declared.kind.get_or_insert(Kind::Magazine);
                    declared.set("publicationName", parts.next().unwrap_or_default());
                }
            }
            _ => {}
        }
    }
    declared
}

impl Declared {
    fn set(&mut self, name: &str, value: &str) {
        let value = value.trim();
        if value.is_empty() || value.chars().count() > 200 {
            return;
        }
        let text = Some(value.to_string());
        match name {
            "publicationName" => self.publication = text,
            "issn" | "eIssn" => self.issn = self.issn.take().or_else(|| issn(value)),
            "number" | "issueIdentifier" => self.number = text,
            "coverDate" => self.date = text,
            "doi" | "startingPage" | "pageRange" => self.is_article = true,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishers_describe_their_issues_in_the_metadata() {
        let xmp = |more: &str| {
            format!(
                "<x xmlns:prism='http://prismstandard.org/namespaces/basic/2.0/' \
                 prism:issn='0395-2037'><prism:publicationName>Le Monde</prism:publicationName>\
                 <prism:number>25321</prism:number><prism:coverDate>2026-12-26</prism:coverDate>\
                 {more}</x>"
            )
        };
        let declared = of_xmp(&xmp(""));
        assert_eq!(declared.publication.as_deref(), Some("Le Monde"));
        assert_eq!(declared.issn.as_deref(), Some("0395-2037"));
        assert_eq!(declared.number.as_deref(), Some("25321"));
        assert_eq!(declared.date.as_deref(), Some("2026-12-26"));
        assert!(!declared.is_article);
        assert!(of_xmp(&xmp("<prism:startingPage>3</prism:startingPage>")).is_article);
        assert!(of_xmp("<x><publicationName>No</publicationName></x>")
            .publication
            .is_none());
        assert!(of_xmp("not XML").publication.is_none());
    }

    #[test]
    fn the_dates_of_articles_are_not_those_of_the_issue() {
        for line in [
            "Samedi 26 décembre 2026 – 82e année – N° 25 321 – 3,40 €",
            "26 décembre 2026",
            "Nr. 12 / 14.3.2026",
            "N° 4123",
            "Genève, 12 mars 2026",
        ] {
            assert!(is_heading(&read(line)), "{line}");
        }
        for line in [
            "Le procès s’est ouvert le lundi 3 mars 2026 devant la cour",
            "Lire notre numéro 12 sur la question",
            "Un titre",
            "2026-12",
        ] {
            assert!(!is_heading(&read(line)), "{line}");
        }
    }
}
