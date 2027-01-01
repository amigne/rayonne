//! The older format (MOBI): one long page of old HTML, whose links are positions in the text, and
//! whose images are numbers of records.

use std::collections::{BTreeSet, HashMap};

use super::container::{Header, Records};
use super::epub::{Book, File, Line};
use super::index::{self, Chapter, Place};
use super::kf8::{image_kind, link};
use super::tidy::{self, Tag};
use crate::archive::{too_large, MAX_ENTRIES};
use crate::error::AppError;

/// Links to different places. Each one adds a name to the text.
const MAX_TARGETS: usize = 100_000;
const LINK: &str = "filepos=";
const BREAK: &str = "<mbp:pagebreak";

pub fn read(records: &Records, header: &Header) -> Result<Book, AppError> {
    let text = header.read_text(records)?;
    let chapters = index::chapters(records, header);
    let mut targets: BTreeSet<usize> = links(&text).collect();
    places(&chapters, &mut targets);
    let html = header.decode(&with_names(&text, &targets));
    let sections = sections(&html);
    let title = header.title().unwrap_or_default();

    // The section where each place is.
    let mut homes: HashMap<usize, usize> = HashMap::new();
    for (n, section) in sections.iter().enumerate() {
        for at in names(section) {
            homes.entry(at).or_insert(n);
        }
    }
    let href = |at: usize| {
        let page = page_name(*homes.get(&at)?);
        Some(link(&page, Some(&name(at))))
    };

    let images = images(records, header)?;
    let mut contents_at = None;
    let mut pages = Vec::new();
    for (n, section) in sections.iter().enumerate() {
        let html = tidy::page(section, true, &title, |tag| {
            if tag.name == "reference" && tag.get("type") == Some("toc") {
                contents_at = tag.get("filepos").and_then(|at| at.trim().parse().ok());
            }
            if matches!(tag.name.as_str(), "guide" | "reference") {
                tag.name.clear();
            }
            modernise(tag, &images, &href);
        });
        pages.push((page_name(n), html));
    }

    let mut contents = lines(chapters, &href);
    if contents.is_empty() {
        let at = contents_at.and_then(|at: usize| homes.get(&at));
        contents = at.map_or_else(Vec::new, |n| from_page(sections[*n], &href));
    }
    if contents.is_empty() {
        contents.push(Line {
            title: title.clone(),
            href: page_name(0),
            lines: Vec::new(),
        });
    }
    Ok(Book {
        title,
        isbns: Vec::new(),
        language: header.language(),
        is_rtl: false,
        pages,
        files: images.into_iter().flatten().collect(),
        contents,
    })
}

fn page_name(number: usize) -> String {
    format!("page{number:05}.xhtml")
}

fn name(at: usize) -> String {
    format!("at{at}")
}

/// The places that links lead to.
fn links(text: &[u8]) -> impl Iterator<Item = usize> + '_ {
    let found = memchr::memmem::find_iter(text, LINK.as_bytes());
    let places = found.filter_map(|at| place_in(&text[at + LINK.len()..]));
    places.filter(|at| *at <= text.len()).take(MAX_TARGETS)
}

/// The number at the start of this value, between quotes or not.
fn place_in(value: &[u8]) -> Option<usize> {
    let start = value
        .iter()
        .position(|b| !matches!(b, b'"' | b'\'' | b' '))?;
    let digits = value[start..].iter().take(12);
    let len = digits.take_while(|b| b.is_ascii_digit()).count();
    let digits = std::str::from_utf8(&value[start..start + len]).ok()?;
    digits.parse().ok()
}

fn places(chapters: &[Chapter], found: &mut BTreeSet<usize>) {
    for chapter in chapters {
        if let Place::Text(at) = chapter.place {
            found.insert(at);
        }
        places(&chapter.chapters, found);
    }
}

/// The text with an element at each of these places, so that they can be found once it is
/// decoded.
fn with_names(text: &[u8], targets: &BTreeSet<usize>) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 24 * targets.len());
    let mut done = 0;
    for &at in targets.iter().filter(|at| **at <= text.len()) {
        // Not inside a tag, nor in the middle of a character.
        let before = &text[done..at];
        let mut place = match memchr::memrchr2(b'<', b'>', before) {
            Some(n) if before[n] == b'<' => done + n,
            _ => at,
        };
        while place > done && text.get(place).is_some_and(|byte| byte & 0xc0 == 0x80) {
            place -= 1;
        }
        out.extend_from_slice(&text[done..place]);
        out.extend_from_slice(format!("<a id=\"{}\"></a>", name(at)).as_bytes());
        done = place;
    }
    out.extend_from_slice(&text[done..]);
    out
}

fn names(section: &str) -> impl Iterator<Item = usize> + '_ {
    let found = memchr::memmem::find_iter(section.as_bytes(), b"<a id=\"at");
    found.filter_map(|at| section[at + 9..].split_once('"')?.0.parse().ok())
}

/// The text cut where pages end. Those that show nothing go with the next one.
fn sections(html: &str) -> Vec<&str> {
    let bytes = html.as_bytes();
    let mut sections = Vec::new();
    let mut start = 0;
    let breaks = memchr::memmem::find_iter(bytes, b"<mbp:").filter(|at| {
        let there = bytes.get(*at..at + BREAK.len());
        there.is_some_and(|there| there.eq_ignore_ascii_case(BREAK.as_bytes()))
    });
    for at in breaks {
        if shows_something(&html[start..at]) && sections.len() < MAX_ENTRIES {
            sections.push(&html[start..at]);
            start = at;
        }
    }
    match sections.is_empty() || shows_something(&html[start..]) {
        true => sections.push(&html[start..]),
        // Its links still lead somewhere.
        false => {
            let last = sections.pop().map_or(0, str::len);
            sections.push(&html[start - last..]);
        }
    }
    sections
}

fn shows_something(html: &str) -> bool {
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        if !rest[..at].trim().is_empty() {
            return true;
        }
        let tag = &rest[at..];
        let is_image = tag
            .as_bytes()
            .get(1..4)
            .is_some_and(|name| name.eq_ignore_ascii_case(b"img"));
        if is_image {
            return true;
        }
        rest = tag.find('>').map_or("", |end| &tag[end + 1..]);
    }
    !rest.trim().is_empty()
}

/// Attributes that only the first readers know.
fn modernise(tag: &mut Tag, images: &[Option<File>], href: &impl Fn(usize) -> Option<String>) {
    if let Some(at) = tag.take("filepos") {
        if let Some(href) = at.trim().parse().ok().and_then(href) {
            tag.set("href", href);
        }
    }
    if tag.name == "img" {
        let number = ["hirecindex", "recindex", "lowrecindex"].map(|name| tag.take(name));
        let mut numbers = number
            .iter()
            .flatten()
            .filter_map(|n| n.trim().parse::<usize>().ok());
        let image = numbers.find_map(|n| images.get(n.checked_sub(1)?)?.as_ref());
        if let Some(image) = image {
            tag.set("src", image.name.clone());
        }
        if tag.get("alt").is_none() {
            tag.set("alt", String::new());
        }
        return;
    }
    if !matches!(
        tag.name.as_str(),
        "p" | "div" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
    ) {
        return;
    }
    // The space above a paragraph, and that before its first line.
    let mut style = tag.take("style").unwrap_or_default();
    for (old, new) in [("height", "margin-top"), ("width", "text-indent")] {
        let Some(size) = tag.take(old) else { continue };
        let size = size.trim();
        let digits = size
            .trim_start_matches('-')
            .trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
        if digits.parse::<f32>().is_ok_and(|n| n.is_finite()) {
            let unit = if size.ends_with(|c: char| c.is_ascii_digit()) {
                "px"
            } else {
                ""
            };
            if !style.is_empty() && !style.trim_end().ends_with(';') {
                style.push(';');
            }
            style.push_str(&format!("{new}:{size}{unit}"));
        }
    }
    if !style.is_empty() {
        tag.set("style", style);
    }
}

fn images(records: &Records, header: &Header) -> Result<Vec<Option<File>>, AppError> {
    let mut images = Vec::new();
    let mut size = 0;
    for number in header.images.map_or(0..0, |first| first..records.len()) {
        let data = records.get(number)?;
        // What follows belongs to the newer format.
        if data.starts_with(b"BOUNDARY") {
            break;
        }
        size += data.len();
        if size > super::MAX_FILES {
            return Err(too_large());
        }
        let n = images.len() + 1;
        images.push(image_kind(data).map(|(extension, kind)| File {
            name: format!("images/{n:05}.{extension}"),
            kind,
            content: data.to_vec(),
        }));
    }
    Ok(images)
}

fn lines(chapters: Vec<Chapter>, href: &impl Fn(usize) -> Option<String>) -> Vec<Line> {
    let mut found = Vec::new();
    for chapter in chapters {
        let below = lines(chapter.chapters, href);
        let place = match chapter.place {
            Place::Text(at) => href(at),
            Place::Fragment(..) => None,
        };
        match place {
            Some(href) => found.push(Line {
                title: chapter.title,
                href,
                lines: below,
            }),
            None => found.extend(below),
        }
    }
    found
}

/// The links of the page that lists the chapters.
fn from_page(section: &str, href: &impl Fn(usize) -> Option<String>) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut rest = section;
    while let Some(at) = rest.find(LINK) {
        rest = &rest[at + LINK.len()..];
        let at = place_in(rest.as_bytes());
        let Some((_, after)) = rest.split_once('>') else {
            break;
        };
        // Up to the end of the link, without the tags inside.
        let ends = memchr::memmem::find_iter(after.as_bytes(), b"</");
        let is_link = |n: &usize| matches!(after.as_bytes().get(n + 2), Some(b'a' | b'A'));
        let end = { ends }.find(is_link);
        let title = crate::text::plain(&after[..end.unwrap_or(0)]);
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(href) = at.and_then(href).filter(|_| !title.is_empty()) {
            lines.push(Line {
                title,
                href,
                lines: Vec::new(),
            });
        }
        rest = after;
        if lines.len() >= 5000 {
            break;
        }
    }
    lines
}
