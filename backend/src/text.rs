//! Extracts the text of books, cut into passages that remember where they are.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{anyhow, ensure, Context, Result};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::archive::{open_zip, MAX_ENTRIES};
use crate::content::Content;
use crate::metadata::{open_package, zip_entry, zip_entry_within};
use crate::poppler;
pub use crate::poppler::PdfError;
use crate::xml;

/// Longest passage, in characters: about 350 words.
const PASSAGE_CHARS: usize = 2000;
const MAX_TEXT_BYTES: u64 = 64 << 20;
/// Longest list of the files that are encrypted.
const MAX_LIST_BYTES: u64 = 16 << 20;
const PDF_TIMEOUT: Duration = Duration::from_secs(300);
/// An archive cannot have more files.
pub const MAX_CHAPTERS: usize = MAX_ENTRIES;
/// Much more than the paragraphs of a chapter. The rest goes into the last one.
const MAX_BLOCKS: usize = 500_000;
/// Addresses are copied into each passage.
pub const MAX_HREF_BYTES: usize = 2048;

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Passage {
    pub location: Value,
    pub text: String,
    /// It comes from an image, and can have mistakes.
    pub recognised: bool,
}

/// A paragraph, and the number of characters before it, spaces excluded.
#[derive(Debug, PartialEq)]
struct Block {
    offset: usize,
    text: String,
}

/// Same definition as `\s` in JavaScript, where offsets are used.
fn is_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// Removes the NUL characters, which PostgreSQL does not take in a text.
pub fn without_nul(text: &mut String) {
    text.retain(|c| c != '\0');
}

/// The same in all the texts of a value, and in its keys.
pub fn value_without_nul(value: &mut Value) {
    match value {
        Value::String(text) => without_nul(text),
        Value::Array(values) => values.iter_mut().for_each(value_without_nul),
        Value::Object(values) => {
            values.retain(|key, _| !key.contains('\0'));
            values.values_mut().for_each(value_without_nul);
        }
        _ => {}
    }
}

pub fn visible_chars(text: &str) -> usize {
    text.chars().filter(|c| !is_space(*c)).count()
}

/// Groups paragraphs into passages, and cuts the ones that are too long.
fn split(blocks: Vec<Block>, locate: impl Fn(usize) -> Value) -> Vec<Passage> {
    let mut passages = Vec::new();
    let mut current: Option<Block> = None;
    let mut length = 0;
    for block in blocks {
        let (mut offset, mut rest) = (block.offset, block.text.as_str());
        while !rest.is_empty() {
            let is_long = rest.char_indices().nth(PASSAGE_CHARS).is_some();
            let (text, after) = rest.split_at(if is_long { cut(rest) } else { rest.len() });
            let size = text.chars().count();
            match &mut current {
                Some(passage) if length + size < PASSAGE_CHARS => {
                    passage.text.push('\n');
                    passage.text.push_str(text);
                    length += size + 1;
                }
                _ => {
                    let text = text.to_string();
                    passages.extend(current.replace(Block { offset, text }));
                    length = size;
                }
            }
            offset += visible_chars(text);
            rest = after.trim_start();
        }
    }
    passages.extend(current);
    passages
        .into_iter()
        .map(|p| Passage {
            location: locate(p.offset),
            // Accents can be apart from their letters, which would hide words from the search.
            // The offset of the passage is still that of the file.
            text: p.text.nfc().collect(),
            recognised: false,
        })
        .collect()
}

/// Text of a piece of HTML, such as the description of a book.
pub fn plain(html: &str) -> String {
    let blocks: Vec<String> = html_blocks(html).into_iter().map(|b| b.text).collect();
    blocks.join("\n")
}

/// Where to cut a long paragraph: after a sentence, or else between words.
fn cut(text: &str) -> usize {
    let end = text
        .char_indices()
        .nth(PASSAGE_CHARS)
        .map_or(text.len(), |(i, _)| i);
    let head = &text[..end];
    let half = head.len() / 2;
    let after = |pattern: &[char]| {
        head.rmatch_indices(' ')
            .map(|(i, _)| i)
            .take_while(|&i| i > half)
            .find(|&i| head[..i].ends_with(pattern))
    };
    after(&['.', '!', '?', '…', '»', '”'])
        .or_else(|| head.rfind(' ').filter(|&i| i > 0))
        .unwrap_or(end)
}

// ----- EPUB -------------------------------------------------------------

/// Addresses of the files that a package document lists, by their identifiers.
pub fn hrefs<'a>(package: &'a roxmltree::Document) -> HashMap<&'a str, &'a str> {
    let items = package.descendants().filter(|n| n.is_element());
    let items = items.filter(|n| n.tag_name().name() == "item");
    items
        .filter_map(|n| Some((n.attribute("id")?, n.attribute("href")?)))
        .filter(|(_, href)| href.len() <= MAX_HREF_BYTES)
        .collect()
}

pub fn epub(bytes: &[u8]) -> Result<Vec<Passage>> {
    let mut zip = open_zip(bytes).map_err(|_| anyhow!("not an EPUB"))?;
    let (folder, package) = open_package(&mut zip)?;
    let package = xml::parse(&package).context("package document")?;
    let element = |name: &'static str| {
        package
            .descendants()
            .filter(move |n| n.is_element() && n.tag_name().name() == name)
    };
    let hrefs = hrefs(&package);
    let encrypted = zip_entry(&mut zip, "META-INF/encryption.xml", MAX_LIST_BYTES)
        .map(|xml| String::from_utf8_lossy(&xml).into_owned())
        .unwrap_or_default();
    let encrypted: HashSet<String> = attribute_values(&encrypted, &[("cipherreference", "uri")])
        .into_iter()
        // Addresses, although some programs write names there.
        .flat_map(|uri| [resolve("", &uri), uri])
        .collect();

    let mut passages = Vec::new();
    let mut budget = MAX_TEXT_BYTES;
    let (mut found, mut total) = (0, 0);
    let mut read = HashSet::new();
    for (spine, item) in element("itemref").enumerate().take(MAX_CHAPTERS) {
        total += 1;
        let Some(href) = item.attribute("idref").and_then(|id| hrefs.get(id)) else {
            continue;
        };
        let path = resolve(&folder, href);
        ensure!(!encrypted.contains(&path), "the file is protected (DRM)");
        if !read.insert(path.clone()) {
            continue;
        }
        let Ok(content) = zip_entry_within(&mut zip, &path, &mut budget) else {
            continue;
        };
        found += 1;
        // A picture can be a chapter of its own.
        if crate::clean::images::kind(&content).is_some() {
            continue;
        }
        let (html, _, _) = encoding_rs::UTF_8.decode(&content);
        passages.extend(split(
            html_blocks(&html),
            |offset| json!({ "spine": spine, "href": href, "offset": offset }),
        ));
    }
    ensure!(found > 0 || total == 0, "no readable chapter");
    Ok(passages)
}

/// Path in the archive of a file referenced by the package document.
pub fn resolve(folder: &str, href: &str) -> String {
    let href = href.split('#').next().unwrap_or(href);
    let decoded = percent_decode(href);
    let mut path: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    for part in decoded.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(path.pop()),
            part => path.push(part),
        }
    }
    path.join("/")
}

pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(code.unwrap_or(bytes[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Elements that do not end a paragraph.
const INLINE: &[&str] = &[
    "a", "abbr", "acronym", "b", "bdi", "bdo", "big", "cite", "code", "del", "dfn", "em", "font",
    "i", "img", "ins", "kbd", "mark", "q", "ruby", "rb", "rp", "rt", "s", "samp", "small", "span",
    "strike", "strong", "sub", "sup", "time", "tt", "u", "var", "wbr",
];

/// Paragraphs of an HTML or XHTML page. Written for the many files that are
/// neither valid XML nor plain HTML.
fn html_blocks(html: &str) -> Vec<Block> {
    let mut out = Blocks::default();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push(&html_escape::decode_html_entities(&rest[..start]));
        rest = &rest[start..];
        let until = |text: &str, end: &str| text.find(end).map_or(text.len(), |i| i + end.len());
        if rest.starts_with("<!--") {
            rest = &rest[until(rest, "-->")..];
        } else if let Some(data) = rest.strip_prefix("<![CDATA[") {
            let end = until(data, "]]>");
            out.push(data[..end].trim_end_matches("]]>"));
            rest = &data[end..];
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            rest = &rest[until(rest, ">")..];
        } else if rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/') {
            let end = tag_end(rest);
            let tag = rest[1..end].trim_end_matches('>');
            rest = &rest[end..];
            let closing = tag.starts_with('/');
            let name = tag
                .trim_start_matches('/')
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("");
            let name = name.rsplit(':').next().unwrap_or("").to_ascii_lowercase();
            if !INLINE.contains(&name.as_str()) {
                out.end_block();
            }
            let hidden = matches!(name.as_str(), "head" | "script" | "style");
            if hidden && !closing && !tag.ends_with('/') {
                rest = &rest[closing_tag(rest, &name)..];
            }
        } else {
            out.push("<");
            rest = &rest[1..];
        }
    }
    out.push(&html_escape::decode_html_entities(rest));
    out.finish()
}

/// Values of these attributes, given with their elements, in the order of a page.
/// Prefixes are left out: `image` and `href` also find `svg:image` and `xlink:href`.
pub fn attribute_values(html: &str, wanted: &[(&str, &str)]) -> Vec<String> {
    let mut values = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        if rest.starts_with("<!--") {
            rest = &rest[rest.find("-->").unwrap_or(rest.len())..];
            continue;
        }
        let end = tag_end(rest);
        let tag = rest[1..end].trim_end_matches(['>', '/']);
        rest = &rest[end..];
        let (name, mut attributes) =
            tag.split_at(tag.find(char::is_whitespace).unwrap_or(tag.len()));
        let local = |name: &str| name.rsplit(':').next().unwrap_or("").to_ascii_lowercase();
        let name = local(name);
        while let Some((key, value)) = attributes.split_once('=') {
            let value = value.trim_start();
            let (value, after) = match value.chars().next() {
                Some(quote @ ('"' | '\'')) => {
                    value[1..].split_once(quote).unwrap_or((&value[1..], ""))
                }
                _ => value.split_once(char::is_whitespace).unwrap_or((value, "")),
            };
            // Attributes without a value can be before this one.
            let key = local(key.split_whitespace().last().unwrap_or(""));
            if wanted.contains(&(name.as_str(), key.as_str())) {
                values.push(html_escape::decode_html_entities(value).into_owned());
            }
            attributes = after;
        }
    }
    values
}

/// End of the tag at the start of `text`; `>` may appear in attributes.
fn tag_end(text: &str) -> usize {
    let mut quote = None;
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (None, '>') => return i + 1,
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if q == c => quote = None,
            _ => {}
        }
    }
    text.len()
}

fn closing_tag(text: &str, name: &str) -> usize {
    text.match_indices("</")
        .map(|(i, _)| i)
        .find(|i| {
            text.get(i + 2..i + 2 + name.len())
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .unwrap_or(text.len())
}

/// Collects text into paragraphs, with single spaces.
#[derive(Default)]
struct Blocks {
    blocks: Vec<Block>,
    current: String,
    start: usize,
    seen: usize,
}

impl Blocks {
    fn push(&mut self, text: &str) {
        for c in text.chars() {
            if is_space(c) {
                if !self.current.is_empty() && !self.current.ends_with(' ') {
                    self.current.push(' ');
                }
                continue;
            }
            if self.current.is_empty() {
                self.start = self.seen;
            }
            self.seen += 1;
            // Soft hyphens would split words; PostgreSQL refuses NUL.
            if c != '\u{ad}' && c != '\0' {
                self.current.push(c);
            }
        }
    }

    fn end_block(&mut self) {
        if self.blocks.len() < MAX_BLOCKS {
            self.keep();
        } else {
            self.push(" ");
        }
    }

    fn finish(mut self) -> Vec<Block> {
        self.keep();
        self.blocks
    }

    fn keep(&mut self) {
        let text = std::mem::take(&mut self.current);
        let text = text.trim_end();
        if !text.is_empty() {
            self.blocks.push(Block {
                offset: self.start,
                text: text.to_string(),
            });
        }
    }
}

// ----- PDF --------------------------------------------------------------

/// Reads a PDF with `pdftotext`.
pub async fn pdf(bytes: Content) -> Result<Vec<Passage>, PdfError> {
    let arguments = ["-q", "-enc", "UTF-8", "-", "-"];
    let text = poppler::run("pdftotext", &arguments, &bytes, MAX_TEXT_BYTES, PDF_TIMEOUT).await?;
    // Up to 64 MiB of text to cut.
    let cut = tokio::task::spawn_blocking(move || pdf_passages(&String::from_utf8_lossy(&text)));
    cut.await.map_err(|e| PdfError::File(e.into()))
}

/// Far more than any book has.
const MAX_PAGES: usize = 20_000;

/// `pdftotext` ends each page with a form feed.
fn pdf_passages(text: &str) -> Vec<Passage> {
    // The text of a page can have some too.
    text.split('\u{c}')
        .take(MAX_PAGES)
        .enumerate()
        .flat_map(|(page, text)| lines(text, &json!({ "page": page + 1 })))
        .collect()
}

/// Passages of a page, from its lines. Empty ones are between paragraphs.
pub fn lines(text: &str, location: &Value) -> Vec<Passage> {
    let mut out = Blocks::default();
    // Fonts that do not say which letters they draw give control characters.
    let text = text.replace(|c: char| c.is_control() && c != '\n', " ");
    let mut lines = text.lines().map(str::trim).peekable();
    while let Some(line) = lines.next() {
        if line.is_empty() {
            out.end_block();
            continue;
        }
        // Put words cut at the end of a line back together.
        let word = line.trim_end_matches(['-', '\u{2010}', '\u{ad}']);
        let cut = word.len() < line.len()
            && word.ends_with(char::is_alphabetic)
            && lines
                .peek()
                .is_some_and(|next| next.starts_with(char::is_lowercase));
        out.push(if cut { word } else { line });
        if !cut {
            out.push(" ");
        }
    }
    out.end_block();
    split(out.blocks, |_| location.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::zip;

    fn texts(html: &str) -> Vec<String> {
        html_blocks(html).into_iter().map(|b| b.text).collect()
    }

    #[test]
    fn html_becomes_paragraphs() {
        let html = "<?xml version='1.0'?><!DOCTYPE html><html><head><title/>\
            <style>p > a {}</style></head><body class='a>b'><h1>One</h1>\n\
            <script src='x'/><p>L&#8217;<em>été</em>&nbsp;et  l&rsquo;hi&shy;ver<br/>a &lt; b</p>\
            <!-- <p>no</p> --><div>x < y<![CDATA[ & z]]></div><SCRIPT>var a='<p>no';</SCRIPT>\
            tail";
        assert_eq!(
            texts(html),
            ["One", "L’été et l’hiver", "a < b", "x < y & z", "tail"]
        );
    }

    #[test]
    fn unfinished_html_is_read_anyway() {
        for html in [
            "a<p",
            "a<p title='",
            "a<!--",
            "a<![CDATA[",
            "a<script>",
            "a</",
        ] {
            assert_eq!(texts(html)[0], "a", "{html}");
        }
        assert!(texts("").is_empty());
    }

    #[test]
    fn long_text_is_cut_between_sentences_without_losing_any() {
        let sentence = "Il était une fois un très long paragraphe. ";
        let html = format!("<p>{}</p><p>Fin.</p>", sentence.repeat(200));
        let all: String = html_blocks(&html).iter().map(|b| b.text.as_str()).collect();
        let passages = split(html_blocks(&html), |offset| json!(offset));
        assert!(passages.len() > 3);
        let visible: Vec<char> = all.chars().filter(|c| !is_space(*c)).collect();
        for p in &passages {
            assert!(p.text.chars().count() <= PASSAGE_CHARS);
            assert!(p.text.ends_with('.'), "{}", p.text);
            let start = p.location.as_u64().unwrap() as usize;
            let own: Vec<char> = p.text.chars().filter(|c| !is_space(*c)).collect();
            assert_eq!(visible[start..start + own.len()], own);
        }
        let total: usize = passages.iter().map(|p| visible_chars(&p.text)).sum();
        assert_eq!(total, visible.len());
        // A single endless word.
        let word = split(html_blocks(&"é".repeat(5000)), |o| json!(o));
        assert_eq!(word.len(), 3);
        assert_eq!(word[2].location, json!(4000));
    }

    fn package(spine: &str) -> String {
        format!(
            "<package xmlns='http://www.idpf.org/2007/opf'><manifest>\
             <item id='a' href='text/chapitre%201.xhtml'/><item id='b' href='../b.html#x'/>\
             <item id='c' href='missing.html'/></manifest><spine>{spine}</spine></package>"
        )
    }

    const CONTAINER: &[u8] = b"<container><rootfiles><rootfile full-path='OPS/p.opf'/>\
        </rootfiles></container>";

    #[test]
    fn epub_passages_know_their_chapter() {
        let package = package("<itemref idref='c'/><itemref idref='b'/><itemref idref='a'/>");
        let book = zip(&[
            ("META-INF/container.xml", CONTAINER),
            ("OPS/p.opf", package.as_bytes()),
            ("OPS/text/chapitre 1.xhtml", b"<body><p>Second</p></body>"),
            ("b.html", b"<body><p>First</p></body>"),
        ]);
        let passages = epub(&book).unwrap();
        assert_eq!(passages.len(), 2);
        assert_eq!(passages[0].text, "First");
        assert_eq!(
            passages[1].location,
            json!({ "spine": 2, "href": "text/chapitre%201.xhtml", "offset": 0 })
        );
    }

    #[test]
    fn unreadable_epubs_are_errors() {
        assert!(epub(b"nothing").is_err());
        let package = package("<itemref idref='a'/>");
        let mut files = vec![
            ("META-INF/container.xml", CONTAINER),
            ("OPS/p.opf", package.as_bytes()),
        ];
        assert!(epub(&zip(&files)).is_err(), "missing chapter");
        files.push(("OPS/text/chapitre 1.xhtml", b"garbage"));
        assert!(epub(&zip(&files)).is_ok());
        files.push((
            "META-INF/encryption.xml",
            b"<CipherReference URI=\"OPS/text/chapitre 1.xhtml\"/>",
        ));
        let error = epub(&zip(&files)).unwrap_err().to_string();
        assert!(error.contains("DRM"), "{error}");
        // As the format wants it: an address.
        files.pop();
        files.push((
            "META-INF/encryption.xml",
            b"<CipherReference URI=\"OPS/text/chapitre%201.xhtml\"/>",
        ));
        let error = epub(&zip(&files)).unwrap_err().to_string();
        assert!(error.contains("DRM"), "{error}");
    }

    #[test]
    fn pictures_of_a_page_are_found() {
        let html = "<body><!-- <img src='no'/> --><p><img alt=\"a > b\" SRC='a%201.jpg'/></p>\
            <img hidden src=b.png><svg:svg><svg:image width='1' xlink:href=\"c&amp;d.jpg\"/>\
            </svg:svg><a href='no'>x</a><img alt='src='/><img src='";
        let wanted = [("img", "src"), ("image", "href")];
        let found = attribute_values(html, &wanted);
        assert_eq!(found, ["a%201.jpg", "b.png", "c&d.jpg", ""]);
    }

    #[test]
    fn pdf_lines_become_paragraphs() {
        let text = "Titre\n\nUne ligne cou-\npée en mor\u{ad}\nceaux, Jean-\nPierre\n\u{c}\
                    \u{c}Page trois\n\u{c}";
        let passages = pdf_passages(text);
        assert_eq!(passages.len(), 2);
        assert_eq!(
            passages[0].text,
            "Titre\nUne ligne coupée en morceaux, Jean- Pierre"
        );
        assert_eq!(passages[1].location, json!({ "page": 3 }));
    }

    #[test]
    fn accents_are_joined_to_their_letters() {
        assert_eq!(pdf_passages("e\u{301}te\u{301}\u{c}")[0].text, "été");
        let package = package("<itemref idref='b'/>");
        let book = zip(&[
            ("META-INF/container.xml", CONTAINER),
            ("OPS/p.opf", package.as_bytes()),
            ("b.html", "<body><p>e\u{301}te\u{301}</p></body>".as_bytes()),
        ]);
        assert_eq!(epub(&book).unwrap()[0].text, "été");
    }

    #[test]
    fn unreadable_fonts_are_left_out() {
        let passages = pdf_passages("\u{12}\u{98}\u{87}\0\n\u{c}Lisible \u{3}\u{99}\n");
        assert_eq!(passages.len(), 1);
        assert_eq!(passages[0].text, "Lisible");
        assert_eq!(passages[0].location, json!({ "page": 2 }));
    }

    fn book(items: &str, spine: &str, pages: &[(&str, &[u8])]) -> Vec<u8> {
        let package =
            format!("<package><manifest>{items}</manifest><spine>{spine}</spine></package>");
        let container = b"<container><rootfile full-path='p.opf'/></container>";
        let mut files: Vec<(&str, &[u8])> = vec![
            ("META-INF/container.xml", container),
            ("p.opf", package.as_bytes()),
        ];
        files.extend(pages);
        zip(&files)
    }

    #[test]
    fn very_long_addresses_are_not_copied() {
        let long = format!("<item id='a' href='a.xhtml#{}'/>", "A".repeat(5 << 20));
        let items = format!("{long}<item id='b' href='b.xhtml'/>");
        let page = b"<p>Some text</p>";
        let file = book(
            &items,
            "<itemref idref='a'/><itemref idref='b'/>",
            &[("a.xhtml", page), ("b.xhtml", page)],
        );
        let passages = epub(&file).unwrap();
        assert_eq!(passages.len(), 1);
        assert_eq!(passages[0].location["href"], "b.xhtml");
    }

    #[test]
    fn a_chapter_has_a_limited_number_of_paragraphs() {
        let html = "<p>a".repeat(MAX_BLOCKS + 1000);
        let blocks = html_blocks(&html);
        assert_eq!(blocks.len(), MAX_BLOCKS + 1);
        let last = blocks.last().unwrap();
        assert_eq!((last.offset, visible_chars(&last.text)), (MAX_BLOCKS, 1000));
    }

    #[test]
    fn a_page_is_read_once_and_what_is_too_large_costs_little() {
        let large = vec![b'a'; MAX_TEXT_BYTES as usize + 1];
        let items = "<item id='a' href='a.xhtml'/><item id='b' href='b.xhtml'/>";
        let spine = "<itemref idref='a'/><itemref idref='b'/>".repeat(10_000);
        let file = book(
            items,
            &spine,
            &[("a.xhtml", &large), ("b.xhtml", b"<p>b</p>")],
        );
        let start = std::time::Instant::now();
        assert_eq!(epub(&file).unwrap().len(), 1);
        assert!(crate::scans::pages::of_epub(&file).unwrap().is_empty());
        assert!(start.elapsed() < Duration::from_secs(60));
    }

    #[test]
    fn a_long_paragraph_is_cut_in_a_reasonable_time() {
        let start = std::time::Instant::now();
        let html = format!("<p>{}</p>", "word and ".repeat(1 << 20));
        assert!(split(html_blocks(&html), |offset| json!(offset)).len() > 4000);
        assert!(start.elapsed() < Duration::from_secs(60));
    }
}
