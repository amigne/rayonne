//! Reads the files for Kindle, and makes from them an EPUB that Rayonne can show. They come from
//! people: nothing in them is trusted. A protection is never removed.

mod container;
mod epub;
mod index;
mod kf8;
mod packing;
mod tidy;

pub use container::is_kindle;
use container::{Header, Records};

use crate::archive::damaged;
use crate::error::AppError;

/// Images and fonts of a book, once unpacked.
const MAX_FILES: usize = 1 << 30;
/// Goes up when the same file gives another EPUB: those that were made are made again.
pub const VERSION: i32 = 1;

/// The formats of these files, whose names say little of what is inside.
pub const FORMATS: [&str; 2] = ["AZW3", "AZW"];

pub fn is_format(format: &str) -> bool {
    FORMATS.contains(&format)
}

pub struct Kindle<'a> {
    records: Records<'a>,
    header: Header<'a>,
}

impl<'a> Kindle<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self, AppError> {
        let records = Records::open(data)?;
        let older = Header::read(&records, 0)?;
        // The newer format is laid out better.
        let header = match older.newer(&records) {
            Some(start) => Header::read(&records, start)?,
            None => older,
        };
        Ok(Self { records, header })
    }

    pub fn is_newer(&self) -> bool {
        self.header.version == 8
    }

    pub fn check_protection(&self) -> Result<(), AppError> {
        self.header.check_protection()
    }

    /// An EPUB for the reader, the search and what else needs the text.
    pub fn to_epub(&self) -> Result<Vec<u8>, AppError> {
        let mut book = match self.is_newer() {
            true => kf8::read(&self.records, &self.header)?,
            false => return Err(damaged()),
        };
        book.isbns = self.texts(104);
        book.write()
    }

    /// Fails for a file that is damaged or cut. One that is protected may be either.
    pub fn check(&self) -> Result<(), AppError> {
        if !self.is_newer() {
            let message = "the older format for Kindle is not accepted";
            return Err(AppError::rejected("unsupported_format", message));
        }
        if self.check_protection().is_ok() {
            self.header.read_text(&self.records)?;
        }
        Ok(())
    }

    pub fn title(&self) -> Option<String> {
        self.header.title()
    }

    pub fn language(&self) -> Option<String> {
        self.header.language()
    }

    /// What is known of the book, by the number that Amazon gives to each field.
    pub fn texts(&self, field: u32) -> Vec<String> {
        self.header.texts(field)
    }

    pub fn cover(&self) -> Option<&'a [u8]> {
        let older = Header::read(&self.records, 0).ok()?;
        let first = match self.header.images {
            _ if self.header.first > 0 => older.images?,
            images => images?,
        };
        let number = self.header.number(201).or_else(|| older.number(201))?;
        let image = self.records.get(first.checked_add(number)?).ok()?;
        kf8::image_kind(image).map(|_| image)
    }
}

#[cfg(test)]
mod tests;
