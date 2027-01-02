//! Finds what the files of an EPUB refer to, and where, so that an address can be
//! changed without touching anything else.
//!
//! Written for the many files that are neither valid XML nor plain HTML. What looks
//! like an address but cannot be changed safely is found too, and said to be inexact.

use std::ops::Range;

use crate::text::percent_decode;

/// Something that refers to another file, or may do.
#[derive(Debug, Clone, PartialEq)]
pub struct Ref {
    /// Where the address is written, without quotes.
    pub range: Range<usize>,
    /// The address, without entities.
    pub value: String,
    /// It is surely an address, and can be replaced.
    pub exact: bool,
    /// The element also gives the type of the file.
    pub typed: bool,
}

#[derive(Debug, Default)]
pub struct Found {
    pub refs: Vec<Ref>,
    /// Scripts, which can name files in any way.
    pub scripts: Vec<String>,
    /// Attributes that can hold addresses among other things.
    pub loose: Vec<String>,
    /// Addresses do not start from the folder of the file.
    pub based: bool,
}

pub struct Attribute<'a> {
    pub name: &'a str,
    pub value: &'a str,
    /// Where the value is in the text.
    pub start: usize,
}

impl Attribute<'_> {
    pub fn range(&self) -> Range<usize> {
        self.start..self.start + self.value.len()
    }

    /// Its name without prefix, in small letters.
    pub fn local(&self) -> String {
        let name = self.name.rsplit(':').next().unwrap_or(self.name);
        name.to_ascii_lowercase()
    }

    pub fn decoded(&self) -> String {
        html_escape::decode_html_entities(self.value)
            .trim()
            .to_string()
    }
}

/// A start tag, an end tag or a processing instruction.
pub struct Tag<'a> {
    pub range: Range<usize>,
    /// Without prefix, in small letters; starts with `/` for an end tag.
    pub name: String,
    pub attributes: Vec<Attribute<'a>>,
    pub closed: bool,
}

impl Tag<'_> {
    pub fn get(&self, name: &str) -> Option<&Attribute<'_>> {
        self.attributes.iter().find(|a| a.name == name)
    }
}

/// The tags of a page, comments left out. The content of scripts and styles has none.
pub fn tags(text: &str) -> Vec<Tag<'_>> {
    let mut tags = Vec::new();
    let mut at = 0;
    while let Some(found) = text[at..].find('<') {
        let start = at + found;
        let rest = &text[start..];
        let skipped = [("<!--", "-->"), ("<![CDATA[", "]]>")];
        if let Some((open, close)) = skipped.iter().find(|(open, _)| rest.starts_with(open)) {
            let end = rest[open.len()..].find(close);
            at = end.map_or(text.len(), |end| start + open.len() + end + close.len());
            continue;
        }
        let named = rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || "/?_".contains(c));
        if !named {
            at = start + 1;
            continue;
        }
        let tag = tag(text, start);
        at = tag.range.end;
        let raw = matches!(tag.name.as_str(), "script" | "style") && !tag.closed;
        if raw {
            at += end_of(&text[at..], &tag.name);
        }
        tags.push(tag);
    }
    tags
}

/// Where the end tag `name` starts.
fn end_of(text: &str, name: &str) -> usize {
    let mut ends = text.match_indices("</").map(|(i, _)| i);
    let ends_here = |i: &usize| {
        let rest = text[i + 2..]
            .split(['>', '<', ' ', '\n', '\r', '\t'])
            .next();
        let rest = rest.unwrap_or_default();
        let local = rest.rsplit(':').next().unwrap_or(rest);
        local.eq_ignore_ascii_case(name)
    };
    ends.find(ends_here).unwrap_or(text.len())
}

fn tag(text: &str, start: usize) -> Tag<'_> {
    let bytes = text.as_bytes();
    let space = |i: usize| bytes[i].is_ascii_whitespace();
    let mut i = start + 1;
    let name_start = i;
    if matches!(bytes.get(i), Some(b'/' | b'?')) {
        i += 1;
    }
    while i < bytes.len() && !space(i) && !matches!(bytes[i], b'>' | b'/' | b'<') {
        i += 1;
    }
    let name = &text[name_start..i];
    let (mark, plain) = match name.strip_prefix('/') {
        Some(plain) => ("/", plain),
        None => ("", name),
    };
    let local = plain.rsplit(':').next().unwrap_or(plain);
    let name = format!("{mark}{}", local.to_ascii_lowercase());
    let mut attributes = Vec::new();
    let mut closed = false;
    while i < bytes.len() {
        match bytes[i] {
            b'>' => {
                i += 1;
                break;
            }
            // The tag was not closed.
            b'<' => break,
            b'/' | b'?' => {
                closed = bytes.get(i + 1) == Some(&b'>');
                i += 1;
            }
            _ if space(i) => i += 1,
            _ => {
                let at = i;
                while i < bytes.len() && !space(i) && !matches!(bytes[i], b'=' | b'>' | b'/' | b'<')
                {
                    i += 1;
                }
                let name = &text[at..i];
                let mut j = i;
                while j < bytes.len() && space(j) {
                    j += 1;
                }
                if bytes.get(j) != Some(&b'=') {
                    // Without a value. A lone character must not stop here for ever.
                    i = i.max(at + 1);
                    while !text.is_char_boundary(i) {
                        i += 1;
                    }
                    continue;
                }
                j += 1;
                while j < bytes.len() && space(j) {
                    j += 1;
                }
                let (from, to, after) = match bytes.get(j) {
                    Some(quote @ (b'"' | b'\'')) => {
                        let from = j + 1;
                        let len = bytes[from..].iter().position(|b| b == quote);
                        let to = len.map_or(bytes.len(), |len| from + len);
                        (from, to, (to + 1).min(bytes.len()))
                    }
                    _ => {
                        let mut to = j;
                        while to < bytes.len() && !space(to) && bytes[to] != b'>' {
                            to += 1;
                        }
                        (j, to, to)
                    }
                };
                attributes.push(Attribute {
                    name,
                    value: &text[from..to],
                    start: from,
                });
                i = after;
            }
        }
    }
    Tag {
        range: start..i,
        name,
        attributes,
        closed,
    }
}

/// Attributes that hold one address.
const ADDRESSES: [&str; 10] = [
    "href",
    "src",
    "poster",
    "data",
    "background",
    "altimg",
    "textref",
    "longdesc",
    "cite",
    "full-path",
];

/// Attributes that hold none, whatever they look like.
const NAMES: [&str; 14] = [
    "alt",
    "class",
    "id",
    "idref",
    "lang",
    "media-type",
    "name",
    "prefix",
    "properties",
    "refines",
    "title",
    "toc",
    "type",
    "version",
];

/// Enough for any book. Each one takes far more memory than its text: beyond, the search stops.
pub const MAX_REFS: usize = 2_000_000;

/// Files that the document type of a page names, such as external entities.
fn in_declarations(text: &str) -> Vec<Ref> {
    let mut refs = Vec::new();
    let starts = text.match_indices("<!");
    for (start, _) in starts.take(MAX_REFS) {
        let rest = &text[start..];
        if !["<!ENTITY", "<!DOCTYPE"]
            .iter()
            .any(|name| rest.starts_with(name))
        {
            continue;
        }
        let end = rest[2..]
            .find(['<', '>', '['])
            .map_or(rest.len(), |end| end + 2);
        let mut at = 0;
        while let Some(open) = rest[at..end].find(['"', '\'']) {
            let from = at + open + 1;
            let quote = &rest[from - 1..from];
            let Some(len) = rest[from..end].find(quote) else {
                break;
            };
            refs.push(Ref {
                range: start + from..start + from + len,
                value: html_escape::decode_html_entities(&rest[from..from + len])
                    .trim()
                    .to_string(),
                exact: false,
                typed: false,
            });
            at = from + len + 1;
        }
    }
    refs
}

/// What a page, an SVG image or any other XML file refers to.
pub fn in_markup(text: &str) -> Found {
    let mut found = Found {
        refs: in_declarations(text),
        ..Found::default()
    };
    for tag in tags(text) {
        if found.refs.len() > MAX_REFS {
            return found;
        }
        if tag.name.starts_with('/') {
            continue;
        }
        let typed = tag.attributes.iter().any(|a| a.local() == "type");
        for a in &tag.attributes {
            if found.refs.len() > MAX_REFS {
                return found;
            }
            let name = a.local();
            if name == "base" || (tag.name == "base" && name == "href") {
                found.based = true;
            }
            if NAMES.contains(&name.as_str()) || a.name.starts_with("xmlns") {
                continue;
            }
            let value = a.decoded();
            if name == "style" {
                let plain = !a.value.contains('&');
                let css = if plain { a.value } else { &value };
                found.refs.extend(in_css(css).into_iter().map(|r| Ref {
                    range: if plain {
                        a.start + r.range.start..a.start + r.range.end
                    } else {
                        a.range()
                    },
                    exact: r.exact && plain,
                    ..r
                }));
            } else if name.ends_with("srcset") {
                let parts = value.split(',').flat_map(|p| p.split_whitespace().next());
                for part in parts.take(MAX_REFS + 1) {
                    found.refs.push(Ref {
                        range: a.range(),
                        value: part.to_string(),
                        exact: false,
                        typed,
                    });
                }
            } else if name.starts_with("on") {
                found.scripts.push(value);
            } else {
                let known = ADDRESSES.contains(&name.as_str());
                let may_be = known
                    || value.contains(['.', '/'])
                    || ["src", "href", "data", "url", "uri"]
                        .iter()
                        .any(|part| name.contains(part));
                if may_be && !known && value.contains([' ', ';', ',', '=', '(', '|']) {
                    found.loose.push(value.clone());
                }
                if may_be {
                    found.refs.push(Ref {
                        range: a.range(),
                        exact: known && value == a.value,
                        value,
                        typed,
                    });
                }
            }
        }
        if tag.closed {
            continue;
        }
        let from = tag.range.end;
        let content = |name| &text[from..from + end_of(&text[from..], name)];
        match tag.name.as_str() {
            "script" => found.scripts.push(content("script").to_string()),
            "style" => {
                let css = content("style");
                found.refs.extend(in_css(css).into_iter().map(|r| Ref {
                    range: from + r.range.start..from + r.range.end,
                    ..r
                }));
                // Entities are read in the pages that are XML, and not in the others.
                if css.contains('&') {
                    let decoded = html_escape::decode_html_entities(css);
                    found.refs.extend(in_css(&decoded).into_iter().map(|r| Ref {
                        range: from..from + css.len(),
                        exact: false,
                        ..r
                    }));
                }
            }
            _ => {}
        }
    }
    // Links that run a program.
    let program = |r: &Ref| r.value.to_ascii_lowercase().starts_with("javascript:");
    found.scripts.extend(
        found
            .refs
            .iter()
            .filter(|r| program(r))
            .map(|r| r.value.clone()),
    );
    found
}

/// `\E9 t\E9` is "été" in a style sheet.
fn unescape_css(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut code = String::new();
        while let Some(digit) = rest.next_if(|c| code.len() < 6 && c.is_ascii_hexdigit()) {
            code.push(digit);
        }
        if code.is_empty() {
            out.extend(rest.next());
        } else {
            let code = u32::from_str_radix(&code, 16).ok().and_then(char::from_u32);
            out.push(code.unwrap_or(char::REPLACEMENT_CHARACTER));
            rest.next_if(|c| c.is_whitespace());
        }
    }
    out
}

/// What a style sheet refers to.
pub fn in_css(text: &str) -> Vec<Ref> {
    let bytes = text.as_bytes();
    let mut refs = Vec::new();
    let mut push = |from: usize, to: usize, surely: bool| {
        let raw = &text[from..to];
        let value = raw.trim();
        let from = from + (raw.len() - raw.trim_start().len());
        if !value.is_empty() {
            refs.push(Ref {
                range: from..from + value.len(),
                value: value.to_string(),
                exact: surely && !value.contains('\\'),
                typed: false,
            });
            // Readers follow the standard, or take the character as it is.
            if value.contains('\\') {
                refs.push(Ref {
                    range: from..from + value.len(),
                    value: unescape_css(value),
                    exact: false,
                    typed: false,
                });
            }
        }
    };
    let string_end = |from: usize, quote: u8| {
        let mut i = from;
        while i < bytes.len() && bytes[i] != quote && bytes[i] != b'\n' {
            i += if bytes[i] == b'\\' { 2 } else { 1 };
        }
        let mut i = i.min(bytes.len());
        while !text.is_char_boundary(i) {
            i += 1;
        }
        i
    };
    let mut import = false;
    let mut i = 0;
    let mut count = 0;
    while i < bytes.len() && count <= MAX_REFS {
        let rest = &bytes[i..];
        if rest.starts_with(b"/*") {
            i += text[i..].find("*/").map_or(rest.len(), |end| end + 2);
        } else if rest.len() >= 4 && rest[..4].eq_ignore_ascii_case(b"url(") {
            i += 4;
            while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
                i += 1;
            }
            let (from, to) = match bytes.get(i) {
                Some(quote @ (b'"' | b'\'')) => (i + 1, string_end(i + 1, *quote)),
                _ => {
                    let mut escaped = false;
                    let end = text[i..].find(|c| {
                        let is_end = c == ')' && !escaped;
                        escaped = c == '\\' && !escaped;
                        is_end
                    });
                    (i, end.map_or(text.len(), |end| i + end))
                }
            };
            push(from, to, true);
            count += 1;
            i = text[to..].find(')').map_or(text.len(), |end| to + end + 1);
            import = false;
        } else if matches!(rest[0], b'"' | b'\'') {
            let to = string_end(i + 1, rest[0]);
            if import || text[i + 1..to].contains('.') {
                push(i + 1, to, import);
                count += 1;
            }
            i = (to + 1).min(text.len());
            while !text.is_char_boundary(i) {
                i += 1;
            }
            import = false;
        } else {
            if rest.len() >= 7 && rest[..7].eq_ignore_ascii_case(b"@import") {
                import = true;
            } else if rest[0] == b';' {
                import = false;
            }
            i += 1;
            while !text.is_char_boundary(i) {
                i += 1;
            }
        }
    }
    refs
}

/// Address of `to` in a file of the folder `folder`, both being paths in the archive.
pub fn relative(folder: &str, to: &str) -> String {
    let from: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    let to: Vec<&str> = to.split('/').collect();
    let most = from.len().min(to.len() - 1);
    let common = (0..most).take_while(|i| from[*i] == to[*i]).count();
    let mut out = "../".repeat(from.len() - common);
    for (i, part) in to[common..].iter().enumerate() {
        if i > 0 {
            out.push('/');
        }
        for c in part.chars() {
            if c.is_control() || c == ' ' || "\"'()<>%?#&\\:,;`{}|^".contains(c) {
                let mut buffer = [0; 4];
                for byte in c.encode_utf8(&mut buffer).bytes() {
                    out.push_str(&format!("%{byte:02X}"));
                }
            } else {
                out.push(c);
            }
        }
    }
    out
}

/// An address without its anchor, unless it leads out of the book or to the same file.
/// The rest tells if something could be read in another way.
pub fn local(address: &str) -> Option<(&str, bool)> {
    let path = address.split('#').next().unwrap_or(address);
    let first = path.split(['/', '?']).next().unwrap_or(path);
    // `chapter:1.xhtml` is wrong, but found.
    let scheme = first.split_once(':').map(|(scheme, _)| scheme);
    let outside = scheme.is_some_and(|s| {
        s.len() > 1
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    }) || path.starts_with("//");
    if path.is_empty() || outside {
        return None;
    }
    let plain = path.split('?').next().unwrap_or(path);
    let sure = plain == path && !path.starts_with('/') && !percent_decode(path).contains('\\');
    Some((plain, sure))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact(found: &[Ref]) -> Vec<&str> {
        let exact = found.iter().filter(|r| r.exact);
        exact.map(|r| r.value.as_str()).collect()
    }

    fn doubtful(found: &[Ref]) -> Vec<&str> {
        let doubtful = found.iter().filter(|r| !r.exact);
        doubtful.map(|r| r.value.as_str()).collect()
    }

    #[test]
    fn addresses_are_found_where_they_are() {
        let page = r##"<?xml version="1.0"?><?xml-stylesheet href="a.css" type="text/css"?>
            <!DOCTYPE html><!-- <img src="no.png"/> --><html class="content">
            <style>p { background: url( 'b é.png' ) } /* url(no.png) */ @import "c.css";</style>
            <body style="background:url(d.png)"><img alt="a > b" src = 'e.png' srcset="f.png 1x, g.png 2x"/>
            <svg:image xlink:href="h.png#x"/><IMG SRC=i.png><p id=content data-x="j">k.png</p>
            <a href="l&amp;m.png" title="n.png">é</a><br/><a href="#here">.</a><![CDATA[<img src="no">]]></body>"##;
        let found = in_markup(page);
        assert_eq!(
            exact(&found.refs),
            ["a.css", "b é.png", "c.css", "d.png", "e.png", "h.png#x", "i.png", "#here"]
        );
        assert_eq!(doubtful(&found.refs), ["f.png", "g.png", "j", "l&m.png"]);
        for r in found.refs.iter().filter(|r| r.exact) {
            assert_eq!(page[r.range.clone()], r.value);
        }
        assert!(found.scripts.is_empty() && !found.based);
        assert!(found.refs[0].typed && !found.refs[4].typed);
    }

    #[test]
    fn scripts_and_bases_are_noticed() {
        let page = "<base href='x/'/><script src='a.js'>load('b.png' + '<img src=\"c\">')</script>\
                    <p onclick='go(\"d\")'><a href='javascript:e()'>f</a>";
        let found = in_markup(page);
        assert!(found.based);
        assert_eq!(
            found.scripts,
            [
                "load('b.png' + '<img src=\"c\">')",
                "go(\"d\")",
                "javascript:e()"
            ]
        );
        assert!(!found.refs.iter().any(|r| r.value == "c"));
    }

    #[test]
    fn style_sheets_are_read() {
        let css = "@import url(\"a.css\"); @import 'b.css' screen; @font-face{src:URL(c.ttf) format('ttf')}\
                   p{content:'d'; background:image-set('e.png' 1x)} q{background:url(f\\ g.png)}";
        let found = in_css(css);
        assert_eq!(exact(&found), ["a.css", "b.css", "c.ttf"]);
        assert_eq!(doubtful(&found), ["e.png", "f\\ g.png", "f g.png"]);
        let found = in_css("p{background:url(\\E9 t\\0000e9\\).png)} q{background:url('\\')}");
        assert_eq!(found[1].value, "été).png");
    }

    #[test]
    fn broken_files_do_not_stop_the_reading() {
        for text in [
            "<",
            "<a",
            "<a b",
            "<a b=",
            "<a b='",
            "<a b='é",
            "<é é=é",
            "<a é",
            "<a /",
            "</",
            "<?",
            "<style>",
            "<style>url(",
            "<script>é",
            "<a b=c",
            "<a style='url(\"é'",
            "<a <b c=d>",
            "<!--",
            "<![CDATA[",
            "<a =b>",
            "<a \u{301}>",
        ] {
            in_markup(text);
            in_css(text);
        }
        for text in [
            "url(",
            "url('é\\",
            "'é\\é",
            "@import",
            "/*",
            "\\",
            "é'",
            "url('\\é",
        ] {
            in_css(text);
        }
    }

    #[test]
    fn addresses_are_written_from_a_folder() {
        for (folder, to, expected) in [
            ("", "a.png", "a.png"),
            ("OEBPS/text", "OEBPS/images/a b.png", "../images/a%20b.png"),
            ("OEBPS", "OEBPS/é&.png", "é%26.png"),
            ("OEBPS/images", "OEBPS/images/a.png", "a.png"),
            ("a/b", "c.png", "../../c.png"),
        ] {
            let address = relative(folder, to);
            assert_eq!(address, expected);
            assert_eq!(crate::text::resolve(folder, &address), to);
        }
    }

    #[test]
    fn only_addresses_in_the_book_are_followed() {
        assert_eq!(local("a.png#b"), Some(("a.png", true)));
        assert_eq!(local("a.png?b"), Some(("a.png", false)));
        assert_eq!(local("/a.png"), Some(("/a.png", false)));
        for outside in [
            "#a",
            "",
            "http://a/b",
            "data:image/png;base64,AA",
            "//a/b",
            "mailto:a",
        ] {
            assert_eq!(local(outside), None, "{outside}");
        }
    }
}
