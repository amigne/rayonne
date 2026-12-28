//! Opening ZIP archives sent by users, within limits.

use std::io::Cursor;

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

pub fn zip_error(error: zip::result::ZipError) -> AppError {
    use zip::result::ZipError;
    match error {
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
    // Before the list of files is loaded in memory.
    check_list(data.as_ref())?;
    let zip = zip::ZipArchive::new(Cursor::new(data)).map_err(zip_error)?;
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
}
