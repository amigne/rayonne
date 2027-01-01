//! Opening ZIP archives sent by users, within limits.

use std::io::{Cursor, Read, Seek, SeekFrom};

use crate::error::AppError;

pub const MAX_ENTRIES: usize = 20_000;
/// Total size of the files in an archive, as the archive declares it. What is
/// really read is limited too, file by file.
pub const MAX_UNPACKED_BYTES: u64 = 4 << 30;

pub fn damaged() -> AppError {
    AppError::Rejected("damaged", "the archive cannot be read".to_string())
}

pub fn too_large() -> AppError {
    let message = "the archive is too large once unpacked";
    AppError::Rejected("archive_limits", message.to_string())
}

pub fn too_many_files() -> AppError {
    let message = "the archive has too many files";
    AppError::Rejected("archive_limits", message.to_string())
}

pub fn encrypted() -> AppError {
    let message = "the archive is protected by a password";
    AppError::Rejected("encrypted", message.to_string())
}

/// The storage did not give a part of an archive, which says nothing of it.
#[derive(Debug)]
pub struct Unfetched(pub String);

impl std::fmt::Display for Unfetched {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the storage did not give a part of the file: {}", self.0)
    }
}

impl std::error::Error for Unfetched {}

/// What a failure to read says: something of the archive, or of the storage.
pub fn read_error(error: std::io::Error) -> AppError {
    match error.get_ref().and_then(|e| e.downcast_ref::<Unfetched>()) {
        Some(unfetched) => AppError::Internal(unfetched.to_string()),
        None => damaged(),
    }
}

pub fn zip_error(error: zip::result::ZipError) -> AppError {
    use zip::result::ZipError;
    match error {
        ZipError::Io(error) => read_error(error),
        ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) => encrypted(),
        ZipError::UnsupportedArchive(_) => AppError::Rejected(
            "unsupported_archive",
            "unsupported ZIP compression".to_string(),
        ),
        _ => damaged(),
    }
}

/// Of the names of all the files of an archive.
const MAX_NAMES_BYTES: usize = 16 << 20;
/// Of the comments and other details of all the files. Each detail of 4 bytes takes ten times
/// more in memory.
const MAX_DETAILS_BYTES: usize = 4 << 20;
/// Of the last record of a large archive, which can have anything at its end.
const MAX_RECORD_BYTES: u64 = 64 << 10;

pub fn open_zip<T: AsRef<[u8]>>(data: T) -> Result<zip::ZipArchive<Cursor<T>>, AppError> {
    open_zip_from(Cursor::new(data))
}

/// Same, for a source made from the whole archive.
pub fn open_zip_from<T: AsRef<[u8]>, R: Read + Seek + From<Cursor<T>>>(
    data: Cursor<T>,
) -> Result<zip::ZipArchive<R>, AppError> {
    // Before the list of files is loaded in memory.
    check_list(data.get_ref().as_ref())?;
    let zip = zip::ZipArchive::new(R::from(data)).map_err(zip_error)?;
    if zip.len() > MAX_ENTRIES {
        return Err(too_many_files());
    }
    // They are copied several times.
    let names = zip
        .file_names()
        .map(|name| name.map_or(0, |name| name.len()));
    if names.sum::<usize>() > MAX_NAMES_BYTES {
        return Err(too_large());
    }
    let mut zip = zip;
    let size = match zip.decompressed_size() {
        Some(size) => size,
        // Not given as soon as a file has its size after its content.
        None => {
            let sizes = (0..zip.len()).map(|i| Ok(zip.by_index_raw(i)?.size().into()));
            let sizes: Result<Vec<u128>, _> = sizes.collect();
            sizes.map_err(zip_error)?.iter().sum()
        }
    };
    if size > u128::from(MAX_UNPACKED_BYTES) {
        return Err(too_large());
    }
    Ok(zip)
}

/// Largest list of files, with the records after it, that is read without the rest.
const MAX_LIST_BYTES: u64 = 16 << 20;
const END_BYTES: u64 = 22;
/// The one of large archives, and what tells where it is.
const LARGE_END_BYTES: u64 = 56;
const LOCATOR_BYTES: u64 = 20;

/// Looks at the list of files of an archive without the rest, within the same limits as
/// [`open_zip`]. Returns false if the archive is not as they usually are: only the whole of it
/// can then be trusted.
pub fn check_end_of_zip(archive: &mut (impl Read + Seek)) -> Result<bool, AppError> {
    let len = archive.seek(SeekFrom::End(0)).map_err(read_error)?;
    let mut read = |start: u64, size: u64| -> Result<Vec<u8>, AppError> {
        let mut bytes = vec![0; size as usize];
        archive.seek(SeekFrom::Start(start)).map_err(read_error)?;
        archive.read_exact(&mut bytes).map_err(read_error)?;
        Ok(bytes)
    };
    fn number<const N: usize>(record: &[u8], at: usize) -> u64 {
        let mut number = [0; 8];
        number[..N].copy_from_slice(&record[at..at + N]);
        u64::from_le_bytes(number)
    }
    if len < END_BYTES {
        return Ok(false);
    }
    // Usually without a comment.
    let mut end = len - END_BYTES;
    let mut record = read(end, END_BYTES)?;
    if !record.starts_with(b"PK\x05\x06") || number::<2>(&record, 20) != 0 {
        let tail = len.min(END_BYTES + u64::from(u16::MAX));
        let bytes = read(len - tail, tail)?;
        let found = memchr::memmem::rfind(&bytes, b"PK\x05\x06");
        let Some(at) = found.filter(|at| at + END_BYTES as usize <= bytes.len()) else {
            return Ok(false);
        };
        record = bytes[at..at + END_BYTES as usize].to_vec();
        end = len - tail + at as u64;
        if end + END_BYTES + number::<2>(&record, 20) != len {
            return Ok(false);
        }
    }
    let mut count = number::<2>(&record, 10);
    let mut size = number::<4>(&record, 12);
    let mut start = number::<4>(&record, 16);
    if count == 0xFFFF || size == 0xFFFF_FFFF || start == 0xFFFF_FFFF {
        let Some(at) = end.checked_sub(LOCATOR_BYTES) else {
            return Ok(false);
        };
        let locator = read(at, LOCATOR_BYTES)?;
        let large = number::<8>(&locator, 8);
        // Nothing between the two.
        if !locator.starts_with(b"PK\x06\x07") || large.checked_add(LARGE_END_BYTES) != Some(at) {
            return Ok(false);
        }
        record = read(large, LARGE_END_BYTES)?;
        if !record.starts_with(b"PK\x06\x06") {
            return Ok(false);
        }
        (count, size, start) = (
            number::<8>(&record, 32),
            number::<8>(&record, 40),
            number::<8>(&record, 48),
        );
        end = large;
    }
    if start.checked_add(size) != Some(end) || size > MAX_LIST_BYTES {
        return Ok(false);
    }
    if count > MAX_ENTRIES as u64 {
        return Err(too_many_files());
    }
    let list = read(start, size)?;
    let (mut rest, mut names, mut details, mut unpacked) = (&list[..], 0, 0, 0u64);
    for _ in 0..count {
        if rest.len() < 46 || !rest.starts_with(b"PK\x01\x02") {
            return Ok(false);
        }
        let [name, extra, comment] = [28, 30, 32].map(|at| number::<2>(rest, at) as usize);
        let Some((header, after)) = rest.split_at_checked(46 + name + extra + comment) else {
            return Ok(false);
        };
        names += name;
        details += extra + comment;
        let file = match number::<4>(header, 24) {
            0xFFFF_FFFF => match large_size(&header[46 + name..46 + name + extra]) {
                Some(size) => size,
                None => return Ok(false),
            },
            size => size,
        };
        unpacked = unpacked.saturating_add(file);
        rest = after;
    }
    if names > MAX_NAMES_BYTES || details > MAX_DETAILS_BYTES || unpacked > MAX_UNPACKED_BYTES {
        return Err(too_large());
    }
    Ok(rest.is_empty())
}

/// Size of a large file once unpacked, from the details of its header.
fn large_size(mut details: &[u8]) -> Option<u64> {
    loop {
        let (head, rest) = details.split_first_chunk::<4>()?;
        let size = usize::from(u16::from_le_bytes([head[2], head[3]]));
        let (detail, after) = rest.split_at_checked(size)?;
        if head[..2] == [1, 0] {
            return Some(u64::from_le_bytes(*detail.first_chunk()?));
        }
        details = after;
    }
}

/// Refuses an archive that has, or says that it has, too many files, or whose list of files
/// is too large. Its last record cannot be trusted: when it is wrong, an earlier one is used,
/// which says something else.
fn check_list(data: &[u8]) -> Result<(), AppError> {
    let (mut headers, mut names, mut details) = (0, 0, 0);
    for at in memchr::memmem::find_iter(data, b"PK") {
        let record = &data[at..];
        match record.get(2..4) {
            Some(b"\x01\x02") => {
                headers += 1;
                let (lengths, _) = record.get(28..34).unwrap_or_default().as_chunks();
                if let [name, extra, comment] = lengths {
                    names += usize::from(u16::from_le_bytes(*name));
                    details += usize::from(u16::from_le_bytes(*extra));
                    details += usize::from(u16::from_le_bytes(*comment));
                }
            }
            // The one of large archives gives its number of files twice, and memory is set
            // aside for them. Beyond the size of the archive, it is not believed.
            Some(b"\x06\x06") => {
                // Each one that is not the last costs memory too.
                headers += 1;
                let size = record.get(4..12).and_then(|size| size.try_into().ok());
                let size = size.map_or(0, u64::from_le_bytes);
                if size > MAX_RECORD_BYTES && size <= record.len() as u64 {
                    return Err(too_large());
                }
                let (numbers, _) = record.get(24..40).unwrap_or_default().as_chunks();
                let mut numbers = numbers.iter().map(|n| u64::from_le_bytes(*n));
                if numbers.any(|n| n > MAX_ENTRIES as u64 && n <= data.len() as u64) {
                    return Err(too_many_files());
                }
            }
            _ => {}
        }
        if headers > MAX_ENTRIES {
            return Err(too_many_files());
        }
        if names > MAX_NAMES_BYTES || details > MAX_DETAILS_BYTES {
            return Err(too_large());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::zip;

    fn refused(data: &[u8]) -> Option<String> {
        open_zip(data).err().map(|e| format!("{e:?}"))
    }

    /// An archive of empty files, whose last record sends to the one of large archives.
    fn elsewhere(files: usize) -> Vec<u8> {
        let names: Vec<String> = (0..files).map(|n| n.to_string()).collect();
        let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
        let mut data = zip(&files);
        let end = data.len() - 22;
        let record: Vec<u8> = data.drain(end..).collect();
        let field = |at: usize| u32::from_le_bytes(record[at..at + 4].try_into().unwrap());
        let count = (names.len() as u64).to_le_bytes();
        data.extend(b"PK\x06\x06");
        data.extend(44u64.to_le_bytes());
        data.extend([45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        data.extend(count);
        data.extend(count);
        data.extend(u64::from(field(12)).to_le_bytes());
        data.extend(u64::from(field(16)).to_le_bytes());
        data.extend(b"PK\x06\x07\0\0\0\0");
        data.extend((end as u64).to_le_bytes());
        data.extend(1u32.to_le_bytes());
        data.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0\0\0\0\0\xff\xff\xff\xff\0\0");
        data
    }

    #[test]
    fn files_are_counted_wherever_the_record_is() {
        let small = elsewhere(3);
        assert_eq!(open_zip(&small[..]).unwrap().len(), 3);
        let large = elsewhere(MAX_ENTRIES + 10);
        // Then with a last record that is cut, or that is wrong.
        let mut wrong = b"PK\x05\x06\0\0\0\0\x01\0\x01\0".to_vec();
        wrong.extend(46u32.to_le_bytes());
        wrong.extend(0x7fff_fff0u32.to_le_bytes());
        wrong.extend([0, 0]);
        for end in [&b""[..], b"PK\x05\x06", &wrong] {
            let data = [&large[..], end].concat();
            assert!(refused(&data).unwrap().contains("too many files"));
        }
        // Said, without the files.
        let mut lie = small;
        let at = memchr::memmem::find(&lie, b"PK\x06\x06").unwrap();
        lie.splice(0..0, vec![0; MAX_ENTRIES * 2]);
        let at = at + MAX_ENTRIES * 2;
        lie[at + 32..at + 40].copy_from_slice(&(MAX_ENTRIES as u64 + 1).to_le_bytes());
        assert!(refused(&lie).unwrap().contains("too many files"));
    }

    #[test]
    fn a_large_list_is_refused_before_it_is_loaded() {
        // The list alone: nothing would open it.
        let list = |name: u16, extra: u16, comment: u16, files: usize| {
            let mut header = b"PK\x01\x02".to_vec();
            header.resize(28, 0);
            for length in [name, extra, comment] {
                header.extend(length.to_le_bytes());
            }
            header.resize(
                46 + usize::from(name) + usize::from(extra) + usize::from(comment),
                0,
            );
            check_list(&header.repeat(files))
                .err()
                .map(|e| format!("{e:?}"))
        };
        assert_eq!(list(200, 60, 40, 10_000), None);
        for (name, extra, comment) in [(60_000, 0, 0), (1, 60_000, 0), (1, 0, 60_000)] {
            assert_eq!(list(name, extra, comment, 10), None);
            let refused = list(name, extra, comment, 300).unwrap();
            assert!(refused.contains("too large"));
        }
    }

    #[test]
    fn records_of_large_archives_are_limited() {
        // Those before the last one, that a wrong address makes the library look for.
        let mut many = b"PK\x03\x04".to_vec();
        many.extend(b"PK\x06\x06".repeat(MAX_ENTRIES + 1));
        many.extend([0; 40]);
        many.extend(b"PK\x06\x07\0\0\0\0\x01\0\0\0\0\0\0\0\x01\0\0\0");
        many.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0\0\0\0\0\xff\xff\xff\xff\0\0");
        assert!(refused(&many).unwrap().contains("too many files"));

        let mut long = elsewhere(3);
        let at = memchr::memmem::find(&long, b"PK\x06\x06").unwrap();
        let added = MAX_RECORD_BYTES as usize;
        long.splice(at + 56..at + 56, vec![0; added]);
        let size = (44 + added as u64).to_le_bytes();
        long[at + 4..at + 12].copy_from_slice(&size);
        assert!(refused(&long).unwrap().contains("too large"));
    }

    #[test]
    fn sizes_count_even_after_the_content() {
        // One of the files says that it is of 3 GiB, and another that its size comes later.
        let mut data = zip(&[("a", b"x"), ("b", b"y"), ("c", b"z")]);
        let headers: Vec<usize> = (0..data.len() - 4)
            .filter(|i| data[*i..].starts_with(b"PK\x01\x02"))
            .collect();
        for header in &headers[..2] {
            data[header + 24..header + 28].copy_from_slice(&(3u32 << 30).to_le_bytes());
        }
        assert!(refused(&data).unwrap().contains("too large"));
        data[headers[2] + 8] |= 8;
        assert!(refused(&data).unwrap().contains("too large"));
    }

    #[test]
    fn the_end_of_an_archive_says_the_same_as_the_whole() {
        let files: &[(&str, &[u8])] = &[("1.jpg", b"one"), ("2.jpg", b"two")];
        let check = |data: &[u8]| check_end_of_zip(&mut Cursor::new(data));
        let data = zip(files);
        assert!(check(&data).unwrap());
        // With a comment.
        let mut commented = data.clone();
        let end = commented.len() - 2;
        commented[end..].copy_from_slice(&5u16.to_le_bytes());
        commented.extend(b"hello");
        assert!(check(&commented).unwrap());
        // What is not usual is left to who reads it whole.
        for unusual in [
            [&b"before"[..], &data].concat(),
            [&data[..], b"after"].concat(),
            data[..data.len() - 1].to_vec(),
            b"PK".to_vec(),
        ] {
            assert!(!check(&unusual).unwrap());
        }
        // Too large once unpacked, as its list says.
        let mut large = data.clone();
        for at in memchr::memmem::find_iter(&data, b"PK\x01\x02") {
            large[at + 24..at + 28].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
        }
        assert!(matches!(
            check(&large),
            Err(AppError::Rejected("archive_limits", _))
        ));
        let names: Vec<String> = (0..=MAX_ENTRIES).map(|n| n.to_string()).collect();
        let many: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
        assert!(matches!(
            check(&zip(&many)),
            Err(AppError::Rejected("archive_limits", _))
        ));
    }
}
