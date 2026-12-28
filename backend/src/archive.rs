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

pub fn open_zip<T: AsRef<[u8]>>(data: T) -> Result<zip::ZipArchive<Cursor<T>>, AppError> {
    // Before the list of files is loaded in memory.
    if declared_entries(data.as_ref()).is_some_and(|count| count > MAX_ENTRIES) {
        return Err(too_many_files());
    }
    let zip = zip::ZipArchive::new(Cursor::new(data)).map_err(zip_error)?;
    if zip.len() > MAX_ENTRIES {
        return Err(too_many_files());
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

/// Number of files according to the last record of the archive. When that sends to another
/// record, which can be anywhere and tell something else, they are counted, up to one too many.
fn declared_entries(data: &[u8]) -> Option<usize> {
    // The record has 22 bytes, then a comment of up to 65,535.
    let tail = &data[data.len().saturating_sub(22 + 65_535)..];
    let record = tail.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let record = tail.get(record..record + 22)?;
    let elsewhere = record[4..12].chunks(2).any(|n| n == [0xff; 2])
        || record[12..20].chunks(4).any(|n| n == [0xff; 4]);
    if elsewhere {
        let files = data.windows(4).filter(|w| w == b"PK\x01\x02");
        return Some(files.take(MAX_ENTRIES + 1).count());
    }
    Some(usize::from(u16::from_le_bytes([record[10], record[11]])))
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
        assert_eq!(declared_entries(&small), Some(3));
        let large = elsewhere(MAX_ENTRIES + 10);
        assert_eq!(declared_entries(&large), Some(MAX_ENTRIES + 1));
        assert!(refused(&large).unwrap().contains("too many files"));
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
