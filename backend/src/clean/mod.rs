//! Makes the files of books smaller, without losing anything that a reader could see:
//! useless files and copies are left out, and images are compressed better.
//!
//! In doubt, everything stays as it is. The new file is then compared with the original
//! (see `verify.rs`), without trusting what was planned.

mod epub;
pub mod images;
pub mod job;
pub mod log;
mod refs;
#[cfg(test)]
mod tests;
mod verify;

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read, Write};

use flate2::write::DeflateEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use zip::read::ZipFile;
use zip::write::ZipWriter;
use zip::{CompressionMethod, ZipArchive};

use crate::archive::open_zip;
use crate::error::AppError;
use log::{Code, Log};
use verify::Difference;

/// Largest file: it is held in memory, with up to two copies of the new one.
pub const MAX_FILE: u64 = 512 << 20;
const MAX_ENTRY: u64 = 256 << 20;
/// The best that all readers can open.
const LEVEL: i64 = 9;

/// Why a file is left as it was.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum Reason {
    Format,
    Protected,
    Signed,
    Damaged,
    TooLarge,
    /// They are in an old encoding, which nobody tells: they cannot be written again as they are.
    Names,
    /// It took too long or too much memory, or the program stopped on an error.
    Failed,
    /// The new file was not the same book. Says what differs, and where.
    Refused(Difference, String),
}

impl Reason {
    /// Kept in the database.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Format => "format",
            Self::Protected => "protected",
            Self::Signed => "signed",
            Self::Damaged => "damaged",
            Self::TooLarge => "too_large",
            Self::Names => "names",
            Self::Failed => "failed",
            Self::Refused(..) => "refused",
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Cleaned(Vec<u8>),
    /// Nothing to gain.
    Unchanged,
    Left(Reason),
}

/// An EPUB file inside another one: another book.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hidden {
    /// Its place in the archive.
    pub index: usize,
    pub name: String,
    /// Size in the archive.
    pub packed: u64,
    /// It is not removed: something leads to it, or it was asked to stay.
    pub stays: bool,
}

/// The EPUB files inside others that must stay there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub all: bool,
    /// Their places in the archive.
    pub some: Vec<usize>,
    /// Only finds the EPUB files, and cleans nothing.
    pub just_look: bool,
}

/// What became of a file, what was decided for its parts, and the other books in it.
pub type Cleaning = (Outcome, Log, Vec<Hidden>);

/// EPUB files that can be taken out of one file at once. The others stay.
pub const MAX_HIDDEN: usize = 100;

type Source<'a> = ZipArchive<Cursor<&'a [u8]>>;

struct Entry {
    name: String,
    /// In the archive.
    packed: u64,
    folder: bool,
    /// Its name is not in UTF-8.
    is_encoded: bool,
}

/// What becomes of the files of an archive that do not stay as they are.
#[derive(Default)]
struct Plan {
    changes: HashMap<usize, Change>,
    /// Size of the new images, which are kept until the new archive is written.
    images: usize,
    hidden: Vec<Hidden>,
}

/// Of all the new images of an archive. What an image has besides its pixels can be
/// compressed to almost nothing in the archive.
const MAX_IMAGES: usize = 512 << 20;

impl Plan {
    fn write_image(&mut self, index: usize, name: String, content: Vec<u8>) -> Result<(), Reason> {
        self.images += content.len();
        if self.images > MAX_IMAGES {
            return Err(Reason::TooLarge);
        }
        self.changes.insert(index, Change::Write { name, content });
        Ok(())
    }
}

enum Change {
    Remove,
    /// A copy, in favour of another file.
    Merge(usize),
    Write {
        name: String,
        content: Vec<u8>,
    },
}

/// What [`clean`] gives, from one process to the other: the length of a text in JSON, this
/// text, then the new file.
pub fn pack((outcome, log, hidden): Cleaning) -> serde_json::Result<Vec<u8>> {
    let (file, reason) = match outcome {
        Outcome::Cleaned(file) => (file, None),
        Outcome::Unchanged => (Vec::new(), None),
        Outcome::Left(reason) => (Vec::new(), Some(reason)),
    };
    let text = serde_json::to_vec(&(reason, log, hidden))?;
    let length = (text.len() as u64).to_le_bytes();
    Ok([&length[..], &text, &file].concat())
}

/// The other way. `None` if something is missing.
pub fn unpack(mut answer: Vec<u8>) -> Option<Cleaning> {
    let (length, rest) = answer.split_first_chunk()?;
    let length = usize::try_from(u64::from_le_bytes(*length)).ok()?;
    let (reason, log, hidden) = serde_json::from_slice(rest.get(..length)?).ok()?;
    answer.drain(..8 + length);
    let outcome = match reason {
        Some(reason) => Outcome::Left(reason),
        None if answer.is_empty() => Outcome::Unchanged,
        None => Outcome::Cleaned(answer),
    };
    Some((outcome, log, hidden))
}

/// Cleans a file, whose format is the one it is known by. This can take much memory, and
/// even stop the program: see [`crate::apart::clean`].
pub fn clean(format: &str, data: &[u8], kept: &Kept) -> Cleaning {
    let (mut log, mut hidden) = (Log::default(), Vec::new());
    let outcome = match work(format, data, kept, &mut log, &mut hidden) {
        Ok(Some(file)) => Outcome::Cleaned(file),
        Ok(None) => Outcome::Unchanged,
        Err(reason) => Outcome::Left(reason),
    };
    (outcome, log, hidden)
}

fn work(
    format: &str,
    data: &[u8],
    kept: &Kept,
    log: &mut Log,
    hidden: &mut Vec<Hidden>,
) -> Result<Option<Vec<u8>>, Reason> {
    if !matches!(format, "EPUB" | "CBZ") || !data.starts_with(b"PK") {
        return Err(Reason::Format);
    }
    if data.len() as u64 > MAX_FILE {
        return Err(Reason::TooLarge);
    }
    let mut zip = open_zip(data).map_err(|e| match e {
        AppError::Rejected("archive_limits", _) => Reason::TooLarge,
        AppError::Rejected("encrypted", _) => Reason::Protected,
        _ => Reason::Damaged,
    })?;
    // Programs would not agree on the one to read.
    if zip.metadata().has_duplicate_names() {
        return Err(Reason::Damaged);
    }
    // Files that share their content could make a new archive of any size.
    if zip.has_overlapping_files().map_err(|_| Reason::Damaged)? {
        return Err(Reason::Damaged);
    }
    let entries = entries(&mut zip)?;
    if entries.iter().any(|e| e.is_encoded) {
        return Err(Reason::Names);
    }
    let mut plan = match format {
        "EPUB" => epub::plan(&mut zip, &entries, kept, log)?,
        _ => comic(&mut zip, &entries, log)?,
    };
    *hidden = std::mem::take(&mut plan.hidden);
    if kept.just_look {
        return Ok(None);
    }
    let file = write(&mut zip, &entries, &plan)?;
    if file.len() >= data.len() {
        return Ok(None);
    }
    let kept: Vec<Option<String>> = (0..entries.len())
        .map(|i| match plan.changes.get(&i) {
            Some(Change::Remove) => None,
            Some(Change::Merge(other)) => Some(match plan.changes.get(other) {
                Some(Change::Write { name, .. }) => name.clone(),
                _ => entries[*other].name.clone(),
            }),
            Some(Change::Write { name, .. }) => Some(name.clone()),
            None => Some(entries[i].name.clone()),
        })
        .collect();
    let names = entries.iter().map(|e| e.name.clone()).zip(kept).collect();
    drop(plan);
    verify::check(format, data, &file, &names).map_err(|(difference, file)| {
        Reason::Refused(difference, file.chars().take(300).collect())
    })?;
    Ok(Some(file))
}

fn entries(zip: &mut Source) -> Result<Vec<Entry>, Reason> {
    let mut entries = Vec::new();
    for i in 0..zip.len() {
        let file = zip.by_index_raw(i).map_err(|_| Reason::Damaged)?;
        if file.encrypted() {
            return Err(Reason::Protected);
        }
        if file.is_symlink() {
            return Err(Reason::Format);
        }
        entries.push(Entry {
            name: file.name().map_err(|_| Reason::Damaged)?.into_owned(),
            packed: file.compressed_size(),
            folder: file.is_dir(),
            is_encoded: std::str::from_utf8(file.name_raw()).is_err(),
        });
    }
    Ok(entries)
}

/// The content of a file, whose checksum is verified.
fn read(zip: &mut Source, index: usize) -> Result<Vec<u8>, Reason> {
    let file = zip.by_index(index).map_err(|_| Reason::Damaged)?;
    let mut content = Vec::new();
    file.take(MAX_ENTRY + 1)
        .read_to_end(&mut content)
        .map_err(|_| Reason::Damaged)?;
    if content.len() as u64 > MAX_ENTRY {
        return Err(Reason::TooLarge);
    }
    Ok(content)
}

/// Whether a file is an EPUB, whatever its name.
fn is_epub(content: &[u8]) -> bool {
    if !content.starts_with(b"PK") {
        return false;
    }
    // It comes first and as it is, even in a file that cannot be opened.
    const START: &[u8] = b"mimetypeapplication/epub+zip";
    if content.get(30..).is_some_and(|c| c.starts_with(START)) {
        return true;
    }
    let Ok(mut zip) = open_zip(content) else {
        return false;
    };
    let mimetype = zip.index_for_name("mimetype");
    let mimetype = mimetype.and_then(|i| {
        let mut start = Vec::new();
        let file = zip.by_index(i).ok()?;
        file.take(100).read_to_end(&mut start).ok()?;
        Some(start)
    });
    mimetype.is_some_and(|text| text.trim_ascii() == b"application/epub+zip")
        || zip.index_for_name("META-INF/container.xml").is_some()
}

/// The EPUB file that is at this place in another one.
pub fn hidden(data: &[u8], index: usize) -> Result<Vec<u8>, AppError> {
    let mut zip = open_zip(data)?;
    read(&mut zip, index).map_err(|_| crate::archive::damaged())
}

/// Size of a content once compressed.
fn deflated(data: &[u8]) -> usize {
    struct Counter(usize);
    impl Write for Counter {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0 += data.len();
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut encoder = DeflateEncoder::new(Counter(0), Compression::new(LEVEL as u32));
    match encoder.write_all(data).and_then(|()| encoder.finish()) {
        Ok(counter) => counter.0,
        Err(_) => usize::MAX,
    }
}

fn write(zip: &mut Source, entries: &[Entry], plan: &Plan) -> Result<Vec<u8>, Reason> {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let problem = |_| Reason::Damaged;
    // Some programs describe a comic there.
    out.set_raw_comment(zip.comment().into()).map_err(problem)?;
    for (i, entry) in entries.iter().enumerate() {
        let (name, new) = match plan.changes.get(&i) {
            Some(Change::Remove | Change::Merge(_)) => continue,
            Some(Change::Write { name, content }) => (name, Some(content)),
            None => (&entry.name, None),
        };
        // Must stay as it is, and first.
        if entry.folder || entry.name == "mimetype" {
            let file = zip.by_index_raw(i).map_err(problem)?;
            copy(&mut out, file, &entry.name).map_err(problem)?;
            continue;
        }
        let old;
        let content = match new {
            Some(content) => content,
            None => {
                old = read(zip, i)?;
                &old
            }
        };
        let packed = deflated(content);
        let least = packed.min(content.len()) as u64;
        let file = zip.by_index_raw(i).map_err(problem)?;
        if new.is_none() && file.compressed_size() <= least {
            copy(&mut out, file, &entry.name).map_err(problem)?;
            continue;
        }
        let method = match packed < content.len() {
            true => CompressionMethod::Deflated,
            false => CompressionMethod::Stored,
        };
        let level = (method == CompressionMethod::Deflated).then_some(LEVEL);
        let options = file.options();
        let options = options.compression_method(method).compression_level(level);
        drop(file);
        out.start_file(name.as_str(), options).map_err(problem)?;
        out.write_all(content).map_err(|_| Reason::Damaged)?;
    }
    Ok(out.finish().map_err(problem)?.into_inner())
}

/// Copies a file as it is packed. A name that is in UTF-8 without saying so says it from now on,
/// as those of the files that are written again: programs would read them in two ways, and mix
/// the pages.
fn copy(
    out: &mut ZipWriter<Cursor<Vec<u8>>>,
    file: ZipFile<'_, impl Read>,
    name: &str,
) -> zip::result::ZipResult<()> {
    match name.is_ascii() {
        true => out.raw_copy_file(file),
        false => out.raw_copy_file_rename(file, name),
    }
}

/// What programs and systems leave in archives.
fn is_junk(name: &str) -> bool {
    let mut parts = name.trim_end_matches('/').split('/');
    let file = parts.next_back().unwrap_or(name);
    let names = [
        "itunesmetadata.plist",
        "itunesartwork",
        "thumbs.db",
        "ehthumbs.db",
        ".ds_store",
        "desktop.ini",
        "__macosx",
    ];
    names.contains(&file.to_ascii_lowercase().as_str())
        || file.starts_with("._")
        || parts.any(|folder| folder == "__MACOSX")
}

/// Another name for an image that becomes a PNG one.
fn png_name(name: &str, used: &mut HashSet<String>) -> String {
    let folder = name.rfind('/').map_or(0, |i| i + 1);
    let stem = match name[folder..].rfind('.') {
        Some(dot) if dot > 0 => &name[..folder + dot],
        _ => name,
    };
    let free = (0..).map(|i| match i {
        0 => format!("{stem}.png"),
        i => format!("{stem}-{i}.png"),
    });
    let mut free = free.filter(|name| !used.contains(&name.to_lowercase()));
    let name = free.next().expect("without end");
    used.insert(name.to_lowercase());
    name
}

// ----- Comics -----------------------------------------------------------

fn comic(zip: &mut Source, entries: &[Entry], log: &mut Log) -> Result<Plan, Reason> {
    let mut plan = Plan::default();
    let mut names: Vec<String> = Vec::new();
    // Other files could name the pages.
    let mut others = String::new();
    for (i, entry) in entries.iter().enumerate() {
        names.push(entry.name.clone());
        if is_junk(&entry.name) {
            log.add(
                Code::RemovedJunk,
                &entry.name,
                None,
                Some((entry.packed, 0)),
            );
            plan.changes.insert(i, Change::Remove);
            names[i].clear();
        } else if !entry.folder && !crate::comic::is_page(&entry.name) {
            let content = read(zip, i)?;
            // Another archive does not name the pages of this one.
            let starts: [&[u8]; 3] = [b"PK\x03\x04", b"Rar!\x1a\x07", b"7z\xbc\xaf\x27\x1c"];
            let is_archive = starts.iter().any(|start| content.starts_with(start));
            if images::kind(&content).is_none() && !is_archive {
                // What is not text takes up to three times more room once it is replaced.
                let content = String::from_utf8_lossy(&content);
                if others.len() + content.len() > epub::MAX_TEXTS {
                    return Err(Reason::TooLarge);
                }
                others.push_str(&content.to_lowercase());
            }
        }
    }
    let order = crate::comic::page_order(&names);
    let time = images::Time::start();
    let mut used = names.iter().map(|name| name.to_lowercase()).collect();
    for (i, entry) in entries.iter().enumerate() {
        if entry.folder || plan.changes.contains_key(&i) {
            continue;
        }
        let data = read(zip, i)?;
        if images::kind(&data).is_none() {
            continue;
        }
        let file = entry.name.rsplit('/').next().unwrap_or(&entry.name);
        let named = others.contains(&file.to_lowercase());
        match time.smaller(&data, entry.packed, !named) {
            images::Smaller::Same(content) => {
                let sizes = (entry.packed, images::packed(&content));
                log.add(Code::Compressed, &entry.name, None, Some(sizes));
                let name = entry.name.clone();
                plan.write_image(i, name, content)?;
            }
            images::Smaller::Png(content) => {
                let name = png_name(&entry.name, &mut used);
                // A page that was not shown may become one: those that were keep their
                // numbers, for the readers who stopped there.
                let old = std::mem::replace(&mut names[i], name.clone());
                if crate::comic::page_order(&names).starts_with(&order) {
                    let sizes = (entry.packed, images::packed(&content));
                    log.add(Code::Converted, &entry.name, Some(&name), Some(sizes));
                    plan.write_image(i, name, content)?;
                } else {
                    names[i] = old;
                    log.add(Code::ImageOrder, &entry.name, None, None);
                }
            }
            images::Smaller::No(code) => log.add(code, &entry.name, None, None),
        }
    }
    Ok(plan)
}
