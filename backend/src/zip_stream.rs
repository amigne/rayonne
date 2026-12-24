//! Writing a ZIP archive of any size to something that cannot go back, such as
//! a download. The `zip` crate needs to.
//!
//! Books and images are already compressed, so nothing is compressed again.

use std::io::{self, Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::write::DeflateEncoder;
use flate2::Compression;

/// Files up to this size are read first, which gives simpler archives.
const SMALL: u64 = 8 << 20;
const BLOCK: usize = 256 * 1024;
const MAX32: u64 = u32::MAX as u64;

const UTF8: u16 = 1 << 11;
/// The checksum and the sizes come after the content.
const DESCRIPTOR: u16 = 1 << 3;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;

struct Entry {
    name: String,
    flags: u16,
    method: u16,
    crc: u32,
    size: u64,
    packed: u64,
    offset: u64,
}

struct Counted<W> {
    inner: W,
    written: u64,
}

impl<W: Write> Write for Counted<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(data)?;
        self.written += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub struct ZipStream<W: Write> {
    out: Counted<W>,
    entries: Vec<Entry>,
    /// Date and time of all entries, as MS-DOS wrote them.
    time: [u8; 4],
}

/// What happened to a file that could be written.
pub enum Added {
    /// Its size.
    Whole(u64),
    /// Its content could not be read to the end. The archive remains valid, and
    /// contains what was read of a large file, or nothing of a small one.
    Unreadable(io::Error),
}

impl<W: Write> ZipStream<W> {
    pub fn new(out: W) -> Self {
        Self {
            out: Counted {
                inner: out,
                written: 0,
            },
            entries: Vec::new(),
            time: dos_time(SystemTime::now()),
        }
    }

    /// Adds a file of the given size, if it is known. Fails if the archive
    /// cannot be written.
    pub fn add(
        &mut self,
        name: &str,
        mut content: impl Read,
        size: Option<u64>,
    ) -> io::Result<Added> {
        if size.is_some_and(|size| size <= SMALL) {
            let mut data = Vec::new();
            return match content.read_to_end(&mut data) {
                Ok(_) => self.add_small(name, &data),
                Err(e) => Ok(Added::Unreadable(e)),
            };
        }
        self.add_large(name, content, size)
    }

    fn add_small(&mut self, name: &str, data: &[u8]) -> io::Result<Added> {
        let size = data.len() as u64;
        let entry = Entry {
            name: name.to_string(),
            flags: UTF8,
            method: STORED,
            crc: crc32fast::hash(data),
            size,
            packed: size,
            offset: self.out.written,
        };
        self.local_header(&entry, false)?;
        self.out.write_all(data)?;
        self.entries.push(entry);
        Ok(Added::Whole(size))
    }

    /// Without a size beforehand, the end of a file that is stored as it is
    /// cannot be found. Deflate marks it, even at its level without compression.
    fn add_large(
        &mut self,
        name: &str,
        mut content: impl Read,
        size: Option<u64>,
    ) -> io::Result<Added> {
        // Some room for what deflate adds.
        let zip64 = size.is_none_or(|size| size > MAX32 - (64 << 20));
        let mut entry = Entry {
            name: name.to_string(),
            flags: UTF8 | DESCRIPTOR,
            method: DEFLATED,
            crc: 0,
            size: 0,
            packed: 0,
            offset: self.out.written,
        };
        self.local_header(&entry, zip64)?;

        let start = self.out.written;
        let mut crc = crc32fast::Hasher::new();
        let mut encoder = DeflateEncoder::new(&mut self.out, Compression::none());
        let mut block = vec![0; BLOCK];
        let mut failure = None;
        loop {
            match content.read(&mut block) {
                Ok(0) => break,
                Ok(n) => {
                    crc.update(&block[..n]);
                    entry.size += n as u64;
                    encoder.write_all(&block[..n])?;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        encoder.finish()?;
        entry.crc = crc.finalize();
        entry.packed = self.out.written - start;

        let mut descriptor = b"PK\x07\x08".to_vec();
        descriptor.extend(entry.crc.to_le_bytes());
        for size in [entry.packed, entry.size] {
            match zip64 {
                true => descriptor.extend(size.to_le_bytes()),
                false => descriptor.extend((size as u32).to_le_bytes()),
            }
        }
        self.out.write_all(&descriptor)?;
        let size = entry.size;
        self.entries.push(entry);
        Ok(failure.map_or(Added::Whole(size), Added::Unreadable))
    }

    fn local_header(&mut self, entry: &Entry, zip64: bool) -> io::Result<()> {
        let mut header = b"PK\x03\x04".to_vec();
        header.extend(self.common(entry, zip64));
        let sizes = if zip64 {
            [u32::MAX; 2]
        } else {
            [entry.packed as u32, entry.size as u32]
        };
        sizes.iter().for_each(|s| header.extend(s.to_le_bytes()));
        header.extend((entry.name.len() as u16).to_le_bytes());
        header.extend((if zip64 { 20u16 } else { 0 }).to_le_bytes());
        header.extend(entry.name.as_bytes());
        if zip64 {
            header.extend([1, 0, 16, 0]);
            header.extend([0; 16]);
        }
        self.out.write_all(&header)
    }

    /// Fields that both headers of a file start with.
    fn common(&self, entry: &Entry, zip64: bool) -> Vec<u8> {
        let version: u16 = if zip64 { 45 } else { 20 };
        let mut fields = Vec::new();
        for field in [version, entry.flags, entry.method] {
            fields.extend(field.to_le_bytes());
        }
        fields.extend(self.time);
        fields.extend(entry.crc.to_le_bytes());
        fields
    }

    /// Writes the list of files, without which the archive cannot be opened.
    pub fn finish(mut self) -> io::Result<W> {
        let start = self.out.written;
        let entries = std::mem::take(&mut self.entries);
        for entry in &entries {
            // Values that do not fit go to an extra field, in this order.
            let mut extra = Vec::new();
            let [size, packed, offset] = [entry.size, entry.packed, entry.offset].map(|value| {
                if value < MAX32 {
                    return value as u32;
                }
                extra.extend(value.to_le_bytes());
                u32::MAX
            });
            let mut header = b"PK\x01\x02".to_vec();
            // Made by version 4.5, for Unix: the attributes are then permissions.
            header.extend([45, 3]);
            header.extend(self.common(entry, !extra.is_empty()));
            header.extend(packed.to_le_bytes());
            header.extend(size.to_le_bytes());
            header.extend((entry.name.len() as u16).to_le_bytes());
            let extra_len = if extra.is_empty() { 0 } else { extra.len() + 4 };
            header.extend((extra_len as u16).to_le_bytes());
            // Comment, disk and internal attributes.
            header.extend([0; 6]);
            header.extend((0o100_644u32 << 16).to_le_bytes());
            header.extend(offset.to_le_bytes());
            header.extend(entry.name.as_bytes());
            if !extra.is_empty() {
                header.extend([1, 0]);
                header.extend((extra.len() as u16).to_le_bytes());
                header.extend(extra);
            }
            self.out.write_all(&header)?;
        }
        let size = self.out.written - start;
        let count = entries.len() as u64;

        let mut end = Vec::new();
        if count > 65_534 || start >= MAX32 || size >= MAX32 {
            end.extend(b"PK\x06\x06");
            end.extend(44u64.to_le_bytes());
            end.extend([45, 3, 45, 0]);
            end.extend([0; 8]);
            for value in [count, count, size, start] {
                end.extend(value.to_le_bytes());
            }
            end.extend(b"PK\x06\x07");
            end.extend([0; 4]);
            end.extend(self.out.written.to_le_bytes());
            end.extend(1u32.to_le_bytes());
        }
        end.extend(b"PK\x05\x06");
        end.extend([0; 4]);
        let count = count.min(65_535) as u16;
        end.extend(count.to_le_bytes());
        end.extend(count.to_le_bytes());
        end.extend((size.min(MAX32) as u32).to_le_bytes());
        end.extend((start.min(MAX32) as u32).to_le_bytes());
        end.extend([0; 2]);
        self.out.write_all(&end)?;
        self.out.flush()?;
        Ok(self.out.inner)
    }
}

/// The date and the time, to two seconds, in UTC.
fn dos_time(now: SystemTime) -> [u8; 4] {
    let seconds = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Days since 1 March 1600, in periods of 400 years.
    let days = days + 135_080;
    let era_day = days % 146_097;
    let year = (era_day - era_day / 1460 + era_day / 36_524 - era_day / 146_096) / 365;
    let day = era_day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = 1600 + days / 146_097 * 400 + year + next;
    let date = (year.clamp(1980, 2107) - 1980) << 9 | month << 5 | date;
    let time = (rest / 3600) << 11 | (rest / 60 % 60) << 5 | (rest % 60 / 2);
    let [t, d] = [time as u16, date as u16].map(u16::to_le_bytes);
    [t[0], t[1], d[0], d[1]]
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::time::Duration;

    use super::*;

    #[test]
    fn archives_can_be_read() {
        let large: Vec<u8> = (0..SMALL as usize * 2).map(|i| (i / 7) as u8).collect();
        let mut zip = ZipStream::new(Vec::new());
        let long = "x".repeat(300);
        for (name, content, size) in [
            ("é/petit.txt", &b"hello"[..], Some(5)),
            ("vide", b"", Some(0)),
            ("grand.bin", &large, Some(large.len() as u64)),
            ("taille inconnue", b"hello", None),
            (&long, b"end", Some(3)),
        ] {
            assert!(matches!(
                zip.add(name, content, size).unwrap(),
                Added::Whole(n) if n == content.len() as u64
            ));
        }
        let data = zip.finish().unwrap();
        let mut zip = zip::ZipArchive::new(Cursor::new(data)).unwrap();
        let mut read = |name: &str| {
            let mut content = Vec::new();
            let mut file = zip.by_name(name).unwrap();
            // The checksum is verified at the end.
            file.read_to_end(&mut content).unwrap();
            content
        };
        assert_eq!(read("é/petit.txt"), b"hello");
        assert_eq!(read("vide"), b"");
        assert!(read("grand.bin") == large);
        assert_eq!(read("taille inconnue"), b"hello");
        assert_eq!(read(&long), b"end");
    }

    #[test]
    fn more_files_than_the_old_format_allows() {
        let mut zip = ZipStream::new(Vec::new());
        for i in 0..70_000 {
            zip.add(&i.to_string(), &b"x"[..], Some(1)).unwrap();
        }
        let data = zip.finish().unwrap();
        let zip = zip::ZipArchive::new(Cursor::new(data)).unwrap();
        assert_eq!(zip.len(), 70_000);
    }

    #[test]
    fn a_file_that_breaks_off_does_not_spoil_the_archive() {
        struct Broken(usize);
        impl Read for Broken {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.0 += 1;
                match self.0 {
                    1..=3 => Ok(buf.len()),
                    _ => Err(io::Error::other("damaged")),
                }
            }
        }
        let mut zip = ZipStream::new(Vec::new());
        for size in [Some(100), Some(SMALL + 1)] {
            let added = zip.add("broken", Broken(0), size).unwrap();
            assert!(matches!(added, Added::Unreadable(_)));
        }
        zip.add("fine", &b"ok"[..], Some(2)).unwrap();
        let data = zip.finish().unwrap();
        let mut zip = zip::ZipArchive::new(Cursor::new(data)).unwrap();
        assert_eq!(zip.len(), 2);
        let mut text = String::new();
        zip.by_name("fine")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "ok");
    }

    #[test]
    fn dates() {
        for (seconds, expected) in [
            (315_532_800, (1980, 1, 1, 0, 0, 0)),
            (951_827_696, (2000, 2, 29, 12, 34, 56)),
            (1_798_761_598, (2026, 12, 31, 23, 59, 58)),
        ] {
            let [a, b, c, d] = dos_time(UNIX_EPOCH + Duration::from_secs(seconds));
            let (time, date) = (u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d]));
            let found = (
                1980 + (date >> 9),
                date >> 5 & 15,
                date & 31,
                time >> 11,
                time >> 5 & 63,
                (time & 31) * 2,
            );
            assert_eq!(found, expected);
        }
    }
}
