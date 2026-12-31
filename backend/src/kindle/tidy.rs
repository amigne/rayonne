//! Turns the HTML of a book, of any age, into XHTML that every reader accepts. No text is lost:
//! what cannot be a tag is text, and tags that are not closed are.

use std::borrow::Cow;

/// Elements inside each other. Those that are deeper leave their text.
const MAX_DEPTH: usize = 80;
/// Values of attributes that are longer are left out.
const MAX_VALUE: usize = 1 << 20;
const MAX_ATTRIBUTES: usize = 100;

/// An opening tag, which the caller can change.
pub struct Tag {
    /// Empty to leave the tag out, and keep what it holds.
    pub name: String,
    pub attributes: Vec<(String, String)>,
    /// Where it is in the source.
    pub at: usize,
    /// Where the text before it ends.
    pub text_end: usize,
}

impl Tag {
    pub fn get(&self, name: &str) -> Option<&str> {
        let found = self.attributes.iter().find(|(known, _)| known == name);
        found.map(|(_, value)| value.as_str())
    }

    pub fn set(&mut self, name: &str, value: String) {
        self.take(name);
        self.attributes.push((name.to_string(), value));
    }

    pub fn take(&mut self, name: &str) -> Option<String> {
        let at = self
            .attributes
            .iter()
            .position(|(known, _)| known == name)?;
        Some(self.attributes.remove(at).1)
    }
}

const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
/// Those that go on in the next block when they are closed in the wrong order.
const STYLES: [&str; 14] = [
    "b", "big", "code", "em", "font", "i", "s", "small", "strike", "strong", "sub", "sup", "tt",
    "u",
];
/// A paragraph ends where one of these starts.
const BLOCKS: [&str; 25] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "div",
    "dl",
    "fieldset",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "ul",
];
/// Their content is not text.
const HIDDEN: [&str; 2] = ["script", "noscript"];

/// What an element that starts here closes, up to what holds it.
fn closed_by(name: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match name {
        "li" => (&["li"], &["ul", "ol"]),
        "dt" | "dd" => (&["dt", "dd"], &["dl"]),
        "tr" => (&["tr"], &["table"]),
        "td" | "th" => (&["td", "th"], &["tr", "table"]),
        "option" => (&["option"], &["select"]),
        name if BLOCKS.contains(&name) => {
            (&["p"], &["table", "td", "th", "li", "div", "blockquote"])
        }
        _ => (&[], &[]),
    }
}

/// A page, or a piece of one. `is_old` is for the HTML of the first readers, where names have no
/// case and paragraphs do not have to be closed. `each` sees all the opening tags in order.
pub fn page(source: &str, is_old: bool, title: &str, mut each: impl FnMut(&mut Tag)) -> String {
    let mut out = Output::default();
    let bytes = source.as_bytes();
    let (mut at, mut text_end) = (0, 0);
    while at < bytes.len() {
        let next = memchr::memchr(b'<', &bytes[at..]).map_or(bytes.len(), |n| at + n);
        if next > at {
            let text = &source[at..next];
            if !text.trim().is_empty() {
                text_end = at + text.trim_end().len();
            }
            out.text(&html_escape::decode_html_entities(text));
            at = next;
            continue;
        }
        let rest = &source[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            at = comment.find("-->").map_or(bytes.len(), |n| at + 4 + n + 3);
        } else if let Some(section) = rest.strip_prefix("<![CDATA[") {
            let len = section.find("]]>").unwrap_or(section.len());
            out.text(&section[..len]);
            text_end = at + 9 + len;
            at = (text_end + 3).min(bytes.len());
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            at = rest.find('>').map_or(bytes.len(), |n| at + n + 1);
        } else if let Some((mut tag, is_closing, is_empty, len)) = read_tag(rest, is_old) {
            tag.at = at;
            tag.text_end = text_end;
            at += len;
            if is_closing {
                out.close(&tag.name);
                continue;
            }
            if HIDDEN.contains(&tag.name.as_str()) {
                if !is_empty {
                    at = end_of(source, at, &tag.name).1;
                }
                continue;
            }
            each(&mut tag);
            let is_raw = matches!(tag.name.as_str(), "style" | "title");
            out.open(&tag, is_empty, is_old);
            if is_raw && !is_empty {
                let (end, next) = end_of(source, at, &tag.name);
                let text = &source[at..end];
                let text = text
                    .trim()
                    .trim_start_matches("<!--")
                    .trim_end_matches("-->");
                match tag.name.as_str() {
                    "title" => out.text(&html_escape::decode_html_entities(text)),
                    _ => out.text(text),
                }
                out.close(&tag.name);
                at = next;
            }
        } else {
            // Not a tag.
            out.text("<");
            text_end = at + 1;
            at += 1;
        }
    }
    out.finish(title)
}

/// Where the content of an element without others ends, and what follows its closing tag.
fn end_of(source: &str, from: usize, name: &str) -> (usize, usize) {
    let bytes = source.as_bytes();
    let close = format!("</{name}");
    let found = memchr::memmem::find_iter(&bytes[from..], b"</").map(|n| from + n);
    let is_it = |at: &usize| {
        let there = bytes.get(*at..at + close.len());
        there.is_some_and(|there| there.eq_ignore_ascii_case(close.as_bytes()))
    };
    let Some(end) = { found }.find(is_it) else {
        return (bytes.len(), bytes.len());
    };
    let next = memchr::memchr(b'>', &bytes[end..]).map_or(bytes.len(), |n| end + n + 1);
    (end, next)
}

fn is_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':')
}

/// A tag at the start of this text: whether it closes, whether it is empty, and its length.
fn read_tag(source: &str, is_old: bool) -> Option<(Tag, bool, bool, usize)> {
    let bytes = source.as_bytes();
    let is_closing = bytes.get(1) == Some(&b'/');
    let start = if is_closing { 2 } else { 1 };
    if !bytes.get(start)?.is_ascii_alphabetic() {
        return None;
    }
    let mut at = start;
    while bytes.get(at).is_some_and(|byte| is_name(*byte)) {
        at += 1;
    }
    let name = |text: &str| match is_old {
        true => text.to_ascii_lowercase(),
        false => text.to_string(),
    };
    let mut tag = Tag {
        name: name(&source[start..at]),
        attributes: Vec::new(),
        at: 0,
        text_end: 0,
    };
    loop {
        while bytes.get(at)?.is_ascii_whitespace() {
            at += 1;
        }
        match bytes[at] {
            b'>' => return Some((tag, is_closing, false, at + 1)),
            b'/' if bytes.get(at + 1) == Some(&b'>') => {
                return Some((tag, is_closing, true, at + 2));
            }
            byte if !is_name(byte) => {
                at += 1;
                continue;
            }
            _ => {}
        }
        let begin = at;
        while bytes.get(at).is_some_and(|byte| is_name(*byte)) {
            at += 1;
        }
        let key = name(&source[begin..at]);
        let mut after = at;
        while bytes.get(after)?.is_ascii_whitespace() {
            after += 1;
        }
        let mut value: Cow<str> = Cow::Borrowed(&key);
        if bytes[after] == b'=' {
            after += 1;
            while bytes.get(after)?.is_ascii_whitespace() {
                after += 1;
            }
            let (from, end) = match bytes[after] {
                quote @ (b'"' | b'\'') => {
                    let end = after + 1 + memchr::memchr(quote, &bytes[after + 1..])?;
                    at = end + 1;
                    (after + 1, end)
                }
                _ => {
                    at = after;
                    while !matches!(bytes.get(at)?, b'>' | b' ' | b'\t' | b'\r' | b'\n') {
                        at += 1;
                    }
                    (after, at)
                }
            };
            value = html_escape::decode_html_entities(&source[from..end]);
        }
        let is_new = tag.get(&key).is_none() && tag.attributes.len() < MAX_ATTRIBUTES;
        if is_new && value.len() <= MAX_VALUE {
            let value = value.into_owned();
            tag.attributes.push((key, value));
        }
    }
}

#[derive(Default)]
struct Output {
    head: String,
    body: String,
    /// Attributes of the page and of its body.
    html: String,
    around: String,
    open: Vec<Tag>,
    in_head: bool,
    in_body: bool,
}

impl Output {
    fn to(&mut self) -> &mut String {
        match self.in_head {
            true => &mut self.head,
            false => &mut self.body,
        }
    }

    fn text(&mut self, text: &str) {
        let is_inside =
            matches!(self.open.last(), Some(tag) if tag.name == "style" || tag.name == "title");
        // Text outside is that of the page.
        if self.in_head && !is_inside {
            if text.trim().is_empty() {
                return;
            }
            self.in_head = false;
        }
        escape(text, false, self.to());
    }

    fn open(&mut self, tag: &Tag, is_empty: bool, is_old: bool) {
        match tag.name.as_str() {
            "html" => return add_attributes(&tag.attributes, &mut self.html),
            "head" => {
                self.in_head = !self.in_body;
                return;
            }
            "body" => {
                (self.in_head, self.in_body) = (false, true);
                return add_attributes(&tag.attributes, &mut self.around);
            }
            // Those of programs that only the maker of the file knows.
            name if name.is_empty() || name.contains(':') => return,
            _ => {}
        }
        let is_of_head = matches!(
            tag.name.as_str(),
            "title" | "meta" | "link" | "style" | "base"
        );
        if self.in_head && !is_of_head {
            self.in_head = false;
        }
        if is_old {
            let (closed, held) = closed_by(&tag.name);
            let mut above = self.open.iter().rev();
            let first = above.find(|open| {
                closed.contains(&open.name.as_str()) || held.contains(&open.name.as_str())
            });
            if let Some(name) = first.map(|open| open.name.clone()) {
                if closed.contains(&name.as_str()) {
                    self.close(&name);
                }
            }
        }
        let is_void = VOID.contains(&tag.name.as_str());
        if !is_void && !is_empty && self.open.len() >= MAX_DEPTH {
            return;
        }
        self.start(tag, is_void || is_empty);
        if !is_void && !is_empty {
            self.open.push(Tag {
                name: tag.name.clone(),
                attributes: tag.attributes.clone(),
                ..*tag
            });
        }
    }

    fn start(&mut self, tag: &Tag, is_empty: bool) {
        let to = self.to();
        to.push('<');
        to.push_str(&tag.name);
        write_attributes(&tag.attributes, to);
        to.push_str(if is_empty { "/>" } else { ">" });
    }

    fn close(&mut self, name: &str) {
        if name == "head" {
            self.in_head = false;
            return;
        }
        let Some(at) = self.open.iter().rposition(|open| open.name == name) else {
            return;
        };
        // One of a style does not close what holds it.
        let is_style = STYLES.contains(&name);
        if is_style
            && self.open[at..]
                .iter()
                .any(|open| BLOCKS.contains(&open.name.as_str()))
        {
            return;
        }
        let closed: Vec<Tag> = self.open.drain(at..).collect();
        for tag in closed.iter().rev() {
            let to = self.to();
            to.push_str("</");
            to.push_str(&tag.name);
            to.push('>');
        }
        for mut tag in closed.into_iter().skip(1) {
            if STYLES.contains(&tag.name.as_str()) {
                // Only one element has it.
                tag.take("id");
                self.start(&tag, false);
                self.open.push(tag);
            }
        }
    }

    fn finish(mut self, title: &str) -> String {
        while let Some(tag) = self.open.pop() {
            self.to().push_str(&format!("</{}>", tag.name));
        }
        let mut page = String::with_capacity(self.head.len() + self.body.len() + 500);
        page.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"");
        page.push_str(&self.html);
        page.push_str("><head>");
        if !self.head.contains("<title>") {
            page.push_str("<title>");
            escape(title, false, &mut page);
            page.push_str("</title>");
        }
        page.push_str(&self.head);
        page.push_str("</head><body");
        page.push_str(&self.around);
        page.push('>');
        page.push_str(&self.body);
        page.push_str("</body></html>");
        page
    }
}

/// Those of the page, which can have several times the same tag.
fn add_attributes(attributes: &[(String, String)], to: &mut String) {
    let is_new = |name: &str| !to.contains(&format!(" {name}=\""));
    let new = attributes.iter().filter(|(name, _)| is_new(name)).cloned();
    let new: Vec<_> = new.collect();
    write_attributes(&new, to);
}

fn write_attributes(attributes: &[(String, String)], to: &mut String) {
    for (name, value) in attributes {
        let start = name.as_bytes()[0];
        let is_known = match name.split_once(':') {
            Some(("xml", "lang" | "space")) => true,
            Some(("epub" | "xlink", rest)) => !rest.is_empty() && !rest.contains(':'),
            Some(_) => false,
            // Those of the page are given to all of them.
            None => name != "xmlns" || value != "http://www.w3.org/1999/xhtml",
        };
        if !is_known || !(start.is_ascii_alphabetic() || start == b'_') {
            continue;
        }
        to.push(' ');
        to.push_str(name);
        to.push_str("=\"");
        escape(value, true, to);
        to.push('"');
    }
}

/// Characters that XML cannot hold are left out.
pub fn escape(text: &str, is_value: bool, to: &mut String) {
    for char in text.chars() {
        match char {
            '&' => to.push_str("&amp;"),
            '<' => to.push_str("&lt;"),
            '>' => to.push_str("&gt;"),
            '"' if is_value => to.push_str("&quot;"),
            '\t' | '\n' | '\r' => to.push(char),
            '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {}
            _ => to.push(char),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(source: &str, is_old: bool) -> String {
        let page = page(source, is_old, "A title", |_| {});
        let parsed = crate::xml::parse_lenient(&page).unwrap_or_else(|e| panic!("{e}: {page}"));
        assert!(parsed
            .root_element()
            .has_tag_name(("http://www.w3.org/1999/xhtml", "html")));
        let start = page.find("<body").unwrap();
        let start = start + page[start..].find('>').unwrap() + 1;
        page[start..page.len() - "</body></html>".len()].to_string()
    }

    #[test]
    fn what_is_right_stays_the_same() {
        let text = "<h1 id=\"a\">One</h1><p class=\"b\">Two <i>three</i><br/>&amp; é</p>\
                    <svg viewBox=\"0 0 1 1\"><linearGradient/></svg>";
        assert_eq!(
            body(&format!("<html><body>{text}</body></html>"), false),
            text
        );
        assert_eq!(body(text, false), text);
    }

    #[test]
    fn old_pages_become_valid() {
        for (old, new) in [
            ("<P>One<P>Two", "<p>One</p><p>Two</p>"),
            (
                "<p class=a>b<p class=a>c",
                "<p class=\"a\">b</p><p class=\"a\">c</p>",
            ),
            (
                "<b>One <i>two</b> three</i>",
                "<b>One <i>two</i></b><i> three</i>",
            ),
            ("<ul><li>a<li>b</ul>c", "<ul><li>a</li><li>b</li></ul>c"),
            ("<p>One<div>Two</div></p>", "<p>One</p><div>Two</div>"),
            ("a < b & c&nbsp;d &eacute;", "a &lt; b &amp; c\u{a0}d é"),
            (
                "<img src=x.png border=0 border=1>",
                "<img src=\"x.png\" border=\"0\"/>",
            ),
            ("<font size=+1>a</font></b>", "<font size=\"+1\">a</font>"),
            ("<o:p>a</o:p><script>b</script>c", "ac"),
            ("a\u{1}<!-- b --><![CDATA[c<]]>", "ac&lt;"),
            (
                "<table><tr><td>a<td>b<tr><td>c</table>",
                "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table>",
            ),
            ("text <a href=\"x", "text &lt;a href=\"x"),
        ] {
            assert_eq!(body(old, true), new);
        }
        let deep = "<div>".repeat(10_000) + "text";
        assert!(body(&deep, true).contains("text"));
    }

    #[test]
    fn the_head_and_its_styles_stay_there() {
        let source =
            "<html lang='fr'><head><title>A &amp; b</title><style>a > b { c: '<' }</style>\
                      <meta charset=utf-8></head><body class='x'>t</body></html>";
        let page = page(source, false, "other", |_| {});
        assert!(page.contains("<html xmlns=\"http://www.w3.org/1999/xhtml\""));
        assert!(page.contains(" lang=\"fr\"><head><title>A &amp; b</title><style>a &gt; b { c: '&lt;' }</style><meta charset=\"utf-8\"/></head><body class=\"x\">t</body>"), "{page}");
    }
}
