//! Reads the XML of files that people send.

use anyhow::{ensure, Result};
use roxmltree::Document;

/// Levels of elements, far more than any metadata have.
const MAX_DEPTH: usize = 100;

/// Parses a document that has a reasonable shape.
pub fn parse(xml: &str) -> Result<Document<'_>> {
    ensure!(is_shallow(xml), "too many nested elements");
    Ok(Document::parse(xml)?)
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn only_reasonable_documents_are_parsed() {
        assert!(parse("<a><b/></a>").is_ok());
        for wrong in ["<a>", "<a", "<!-- <a/>", ""] {
            assert!(parse(wrong).is_err());
        }
        let deep = "<a>".repeat(200_000) + &"</a>".repeat(200_000);
        assert!(parse(&deep).is_err());
    }
}
