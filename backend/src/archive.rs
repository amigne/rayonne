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
    if zip
        .decompressed_size()
        .is_some_and(|size| size > u128::from(MAX_UNPACKED_BYTES))
    {
        return Err(too_large());
    }
    Ok(zip)
}

/// Number of files according to the last record of the archive. Archives with
/// more than 65,534 files have 65,535 there.
fn declared_entries(data: &[u8]) -> Option<usize> {
    // The record has 22 bytes, then a comment of up to 65,535.
    let tail = &data[data.len().saturating_sub(22 + 65_535)..];
    let record = tail.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let count = tail.get(record + 10..record + 12)?;
    Some(usize::from(u16::from_le_bytes([count[0], count[1]])))
}
