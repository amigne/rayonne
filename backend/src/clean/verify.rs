//! Checks that a cleaned file is the same book as the original.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;

use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use super::epub::{class, Class, Doc, Names};
use super::{images, read, refs};
use crate::archive::open_zip;
use crate::comic::{page_order, Comic};
use crate::{contents, metadata, text};

/// What differs in the new file. The interface has a text for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Difference {
    /// It cannot be read as a book.
    Unreadable,
    Files,
    Text,
    Contents,
    Metadata,
    Cover,
    /// Something else than a reference changed in a file.
    Content,
    Reference,
    Image,
    Pages,
}

/// With the file where it was found, if there is one.
type Result<T> = std::result::Result<T, (Difference, String)>;

fn ensure(condition: bool, difference: Difference, file: &str) -> Result<()> {
    match condition {
        true => Ok(()),
        false => Err((difference, file.to_string())),
    }
}

fn unreadable<E>(_: E) -> (Difference, String) {
    (Difference::Unreadable, String::new())
}

struct Archive<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    names: Vec<String>,
}

impl<'a> Archive<'a> {
    fn open(data: &'a [u8]) -> Result<Self> {
        let mut zip = open_zip(data).map_err(unreadable)?;
        let entries = super::entries(&mut zip);
        let entries = entries.map_err(unreadable)?;
        Ok(Self {
            names: entries.into_iter().map(|e| e.name).collect(),
            zip,
        })
    }

    fn read(&mut self, index: usize) -> Result<Vec<u8>> {
        let name = &self.names[index];
        read(&mut self.zip, index).map_err(|_| (Difference::Unreadable, name.clone()))
    }
}

/// Compares two files. `moved` gives, for each file of the first, its name in the second
/// one, unless it was left out.
pub(super) fn check(
    format: &str,
    old: &[u8],
    new: &[u8],
    moved: &HashMap<String, Option<String>>,
) -> Result<()> {
    let (mut before, mut after) = (Archive::open(old)?, Archive::open(new)?);
    let expected: HashSet<&String> = moved.values().flatten().collect();
    let found: HashSet<&String> = after.names.iter().collect();
    ensure(expected == found, Difference::Files, "")?;
    ensure(found.len() == after.names.len(), Difference::Files, "")?;
    let known = before.names.iter().all(|n| moved.contains_key(n));
    ensure(
        known && before.names.len() == moved.len(),
        Difference::Files,
        "",
    )?;
    let places =
        |names: &[String]| -> HashMap<String, usize> { names.iter().cloned().zip(0..).collect() };
    let new_places = places(&after.names);
    let old_names = Names::new(files(&before.names));
    let new_names = Names::new(files(&after.names));

    for index in 0..before.names.len() {
        let name = before.names[index].clone();
        if name.ends_with('/') {
            continue;
        }
        let content = before.read(index)?;
        let kind = class(&name, &content);
        let is_text = format == "EPUB" && matches!(kind, Class::Markup | Class::Css);
        let Some(new_name) = &moved[&name] else {
            continue;
        };
        let new_content = after.read(new_places[new_name])?;
        if is_text {
            let compared = compare(
                (&name, &content, &before.names, &old_names),
                (new_name, &new_content, &after.names, &new_names),
                moved,
            );
            compared?;
        } else if content != new_content {
            let is_image = images::kind(&content).is_some();
            ensure(is_image, Difference::Content, &name)?;
            ensure(
                images::same(&content, &new_content),
                Difference::Image,
                &name,
            )?;
        }
    }
    match format {
        "EPUB" => epub(old, new),
        _ => comic(&before.names, &after.names, new, moved),
    }
}

fn files(names: &[String]) -> impl Iterator<Item = (usize, &str)> {
    let files = names.iter().enumerate().filter(|(_, n)| !n.ends_with('/'));
    files.map(|(i, n)| (i, n.as_str()))
}

type Side<'a> = (&'a str, &'a [u8], &'a [String], &'a Names);

/// Compares two versions of a page or of a style sheet: all their references lead to the
/// same places, and the rest is the same.
fn compare(old: Side, new: Side, moved: &HashMap<String, Option<String>>) -> Result<()> {
    let kind = class(old.0, old.1);
    let (a, b) = (Doc::new(old.0, kind, old.1), Doc::new(new.0, kind, new.1));
    let place = |side: &Side, folder: &str, r: &refs::Ref| -> Vec<String> {
        let (found, _) = side.3.find(folder, r);
        found.into_iter().map(|i| side.2[i].clone()).collect()
    };
    // Lines of the package document for the files that another one replaces, or that were left out.
    let gone = |r: &refs::Ref| {
        let found = place(&old, &a.folder, r);
        let is_out = !found.is_empty() && found.iter().all(|name| moved[name].is_none());
        is_out
            || found.iter().any(|name| {
                let new = moved[name].as_ref();
                new.is_some() && moved.values().filter(|n| n.as_ref() == new).count() > 1
            })
    };
    let is_package = a.text.contains("<manifest") || a.text.contains(":manifest");
    let mut left_out = Vec::new();
    if is_package && old.1 != new.1 {
        let (tags, new_tags) = (refs::tags(&a.text), refs::tags(&b.text));
        for (i, tag) in tags.iter().enumerate().filter(|(_, t)| t.name == "item") {
            let Some(href) = tag.get("href") else {
                continue;
            };
            let r = a.refs.iter().find(|r| r.range == href.range());
            let there = new_tags.iter().any(|t| {
                t.name == "item" && t.get("id").map(|a| a.value) == tag.get("id").map(|a| a.value)
            });
            if there || !r.is_some_and(gone) {
                continue;
            }
            // What is left does not name it: it is not in the reading order, for example.
            let id = tag.get("id").map(|a| a.decoded()).unwrap_or_default();
            let is_named = new_tags.iter().flat_map(|t| &t.attributes).any(|a| {
                let value = a.decoded();
                let mut words = value.split_whitespace();
                !matches!(a.name, "id" | "href" | "media-type" | "properties")
                    && words.any(|w| w.rsplit('#').next() == Some(&*id))
            });
            ensure(!is_named, Difference::Reference, old.0)?;
            let end = match tags.get(i + 1).filter(|t| !tag.closed && t.name == "/item") {
                Some(next) => next.range.end,
                None => tag.range.end,
            };
            left_out.push(a.text[..tag.range.start].trim_end().len()..end);
        }
    }
    let stays = |r: &&refs::Ref| !left_out.iter().any(|out| out.contains(&r.range.start));
    let old_refs: Vec<&refs::Ref> = a.refs.iter().filter(stays).collect();
    let reference = |condition: bool| ensure(condition, Difference::Reference, old.0);
    reference(old_refs.len() == b.refs.len())?;
    for (r, s) in old_refs.iter().zip(&b.refs) {
        let mut expected = Vec::new();
        for name in place(&old, &a.folder, r) {
            match &moved[&name] {
                Some(new) => expected.push(new.clone()),
                None => return Err((Difference::Reference, name)),
            }
        }
        let mut found = place(&new, &b.folder, s);
        expected.sort();
        found.sort();
        reference(expected == found)?;
        let anchor = |r: &refs::Ref| {
            r.value
                .split_once('#')
                .map(|(_, anchor)| anchor.to_string())
        };
        reference(anchor(r) == anchor(s))?;
        reference(!expected.is_empty() || r.value == s.value)?;
    }
    // The type of an image that has another format is the only other change.
    let types = |text: &str| -> Vec<std::ops::Range<usize>> {
        let tags = refs::tags(text);
        let items = tags.iter().filter(|t| is_package && t.name == "item");
        let types = items.filter_map(|t| t.get("media-type").map(|a| a.range()));
        types.collect()
    };
    let mut old_holes: Vec<_> = old_refs.iter().map(|r| r.range.clone()).collect();
    old_holes.extend(types(&a.text));
    old_holes.extend(left_out);
    let mut new_holes: Vec<_> = b.refs.iter().map(|r| r.range.clone()).collect();
    new_holes.extend(types(&b.text));
    let same = without(&a.text, old_holes) == without(&b.text, new_holes);
    ensure(same, Difference::Content, old.0)
}

/// A text without some parts of it.
fn without(text: &str, mut holes: Vec<std::ops::Range<usize>>) -> String {
    holes.sort_by_key(|hole| hole.start);
    let mut out = String::new();
    let mut at = 0;
    for hole in holes {
        if hole.start > at {
            out.push_str(&text[at..hole.start]);
        }
        at = at.max(hole.end);
    }
    out.push_str(&text[at..]);
    out
}

fn epub(old: &[u8], new: &[u8]) -> Result<()> {
    let before = text::epub(old).map_err(unreadable)?;
    let after = text::epub(new).map_err(unreadable)?;
    ensure(before == after, Difference::Text, "")?;
    match (contents::epub(old), contents::epub(new)) {
        (Ok(before), Ok(after)) => ensure(before == after, Difference::Contents, "")?,
        (Err(_), Err(_)) => {}
        _ => return Err((Difference::Contents, String::new())),
    }
    let (before, after) = (
        metadata::of_epub(old).map_err(unreadable)?,
        metadata::of_epub(new).map_err(unreadable)?,
    );
    let covers = before.cover.is_some() == after.cover.is_some();
    ensure(covers, Difference::Cover, "")?;
    let plain = |meta| metadata::ExtractedMeta {
        cover: None,
        ..meta
    };
    ensure(plain(before) == plain(after), Difference::Metadata, "")
}

/// Images and descriptions were compared: what is left is the order of the pages.
fn comic(
    old: &[String],
    new: &[String],
    data: &[u8],
    moved: &HashMap<String, Option<String>>,
) -> Result<()> {
    let (before, after) = (page_order(old), page_order(new));
    ensure(before.len() <= after.len(), Difference::Pages, "")?;
    for (a, b) in before.iter().zip(&after) {
        let same = moved[&old[*a]].as_ref() == Some(&new[*b]);
        ensure(same, Difference::Pages, &old[*a])?;
    }
    if after.is_empty() {
        return Ok(());
    }
    let comic = Comic::open(data.to_vec()).map_err(unreadable)?;
    ensure(comic.page_count() == after.len(), Difference::Pages, "")
}
