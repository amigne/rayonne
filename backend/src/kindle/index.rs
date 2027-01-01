//! The tables of these files: a name for each entry, with numbers sorted by tag.

use std::collections::HashMap;

use super::container::{part, u16_at, u32_at, Header, Records};
use crate::archive::damaged;
use crate::error::AppError;

/// Entries of a table. Each page of a long book has a few.
const MAX_ENTRIES: usize = 500_000;
const MAX_VALUES: usize = 4_000_000;

pub struct Entry {
    pub name: Vec<u8>,
    tags: Vec<(u8, Vec<u32>)>,
}

impl Entry {
    pub fn value(&self, tag: u8, number: usize) -> Option<usize> {
        let (_, values) = self.tags.iter().find(|(known, _)| *known == tag)?;
        values.get(number).map(|value| *value as usize)
    }
}

pub struct Index {
    pub entries: Vec<Entry>,
    /// Names that the entries refer to, by their place.
    names: HashMap<usize, Vec<u8>>,
}

struct Tag {
    tag: u8,
    values: usize,
    mask: u8,
    is_end: bool,
}

/// A number of variable length, whose last byte has its first bit set.
fn number(data: &[u8], at: &mut usize) -> Result<u32, AppError> {
    let mut value = 0u32;
    for _ in 0..5 {
        let byte = *data.get(*at).ok_or_else(damaged)?;
        *at += 1;
        value = value << 7 | (byte & 0x7f) as u32;
        if byte & 0x80 != 0 {
            return Ok(value);
        }
    }
    Err(damaged())
}

impl Index {
    pub fn read(records: &Records, header: &Header, first: usize) -> Result<Self, AppError> {
        let first = header.first + first;
        let head = records.get(first)?;
        if !head.starts_with(b"INDX") {
            return Err(damaged());
        }
        let (count, name_records) = (u32_at(head, 24)? as usize, u32_at(head, 52)? as usize);
        if count > records.len() || name_records > records.len() {
            return Err(damaged());
        }
        let (controls, tags) = tags(head, u32_at(head, 4)? as usize)?;

        let mut names = HashMap::new();
        for n in 0..name_records {
            let record = records.get(first + count + 1 + n)?;
            let mut at = 0;
            while record.get(at).is_some_and(|byte| *byte != 0) {
                let place = at;
                let len = number(record, &mut at)? as usize;
                // Zeros can follow the last one.
                let Ok(name) = part(record, at, len) else {
                    break;
                };
                names.insert(n * 0x10000 + place, name.to_vec());
                at += len;
            }
        }

        let mut entries = Vec::new();
        let mut values = 0;
        for n in 1..=count {
            let record = records.get(first + n)?;
            if !record.starts_with(b"INDX") {
                return Err(damaged());
            }
            let (places, here) = (u32_at(record, 20)? as usize, u32_at(record, 24)? as usize);
            if entries.len() + here > MAX_ENTRIES {
                return Err(damaged());
            }
            for n in 0..here {
                let start = u16_at(record, places.saturating_add(4 + 2 * n))?;
                let end = match n + 1 < here {
                    true => u16_at(record, places + 6 + 2 * n)?,
                    false => places,
                };
                let len = *record.get(start).ok_or_else(damaged)? as usize;
                let name = part(record, start + 1, len)?.to_vec();
                let data = record.get(start + 1 + len..end).ok_or_else(damaged)?;
                let tags = read_tags(data, controls, &tags)?;
                values += tags.iter().map(|(_, values)| values.len()).sum::<usize>();
                if values > MAX_VALUES {
                    return Err(damaged());
                }
                entries.push(Entry { name, tags });
            }
        }
        Ok(Self { entries, names })
    }

    pub fn name(&self, place: usize) -> Option<&[u8]> {
        self.names.get(&place).map(Vec::as_slice)
    }
}

fn tags(head: &[u8], start: usize) -> Result<(usize, Vec<Tag>), AppError> {
    if part(head, start, 4)? != b"TAGX" {
        return Err(damaged());
    }
    let len = u32_at(head, start + 4)? as usize;
    let controls = u32_at(head, start + 8)? as usize;
    let table = part(head, start + 12, len.checked_sub(12).ok_or_else(damaged)?)?;
    let tags = table.as_chunks::<4>().0.iter().map(|tag| Tag {
        tag: tag[0],
        values: tag[1] as usize,
        mask: tag[2],
        is_end: tag[3] == 1,
    });
    Ok((controls, tags.collect()))
}

fn read_tags(data: &[u8], controls: usize, tags: &[Tag]) -> Result<Vec<(u8, Vec<u32>)>, AppError> {
    enum Len {
        Times(usize),
        Bytes(usize),
    }
    let mut control = 0;
    let mut at = controls;
    let mut found = Vec::new();
    for tag in tags {
        if tag.is_end {
            control += 1;
            continue;
        }
        let value = *data.get(control).ok_or_else(damaged)? & tag.mask;
        if value == 0 {
            continue;
        }
        let len = match value == tag.mask && tag.mask.count_ones() > 1 {
            true => Len::Bytes(number(data, &mut at)? as usize),
            false => Len::Times((value >> tag.mask.trailing_zeros()) as usize),
        };
        found.push((tag, len));
    }
    let mut read = Vec::new();
    for (tag, len) in found {
        let mut values = Vec::new();
        match len {
            Len::Times(times) => {
                for _ in 0..times * tag.values {
                    values.push(number(data, &mut at)?);
                }
            }
            Len::Bytes(bytes) => {
                let end = at + bytes;
                while at < end {
                    values.push(number(data, &mut at)?);
                }
            }
        }
        read.push((tag.tag, values));
    }
    Ok(read)
}

/// An entry of the table of contents.
#[derive(Debug, PartialEq)]
pub struct Chapter {
    pub title: String,
    /// Where it is: in the text, or a fragment and what follows its start.
    pub place: Place,
    pub chapters: Vec<Chapter>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Text(usize),
    Fragment(usize, usize),
}

const MAX_LEVELS: usize = 10;

/// The table of contents. One that is damaged is left out: the text is there without it.
pub fn chapters(records: &Records, header: &Header) -> Vec<Chapter> {
    let Some(first) = header.contents else {
        return Vec::new();
    };
    let Ok(index) = Index::read(records, header, first) else {
        return Vec::new();
    };
    let level = |entry: &Entry| entry.value(4, 0).unwrap_or(0);
    let mut seen = vec![false; index.entries.len()];
    let tops = (0..index.entries.len()).filter(|n| level(&index.entries[*n]) == 0);
    let tops: Vec<usize> = tops.collect();
    list(&index, header, &tops, &mut seen, 0)
}

fn list(
    index: &Index,
    header: &Header,
    numbers: &[usize],
    seen: &mut [bool],
    level: usize,
) -> Vec<Chapter> {
    let mut chapters = Vec::new();
    for &number in numbers {
        // Damaged entries can lead to each other.
        if level > MAX_LEVELS || seen.get(number).is_none_or(|seen| *seen) {
            continue;
        }
        seen[number] = true;
        let entry = &index.entries[number];
        let children: Vec<usize> = match (entry.value(22, 0), entry.value(23, 0)) {
            (Some(first), Some(last)) => (first..=last.min(index.entries.len())).collect(),
            _ => Vec::new(),
        };
        let below = list(index, header, &children, seen, level + 1);
        let place = match (entry.value(6, 0), entry.value(6, 1), entry.value(1, 0)) {
            (Some(fragment), Some(after), _) => Some(Place::Fragment(fragment, after)),
            (_, _, Some(at)) => Some(Place::Text(at)),
            _ => None,
        };
        let title = entry.value(3, 0).and_then(|place| index.name(place));
        let title = title.map(|title| header.decode(title));
        match (title, place) {
            (Some(title), Some(place)) => chapters.push(Chapter {
                title: html_escape::decode_html_entities(&title).trim().to_string(),
                place,
                chapters: below,
            }),
            _ => chapters.extend(below),
        }
    }
    chapters
}
