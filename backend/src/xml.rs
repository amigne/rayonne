//! Reads the XML of files that people send.

use anyhow::{ensure, Result};
use roxmltree::{Document, ParsingOptions};

/// Levels of elements, far more than any metadata have.
const MAX_DEPTH: usize = 100;
/// The largest documents describe thousands of files, in a few megabytes.
const MAX_BYTES: usize = 16 << 20;
const MAX_NODES: u32 = 500_000;
/// The parser compares each attribute of an element with the others.
const MAX_ATTRIBUTES: usize = 250;
/// Bytes of the name of an element or an attribute, and of its namespace. The parser
/// compares them again and again.
const MAX_NAME: usize = 1000;
/// Prefixes known at one place: each element that adds one copies those around it.
const MAX_PREFIXES: usize = 64;
/// Bytes that the parser copies to join sections of text: each one copies those before.
const MAX_JOINED: usize = 256 << 20;

/// Parses a document that has a reasonable shape.
pub fn parse(xml: &str) -> Result<Document<'_>> {
    ensure!(xml.len() <= MAX_BYTES, "the document is too long");
    ensure!(
        is_reasonable(xml),
        "too many nested elements, attributes or sections"
    );
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_NODES,
    };
    let document = Document::parse_with_options(xml, options)?;
    // Those who read the document look at the names of each element.
    let is_long = |name: &str, space: Option<&str>| {
        name.len() > MAX_NAME || space.is_some_and(|space| space.len() > MAX_NAME)
    };
    let long = document.descendants().any(|node| {
        is_long(node.tag_name().name(), node.tag_name().namespace())
            || node.attributes().any(|a| is_long(a.name(), a.namespace()))
    });
    ensure!(!long, "a name is too long");
    Ok(document)
}

/// Whether elements are nested at most [`MAX_DEPTH`] times, with few attributes and
/// prefixes, and texts in few sections, before they are parsed.
fn is_reasonable(xml: &str) -> bool {
    // The prefixes that each open element adds.
    let mut open: Vec<usize> = Vec::new();
    let mut prefixes = 0;
    // Of the current text, and of what the parser copied to join its sections.
    let (mut text, mut joined) = (0, 0);
    let mut rest = xml;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        text += start;
        let is_section = rest.starts_with("<![CDATA[");
        if is_section {
            joined += text;
            if joined > MAX_JOINED {
                return false;
            }
        }
        let skipped = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")];
        let skipped = skipped.iter().find(|(open, _)| rest.starts_with(open));
        let end = if let Some((open, close)) = skipped {
            let end = rest[open.len()..].find(close);
            end.map(|end| open.len() + end + close.len())
        } else {
            let mut quote = None;
            let mut attributes = 0;
            // The name being read, and whether the next value is a namespace.
            let (mut name, mut is_space) = (1, false);
            let mut is_long = false;
            let mut value = 0;
            let end = rest.char_indices().find(|&(at, c)| {
                match quote {
                    Some(q) if q == c => {
                        is_long |= is_space && at - value > MAX_NAME;
                        (quote, is_space, name) = (None, false, at + 1);
                    }
                    None if matches!(c, '"' | '\'' | '=' | '>' | '/') || c.is_whitespace() => {
                        is_long |= at - name.min(at) > MAX_NAME;
                        is_space |= rest[name.min(at)..at].starts_with("xmlns");
                        name = at + c.len_utf8();
                        if matches!(c, '"' | '\'') {
                            (quote, value) = (Some(c), name);
                            attributes += 1;
                        }
                    }
                    _ => {}
                }
                quote.is_none() && c == '>'
            });
            let end = end.map(|(at, _)| at);
            if attributes > MAX_ATTRIBUTES || is_long {
                return false;
            }
            if rest.starts_with("</") {
                prefixes -= open.pop().unwrap_or_default();
            } else {
                let tag = &rest[..end.unwrap_or(rest.len())];
                let added = tag.matches("xmlns").count();
                if prefixes + added > MAX_PREFIXES {
                    return false;
                }
                if !tag.ends_with('/') {
                    open.push(added);
                    prefixes += added;
                }
            }
            end.map(|end| end + 1)
        };
        if open.len() > MAX_DEPTH {
            return false;
        }
        // Without an end, the parser refuses it too.
        let Some(end) = end else { break };
        text = if is_section { text + end } else { 0 };
        rest = &rest[end..];
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_are_refused() {
        let long = "a".repeat(MAX_NAME + 1);
        assert!(parse(&format!("<a b='{long}'>{long}</a>")).is_ok());
        for xml in [
            format!("<{long}/>"),
            format!("<a {long}=''/>"),
            format!("<a xmlns='{long}'/>"),
            format!("<x:a xmlns:x='{long}'/>"),
        ] {
            assert!(parse(&xml).is_err());
            // Before the parser compares them.
            assert!(!is_reasonable(&xml), "{}", &xml[..20]);
        }
        for xml in [
            format!("<{long}:a xmlns:{long}=''/>"),
            format!("<a xmlns:x\n =\n \"{long}\"/>"),
            format!("<a b='c'xmlns='{long}'/>"),
            format!("<a><b c=''/><b xmlns='{long}'/></a>"),
        ] {
            assert!(!is_reasonable(&xml), "{}", &xml[..20]);
        }
        let short = "a".repeat(MAX_NAME);
        let xml = format!("<{short} xmlns='{short}' b='{long}'>{long}</{short}>");
        assert!(is_reasonable(&xml));
    }

    #[test]
    fn nested_elements_are_counted() {
        let shallow = "<a b='>'/><!-- <a> --><a c=\"/\">".to_string() + &"<b/><b></b>".repeat(500);
        assert!(is_reasonable(&shallow));
        // What looks like an end is not always one.
        for level in [
            "<a>",
            "<a><!--</a>-->",
            "<a><![CDATA[</a>]]>",
            "<a b='/>'>",
            "<a><?x </a>?>",
        ] {
            assert!(is_reasonable(&level.repeat(MAX_DEPTH)), "{level}");
            assert!(!is_reasonable(&level.repeat(MAX_DEPTH + 1)), "{level}");
        }
    }

    #[test]
    fn only_reasonable_documents_are_parsed() {
        assert!(parse("<a><b/></a>").is_ok());
        for wrong in ["<a>", "<a", "<!-- <a/>", ""] {
            assert!(parse(wrong).is_err());
        }
        let deep = "<a>".repeat(200_000) + &"</a>".repeat(200_000);
        assert!(parse(&deep).is_err());
    }

    #[test]
    fn costly_documents_are_refused_before_they_are_parsed() {
        let element = |count: usize| {
            let attributes: String = (0..count).map(|i| format!(" a{i}=''")).collect();
            format!("<a{attributes}/>")
        };
        assert!(parse(&element(MAX_ATTRIBUTES)).is_ok());
        assert!(parse(&element(1_000_000)).is_err());
        assert!(parse(&format!("<a>{}</a>", "<b/>".repeat(1000))).is_ok());
        assert!(parse(&format!("<a>{}</a>", "<b/>".repeat(600_000))).is_err());
        assert!(parse(&format!("<a>{}</a>", " ".repeat(MAX_BYTES))).is_err());

        // Sections of one text are joined one after the other.
        let sections = |text: usize, count: usize| {
            let sections = "<![CDATA[x]]>".repeat(count);
            format!("<a>{}{sections}</a>", " ".repeat(text))
        };
        assert!(parse(&sections(1_000_000, 100)).is_ok());
        assert!(parse(&sections(1_000_000, 1000)).is_err());
        assert!(parse(&sections(0, 100_000)).is_err());
        let apart = "<b><![CDATA[x]]></b>".repeat(100_000);
        assert!(parse(&format!("<a>{apart}</a>")).is_ok());

        // Those of elements beside each other do not add up.
        let around = |levels: usize| {
            let start: String = (0..levels).map(|i| format!("<a xmlns:n{i}='n'>")).collect();
            let inside = "<b xmlns='x'><c xmlns:d='d'/></b>".repeat(100);
            format!("{start}{inside}{}", "</a>".repeat(levels))
        };
        assert!(parse(&around(20)).is_ok());
        assert!(parse(&around(MAX_PREFIXES)).is_err());
    }
}
