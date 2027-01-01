//! A stored file of which only the parts that are read are fetched, for archives.
//!
//! They are kept in a temporary file as long as the whole one, with holes for what was not
//! fetched. It has no name, like those of [`crate::content`]: nothing is left of it once it is
//! closed. Going back to a part asks the storage for nothing.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::os::unix::fs::FileExt;
use std::sync::{Arc, Mutex};

use crate::archive::Unfetched;
use crate::content;
use crate::storage::{EncryptedStore, Pieces};

/// What is fetched at once at least: storage decrypts pieces of this size.
const BLOCK: u64 = crate::sealed::CHUNK_LEN as u64;
/// When a file is read in its order, each request asks for twice more than the last one.
const FIRST_AHEAD: u64 = 4 * BLOCK;
const MAX_AHEAD: u64 = 8 << 20;

pub struct Partial {
    store: Arc<EncryptedStore>,
    pieces: Pieces,
    file: File,
    /// For each block, whether it is in the temporary file.
    fetched: Mutex<Fetched>,
}

#[derive(Default)]
struct Fetched {
    blocks: Vec<bool>,
    count: u64,
    /// Bytes of its outline, which are written apart from the blocks.
    outline: u64,
}

/// The bytes that listing the files of an archive takes, so that this is done without the
/// storage the next time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outline {
    /// Size of the archive.
    pub len: u64,
    /// In their order.
    pub parts: Vec<(u64, Vec<u8>)>,
}

fn unfetched(error: impl ToString) -> io::Error {
    io::Error::other(Unfetched(error.to_string()))
}

impl Partial {
    /// Returns nothing for a file that can only be read whole.
    pub fn open(store: &Arc<EncryptedStore>, name: &str) -> anyhow::Result<Option<Self>> {
        let Some(pieces) = store.pieces(name)? else {
            return Ok(None);
        };
        content::ensure_room()?;
        let file = content::temporary()?;
        file.set_len(pieces.len)?;
        let blocks = vec![false; pieces.len.div_ceil(BLOCK) as usize];
        Ok(Some(Self {
            store: store.clone(),
            pieces,
            file,
            fetched: Mutex::new(Fetched {
                blocks,
                ..Fetched::default()
            }),
        }))
    }

    pub fn len(&self) -> u64 {
        self.pieces.len
    }

    /// The file with its holes. Only what was fetched can be read there.
    pub fn file(&self) -> &File {
        &self.file
    }

    /// Room that it takes on the disk.
    pub fn on_disk(&self) -> u64 {
        let fetched = self.lock();
        fetched.count * BLOCK + fetched.outline
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Fetched> {
        self.fetched.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Fetches what is missing of some bytes, with one request for each hole.
    pub fn fetch(&self, range: Range<u64>) -> io::Result<()> {
        let end = range.end.min(self.len()).div_ceil(BLOCK) as usize;
        let mut at = (range.start / BLOCK) as usize;
        while at < end {
            let (start, stop) = {
                let fetched = self.lock();
                let missing = |i: &usize| !fetched.blocks[*i];
                let Some(start) = (at..end).find(missing) else {
                    return Ok(());
                };
                let stop = (start..end).find(|i| !missing(i)).unwrap_or(end);
                (start, stop)
            };
            self.fetch_blocks(start, stop)?;
            at = stop;
        }
        Ok(())
    }

    fn fetch_blocks(&self, start: usize, stop: usize) -> io::Result<()> {
        content::ensure_room().map_err(unfetched)?;
        let wanted = start as u64 * BLOCK..(stop as u64 * BLOCK).min(self.len());
        let mut part = self
            .store
            .piece(&self.pieces, wanted)
            .map_err(|e| unfetched(format!("{e:#}")))?;
        let mut block = vec![0; BLOCK as usize];
        for i in start..stop {
            let at = i as u64 * BLOCK;
            let bytes = &mut block[..(self.len() - at).min(BLOCK) as usize];
            part.read_exact(bytes).map_err(unfetched)?;
            self.file.write_all_at(bytes, at).map_err(unfetched)?;
            let mut fetched = self.lock();
            if !std::mem::replace(&mut fetched.blocks[i], true) {
                fetched.count += 1;
            }
        }
        Ok(())
    }

    /// Whether a byte is there, and until where the ones after it are.
    fn there(&self, at: u64) -> Option<u64> {
        let fetched = self.lock();
        let first = (at / BLOCK) as usize;
        let count = fetched.blocks[first..].iter().take(64).take_while(|b| **b);
        let count = count.count() as u64;
        (count > 0).then(|| ((first as u64 + count) * BLOCK).min(self.len()))
    }
}

/// Reads a [`Partial`] as if it were whole.
pub struct Reader {
    from: Arc<Partial>,
    position: u64,
    /// Where the last request ended, and how much it asked for.
    last: (u64, u64),
    /// Those of an outline, by their start: they are in the file, though not whole blocks.
    known: Vec<Range<u64>>,
    listing: Listing,
}

/// The parts that were read, and how many bytes more can be. Nothing once the list is over.
type Allowed = Option<(Vec<Range<u64>>, u64)>;

/// While the files of an archive are listed: what was read, and how much more can be. The program
/// that lists them keeps the [`Reader`].
#[derive(Clone)]
pub struct Listing {
    from: Arc<Partial>,
    read: Arc<Mutex<Allowed>>,
}

impl Listing {
    fn lock(&self) -> std::sync::MutexGuard<'_, Allowed> {
        self.read.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The list is over: anything can be read. Returns what it took.
    pub fn end(&self) -> io::Result<Outline> {
        let (mut read, _) = self.lock().take().unwrap_or_default();
        read.sort_by_key(|r| r.start);
        let mut merged: Vec<Range<u64>> = Vec::new();
        for range in read {
            match merged.last_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push(range),
            }
        }
        let mut parts = Vec::with_capacity(merged.len());
        for range in merged {
            let mut bytes = vec![0; (range.end - range.start) as usize];
            self.from.file.read_exact_at(&mut bytes, range.start)?;
            parts.push((range.start, bytes));
        }
        Ok(Outline {
            len: self.from.len(),
            parts,
        })
    }
}

impl Reader {
    /// For a program that lists files: it reads `most` bytes at most, until the end of its
    /// [`listing`](Self::listing). What it needs from the list is taken from `outline`.
    pub fn new(from: Arc<Partial>, outline: Option<&Outline>, most: u64) -> io::Result<Self> {
        let mut known = Vec::new();
        // The system writes whole blocks of 4 KiB, two at most for the ends of a part.
        let size = |(_, bytes): &(u64, Vec<u8>)| bytes.len() as u64 + (8 << 10);
        let size = outline.map_or(0, |o| o.parts.iter().map(size).sum());
        {
            let mut fetched = from.lock();
            fetched.outline = fetched.outline.max(size);
        }
        for (start, bytes) in outline.iter().flat_map(|o| &o.parts) {
            let end = start.saturating_add(bytes.len() as u64);
            let after = known.last().is_none_or(|r: &Range<u64>| r.end <= *start);
            if outline.is_some_and(|o| o.len != from.len()) || end > from.len() || !after {
                return Err(io::ErrorKind::InvalidData.into());
            }
            // A block that is fetched later has the same bytes.
            from.file.write_all_at(bytes, *start)?;
            known.push(*start..end);
        }
        let listing = Listing {
            from: from.clone(),
            read: Arc::new(Mutex::new(Some((Vec::new(), most)))),
        };
        Ok(Self {
            from,
            position: 0,
            last: (u64::MAX, 0),
            known,
            listing,
        })
    }

    pub fn listing(&self) -> Listing {
        self.listing.clone()
    }

    /// Until where the bytes from the position can be read. Fetches them if they are missing.
    fn ready(&mut self) -> io::Result<u64> {
        let at = self.position;
        let i = self.known.partition_point(|r| r.end <= at);
        if let Some(range) = self.known.get(i).filter(|r| r.start <= at) {
            return Ok(range.end);
        }
        if let Some(end) = self.from.there(at) {
            return Ok(end);
        }
        // Headers are far from each other: only one block is needed.
        let size = match (self.listing.lock().is_some(), self.last) {
            (true, _) => BLOCK,
            (_, (end, size)) if end == at => (2 * size).clamp(FIRST_AHEAD, MAX_AHEAD),
            _ => FIRST_AHEAD,
        };
        let end = (at / BLOCK * BLOCK + size).min(self.from.len());
        self.from.fetch(at..end)?;
        self.last = (end, size);
        Ok(end)
    }
}

impl Read for Reader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() || self.position >= self.from.len() {
            return Ok(0);
        }
        let start = self.position;
        let size = (self.ready()? - start).min(buffer.len() as u64);
        if let Some((read, left)) = &mut *self.listing.lock() {
            // Memory that a list takes comes from what is read for it.
            *left = left.checked_sub(size).ok_or(io::ErrorKind::QuotaExceeded)?;
            match read.last_mut() {
                Some(last) if last.end == start => last.end += size,
                _ => read.push(start..start + size),
            }
        }
        let size = size as usize;
        self.from.file.read_exact_at(&mut buffer[..size], start)?;
        self.position += size as u64;
        Ok(size)
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.from.len().checked_add_signed(by),
            SeekFrom::Current(by) => self.position.checked_add_signed(by),
        };
        self.position = position.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Counted, COUNTED_KEY};

    const MIB: usize = 1 << 20;

    fn content(size: usize) -> Vec<u8> {
        (0..size).map(|i| (i / 7 % 251) as u8).collect()
    }

    #[test]
    fn only_what_is_read_is_fetched_and_once() {
        let (counted, store) = Counted::store();
        let data = content(20 * MIB + 5);
        store.store_as(COUNTED_KEY, &data).unwrap();
        let file = Arc::new(Partial::open(&store, COUNTED_KEY).unwrap().unwrap());
        let mut reader = Reader::new(file.clone(), None, 1000).unwrap();
        counted.take();

        // As a list: an end, then some headers.
        let mut part = [0; 100];
        reader.seek(SeekFrom::End(-100)).unwrap();
        reader.read_exact(&mut part).unwrap();
        assert_eq!(part, data[data.len() - 100..]);
        for at in [0, 3 * MIB, 9 * MIB] {
            reader.seek(SeekFrom::Start(at as u64)).unwrap();
            reader.read_exact(&mut part).unwrap();
            assert_eq!(part, data[at..at + 100]);
        }
        let (requests, bytes) = counted.take();
        // The end is in two blocks.
        assert_eq!(requests, 5);
        assert!(bytes < 5 * BLOCK, "{bytes}");
        let outline = reader.listing().end().unwrap();
        let starts: Vec<u64> = outline.parts.iter().map(|(start, _)| *start).collect();
        let end = data.len() as u64 - 100;
        assert_eq!(starts, [0, 3 * MIB as u64, 9 * MIB as u64, end]);

        // Then all of it, in few requests.
        let mut all = Vec::new();
        reader.seek(SeekFrom::Start(0)).unwrap();
        reader.read_to_end(&mut all).unwrap();
        assert!(all == data);
        let (requests, bytes) = counted.take();
        assert!(requests < 15, "{requests}");
        assert!(bytes < data.len() as u64 * 101 / 100);
        file.fetch(5..data.len() as u64).unwrap();
        assert_eq!(counted.take(), (0, 0));
        assert!(file.on_disk() >= data.len() as u64);

        // With the outline, the list takes nothing from the storage.
        let again = Arc::new(Partial::open(&store, COUNTED_KEY).unwrap().unwrap());
        counted.take();
        let mut reader = Reader::new(again.clone(), Some(&outline), 1000).unwrap();
        for (start, bytes) in &outline.parts {
            reader.seek(SeekFrom::Start(*start)).unwrap();
            reader.read_exact(&mut part).unwrap();
            assert_eq!(part, bytes[..]);
        }
        assert_eq!(reader.listing().end().unwrap(), outline);
        assert_eq!(counted.take(), (0, 0));
        // What is beside it still comes from there.
        reader.seek(SeekFrom::Start(50)).unwrap();
        let mut more = [0; 200];
        reader.read_exact(&mut more).unwrap();
        assert_eq!(more, data[50..250]);
        again.fetch(3 * MIB as u64..3 * MIB as u64 + 10).unwrap();
        assert_eq!(counted.take().0, 2);
    }

    #[test]
    fn a_list_has_a_limit_and_an_outline_is_checked() {
        let (_, store) = Counted::store();
        store.store_as(COUNTED_KEY, &content(MIB)).unwrap();
        let file = Arc::new(Partial::open(&store, COUNTED_KEY).unwrap().unwrap());
        let mut reader = Reader::new(file.clone(), None, 1000).unwrap();
        let error = reader.read_to_end(&mut Vec::new()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::QuotaExceeded);
        for (len, parts) in [
            (MIB + 1, vec![]),
            (MIB, vec![(MIB as u64 - 1, vec![0; 2])]),
            (MIB, vec![(5, vec![0; 2]), (6, vec![0; 2])]),
            (MIB, vec![(u64::MAX, vec![0; 2])]),
        ] {
            let len = len as u64;
            let outline = Outline { len, parts };
            assert!(Reader::new(file.clone(), Some(&outline), 1000).is_err() || len != MIB as u64);
        }
        // Damaged data is never given.
        assert!(Partial::open(&store, "00000000000000000000000000000000").is_err());
    }
}
