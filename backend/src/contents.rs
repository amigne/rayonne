//! Reads the parts and chapters of a book from its file: the table of contents of an
//! EPUB, or the outline of a PDF. Files are not trusted: what is read has limits.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{anyhow, ensure, Context, Result};
use roxmltree::{Document, Node, ParsingOptions};
use serde::Serialize;
use serde_json::{json, Value};

use crate::archive::open_zip;
use crate::content::Content;
use crate::metadata::{open_package, zip_entry, Zip};
use crate::poppler::{self, PdfError};
use crate::text::{percent_decode, resolve};

const MAX_CHAPTERS: usize = 2000;
/// Levels below the first one.
const MAX_LEVEL: usize = 7;
const MAX_TITLE_CHARS: usize = 300;
const MAX_ANCHOR_BYTES: usize = 200;
const MAX_TABLE_BYTES: u64 = 8 << 20;
/// Levels of elements, some of which are only there for the layout.
const MAX_DEPTH: usize = 100;
const MAX_NODES: u32 = 200_000;
const PDF_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Serialize)]
pub struct Chapter {
    pub title: String,
    /// 0 for a part, or for a chapter that is in none.
    pub level: usize,
    /// As for the passages found by the search, or nothing if the file does not tell.
    pub location: Option<Value>,
}

/// Parses XML that has a reasonable shape. A document type is left out, and one with
/// its own declarations refused: nothing useful has any.
fn parse(xml: &str) -> Result<Document<'_>> {
    let xml = match xml.find("<!DOCTYPE") {
        Some(start) => {
            let end = xml[start..].find('>').context("document type")?;
            let (kind, content) = xml[start..].split_at(end + 1);
            ensure!(!kind.contains('['), "declarations in the document type");
            content
        }
        None => xml,
    };
    ensure!(is_shallow(xml), "too many nested elements");
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_NODES,
    };
    Ok(Document::parse_with_options(xml, options)?)
}

/// Whether elements are nested at most [`MAX_DEPTH`] times, before they are parsed.
fn is_shallow(xml: &str) -> bool {
    let mut depth = 0_usize;
    let mut rest = xml;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        let skipped = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")];
        let skipped = skipped.iter().find(|(open, _)| rest.starts_with(open));
        let end = if let Some((open, close)) = skipped {
            let end = rest[open.len()..].find(close);
            end.map(|end| open.len() + end + close.len())
        } else {
            let mut quote = None;
            let end = rest.find(|c: char| {
                match quote {
                    Some(q) if q == c => quote = None,
                    None if matches!(c, '"' | '\'') => quote = Some(c),
                    _ => {}
                }
                quote.is_none() && c == '>'
            });
            if rest.starts_with("</") {
                depth = depth.saturating_sub(1);
            } else if !end.is_some_and(|end| rest[..end].ends_with('/')) {
                depth += 1;
            }
            end.map(|end| end + 1)
        };
        if depth > MAX_DEPTH {
            return false;
        }
        // Without an end, the parser refuses it too.
        let Some(end) = end else { break };
        rest = &rest[end..];
    }
    true
}

/// Writes the named entities of HTML, such as `&nbsp;`, as characters: XML does not
/// know them. Characters that it forbids are left out.
fn plain_xml(text: &str) -> String {
    let allowed = |c: &char| !c.is_control() || matches!(c, '\n' | '\t' | '\r');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.extend(rest[..start].chars().filter(allowed));
        rest = &rest[start..];
        let name = rest[1..].split(|c: char| !c.is_ascii_alphanumeric()).next();
        let name = name.unwrap_or_default();
        let end = name.len() + 2;
        let known =
            ["amp", "lt", "gt", "quot", "apos"].contains(&name) || rest[1..].starts_with('#');
        if !known && !name.is_empty() && rest[1 + name.len()..].starts_with(';') {
            let decoded = html_escape::decode_html_entities(&rest[..end]);
            if decoded == rest[..end] {
                out.push_str("&amp;");
                rest = &rest[1..];
            } else {
                out.push_str(&html_escape::encode_text(&decoded));
                rest = &rest[end..];
            }
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.extend(rest.chars().filter(allowed));
    out
}

fn elements<'a, 'x>(node: Node<'a, 'x>, name: &str) -> impl Iterator<Item = Node<'a, 'x>> {
    let name = name.to_string();
    let children = node.children().filter(|n| n.is_element());
    children.filter(move |n| n.tag_name().name() == name)
}

/// The text of an element, on one line.
fn title(node: Node) -> String {
    let texts = node.descendants().filter(|n| n.is_text());
    let mut out = String::new();
    let mut length = 0;
    for word in texts
        .filter_map(|n| n.text())
        .flat_map(|text| text.split_inclusive(char::is_whitespace))
    {
        for c in word.chars().filter(|c| *c != '\u{ad}') {
            if c.is_whitespace() {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                    length += 1;
                }
            } else {
                out.push(c);
                length += 1;
            }
            if length > MAX_TITLE_CHARS {
                out.pop();
                out.push('…');
                return out;
            }
        }
    }
    out.trim_end().to_string()
}

struct Table<F> {
    chapters: Vec<Chapter>,
    /// Where an address of the table leads.
    locate: F,
}

impl<F: Fn(&str) -> Option<Value>> Table<F> {
    fn new(locate: F) -> Self {
        Self {
            chapters: Vec::new(),
            locate,
        }
    }

    fn add(&mut self, title: String, level: usize, target: Option<&str>) {
        if !title.is_empty() && self.chapters.len() < MAX_CHAPTERS {
            let location = target.and_then(&self.locate);
            self.chapters.push(Chapter {
                title,
                level,
                location,
            });
        }
    }

    /// The `<ol>` of the navigation document of EPUB 3.
    fn nav(&mut self, list: Node, level: usize) {
        if level > MAX_LEVEL {
            return;
        }
        for item in elements(list, "li") {
            let mut names = item.children().filter(|n| n.is_element());
            if let Some(name) = names.find(|n| matches!(n.tag_name().name(), "a" | "span")) {
                self.add(title(name), level, name.attribute("href"));
            }
            for inner in elements(item, "ol") {
                self.nav(inner, level + 1);
            }
        }
    }

    /// The `navMap` of EPUB 2, or a `navPoint` of it.
    fn ncx(&mut self, parent: Node, level: usize) {
        if level > MAX_LEVEL {
            return;
        }
        for point in elements(parent, "navPoint") {
            let target = elements(point, "content").next();
            let target = target.and_then(|n| n.attribute("src"));
            if let Some(label) = elements(point, "navLabel").next() {
                self.add(title(label), level, target);
            }
            self.ncx(point, level + 1);
        }
    }

    /// The outline that Poppler writes: the chapters of an `<item>` follow it.
    fn outline(&mut self, list: Node, level: usize) {
        if level > MAX_LEVEL {
            return;
        }
        for node in list.children().filter(|n| n.is_element()) {
            match node.tag_name().name() {
                "item" => self.add(title(node), level, node.attribute("page")),
                "outline" => self.outline(node, level + 1),
                _ => {}
            }
        }
    }
}

// ----- EPUB -------------------------------------------------------------

/// Chapters of an EPUB, if it has a table of contents.
pub fn epub(bytes: &[u8]) -> Result<Vec<Chapter>> {
    let mut zip = open_zip(bytes).map_err(|_| anyhow!("not an EPUB"))?;
    let (folder, package) = open_package(&mut zip)?;
    let package = plain_xml(&package);
    let package = parse(&package).context("package document")?;
    let named = |name: &'static str| {
        let all = package.descendants().filter(|n| n.is_element());
        all.filter(move |n| n.tag_name().name() == name)
    };
    let items: Vec<Node> = named("item").collect();
    let hrefs: HashMap<&str, &str> = items
        .iter()
        .filter_map(|n| Some((n.attribute("id")?, n.attribute("href")?)))
        .collect();
    // The first place of each page, as the text of the book is located.
    let mut spine: HashMap<String, (usize, &str)> = HashMap::new();
    for (index, item) in named("itemref").enumerate() {
        if let Some(href) = item.attribute("idref").and_then(|id| hrefs.get(id)) {
            let path = resolve(&folder, href);
            spine.entry(path).or_insert((index, href));
        }
    }

    let nav = items.iter().find(|n| {
        let properties = n.attribute("properties").unwrap_or_default();
        properties.split_whitespace().any(|p| p == "nav")
    });
    let ncx = named("spine")
        .find_map(|n| hrefs.get(n.attribute("toc")?).copied())
        .or_else(|| {
            let old = |n: &&Node| n.attribute("media-type") == Some("application/x-dtbncx+xml");
            items.iter().find(old)?.attribute("href")
        });
    // Books often have both, for old and new readers: one may be damaged or empty.
    let mut problem = None;
    let tables = [(nav.and_then(|n| n.attribute("href")), true), (ncx, false)];
    for (href, is_nav) in tables {
        let Some(href) = href else { continue };
        match epub_table(&mut zip, &resolve(&folder, href), is_nav, &spine) {
            Ok(chapters) if !chapters.is_empty() => return Ok(chapters),
            Ok(_) => {}
            Err(e) => problem = Some(e.context("table of contents")),
        }
    }
    problem.map_or(Ok(Vec::new()), Err)
}

fn epub_table(
    zip: &mut Zip,
    path: &str,
    is_nav: bool,
    spine: &HashMap<String, (usize, &str)>,
) -> Result<Vec<Chapter>> {
    let content = zip_entry(zip, path, MAX_TABLE_BYTES)?;
    let (content, _, _) = encoding_rs::UTF_8.decode(&content);
    let content = plain_xml(&content);
    let document = parse(&content)?;
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut table = Table::new(|target: &str| {
        // An address with only an anchor is that of the table itself.
        let (page, anchor) = target.split_once('#').unwrap_or((target, ""));
        let page = match page {
            "" => path.to_string(),
            page => resolve(folder, page),
        };
        let (index, href) = spine.get(&page)?;
        let mut location = json!({ "spine": index, "href": href });
        let anchor = percent_decode(anchor);
        if !anchor.is_empty() && anchor.len() <= MAX_ANCHOR_BYTES {
            location["anchor"] = json!(anchor);
        }
        Some(location)
    });
    let mut all = document.descendants().filter(|n| n.is_element());
    if is_nav {
        let toc = all.find(|n| {
            let kind = n.attribute(("http://www.idpf.org/2007/ops", "type"));
            let is_toc = |kinds: &str, toc| kinds.split_whitespace().any(|k| k == toc);
            n.tag_name().name() == "nav"
                && (is_toc(kind.unwrap_or_default(), "toc")
                    || is_toc(n.attribute("role").unwrap_or_default(), "doc-toc"))
        });
        for list in toc.into_iter().flat_map(|nav| elements(nav, "ol")) {
            table.nav(list, 0);
        }
    } else if let Some(map) = all.find(|n| n.tag_name().name() == "navMap") {
        table.ncx(map, 0);
    }
    Ok(table.chapters)
}

// ----- PDF --------------------------------------------------------------

/// Chapters of a PDF, if it has an outline. `pdftohtml` writes it after the pages:
/// only the first one is asked for.
pub async fn pdf(bytes: &Content) -> Result<Vec<Chapter>, PdfError> {
    let arguments = [
        "-xml", "-i", "-q", "-stdout", "-f", "1", "-l", "1", "-", "outline",
    ];
    let written = poppler::run(
        "pdftohtml",
        &arguments,
        bytes,
        2 * MAX_TABLE_BYTES,
        PDF_TIMEOUT,
    );
    pdf_outline(&String::from_utf8_lossy(&written.await?)).map_err(PdfError::File)
}

fn pdf_outline(xml: &str) -> Result<Vec<Chapter>> {
    // Text of the page cannot contain these tags: it is escaped.
    let (Some(start), Some(end)) = (xml.find("<outline>"), xml.rfind("</outline>")) else {
        return Ok(Vec::new());
    };
    let xml = plain_xml(xml.get(start..end + "</outline>".len()).unwrap_or_default());
    let document = parse(&xml).context("outline")?;
    let mut table = Table::new(|page: &str| {
        let page: u32 = page.parse().ok().filter(|page| *page > 0)?;
        Some(json!({ "page": page }))
    });
    table.outline(document.root_element(), 0);
    Ok(table.chapters)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::zip;

    const PACKAGE: &str = "<package xmlns='http://www.idpf.org/2007/opf'><manifest>\
        <item id='n' href='nav/toc.xhtml' properties='scripted nav'/>\
        <item id='x' href='toc.ncx' media-type='application/x-dtbncx+xml'/>\
        <item id='a' href='text/a%20b.xhtml'/><item id='b' href='text/b.xhtml'/></manifest>\
        <spine toc='x'><itemref idref='lost'/><itemref idref='a'/><itemref idref='b'/></spine>\
        </package>";
    const NCX: &str = "<?xml version='1.0'?><!DOCTYPE ncx PUBLIC '-//NISO//DTD ncx 2005-1//EN' \
        'http://www.daisy.org/z3986/2005/ncx-2005-1.dtd'>\
        <ncx xmlns='http://www.daisy.org/z3986/2005/ncx/'><navMap><navPoint>\
        <navLabel><text>Old</text></navLabel><content src='text/b.xhtml'/>\
        <navPoint><navLabel><text>Deeper</text></navLabel><content src='gone.xhtml'/></navPoint>\
        </navPoint></navMap></ncx>";

    fn book(nav: &str, ncx: &str) -> Vec<u8> {
        zip(&[
            (
                "META-INF/container.xml",
                b"<container><rootfile full-path='OPS/p.opf'/></container>",
            ),
            ("OPS/p.opf", PACKAGE.as_bytes()),
            ("OPS/nav/toc.xhtml", nav.as_bytes()),
            ("OPS/toc.ncx", ncx.as_bytes()),
        ])
    }

    fn nav(list: &str) -> String {
        format!(
            "<!DOCTYPE html><html xmlns='http://www.w3.org/1999/xhtml' \
             xmlns:epub='http://www.idpf.org/2007/ops'><body>\
             <nav epub:type='landmarks'><ol><li><a href='x'>No</a></li></ol></nav>\
             <nav epub:type='toc'><h1>Contents</h1><ol>{list}</ol></nav></body></html>"
        )
    }

    fn chapter(title: &str, level: usize, location: Value) -> Chapter {
        Chapter {
            title: title.into(),
            level,
            location: Some(location).filter(|l| !l.is_null()),
        }
    }

    #[test]
    fn the_newer_table_of_an_epub_comes_first() {
        let list = "<li><span>Part&nbsp;I</span><ol>\
            <li><a href='../text/a%20b.xhtml#caf%C3%A9'>The <em>first</em>\n  day &amp; night</a></li>\
            <li><a href='../text/b.xhtml'>&unknown; two</a></li></ol></li>\
            <li><a href='https://example.org/'>Elsewhere</a></li><li><a href='#x'> </a></li>";
        let found = epub(&book(&nav(list), NCX)).unwrap();
        let first = json!({ "spine": 1, "href": "text/a%20b.xhtml", "anchor": "café" });
        let second = json!({ "spine": 2, "href": "text/b.xhtml" });
        assert_eq!(
            found,
            [
                chapter("Part I", 0, Value::Null),
                chapter("The first day & night", 1, first),
                chapter("&unknown; two", 1, second.clone()),
                chapter("Elsewhere", 0, Value::Null),
            ]
        );
        // The older one, when the other is empty or damaged.
        for broken in [nav(""), "<html><nav".to_string(), String::new()] {
            let old = [
                chapter("Old", 0, second.clone()),
                chapter("Deeper", 1, Value::Null),
            ];
            assert_eq!(epub(&book(&broken, NCX)).unwrap(), old);
        }
        assert!(epub(&book(&nav(""), "<ncx/>")).unwrap().is_empty());
        assert!(epub(&book("<", "<")).is_err());
        assert!(epub(b"nothing").is_err());
    }

    #[test]
    fn tables_have_limits() {
        let long = "x".repeat(10_000);
        let many = format!("<li><a href='x'>{long}</a></li>").repeat(5);
        let found = epub(&book(&nav(&many), "")).unwrap();
        assert_eq!(found[4].title.chars().count(), MAX_TITLE_CHARS + 1);
        let many = "<li><a href='x'>y</a></li>".repeat(MAX_CHAPTERS + 10);
        assert_eq!(epub(&book(&nav(&many), "")).unwrap().len(), MAX_CHAPTERS);
        let deep = |levels| {
            let list = "<li><a href='x'>y</a><ol>".repeat(levels) + &"</ol></li>".repeat(levels);
            epub(&book(&nav(&list), ""))
        };
        assert_eq!(deep(20).unwrap().len(), MAX_LEVEL + 1);
        assert!(deep(100_000).is_err());
        // Declarations could make a short table a huge one.
        let own = "<!DOCTYPE ncx [<!ENTITY a 'b'>]><ncx/>";
        assert!(epub(&book("", own)).is_err());
    }

    #[test]
    fn nested_elements_are_counted() {
        let shallow = "<a b='>'/><!-- <a> --><a c=\"/\">".to_string() + &"<b/><b></b>".repeat(500);
        assert!(is_shallow(&shallow));
        // What looks like an end is not always one.
        for level in [
            "<a>",
            "<a><!--</a>-->",
            "<a><![CDATA[</a>]]>",
            "<a b='/>'>",
            "<a><?x </a>?>",
        ] {
            assert!(is_shallow(&level.repeat(MAX_DEPTH)), "{level}");
            assert!(!is_shallow(&level.repeat(MAX_DEPTH + 1)), "{level}");
        }
    }

    #[test]
    fn an_outline_gives_pages() {
        let xml = "<pdf2xml><page><text>&lt;outline&gt;</text></page><outline>\n\
            <item page=\"1\">Part &lt;1&gt;\u{1}</item>\n<outline><item page=\"12\">One</item></outline>\n\
            <item>Nowhere</item></outline></pdf2xml>";
        assert_eq!(
            pdf_outline(xml).unwrap(),
            [
                chapter("Part <1>", 0, json!({ "page": 1 })),
                chapter("One", 1, json!({ "page": 12 })),
                chapter("Nowhere", 0, Value::Null),
            ]
        );
        assert!(pdf_outline("<pdf2xml></pdf2xml>").unwrap().is_empty());
        assert!(pdf_outline("<outline><item></outline>").is_err());
    }
}
