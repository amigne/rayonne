//! The two ways to pack a text in these files.

use super::container::{part, u16_at, u32_at};
use crate::archive::damaged;
use crate::error::AppError;

/// Largest text of one record. They have 4 KB, or 64 KB at most.
const MAX_RECORD: usize = 1 << 20;
/// Parts of words that are kept once they were unpacked, for all of them.
const MAX_KEPT: usize = 64 << 20;
const MAX_DEPTH: usize = 32;

pub enum Unpacker<'a> {
    Plain,
    PalmDoc,
    Huffman(Box<Huffman<'a>>),
}

impl<'a> Unpacker<'a> {
    pub fn new(packing: usize, huffman: &[&'a [u8]]) -> Result<Self, AppError> {
        Ok(match packing {
            1 => Self::Plain,
            2 => Self::PalmDoc,
            17480 => Self::Huffman(Box::new(Huffman::new(huffman)?)),
            _ => return Err(damaged()),
        })
    }

    pub fn unpack(&mut self, data: &[u8], text: &mut Vec<u8>) -> Result<(), AppError> {
        match self {
            Self::Plain => text.extend_from_slice(data),
            Self::PalmDoc => palmdoc(data, text)?,
            Self::Huffman(huffman) => {
                let mut record = Vec::new();
                huffman.unpack(data, &mut record, 0)?;
                text.append(&mut record);
            }
        }
        Ok(())
    }
}

/// Copies of what came just before.
fn palmdoc(data: &[u8], text: &mut Vec<u8>) -> Result<(), AppError> {
    let start = text.len();
    let mut at = 0;
    while let Some(&byte) = data.get(at) {
        at += 1;
        match byte {
            1..=8 => {
                let end = (at + byte as usize).min(data.len());
                text.extend_from_slice(&data[at..end]);
                at = end;
            }
            0 | 9..=0x7f => text.push(byte),
            0xc0.. => text.extend([b' ', byte ^ 0x80]),
            0x80..=0xbf => {
                // One that was cut at the end of the record.
                let Some(&next) = data.get(at) else { break };
                at += 1;
                let pair = (byte as usize) << 8 | next as usize;
                let (distance, len) = (pair >> 3 & 0x7ff, (pair & 7) + 3);
                if distance == 0 || distance > text.len() - start {
                    return Err(damaged());
                }
                for _ in 0..len {
                    text.push(text[text.len() - distance]);
                }
            }
        }
    }
    Ok(())
}

/// Codes of variable length for parts of words, which are packed in the same way.
pub struct Huffman<'a> {
    /// By the first byte of a code: its length, whether it is known, and the largest code.
    starts: Vec<(u32, bool, u32)>,
    /// By length: the smallest and the largest code.
    ranges: Vec<(u32, u32)>,
    parts: Vec<Part<'a>>,
    kept: usize,
}

enum Part<'a> {
    Packed(&'a [u8]),
    Ready(std::rc::Rc<[u8]>),
    /// It is being unpacked: one that holds itself has no end.
    Open,
}

impl<'a> Huffman<'a> {
    fn new(records: &[&'a [u8]]) -> Result<Self, AppError> {
        let (first, others) = records.split_first().ok_or_else(damaged)?;
        if !first.starts_with(b"HUFF") {
            return Err(damaged());
        }
        let largest = |code: u32, len: u32| {
            let code = ((code as u64 + 1) << (32 - len)).wrapping_sub(1);
            code as u32
        };
        let (starts_at, ranges_at) = (u32_at(first, 8)? as usize, u32_at(first, 12)? as usize);
        let mut starts = Vec::with_capacity(256);
        for n in 0..256 {
            let value = u32_at(first, starts_at.saturating_add(4 * n))?;
            let len = value & 0x1f;
            if len == 0 {
                return Err(damaged());
            }
            starts.push((len, value & 0x80 != 0, largest(value >> 8, len)));
        }
        let mut ranges = vec![(0, 0)];
        for len in 1..=32u32 {
            let at = ranges_at.saturating_add(8 * (len as usize - 1));
            let smallest = (u32_at(first, at)? as u64) << (32 - len);
            ranges.push((smallest as u32, largest(u32_at(first, at + 4)?, len)));
        }
        let mut parts = Vec::new();
        for record in others {
            if !record.starts_with(b"CDIC") {
                return Err(damaged());
            }
            let (count, bits) = (u32_at(record, 8)? as usize, u32_at(record, 12)?);
            let here = 1usize.checked_shl(bits).unwrap_or(0).min(1 << 16);
            for n in 0..here.min(count.saturating_sub(parts.len())) {
                let at = 16 + u16_at(record, 16 + 2 * n)?;
                let len = u16_at(record, at)?;
                let bytes = part(record, at + 2, len & 0x7fff)?;
                parts.push(match len & 0x8000 {
                    0 => Part::Packed(bytes),
                    _ => Part::Ready(bytes.into()),
                });
            }
        }
        Ok(Self {
            starts,
            ranges,
            parts,
            kept: 0,
        })
    }

    fn unpack(&mut self, data: &[u8], text: &mut Vec<u8>, depth: usize) -> Result<(), AppError> {
        if depth > MAX_DEPTH {
            return Err(damaged());
        }
        let total = data.len() * 8;
        let mut at = 0;
        while at < total {
            // The next 32 bits, with zeros after the end.
            let bytes = (0..5).map(|n| *data.get(at / 8 + n).unwrap_or(&0) as u64);
            let five = bytes.fold(0, |all, byte| all << 8 | byte);
            let code = (five >> (8 - at % 8)) as u32;
            let (mut len, is_known, mut largest) = self.starts[(code >> 24) as usize];
            if !is_known {
                while code < self.ranges[len as usize].0 {
                    len += 1;
                    if len > 32 {
                        return Err(damaged());
                    }
                }
                largest = self.ranges[len as usize].1;
            }
            at += len as usize;
            if at > total {
                break;
            }
            let number = (largest.wrapping_sub(code) as u64 >> (32 - len)) as usize;
            let ready = self.part(number, depth)?;
            if text.len() + ready.len() > MAX_RECORD {
                return Err(damaged());
            }
            text.extend_from_slice(&ready);
        }
        Ok(())
    }

    fn part(&mut self, number: usize, depth: usize) -> Result<std::rc::Rc<[u8]>, AppError> {
        let part = self.parts.get_mut(number).ok_or_else(damaged)?;
        let packed = match part {
            Part::Ready(ready) => return Ok(ready.clone()),
            Part::Open => return Err(damaged()),
            Part::Packed(packed) => *packed,
        };
        *part = Part::Open;
        let mut text = Vec::new();
        self.unpack(packed, &mut text, depth + 1)?;
        self.kept += text.len();
        if self.kept > MAX_KEPT {
            return Err(damaged());
        }
        let ready: std::rc::Rc<[u8]> = text.into();
        self.parts[number] = Part::Ready(ready.clone());
        Ok(ready)
    }
}
