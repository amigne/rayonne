//! Short excerpts of passages, with the words to highlight.

use std::collections::HashSet;
use std::ops::Range;

use serde::Serialize;

/// Length of an excerpt, in characters.
const LENGTH: usize = 240;
/// Characters shown before the first word found.
const LEAD: usize = 60;

#[derive(Debug, PartialEq, Serialize)]
pub struct Piece {
    pub text: String,
    /// Whether this is a word that was searched for.
    pub found: bool,
}

/// Words of a text in lower case, to look up which ones to highlight.
pub fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    word_ranges(text).map(|range| text[range].to_lowercase())
}

fn word_ranges(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut end = 0;
    std::iter::from_fn(move || {
        let start = end + text[end..].find(char::is_alphanumeric)?;
        end = text[start..]
            .find(|c: char| !c.is_alphanumeric())
            .map_or(text.len(), |length| start + length);
        Some(start..end)
    })
}

/// Chooses the part of a text with the most different words of `found`, or else
/// its beginning.
pub fn choose(text: &str, found: &HashSet<String>) -> Range<usize> {
    let matches: Vec<(Range<usize>, String)> = word_ranges(text)
        .map(|range| (range.clone(), text[range].to_lowercase()))
        .filter(|(_, word)| found.contains(word))
        .collect();
    let mut best = (0, 0);
    for (i, (first, _)) in matches.iter().enumerate() {
        let end = forward(text, first.start, LENGTH - LEAD);
        let within = matches[i..].iter().take_while(|(m, _)| m.end <= end);
        let distinct = within.map(|(_, word)| word).collect::<HashSet<_>>().len();
        if distinct > best.0 {
            best = (distinct, first.start);
        }
    }

    // Starts and ends between words.
    let before = text[..best.1].char_indices().rev();
    let mut start = before.take(LEAD).last().map_or(0, |(i, _)| i);
    if start > 0 {
        let space = text[start..best.1].find(char::is_whitespace);
        start = space.map_or(best.1, |i| start + i);
    }
    start += text[start..].len() - text[start..].trim_start().len();
    let mut end = forward(text, start, LENGTH);
    if end < text.len() {
        let space = text[start..end].rfind(char::is_whitespace);
        end = space.map_or(end, |i| start + i);
    }
    start..end.max(start)
}

/// The place `count` characters after `start`.
fn forward(text: &str, start: usize, count: usize) -> usize {
    let mut rest = text[start..].char_indices();
    rest.nth(count).map_or(text.len(), |(i, _)| start + i)
}

/// Splits a text around the words of `found`.
pub fn pieces(text: &str, found: &HashSet<String>) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut done = 0;
    let mut add = |range: Range<usize>, found: bool| {
        if !range.is_empty() {
            pieces.push(Piece {
                text: text[range].replace('\n', " "),
                found,
            });
        }
    };
    for range in word_ranges(text) {
        if found.contains(&text[range.clone()].to_lowercase()) {
            add(done..range.start, false);
            done = range.end;
            add(range, true);
        }
    }
    add(done..text.len(), false);
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(words: &[&str]) -> HashSet<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn words_found_are_marked() {
        let found = set(&["été", "l"]);
        let marked: Vec<(String, bool)> = pieces("L’Été\ndernier, étés", &found)
            .into_iter()
            .map(|p| (p.text, p.found))
            .collect();
        let expected = [("L", true), ("’", false), ("Été", true)];
        assert_eq!(marked[..3], expected.map(|(t, f)| (t.to_string(), f)));
        assert_eq!(marked[3], (" dernier, étés".to_string(), false));
        assert!(pieces("", &found).is_empty());
    }

    #[test]
    fn the_excerpt_shows_the_most_words() {
        let filler = "énormément de mots sans intérêt ".repeat(20);
        let text = format!("whale {filler}, blue whale {filler}");
        let excerpt = &text[choose(&text, &set(&["blue", "whale"]))];
        assert!(excerpt.contains(", blue whale "), "{excerpt}");
        assert!(excerpt.chars().count() <= LENGTH);
        // Whole words only.
        assert!(text.contains(&format!(" {excerpt} ")));

        assert!(text.starts_with(&text[choose(&text, &set(&[]))]));
        assert_eq!(choose("", &set(&[])), 0..0);
        assert_eq!(choose("short", &set(&["short"])), 0..5);
        let endless = "é".repeat(1000);
        assert_eq!(choose(&endless, &set(&[])), 0..2 * LENGTH);
        let end = format!("{filler}end");
        assert!(end[choose(&end, &set(&["end"]))].ends_with(" end"));
    }
}
