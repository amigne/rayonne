//! The container of the files for Kindle: a database of records, as those of Palm computers.

use std::ops::Range;

use super::packing::Unpacker;
use crate::archive::{damaged, encrypted, too_large};
use crate::error::AppError;

const NONE: u32 = u32::MAX;
/// Text of a book, once unpacked. The longest ones have about 10 MB.
const MAX_TEXT: usize = 128 << 20;
const MAX_FIELDS: u32 = 10_000;

/// Big-endian numbers, or an error when the file ends before.
pub fn u16_at(data: &[u8], at: usize) -> Result<usize, AppError> {
    let bytes = at.checked_add(2).and_then(|end| data.get(at..end));
    let bytes = bytes.ok_or_else(damaged)?;
    Ok(u16::from_be_bytes([bytes[0], bytes[1]]) as usize)
}

pub fn u32_at(data: &[u8], at: usize) -> Result<u32, AppError> {
    let bytes = at.checked_add(4).and_then(|end| data.get(at..end));
    let bytes = bytes.ok_or_else(damaged)?;
    Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// A slice of these bytes, or an error when they do not have it.
pub fn part(data: &[u8], start: usize, len: usize) -> Result<&[u8], AppError> {
    let end = start.checked_add(len).ok_or_else(damaged)?;
    data.get(start..end).ok_or_else(damaged)
}

/// Whether a file starts as those for Kindle, protected or not.
pub fn is_kindle(data: &[u8]) -> bool {
    data.get(60..68) == Some(b"BOOKMOBI")
}

pub struct Records<'a> {
    data: &'a [u8],
    places: Vec<Range<usize>>,
}

impl<'a> Records<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self, AppError> {
        if !is_kindle(data) {
            return Err(damaged());
        }
        let count = u16_at(data, 76)?;
        let mut starts = Vec::with_capacity(count + 1);
        for n in 0..count {
            starts.push(u32_at(data, 78 + 8 * n)? as usize);
        }
        starts.push(data.len());
        let is_ordered = starts.windows(2).all(|pair| pair[0] <= pair[1]);
        if count == 0 || !is_ordered || starts[0] < 78 + 8 * count {
            return Err(damaged());
        }
        let places = starts.windows(2).map(|pair| pair[0]..pair[1]).collect();
        Ok(Self { data, places })
    }

    pub fn len(&self) -> usize {
        self.places.len()
    }

    pub fn get(&self, number: usize) -> Result<&'a [u8], AppError> {
        let place = self.places.get(number).ok_or_else(damaged)?;
        Ok(&self.data[place.clone()])
    }
}

/// The first record of a book. A file can hold two: the older format, then the newer one.
pub struct Header<'a> {
    /// The record where it is: the numbers of the others start there.
    pub first: usize,
    pub version: u32,
    pub is_utf8: bool,
    is_protected: bool,
    packing: usize,
    text_len: usize,
    text_records: usize,
    huffman: Option<(usize, usize)>,
    trailers: usize,
    pub images: Option<usize>,
    pub contents: Option<usize>,
    /// Newer format: where the flows, the skeletons and the fragments are described.
    pub flows: Option<usize>,
    pub skeletons: Option<usize>,
    pub fragments: Option<usize>,
    title: &'a [u8],
    language: u32,
    /// What is known of the book, by type.
    fields: Vec<(u32, &'a [u8])>,
}

impl<'a> Header<'a> {
    pub fn read(records: &Records<'a>, first: usize) -> Result<Self, AppError> {
        let data = records.get(first)?;
        if part(data, 16, 4)? != b"MOBI" {
            return Err(damaged());
        }
        let len = u32_at(data, 20)? as usize;
        // Fields after the end of the header belong to something else.
        let number = |at: usize| match at + 4 <= 16 + len {
            true => u32_at(data, at).ok().filter(|n| *n != NONE),
            false => None,
        };
        let record = |at: usize| Some(number(at)? as usize).filter(|n| first + n < records.len());
        let version = number(36).unwrap_or(0);
        let is_newer = version == 8;
        let title = match (number(84), number(88)) {
            (Some(at), Some(len)) => part(data, at as usize, len as usize).unwrap_or_default(),
            _ => &[],
        };
        let fields = match number(128) {
            Some(flags) if flags & 0x40 != 0 => fields(data, 16 + len).unwrap_or_default(),
            _ => Vec::new(),
        };
        Ok(Self {
            first,
            version,
            is_utf8: number(28) == Some(65001),
            is_protected: u16_at(data, 12)? != 0,
            packing: u16_at(data, 0)?,
            text_len: u32_at(data, 4)? as usize,
            text_records: u16_at(data, 8)?,
            huffman: record(112).zip(number(116).map(|n| n as usize)),
            trailers: match version >= 5 && len >= 228 {
                true => u16_at(data, 242)?,
                false => 0,
            },
            images: record(108),
            contents: record(244),
            flows: record(192).filter(|_| is_newer),
            fragments: record(248).filter(|_| is_newer),
            skeletons: record(252).filter(|_| is_newer),
            title,
            language: number(92).unwrap_or(0),
            fields,
        })
    }

    /// Where the newer format starts in a file that holds both.
    pub fn newer(&self, records: &Records) -> Option<usize> {
        let start = u32_at(self.field(121)?, 0).ok()? as usize;
        let before = records.get(start.checked_sub(1)?).ok()?;
        (before.starts_with(b"BOUNDARY") && start < records.len()).then_some(start)
    }

    pub fn field(&self, wanted: u32) -> Option<&'a [u8]> {
        self.all(wanted).next()
    }

    fn all(&self, wanted: u32) -> impl Iterator<Item = &'a [u8]> + '_ {
        let found = self.fields.iter().filter(move |(kind, _)| *kind == wanted);
        found.map(|(_, value)| *value)
    }

    pub fn number(&self, wanted: u32) -> Option<usize> {
        let number = u32_at(self.field(wanted)?, 0).ok()?;
        (number != NONE).then_some(number as usize)
    }

    pub fn text(&self, wanted: u32) -> Option<String> {
        self.texts(wanted).into_iter().next()
    }

    pub fn texts(&self, wanted: u32) -> Vec<String> {
        let texts = self.all(wanted).map(|value| self.decode(value));
        let texts = texts.map(|text| html_escape::decode_html_entities(&text).trim().to_string());
        texts.filter(|text| !text.is_empty()).collect()
    }

    pub fn title(&self) -> Option<String> {
        self.text(503).or_else(|| {
            let title = self.decode(self.title);
            let title = html_escape::decode_html_entities(&title).trim().to_string();
            Some(title).filter(|title| !title.is_empty())
        })
    }

    /// The code of its language, from the number that Windows gives to it.
    pub fn language(&self) -> Option<String> {
        self.text(524).or_else(|| {
            let known = LANGUAGES.iter().find(|(n, _)| *n == self.language & 0x3ff);
            known.map(|(_, code)| code.to_string())
        })
    }

    pub fn decode(&self, bytes: &[u8]) -> String {
        let encoding = match self.is_utf8 {
            true => encoding_rs::UTF_8,
            false => encoding_rs::WINDOWS_1252,
        };
        let (text, _) = encoding.decode_without_bom_handling(bytes);
        text.into_owned()
    }

    pub fn check_protection(&self) -> Result<(), AppError> {
        match self.is_protected {
            true => Err(encrypted()),
            false => Ok(()),
        }
    }

    /// The whole text, once unpacked.
    pub fn read_text(&self, records: &Records) -> Result<Vec<u8>, AppError> {
        self.check_protection()?;
        if self.text_len > MAX_TEXT {
            return Err(too_large());
        }
        let huffman = match self.huffman {
            Some((first, count)) => {
                let numbers = (0..count).map(|n| records.get(self.first + first + n));
                numbers.collect::<Result<Vec<_>, _>>()?
            }
            None => Vec::new(),
        };
        let mut unpacker = Unpacker::new(self.packing, &huffman)?;
        let mut text = Vec::with_capacity(self.text_len);
        for n in 1..=self.text_records {
            let record = records.get(self.first + n)?;
            let end = record.len().saturating_sub(trailers(record, self.trailers));
            unpacker.unpack(&record[..end], &mut text)?;
            if text.len() > MAX_TEXT {
                return Err(too_large());
            }
        }
        Ok(text)
    }
}

fn fields(data: &[u8], start: usize) -> Result<Vec<(u32, &[u8])>, AppError> {
    if part(data, start, 4)? != b"EXTH" {
        return Err(damaged());
    }
    let count = u32_at(data, start + 8)?.min(MAX_FIELDS);
    let mut fields = Vec::new();
    let mut at = start + 12;
    for _ in 0..count {
        let len = u32_at(data, at + 4)? as usize;
        let len = len.checked_sub(8).ok_or_else(damaged)?;
        fields.push((u32_at(data, at)?, part(data, at + 8, len)?));
        at += 8 + len;
    }
    Ok(fields)
}

/// How many bytes follow the text of a record: each kind has its length at its end.
fn trailers(record: &[u8], flags: usize) -> usize {
    let mut left = record;
    for kind in 1..16 {
        if flags >> kind & 1 == 0 {
            continue;
        }
        let mut len = 0;
        for (n, byte) in left.iter().rev().take(4).enumerate() {
            len |= ((byte & 0x7f) as usize) << (7 * n);
            if byte & 0x80 != 0 {
                break;
            }
        }
        left = &left[..left.len().saturating_sub(len)];
    }
    // The end of a character that was cut, which the next record has too.
    if flags & 1 != 0 {
        let len = left.last().map_or(0, |byte| (byte & 3) as usize + 1);
        left = &left[..left.len().saturating_sub(len)];
    }
    record.len() - left.len()
}

const LANGUAGES: [(u32, &str); 38] = [
    (1, "ar"),
    (2, "bg"),
    (3, "ca"),
    (4, "zh"),
    (5, "cs"),
    (6, "da"),
    (7, "de"),
    (8, "el"),
    (9, "en"),
    (10, "es"),
    (11, "fi"),
    (12, "fr"),
    (13, "he"),
    (14, "hu"),
    (15, "is"),
    (16, "it"),
    (17, "ja"),
    (18, "ko"),
    (19, "nl"),
    (20, "no"),
    (21, "pl"),
    (22, "pt"),
    (23, "rm"),
    (24, "ro"),
    (25, "ru"),
    (26, "hr"),
    (27, "sk"),
    (28, "sq"),
    (29, "sv"),
    (30, "th"),
    (31, "tr"),
    (33, "id"),
    (34, "uk"),
    (36, "sl"),
    (37, "et"),
    (38, "lv"),
    (39, "lt"),
    (42, "vi"),
];
