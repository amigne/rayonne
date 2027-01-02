//! Reading comic archives (CBZ and CBR) page by page.
//!
//! Archives are untrusted. Nothing is ever unpacked under its own name: the names inside
//! an archive are only used to pick and sort images. A page that gives more than the archive
//! says is stopped, one that is too large for its reader is refused, and a large one is in a
//! temporary file rather than in memory.
//!
//! Those who read only have the parts of the archive that they need fetched from the
//! storage (see [`Partial`]), unless it can only be read whole.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::future::Future;
use std::io::{Cursor, ErrorKind, Read, Seek, SeekFrom, Write};
use std::ops::{Deref, Range};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use sqlx::PgPool;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::apart::{self, Task};
use crate::archive::{
    check_end_of_zip, damaged, encrypted, open_zip_from, read_error, too_large, too_many_files,
    zip_error, MAX_ENTRIES, MAX_UNPACKED_BYTES,
};
use crate::auth::share::{self, Who};
use crate::content::{Builder, Content};
use crate::error::AppError;
use crate::outlines;
use crate::partial::{Outline, Partial, Reader};
use crate::poppler::Input;
use crate::routes::edit::MAX_COVER_BYTES;
use crate::storage::EncryptedStore;

/// Largest page that is held in memory.
const MAX_IN_MEMORY: u64 = 16 << 20;
/// Pages above this size are taken out one at a time, for everybody.
const LARGE: u64 = 64 << 20;
/// Images are compressed already: a large page that packs this many times smaller was made to
/// fill the disk.
const MAX_RATIO: u64 = 50;
/// Memory a RAR decoder may use, mostly for its dictionary.
const MAX_DECODER_BYTES: u64 = 256 << 20;
/// To take a page out, on a slow computer and with those before it in a solid archive.
const MAX_TIME: Duration = Duration::from_secs(60);
/// Files of a solid archive, all together: a page can need all those before it.
const MAX_SOLID_BYTES: u64 = 1 << 30;
/// Names of all the files of a comic, which are sorted.
const MAX_NAMES_BYTES: usize = 4 << 20;
/// What is read of an archive to list its files, when only its parts are: the memory that this
/// takes comes from there. The end of a ZIP archive is read twice.
const MAX_LIST_BYTES: u64 = 34 << 20;
const COVER_MIB: u32 = (MAX_COVER_BYTES >> 20) as u32;
/// Pages, of all comics, that are taken out at the same time.
const MAX_AT_ONCE: usize = 4;
/// Same, for those of solid archives, which are fetched while they are unpacked.
const MAX_STREAMED: usize = 2;
/// Comics whose files are listed, and pages that are fetched, at the same time.
const MAX_FETCHED: usize = 16;
/// For the pages on their way to one person, in MiB: a slow client keeps them there, in memory or on
/// the disk. A larger page is not sent.
pub const MAX_SENT_MIB: u32 = 3 * PAGE_MIB;
/// What a page takes of it, while its size is not known. A larger one takes all of it.
const PAGE_MIB: u32 = 64;

/// What an archive is read from.
enum Source {
    Whole(Cursor<Bytes>),
    Parts(Reader),
}

impl From<Cursor<Bytes>> for Source {
    fn from(whole: Cursor<Bytes>) -> Self {
        Self::Whole(whole)
    }
}

impl Read for Source {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Whole(data) => data.read(buffer),
            Self::Parts(data) => data.read(buffer),
        }
    }
}

impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        match self {
            Self::Whole(data) => data.seek(to),
            Self::Parts(data) => data.seek(to),
        }
    }
}

/// A RAR archive whose reading fails once its time has passed: its decoder has no such limit.
struct Timed {
    data: Source,
    watch: Watch,
}

#[derive(Default)]
struct Watched {
    /// When the reading of the current entry must end. The time that the storage takes does
    /// not count.
    end: Option<Instant>,
    /// Reading stops at once: only the place where it starts is asked.
    is_asked: bool,
    place: Option<u64>,
}

type Watch = Arc<Mutex<Watched>>;

impl Read for Timed {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let mut watch = lock(&self.watch);
        if watch.is_asked {
            watch.place = Some(self.data.stream_position()?);
            return Err(ErrorKind::Unsupported.into());
        }
        let start = Instant::now();
        if watch.end.is_some_and(|end| start >= end) {
            return Err(ErrorKind::TimedOut.into());
        }
        let read = self.data.read(buffer);
        if let Some(end) = &mut watch.end {
            *end += start.elapsed();
        }
        read
    }
}

impl Seek for Timed {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.data.seek(to)
    }
}

enum Archive {
    /// With the whole file, for the entries that are read apart.
    Zip(Box<zip::ZipArchive<Source>>, Held),
    Rar(Box<rar_reader::Archive<Timed>>, Watch),
    /// The variants before RAR 5: nothing limits the memory and the time that their filters
    /// take, so that each entry is read apart. The list is only for a file read by its parts.
    OldRar(Option<Box<rar_reader::Archive<Timed>>>, Watch, Held),
}

/// Refuses an entry whose sizes are not those of an image.
fn check_size(packed: u64, size: u64) -> Result<(), AppError> {
    // Compressed data can be long and give nothing.
    let is_long = packed > size.saturating_add(size >> 6).saturating_add(1 << 20);
    let is_bomb = size > LARGE && size / MAX_RATIO > packed;
    match is_long || is_bomb || size > MAX_UNPACKED_BYTES {
        true => Err(too_large()),
        false => Ok(()),
    }
}

/// The file of an archive.
#[derive(Clone)]
enum Held {
    Whole(Content),
    Parts(Arc<Partial>),
}

impl Archive {
    /// Where the data of an entry is in the file, and its size once unpacked.
    fn place(&mut self, entry: usize) -> Result<(Range<u64>, u64), AppError> {
        let is_rar5 = matches!(self, Self::Rar(..));
        let (start, packed, size) = match self {
            Self::Zip(zip, _) => {
                let file = zip.by_index_raw(entry).map_err(zip_error)?;
                let start = file.data_start().ok_or_else(damaged)?;
                (start, file.compressed_size(), file.size())
            }
            Self::Rar(rar, watch) | Self::OldRar(Some(rar), watch, _) => {
                let is_solid = rar.is_solid();
                let file = rar.entries().get(entry).ok_or_else(damaged)?;
                let (packed, size) = (file.packed_size, file.size);
                // The next page goes on from the one before, unless something fails meanwhile. Its
                // place is not needed.
                if is_rar5 && is_solid {
                    check_size(packed, size)?;
                    return Ok((0..packed, size));
                }
                *lock(watch) = Watched {
                    is_asked: true,
                    ..Default::default()
                };
                // Fails before anything is unpacked.
                let read = rar.test(entry);
                let place = std::mem::take(&mut *lock(watch)).place;
                match (place, read) {
                    (Some(place), _) => (place, packed, size),
                    (None, Ok(())) => (0, 0, size),
                    (None, Err(e)) => return Err(rar_error(e)),
                }
            }
            // It is not fetched, and its size is only known where it is read.
            Self::OldRar(None, ..) => (0, 0, 0),
        };
        check_size(packed, size)?;
        Ok((start..start.saturating_add(packed), size))
    }
}

struct Page {
    /// Position of the entry in the archive.
    entry: usize,
    content_type: &'static str,
}

pub struct Comic {
    archive: Mutex<Archive>,
    /// Who waits for the archive must not hold a thread.
    turn: Arc<tokio::sync::Mutex<()>>,
    pages: Vec<Page>,
    /// Position of `ComicInfo.xml`, which describes the comic.
    info: Option<usize>,
    /// Size of the archive and of its list of files, which stay in memory while the comic is
    /// open.
    bytes: usize,
    /// The file, if only its parts are fetched.
    parts: Option<Arc<Partial>>,
    /// A page needs those before it.
    is_solid: bool,
}

fn rar_error(error: rar_reader::Error) -> AppError {
    use rar_reader::{Error, Unsupported};
    match error {
        Error::Unsupported(Unsupported::EncryptedData | Unsupported::EncryptedHeaders) => {
            encrypted()
        }
        Error::Unsupported(_) => unsupported("unsupported RAR variant"),
        Error::MissingVolume(_) | Error::NotFirstVolume => {
            AppError::Rejected("volumes", "RAR archive in several parts".to_string())
        }
        Error::Limit(_) => too_large(),
        Error::Io(e) if e.kind() == ErrorKind::TimedOut => too_large(),
        Error::Io(e) => read_error(e),
        Error::Output(e) => no_room(e),
        _ => damaged(),
    }
}

/// The temporary folder is full, which says nothing of the archive.
fn no_room(error: std::io::Error) -> AppError {
    AppError::Internal(format!("writing a page: {error}"))
}

fn unsupported(message: &str) -> AppError {
    AppError::Rejected("unsupported_archive", message.to_string())
}

impl Comic {
    /// Opens an archive. Its type comes from its content: many `.cbr` files are
    /// in fact ZIP archives, and the other way round.
    pub fn open(data: impl Into<Content>) -> Result<Self, AppError> {
        let data = data.into();
        let source = Cursor::new(Bytes::from(data.clone()));
        if data.starts_with(b"Rar!\x1a\x07") {
            let is_old = is_old(&data);
            let (rar, names, watch) = open_rar(source.into(), is_old).map_err(rar_refusal)?;
            Self::of_rar(rar, names, watch, is_old, Held::Whole(data))
        } else if data.starts_with(b"PK") {
            Self::of_zip(open_zip_from(source)?, Held::Whole(data))
        } else {
            Err(damaged())
        }
    }

    /// Opens a stored archive by its parts. Returns nothing for one that can only be read whole,
    /// or that is not as they usually are. The outline is for one that takes long to list.
    pub fn open_parts(
        store: &Arc<EncryptedStore>,
        key: &str,
        outline: Option<&Outline>,
    ) -> Result<Option<(Self, Option<Outline>)>, AppError> {
        let Some(parts) = Partial::open(store, key)? else {
            return Ok(None);
        };
        let parts = Arc::new(parts);
        // An outline that is not right is made again.
        let reader = Reader::new(parts.clone(), outline, MAX_LIST_BYTES)
            .or_else(|_| Reader::new(parts.clone(), None, MAX_LIST_BYTES));
        let mut reader = reader.map_err(read_error)?;
        let mut start = Vec::new();
        let first = reader.by_ref().take(8).read_to_end(&mut start);
        first.map_err(read_error)?;
        reader.rewind().map_err(read_error)?;
        let (held, listing) = (Held::Parts(parts), reader.listing());
        if start.starts_with(b"Rar!\x1a\x07") {
            let is_old = is_old(&start);
            let (rar, names, watch) = match open_rar(Source::Parts(reader), is_old) {
                Err(Refused::Rar(rar_reader::Error::Io(e))) if is_quota(&e) => return Ok(None),
                opened => opened.map_err(rar_refusal)?,
            };
            let made = listing.end().map_err(read_error)?;
            let comic = Self::of_rar(rar, names, watch, is_old, held)?;
            Ok(Some((comic, Some(made))))
        } else if start.starts_with(b"PK") {
            match check_end_of_zip(&mut reader) {
                Ok(true) => {}
                Ok(false) => return Ok(None),
                Err(e) => return Err(e),
            }
            let zip = match zip::ZipArchive::new(Source::Parts(reader)) {
                Err(zip::result::ZipError::Io(e)) if is_quota(&e) => return Ok(None),
                zip => zip.map_err(zip_error)?,
            };
            listing.end().map_err(read_error)?;
            if zip.len() > MAX_ENTRIES {
                return Err(too_many_files());
            }
            Ok(Some((Self::of_zip(zip, held)?, None)))
        } else {
            Err(damaged())
        }
    }

    fn of_rar(
        rar: rar_reader::Archive<Timed>,
        names: Vec<String>,
        watch: Watch,
        is_old: bool,
        held: Held,
    ) -> Result<Self, AppError> {
        // What the decoder keeps from one page to the next.
        let window = rar.entries().iter().map(|e| e.dictionary_size).max();
        let mut bytes = held.in_memory();
        bytes += window.unwrap_or(0).min(MAX_DECODER_BYTES) as usize;
        bytes += names.iter().map(|name| 512 + name.len()).sum::<usize>();
        let is_solid = rar.is_solid();
        let parts = held.parts();
        let archive = match is_old && !apart::is_here() {
            true => {
                let list = parts.is_some().then(|| Box::new(rar));
                Archive::OldRar(list, watch, held)
            }
            false => Archive::Rar(Box::new(rar), watch),
        };
        Self::new(archive, names, bytes, parts, is_solid)
    }

    fn of_zip(zip: zip::ZipArchive<Source>, held: Held) -> Result<Self, AppError> {
        let mut bytes = held.in_memory();
        // The smallest details of files take this many times more once read.
        let list = held.size().saturating_sub(zip.central_directory_start());
        bytes += 12 * list as usize;
        let names = zip
            .file_names()
            .map(|name| Ok(name.map_err(zip_error)?.into_owned()))
            .collect::<Result<_, AppError>>()?;
        let parts = held.parts();
        Self::new(
            Archive::Zip(Box::new(zip), held),
            names,
            bytes,
            parts,
            false,
        )
    }

    fn new(
        archive: Archive,
        names: Vec<String>,
        bytes: usize,
        parts: Option<Arc<Partial>>,
        is_solid: bool,
    ) -> Result<Self, AppError> {
        if names.iter().map(String::len).sum::<usize>() > MAX_NAMES_BYTES {
            return Err(too_large());
        }
        let info = names.iter().position(|name| {
            let file = name.rsplit(['/', '\\']).next();
            file.is_some_and(|file| file.eq_ignore_ascii_case("ComicInfo.xml"))
        });
        let images: Vec<Page> = page_order(&names)
            .into_iter()
            .filter_map(|entry| {
                let content_type = image_type(&names[entry])?;
                Some(Page {
                    entry,
                    content_type,
                })
            })
            .collect();
        if images.is_empty() {
            return Err(AppError::Rejected(
                "no_images",
                "no image in this archive".to_string(),
            ));
        }
        Ok(Self {
            archive: Mutex::new(archive),
            turn: Arc::default(),
            pages: images,
            info,
            bytes,
            parts,
            is_solid,
        })
    }

    /// Room that it takes on the disk, which grows while it is read by its parts.
    fn on_disk(&self) -> u64 {
        self.parts.as_ref().map_or(0, |parts| parts.on_disk())
    }

    /// Fetches what a page needs from the storage, before it is taken out: this can be slow, and
    /// takes little memory. Those of a solid archive are fetched while they are unpacked.
    /// Returns the size of the page.
    fn fetch(&self, number: usize) -> Result<u64, AppError> {
        let Some(page) = self.pages.get(number) else {
            return Ok(0);
        };
        let (place, size) = lock(&self.archive).place(page.entry)?;
        // Nothing is fetched of what will not be sent.
        room_of_page(size)?;
        if let (Some(parts), false) = (&self.parts, self.is_solid) {
            parts.fetch(place).map_err(read_error)?;
        }
        Ok(size)
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Content type and content of a page, counted from 0.
    pub fn page(&self, number: usize) -> Result<(&'static str, Content), AppError> {
        let page = self
            .pages
            .get(number)
            .ok_or_else(|| AppError::rejected("page_not_found", "no such page"))?;
        Ok((page.content_type, self.entry(page.entry)?))
    }

    /// Content of `ComicInfo.xml`, if there is one that can be read.
    pub fn info(&self) -> Option<Content> {
        let info = self.entry(self.info?).ok()?;
        (info.len() as u64 <= LARGE).then_some(info)
    }

    fn entry(&self, entry: usize) -> Result<Content, AppError> {
        use zip::CompressionMethod::{Deflated, Stored};
        let mut archive = lock(&self.archive);
        let apart = match &mut *archive {
            Archive::OldRar(_, _, held) => Some(held.clone()),
            // The other ways can need as much memory as those of RAR archives.
            Archive::Zip(zip, held) if !apart::is_here() => {
                let file = zip.by_index_raw(entry).map_err(zip_error)?;
                let is_usual = matches!(file.compression(), Stored | Deflated);
                (!is_usual).then(|| held.clone())
            }
            _ => None,
        };
        let Some(held) = apart else {
            drop(archive);
            return self.entry_here(entry);
        };
        // Usually there already: the other process has nothing else than the file.
        if let Held::Parts(parts) = &held {
            let (place, _) = archive.place(entry)?;
            parts.fetch(place).map_err(read_error)?;
        }
        // Nothing is written to the file while the other process reads it: `archive` is held.
        let file = match &held {
            Held::Whole(data) => data.into(),
            Held::Parts(parts) => Input::File(parts.file()),
        };
        // This runs where threads can wait.
        tokio::runtime::Handle::try_current()
            .map_err(|e| AppError::Internal(e.to_string()))?
            .block_on(apart::entry(entry, file, MAX_IN_MEMORY))
    }

    /// Reads an entry in this process.
    pub fn entry_here(&self, entry: usize) -> Result<Content, AppError> {
        let end = Instant::now() + MAX_TIME;
        let mut content;
        match &mut *lock(&self.archive) {
            Archive::Zip(zip, _) => {
                let mut file = zip.by_index(entry).map_err(zip_error)?;
                let size = file.size();
                check_size(file.compressed_size(), size)?;
                content = Builder::with_memory(size, MAX_IN_MEMORY);
                let (mut block, mut given) = (vec![0; 128 * 1024], 0);
                loop {
                    let read = file.read(&mut block).map_err(read_error)?;
                    if read == 0 {
                        break;
                    }
                    // The declared size may be a lie: limit what is actually read.
                    given += read as u64;
                    if given > size || Instant::now() > end {
                        return Err(too_large());
                    }
                    content.write_all(&block[..read]).map_err(no_room)?;
                }
            }
            Archive::Rar(rar, watch) => {
                let file = rar.entries().get(entry).ok_or_else(damaged)?;
                content = Builder::with_memory(file.size, MAX_IN_MEMORY);
                lock(watch).end = Some(end);
                rar.extract(entry, &mut content).map_err(rar_error)?;
            }
            Archive::OldRar(..) => return Err(damaged()),
        }
        content.finish().map_err(no_room)
    }
}

impl Held {
    fn parts(&self) -> Option<Arc<Partial>> {
        match self {
            Self::Whole(_) => None,
            Self::Parts(parts) => Some(parts.clone()),
        }
    }

    fn size(&self) -> u64 {
        match self {
            Self::Whole(data) => data.len() as u64,
            Self::Parts(parts) => parts.len(),
        }
    }

    /// Large files are not there either, but the memory of the system has them while it can.
    fn in_memory(&self) -> usize {
        match self {
            Self::Whole(data) => data.len(),
            Self::Parts(_) => 0,
        }
    }
}

/// More than what a list may take was read.
fn is_quota(error: &std::io::Error) -> bool {
    error.kind() == ErrorKind::QuotaExceeded
}

/// Whether an archive is older than RAR 5. What each of its files says of its version is not
/// what chooses how it is read.
fn is_old(data: &[u8]) -> bool {
    data.starts_with(b"Rar!\x1a\x07\0")
}

/// Why a RAR archive is not opened.
enum Refused {
    Rar(rar_reader::Error),
    App(AppError),
}

impl From<AppError> for Refused {
    fn from(error: AppError) -> Self {
        Self::App(error)
    }
}

fn rar_refusal(refused: Refused) -> AppError {
    match refused {
        Refused::Rar(error) => rar_error(error),
        Refused::App(error) => error,
    }
}

type OpenRar = (rar_reader::Archive<Timed>, Vec<String>, Watch);

fn open_rar(data: Source, is_old: bool) -> Result<OpenRar, Refused> {
    let mut limits = rar_reader::Limits::default();
    limits.max_entry_size = MAX_UNPACKED_BYTES;
    limits.ratio_floor = LARGE;
    limits.max_ratio = MAX_RATIO;
    limits.max_memory = MAX_DECODER_BYTES;
    limits.max_entries = MAX_ENTRIES as u32;
    // It counts all the pages read since the comic was opened, again and again.
    limits.max_total_size = u64::MAX;
    let watch = Watch::default();
    let source = Timed {
        data,
        watch: watch.clone(),
    };
    let rar = rar_reader::Archive::with_limits(source, limits).map_err(Refused::Rar)?;
    let texts = rar.entries().iter().map(|e| {
        use rar_reader::EntryKind::{FileCopy, Hardlink, Junction, Symlink};
        let target = match &e.kind {
            Symlink { target, .. }
            | Hardlink { target }
            | Junction { target }
            | FileCopy { target } => target.len(),
            _ => 0,
        };
        e.name.len() + e.raw_name.len() + target
    });
    if texts.sum::<usize>() > 2 * MAX_NAMES_BYTES {
        return Err(too_large().into());
    }
    let names = rar
        .entries()
        .iter()
        .map(|e| {
            if e.is_file() {
                e.name.clone()
            } else {
                String::new()
            }
        })
        .collect();
    let max = match rar.is_solid() {
        true => MAX_SOLID_BYTES,
        false => MAX_UNPACKED_BYTES,
    };
    if rar
        .entries()
        .iter()
        .map(|e| e.size)
        .fold(0, u64::saturating_add)
        > max
    {
        return Err(too_large().into());
    }
    // Say so now rather than on the first page that needs it.
    if rar.entries().iter().any(|e| e.is_file() && e.encrypted) {
        return Err(encrypted().into());
    }
    // Only compressed files depend on the ones before them.
    let solid = |e: &rar_reader::Entry| {
        e.is_file() && e.solid && is_old && e.method != rar_reader::Method::Store
    };
    if rar.entries().iter().any(solid) {
        return Err(unsupported("unsupported solid RAR 4 archive").into());
    }
    Ok((rar, names, watch))
}

/// Whether a file of an archive is shown as a page.
pub fn is_page(name: &str) -> bool {
    image_type(name).is_some()
}

/// Positions of the pages among the files of an archive, in the order of reading.
pub fn page_order(names: &[String]) -> Vec<usize> {
    let pages = (0..names.len()).filter(|i| is_page(&names[*i]));
    // Once for all: names are compared many times.
    let mut pages: Vec<(usize, String)> = pages.map(|i| (i, names[i].to_lowercase())).collect();
    pages.sort_by(|(i, a), (j, b)| natural_order(a, b).then_with(|| names[*i].cmp(&names[*j])));
    pages.into_iter().map(|(i, _)| i).collect()
}

/// Content type of an image a browser can show, or `None` for anything else,
/// including the hidden files macOS adds to archives.
fn image_type(name: &str) -> Option<&'static str> {
    let mut parts = name.rsplit(['/', '\\']);
    let file = parts.next()?;
    if file.starts_with('.') || parts.any(|folder| folder == "__MACOSX") {
        return None;
    }
    match file.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "avif" => Some("image/avif"),
        _ => None,
    }
}

/// Compares names in small letters, folder by folder, with numbers by value: `page2` comes
/// before `page10`.
fn natural_order(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (a.split(['/', '\\']), b.split(['/', '\\']));
    loop {
        match (left.next(), right.next()) {
            (Some(x), Some(y)) => match compare_names(x, y) {
                Ordering::Equal => {}
                order => return order,
            },
            (x, y) => return x.is_some().cmp(&y.is_some()),
        }
    }
}

fn compare_names(mut a: &str, mut b: &str) -> Ordering {
    while let (Some(x), Some(y)) = (a.chars().next(), b.chars().next()) {
        let order = if x.is_ascii_digit() && y.is_ascii_digit() {
            let (m, n) = (take_number(&mut a), take_number(&mut b));
            m.len().cmp(&n.len()).then_with(|| m.cmp(n))
        } else {
            a = &a[x.len_utf8()..];
            b = &b[y.len_utf8()..];
            x.cmp(&y)
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

/// Removes the leading digits of a text and returns them without leading zeros.
fn take_number<'a>(text: &mut &'a str) -> &'a str {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (digits, rest) = text.split_at(end);
    *text = rest;
    digits.trim_start_matches('0')
}

/// A panic in a decoder must not lock everyone out of the comic.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Comics that are kept, whatever their size.
const MAX_KEPT: usize = 100;

/// Comics being read, so that turning a page does not fetch and decrypt the
/// whole file again. They are held in memory only, and dropped when idle.
pub struct ComicCache {
    open: Mutex<Vec<Cached>>,
    /// Where the outlines of comics are.
    pool: Option<PgPool>,
    /// One file is loaded whole at a time: this bounds memory.
    loading: tokio::sync::Mutex<()>,
    /// Those being opened: several people can ask for the same one, which is opened once.
    opening: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Each person only has one comic that loads, or waits for its turn, and so do their programs.
    loads: Mutex<HashMap<Who, Arc<Semaphore>>>,
    /// Each person only has one page that is unpacked.
    unpacking: Mutex<HashMap<Who, Arc<Semaphore>>>,
    /// Room for the pages on their way to each person.
    rooms: Mutex<HashMap<Who, Arc<Semaphore>>>,
    budget: usize,
    /// Same, for what was fetched, on the disk.
    disk_budget: u64,
    idle: Duration,
    cleaning: std::sync::Once,
}

struct Cached {
    object_key: String,
    comic: Arc<Comic>,
    last_used: Instant,
}

impl Default for ComicCache {
    fn default() -> Self {
        Self::new(256 << 20, Duration::from_secs(600))
    }
}

impl ComicCache {
    /// With the outlines that this database keeps.
    pub fn with(pool: PgPool) -> Self {
        Self {
            pool: Some(pool),
            ..Self::default()
        }
    }

    fn new(budget: usize, idle: Duration) -> Self {
        Self {
            open: Mutex::default(),
            pool: None,
            opening: Mutex::default(),
            disk_budget: 1 << 30,
            loading: tokio::sync::Mutex::default(),
            loads: Mutex::default(),
            unpacking: Mutex::default(),
            rooms: Mutex::default(),
            budget,
            idle,
            cleaning: std::sync::Once::new(),
        }
    }

    pub async fn get(
        self: &Arc<Self>,
        person: Who,
        store: &Arc<EncryptedStore>,
        object_key: &str,
    ) -> Result<Arc<Comic>, AppError> {
        self.cleaning.call_once(|| self.clean());
        match self.find(object_key) {
            Some(comic) => Ok(comic),
            None => self.load_for(person, store, object_key).await,
        }
    }

    /// Drops those that nobody reads any more, as long as the cache is there.
    fn clean(self: &Arc<Self>) {
        let (cache, idle) = (Arc::downgrade(self), self.idle);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(idle / 10).await;
                let Some(cache) = cache.upgrade() else {
                    return;
                };
                lock(&cache.open).retain(|c| c.last_used.elapsed() < idle);
            }
        });
    }

    async fn load_for(
        self: &Arc<Self>,
        person: Who,
        store: &Arc<EncryptedStore>,
        object_key: &str,
    ) -> Result<Arc<Comic>, AppError> {
        // Those who leave while they wait here ask for nothing more.
        let place = place(&self.loads, person, 1, 1).await?;
        // Several pages of a comic are asked for at once: the first one loaded it.
        if let Some(comic) = self.find(object_key) {
            return Ok(comic);
        }
        let (cache, store, key) = (self.clone(), store.clone(), object_key.to_string());
        // Goes on when the client leaves: what was started cannot be stopped, and the next
        // one must wait for it.
        let load = tokio::spawn(async move {
            let _place = place;
            cache.load(store, key).await
        });
        load.await.map_err(|e| AppError::Internal(e.to_string()))?
    }

    async fn load(&self, store: Arc<EncryptedStore>, key: String) -> Result<Arc<Comic>, AppError> {
        static PLACES: Semaphore = Semaphore::const_new(MAX_FETCHED);
        let turn = {
            let mut opening = lock(&self.opening);
            opening.retain(|_, turn| Arc::strong_count(turn) > 1);
            opening.entry(key.clone()).or_default().clone()
        };
        let _turn = turn.lock().await;
        if let Some(comic) = self.find(&key) {
            return Ok(comic);
        }
        let place = PLACES.acquire().await.map_err(anyhow::Error::from)?;
        let outline = match &self.pool {
            Some(pool) => outlines::find(pool, &store, &key)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(error = %format!("{e:#}"), "the list of a comic cannot be used");
                    None
                }),
            None => None,
        };
        let (from, object, is_known) = (store.clone(), key.clone(), outline.is_some());
        let opened = blocking(move || Comic::open_parts(&from, &object, outline.as_ref()));
        let opened = opened.await?;
        drop(place);
        if let Some((comic, outline)) = opened {
            if let (Some(pool), Some(outline), false) = (&self.pool, outline, is_known) {
                if let Err(e) = outlines::keep(pool, &store, &key, &outline).await {
                    tracing::warn!(error = %format!("{e:#}"), "the list of a comic is not kept");
                }
            }
            return Ok(self.insert(&key, Arc::new(comic)));
        }
        let _guard = self.loading.lock().await;
        let object = key.clone();
        let file = blocking(move || Ok(store.whole(&object)?)).await?;
        // Nothing limits the memory that the list of a RAR archive takes while it is read:
        // this one only opens those that could be opened apart.
        apart::read(Task::Count, &file).await?;
        let comic = blocking(move || Comic::open(file)).await?;
        Ok(self.insert(&key, Arc::new(comic)))
    }

    /// Content type and content of a page of `comic`, for someone who reads it.
    pub async fn page(
        self: &Arc<Self>,
        person: Who,
        comic: impl Future<Output = Result<Arc<Comic>, AppError>>,
        number: usize,
    ) -> Result<(&'static str, Sent), AppError> {
        static PLACES: Semaphore = Semaphore::const_new(MAX_AT_ONCE);
        static PLACES_STREAMED: Semaphore = Semaphore::const_new(MAX_STREAMED);
        static PLACES_LARGE: Semaphore = Semaphore::const_new(1);
        static FETCHES: Semaphore = Semaphore::const_new(MAX_FETCHED);
        // Those who leave while they wait give their place back. What is started goes on.
        // First, so that nobody waits with a whole comic in memory.
        let mut room = self.room(person, PAGE_MIB).await?;
        let mut comic = comic.await?;
        let mut turn = comic.turn.clone().lock_owned().await;
        // A slow storage does not hold the few places of those who unpack.
        let fetch = FETCHES.acquire().await.map_err(anyhow::Error::from)?;
        let (cache, fetched) = (self.clone(), comic.clone());
        let (held, size) = blocking(move || {
            let _held = fetch;
            let size = fetched.fetch(number);
            // Here, for those who leave, and for the pages that are not sent.
            cache.keep(&fetched);
            cache.trim();
            Ok((turn, size?))
        })
        .await?;
        turn = held;
        let wanted = room_of_page(size)?;
        if wanted > PAGE_MIB {
            // The others read this comic meanwhile, and this person has no other page on its way.
            // The comic stays in the cache, or not: what waits here is not counted.
            let waiting = Arc::downgrade(&comic);
            drop((turn, room, comic));
            room = self.room(person, wanted).await?;
            comic = waiting.upgrade().ok_or(AppError::TooFast(5))?;
            turn = comic.turn.clone().lock_owned().await;
        }
        let places = match comic.parts.is_some() && comic.is_solid {
            true => &PLACES_STREAMED,
            // It takes long, and room on the disk: the others go on meanwhile.
            false if size > LARGE => &PLACES_LARGE,
            false => &PLACES,
        };
        // With several comics at once, someone would take the places of all.
        let own = self::place(&self.unpacking, person, 1, 1).await?;
        let place = places.acquire().await.map_err(anyhow::Error::from)?;
        let cache = self.clone();
        let ((content_type, content), room) = blocking(move || {
            let _held = (turn, own, place);
            let page = comic.page(number);
            // Those of solid archives are fetched there, which can be long.
            cache.keep(&comic);
            cache.trim();
            Ok((page?, room))
        })
        .await?;
        Ok((content_type, Sent::page(content, room)?))
    }

    /// The cover of a book, for someone who looks at it.
    pub async fn cover(
        &self,
        person: Who,
        load: impl FnOnce() -> Result<Vec<u8>, AppError> + Send + 'static,
    ) -> Result<Sent, AppError> {
        let room = self.room(person, COVER_MIB).await?;
        // It goes on for those who leave: its room too.
        let (cover, room) = blocking(move || Ok((load()?, room))).await?;
        Ok(Sent::keep(cover, room))
    }

    /// Room for a list with this many bytes of texts, of which a few copies are needed.
    pub async fn list_room(
        &self,
        person: Who,
        bytes: i64,
    ) -> Result<OwnedSemaphorePermit, AppError> {
        let mib = (bytes.max(0) >> 18) + 1;
        self.room(person, mib.min(MAX_SENT_MIB as i64) as u32).await
    }

    async fn room(&self, person: Who, mib: u32) -> Result<OwnedSemaphorePermit, AppError> {
        place(&self.rooms, person, MAX_SENT_MIB, mib).await
    }

    fn find(&self, object_key: &str) -> Option<Arc<Comic>> {
        let mut open = lock(&self.open);
        let cached = open.iter_mut().find(|c| c.object_key == object_key)?;
        cached.last_used = Instant::now();
        Some(cached.comic.clone())
    }

    /// This comic was just used: others can have been while its page was fetched.
    fn keep(&self, comic: &Arc<Comic>) {
        let mut open = lock(&self.open);
        if let Some(cached) = open.iter_mut().find(|c| Arc::ptr_eq(&c.comic, comic)) {
            cached.last_used = Instant::now();
        }
    }

    /// Adds a comic and drops the least recently used ones that exceed the
    /// budget. The new one always stays, whatever its size.
    fn insert(&self, object_key: &str, comic: Arc<Comic>) -> Arc<Comic> {
        lock(&self.open).push(Cached {
            object_key: object_key.to_string(),
            comic: comic.clone(),
            last_used: Instant::now(),
        });
        self.trim();
        comic
    }

    /// Drops the least recently used comics beyond the budgets. What was fetched of the others
    /// grows while they are read.
    fn trim(&self) {
        let mut open = lock(&self.open);
        open.sort_by_key(|c| std::cmp::Reverse(c.last_used));
        // Each one can have a file open.
        open.truncate(MAX_KEPT);
        let (mut memory, mut disk, mut is_first) = (0, 0, true);
        open.retain(|c| {
            memory += c.comic.bytes;
            disk += c.comic.on_disk();
            let fits = memory <= self.budget && disk <= self.disk_budget;
            std::mem::take(&mut is_first) || fits
        });
    }
}

/// Room for a page of this size, in MiB.
fn room_of_page(size: u64) -> Result<u32, AppError> {
    match size {
        ..=LARGE => Ok(PAGE_MIB),
        _ if size <= u64::from(MAX_SENT_MIB) << 20 => Ok(MAX_SENT_MIB),
        _ => Err(page_too_large()),
    }
}

fn page_too_large() -> AppError {
    AppError::rejected("page_too_large", "this page is too large")
}

/// How long someone waits for their other requests.
const PATIENCE: Duration = Duration::from_secs(60);

/// Takes `wanted` of the `all` places that each person has.
async fn place(
    places: &Mutex<HashMap<Who, Arc<Semaphore>>>,
    person: Who,
    all: u32,
    wanted: u32,
) -> Result<OwnedSemaphorePermit, AppError> {
    let place = {
        let mut places = lock(places);
        // Those that nobody uses.
        places.retain(|id, place| *id == person || Arc::strong_count(place) > 1);
        let new = || Arc::new(Semaphore::new(all as usize));
        places.entry(person).or_insert_with(new).clone()
    };
    // What takes the others can be stuck, such as with a client that reads nothing.
    let place = tokio::time::timeout(PATIENCE, place.acquire_many_owned(wanted)).await;
    let place = place.map_err(|_| AppError::TooFast(5))?;
    Ok(place.map_err(anyhow::Error::from)?)
}

/// A page that is kept until it is sent.
pub struct Sent {
    content: Content,
    room: OwnedSemaphorePermit,
}

impl Sent {
    /// `room` was for the largest content: gives back what is not used.
    pub fn keep(content: impl Into<Content>, mut room: OwnedSemaphorePermit) -> Self {
        let content = content.into();
        let used = (content.len() >> 20) + 1;
        drop(room.split(room.num_permits().saturating_sub(used)));
        Self { content, room }
    }

    /// The size of some pages was not known when `room` was taken, or was a lie.
    fn page(content: Content, room: OwnedSemaphorePermit) -> Result<Self, AppError> {
        match content.len() > room.num_permits() << 20 {
            true => Err(page_too_large()),
            false => Ok(Self::keep(content, room)),
        }
    }

    /// The body of an answer.
    pub fn body(self) -> Body {
        share::sent(self.content, self.room)
    }
}

impl Deref for Sent {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.content
    }
}

/// A list in JSON, which keeps its room until it is sent.
pub fn list(content: impl Serialize, room: OwnedSemaphorePermit) -> Result<Response, AppError> {
    let content = serde_json::to_vec(&content).map_err(anyhow::Error::from)?;
    let json = [(header::CONTENT_TYPE, "application/json")];
    Ok((json, Sent::keep(content, room).body()).into_response())
}

/// Runs file access or decompression away from the threads that serve requests.
pub async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::test_support::{old_rar, rar, zip, Counted, Counts, COUNTED_KEY};

    fn message<T>(result: Result<T, AppError>) -> String {
        match result {
            Err(AppError::Rejected(_, message)) => message,
            Err(other) => panic!("{other:?}"),
            Ok(_) => panic!("accepted"),
        }
    }

    #[test]
    fn a_page_of_a_rar_archive_has_a_time_limit() {
        let data = Cursor::new(Bytes::from(rar(&[("1.jpg", b"page")])));
        let Ok((mut archive, _, watch)) = open_rar(data.into(), false) else {
            panic!("refused");
        };
        lock(&watch).end = Some(Instant::now());
        let late = archive.extract_to_vec(0).map_err(rar_error);
        assert!(matches!(late, Err(AppError::Rejected("archive_limits", _))));
        lock(&watch).end = Some(Instant::now() + MAX_TIME);
        assert_eq!(archive.extract_to_vec(0).unwrap(), b"page");
    }

    #[test]
    fn the_age_of_an_archive_is_that_of_its_signature() {
        assert!(is_old(b"Rar!\x1a\x07\0..."));
        assert!(!is_old(&crate::test_support::rar(&[("1.jpg", b"page")])));
    }

    #[test]
    fn pages_are_sorted_and_other_files_ignored() {
        let files: &[(&str, &[u8])] = &[
            ("ch10/1.png", b"5"),
            ("ch2/page10.JPG", b"4"),
            ("ch2/page2.jpg", b"3"),
            ("ch2/page002.jpg", b"2"),
            ("__MACOSX/ch2/page1.jpg", b"no"),
            ("ch2/._page1.jpg", b"no"),
            ("ComicInfo.xml", b"no"),
            ("../../cover.webp", b"1"),
        ];
        for data in [zip(files), rar(files)] {
            let comic = Comic::open(data).unwrap();
            let pages: Vec<_> = (0..comic.page_count())
                .map(|n| comic.page(n).unwrap())
                .map(|(kind, page)| (kind, page.to_vec()))
                .collect();
            assert_eq!(
                pages,
                [
                    ("image/webp", b"1".to_vec()),
                    ("image/jpeg", b"2".to_vec()),
                    ("image/jpeg", b"3".to_vec()),
                    ("image/jpeg", b"4".to_vec()),
                    ("image/png", b"5".to_vec()),
                ]
            );
            assert_eq!(message(comic.page(5)), "no such page");
        }
    }

    /// Which becomes eight times smaller.
    fn repeated(size: usize) -> Vec<u8> {
        let noise = noise(size / 8, 9);
        noise.chunks(1024).flat_map(|c| c.repeat(8)).collect()
    }

    /// Bytes that nothing makes smaller.
    fn noise(size: usize, seed: u64) -> Vec<u8> {
        let mut state = seed * 2 + 1;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        };
        (0..size).map(|_| next()).collect()
    }

    fn stored(archive: &[u8]) -> (Counts, Arc<EncryptedStore>) {
        let (counts, store) = Counted::store();
        store.store_as(COUNTED_KEY, archive).unwrap();
        (counts, store)
    }

    #[test]
    fn a_large_comic_is_read_by_its_parts() {
        const PAGE: usize = 1 << 20;
        let pages: Vec<Vec<u8>> = (0..12).map(|i| noise(PAGE, i)).collect();
        let names: Vec<String> = (0..12).map(|i| format!("page{i}.jpg")).collect();
        let files: Vec<(&str, &[u8])> = names
            .iter()
            .zip(&pages)
            .map(|(name, page)| (&name[..], &page[..]))
            .collect();
        for (data, requests) in [(zip(&files), 3), (rar(&files), 14), (old_rar(&files), 14)] {
            let (counts, store) = stored(&data);
            let open = |outline: Option<&Outline>| {
                Comic::open_parts(&store, COUNTED_KEY, outline)
                    .unwrap()
                    .unwrap()
            };
            let (comic, outline) = open(None);
            let (asked, bytes) = counts.take();
            assert!(asked <= requests, "{asked}");
            assert!(bytes < 15 << 16, "{bytes}");
            assert_eq!(comic.page_count(), 12);
            // One page takes what it needs, whatever its place.
            for number in [9, 3] {
                comic.fetch(number).unwrap();
                let (asked, bytes) = counts.take();
                assert!(asked <= 3, "{asked}");
                assert!(bytes < PAGE as u64 + (8 << 16), "{bytes}");
                assert!(comic.page(number).unwrap().1[..] == pages[number]);
                assert_eq!(counts.take(), (0, 0));
            }
            assert!(comic.on_disk() < 3 * PAGE as u64);
            let whole = Comic::open(data.clone()).unwrap();
            for number in 0..12 {
                let (page, same) = (comic.page(number).unwrap(), whole.page(number).unwrap());
                assert!(page.0 == same.0 && page.1[..] == same.1[..]);
            }
            // The list of a RAR archive is then known: only the header of the object is read.
            if let Some(outline) = outline {
                counts.take();
                let (comic, _) = open(Some(&outline));
                assert_eq!(counts.take().0, 1);
                assert!(comic.page(11).unwrap().1[..] == pages[11]);
                // One that is not right changes nothing.
                let wrong = Outline {
                    len: outline.len + 1,
                    ..outline
                };
                assert_eq!(open(Some(&wrong)).0.page_count(), 12);
            } else {
                assert!(data.starts_with(b"PK"));
            }
        }
    }

    /// Programs that write an archive in one go put the size of each file after it.
    #[tokio::test(flavor = "multi_thread")]
    async fn sizes_that_come_after_a_page_are_not_needed() {
        use std::io::Write;
        use zip::CompressionMethod::{Bzip2, Deflated, Stored};
        const BLOCK: usize = crate::sealed::CHUNK_LEN;
        let pages = [noise(2 * BLOCK, 1), noise(3 * BLOCK, 2)];
        for method in [Stored, Deflated, Bzip2] {
            let make = |padding: usize| {
                let options = zip::write::SimpleFileOptions::default();
                let mut zip = zip::ZipWriter::new_stream(Vec::new());
                let padding = vec![b'a'; padding];
                for (name, method, content) in [
                    ("a.txt", Stored, &padding),
                    ("1.jpg", method, &pages[0]),
                    ("2.jpg", method, &pages[1]),
                ] {
                    let options = options.compression_method(method);
                    zip.start_file(name, options).unwrap();
                    zip.write_all(content).unwrap();
                }
                zip.finish().unwrap().into_inner()
            };
            let end = {
                let mut zip = zip::ZipArchive::new(Cursor::new(make(0))).unwrap();
                let page = zip.by_index_raw(1).unwrap();
                (page.data_start().unwrap() + page.compressed_size()) as usize
            };
            // What follows the page is in the same block, in the next one, or in both.
            for before in [0, 1, 8, 15, 40] {
                let data = make(8 * BLOCK - before - end);
                let (_, store) = stored(&data);
                let pages = pages.clone();
                let read = move || {
                    let opened = Comic::open_parts(&store, COUNTED_KEY, None).unwrap();
                    let (comic, _) = opened.unwrap();
                    for (number, page) in pages.iter().enumerate() {
                        comic.fetch(number).unwrap();
                        let read = comic.page(number);
                        let read = read.unwrap_or_else(|e| panic!("{method} {before}: {e:?}"));
                        assert!(read.1[..] == page[..], "{method} {before}");
                    }
                };
                tokio::task::spawn_blocking(read).await.unwrap();
            }
        }
    }

    #[test]
    fn archives_are_refused_by_their_parts_as_whole() {
        let pages: &[(&str, &[u8])] = &[("1.jpg", b"first page"), ("2.jpg", b"second page")];
        let cut = |data: Vec<u8>| data[..data.len() / 2].to_vec();
        let mut early = zip(pages);
        early.splice(0..0, *b"PK before");
        for data in [
            b"hello".to_vec(),
            zip(&[("a.txt", b"x")]),
            rar(&[("a.txt", b"x")]),
            cut(zip(pages)),
            cut(rar(pages)),
            early,
        ] {
            let (_, store) = stored(&data);
            // Nothing is known of an unusual one before it is read whole.
            let parts = match Comic::open_parts(&store, COUNTED_KEY, None) {
                Ok(None) => Comic::open(data.clone()),
                parts => parts.map(|parts| parts.unwrap().0),
            };
            let pages = |comic: Result<Comic, AppError>| {
                let comic = comic.map_err(|e| format!("{e:?}"))?;
                Ok::<_, String>(
                    (0..comic.page_count())
                        .map(|n| comic.page(n).ok().map(|(kind, page)| (kind, page.to_vec())))
                        .collect(),
                )
            };
            let (parts, whole): (Result<Vec<_>, _>, Result<Vec<_>, _>) =
                (pages(parts), pages(Comic::open(data)));
            assert_eq!(parts, whole);
        }
        // Encrypted in one piece: it can only be read whole.
        let (_, store) = Counted::store();
        let backend = Counted::backend().1;
        let object = crate::storage::encrypt_value(&[7; 32], &zip(pages)).unwrap();
        backend.put(COUNTED_KEY, &mut &object[..]).unwrap();
        drop(store);
        let store = Arc::new(EncryptedStore::new(backend, [7; 32], None));
        let parts = Comic::open_parts(&store, COUNTED_KEY, None);
        assert!(parts.unwrap().is_none());
    }

    #[test]
    fn a_failure_of_the_storage_says_nothing_of_the_archive() {
        let page = noise(3 << 20, 1);
        for data in [
            zip(&[("1.jpg", &page), ("2.jpg", b"x")]),
            rar(&[("1.jpg", &page), ("2.jpg", b"x")]),
        ] {
            let (_, store) = stored(&data);
            let opened = Comic::open_parts(&store, COUNTED_KEY, None).unwrap();
            let (comic, _) = opened.unwrap();
            store.delete(COUNTED_KEY).unwrap();
            assert!(matches!(comic.fetch(0), Err(AppError::Internal(_))));
            assert!(matches!(comic.page(0), Err(AppError::Internal(_))));
        }
    }

    #[tokio::test]
    async fn a_comic_that_loads_whole_does_not_hold_up_the_others() {
        let (_, store) = stored(&zip(&[("1.jpg", b"page")]));
        let cache = Arc::new(ComicCache::default());
        let _whole = cache.loading.lock().await;
        let opened = cache.get((Uuid::new_v4(), false), &store, COUNTED_KEY);
        let opened = tokio::time::timeout(Duration::from_secs(10), opened).await;
        let comic = std::future::ready(opened.unwrap());
        let page = cache.page((Uuid::new_v4(), false), comic, 0).await.unwrap();
        assert_eq!(&page.1[..], b"page");
    }

    #[test]
    fn what_was_fetched_has_a_budget_too() {
        let mut cache = ComicCache::new(1 << 30, Duration::from_secs(600));
        cache.disk_budget = 3 << 20;
        for key in ["a", "b"] {
            let (_, store) = stored(&zip(&[("1.jpg", &noise(2 << 20, 3))]));
            let opened = Comic::open_parts(&store, COUNTED_KEY, None).unwrap();
            let comic = cache.insert(key, Arc::new(opened.unwrap().0));
            assert_eq!(lock(&cache.open).len(), if key == "a" { 1 } else { 2 });
            comic.fetch(0).unwrap();
        }
        cache.trim();
        assert!(cache.find("a").is_none() && cache.find("b").is_some());
    }

    #[test]
    fn a_solid_archive_goes_on_from_page_to_page() {
        let files: [(&str, &[u8]); 2] = [("1.jpg", b"first"), ("2.jpg", b"second")];
        for is_solid in [false, true] {
            let comic = Comic::open(crate::test_support::rar_with(&files, is_solid)).unwrap();
            assert_eq!(comic.is_solid, is_solid);
            // Nothing is asked of the decoder, which would forget what it has.
            let (place, size) = lock(&comic.archive).place(1).unwrap();
            assert_eq!((place.start == 0, size), (is_solid, 6));
            for (number, (_, content)) in files.iter().enumerate() {
                assert_eq!(comic.fetch(number).unwrap(), content.len() as u64);
                assert_eq!(&comic.page(number).unwrap().1[..], *content);
            }
        }
    }

    #[test]
    fn a_comic_whose_page_was_fetched_stays_open() {
        let comic = || Arc::new(Comic::open(zip(&[("1.jpg", b"x")])).unwrap());
        let cache = ComicCache::new(comic().bytes, Duration::from_secs(600));
        let first = cache.insert("a", comic());
        lock(&cache.open).push(Cached {
            object_key: "b".to_string(),
            comic: comic(),
            last_used: Instant::now(),
        });
        cache.keep(&first);
        cache.trim();
        assert!(cache.find("a").is_some() && cache.find("b").is_none());
    }

    #[test]
    fn numbers_sort_by_value() {
        let names = [
            "p10",
            "p9b",
            "P1",
            "p",
            "p09",
            "p99999999999999999999999",
            "é2",
        ];
        // The end of a page, which comes after its name.
        let pages = names.map(|name| format!("{name}/1.jpg"));
        let order = page_order(&pages);
        let names: Vec<&str> = order.into_iter().map(|i| names[i]).collect();
        assert_eq!(
            names,
            [
                "p",
                "P1",
                "p09",
                "p9b",
                "p10",
                "p99999999999999999999999",
                "é2"
            ]
        );
    }

    #[test]
    fn damaged_archives_are_refused_clearly() {
        let pages: &[(&str, &[u8])] = &[("1.jpg", b"first page"), ("2.jpg", b"second page")];
        assert_eq!(
            message(Comic::open(b"hello".to_vec())),
            message(Err::<(), _>(damaged()))
        );
        assert_eq!(
            message(Comic::open(zip(&[("a.txt", b"x")]))),
            "no image in this archive"
        );
        for data in [zip(pages), rar(pages)] {
            assert!(Comic::open(data[..data.len() / 2].to_vec())
                .and_then(|c| c.page(c.page_count() - 1))
                .is_err());
            // A damaged page is reported, and the others can still be read.
            let mut damaged = data.clone();
            let at = data.windows(6).position(|w| w == b"second").unwrap();
            damaged[at] ^= 1;
            let comic = Comic::open(damaged).unwrap();
            assert_eq!(comic.page(0).unwrap().1[..], b"first page"[..]);
            assert_eq!(message(comic.page(1)), "the archive cannot be read");
        }
    }

    #[test]
    fn a_decompression_bomb_is_stopped() {
        let huge = vec![0; LARGE as usize + 1];
        let data = zip(&[("1.jpg", &huge)]);
        assert!(data.len() < 1 << 20);
        let comic = Comic::open(data).unwrap();
        assert!(message(comic.page(0)).contains("too large"));
    }

    #[test]
    fn a_page_can_be_larger_than_what_is_held_in_memory() {
        let page = noise(70 << 20, 5);
        for data in [
            zip(&[("1.jpg", &page), ("2.jpg", b"next")]),
            rar(&[("1.jpg", &page), ("2.jpg", b"next")]),
            old_rar(&[("1.jpg", &page), ("2.jpg", b"next")]),
        ] {
            let comic = Comic::open(data).unwrap();
            let (_, content) = comic.page(0).unwrap();
            assert!(content.file().is_some() && content[..] == page[..]);
            let (_, content) = comic.page(1).unwrap();
            assert!(content.file().is_none() && content[..] == b"next"[..]);
        }
    }

    #[test]
    fn a_page_that_gives_more_than_its_archive_says_is_stopped() {
        let page = vec![7; 5 << 20];
        let mut data = zip(&[("1.jpg", &page)]);
        // Both places where its size is.
        for (header, at) in [(b"PK\x03\x04", 22), (b"PK\x01\x02", 24)] {
            let found = memchr::memmem::rfind(&data, header).unwrap() + at;
            data[found..found + 4].copy_from_slice(&(1u32 << 20).to_le_bytes());
        }
        let comic = Comic::open(data).unwrap();
        assert!(comic.page(0).is_err());
    }

    #[tokio::test]
    async fn a_large_page_is_sent_whole() {
        let page = noise(17 << 20, 6);
        for size in [0, 5, page.len()] {
            let content = Content::from(page[..size].to_vec());
            let sent = share::sent(content, ());
            let sent = axum::body::to_bytes(sent, usize::MAX).await.unwrap();
            assert!(sent == page[..size]);
        }
    }

    #[test]
    fn many_long_names_are_refused() {
        let names = |length: usize| -> Vec<String> {
            let name = |i: usize| format!("{}{i}.jpg", "a/".repeat(length / 2));
            (0..3000).map(name).collect()
        };
        let archive = |names: &[String]| {
            let files: Vec<(&str, &[u8])> = names.iter().map(|n| (&n[..], &b"x"[..])).collect();
            [zip(&files), rar(&files)]
        };
        for (length, is_open) in [(1000, true), (1800, false)] {
            for data in archive(&names(length)) {
                assert_eq!(Comic::open(data).is_ok(), is_open);
            }
        }
    }

    #[test]
    fn the_list_of_files_counts_in_the_cache() {
        let names: Vec<String> = (0..2000).map(|i| format!("{i}.txt")).collect();
        let mut files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
        files.push(("1.jpg", b"x"));
        let (zip, rar) = (zip(&files), rar(&files));
        assert!(Comic::open(zip.clone()).unwrap().bytes > 5 * zip.len());
        assert!(Comic::open(rar.clone()).unwrap().bytes > 5 * rar.len());
    }

    #[test]
    fn the_cache_keeps_recent_comics_within_its_budget() {
        let comic = || Arc::new(Comic::open(zip(&[("1.jpg", b"x")])).unwrap());
        let cache = ComicCache::new(comic().bytes * 2, Duration::from_secs(600));
        cache.insert("a", comic());
        cache.insert("b", comic());
        cache.find("a").unwrap();
        cache.insert("c", comic());
        assert!(cache.find("b").is_none());
        assert!(cache.find("a").is_some() && cache.find("c").is_some());
    }

    #[tokio::test]
    async fn a_large_page_takes_its_whole_size() {
        let (most, person) = (u64::from(MAX_SENT_MIB) << 20, (Uuid::new_v4(), false));
        assert_eq!(room_of_page(LARGE).unwrap(), PAGE_MIB);
        assert_eq!(room_of_page(LARGE + 1).unwrap(), MAX_SENT_MIB);
        assert_eq!(room_of_page(most).unwrap(), MAX_SENT_MIB);
        assert!(message(room_of_page(most + 1)).contains("too large"));

        let cache = Arc::new(ComicCache::default());
        let large = noise(70 << 20, 5);
        let open = |data| {
            let comic = Arc::new(Comic::open(data).unwrap());
            std::future::ready(Ok(cache.insert(&Uuid::new_v4().to_string(), comic)))
        };
        let comic = open(zip(&[("1.jpg", &large)]));
        let page = cache.page(person, comic, 0).await.unwrap().1;
        assert_eq!(page.len(), large.len());
        let left = MAX_SENT_MIB - 71;
        let more = cache.room(person, left + 1);
        assert!(tokio::time::timeout(Duration::from_millis(20), more)
            .await
            .is_err());
        assert!(cache.room(person, left).await.is_ok());
        // Another one waits for all the room.
        let next = open(old_rar(&[("1.jpg", &large)]));
        let mut next = std::pin::pin!(cache.page(person, next, 0));
        let early = tokio::time::timeout(Duration::from_secs(2), &mut next).await;
        assert!(early.is_err());
        drop(page);
        assert_eq!(next.await.unwrap().1.len(), large.len());

        for (size, fits) in [(1 << 20, true), ((1 << 20) + 1, false)] {
            let room = cache.room(person, 1).await.unwrap();
            assert_eq!(Sent::page(vec![0; size].into(), room).is_ok(), fits);
        }
        assert!(cache.room(person, MAX_SENT_MIB).await.is_ok());
    }

    #[tokio::test]
    async fn a_large_page_does_not_keep_its_comic_while_it_waits() {
        let cache = Arc::new(ComicCache::default());
        let person = (Uuid::new_v4(), false);
        // Enough for its first step only.
        let busy = cache.room(person, MAX_SENT_MIB - PAGE_MIB).await.unwrap();
        let comic = Comic::open(zip(&[("1.jpg", &repeated(65 << 20))])).unwrap();
        let comic = cache.insert("a", Arc::new(comic));
        let kept = Arc::downgrade(&comic);
        let page = cache.page(person, std::future::ready(Ok(comic)), 0);
        let mut page = std::pin::pin!(page);
        let early = tokio::time::timeout(Duration::from_secs(1), &mut page).await;
        assert!(early.is_err());
        // The cache needs room for others.
        lock(&cache.open).clear();
        assert!(kept.upgrade().is_none());
        drop(busy);
        assert!(matches!(page.await, Err(AppError::TooFast(_))));
    }

    #[tokio::test]
    async fn pages_that_are_not_sent_have_a_budget_too() {
        let mut cache = ComicCache::new(1 << 30, Duration::from_secs(600));
        // More than one of these comics, and less than two.
        cache.disk_budget = 6 << 20;
        let cache = Arc::new(cache);
        let person = (Uuid::new_v4(), false);
        let on_disk = || -> u64 { lock(&cache.open).iter().map(|c| c.comic.on_disk()).sum() };
        let open = |name: &str, archive: &[u8]| {
            let (_, store) = stored(archive);
            let opened = Comic::open_parts(&store, COUNTED_KEY, None).unwrap();
            cache.insert(name, Arc::new(opened.unwrap().0))
        };
        // Damaged: found once it is fetched.
        let mut damaged = zip(&[("1.jpg", &noise(2 << 20, 3))]);
        damaged[1 << 20] ^= 1;
        for name in ["a", "b", "c"] {
            let comic = open(name, &damaged);
            let page = cache.page(person, std::future::ready(Ok(comic)), 0);
            assert!(page.await.is_err());
            assert!((2 << 20..=6 << 20).contains(&on_disk()), "{}", on_disk());
        }
        // Someone who leaves once the page is asked for.
        let whole = zip(&[("1.jpg", &noise(2 << 20, 4))]);
        for name in ["d", "e", "f"] {
            let comic = open(name, &whole);
            let page = cache.page(person, std::future::ready(Ok(comic)), 0);
            let _ = tokio::time::timeout(Duration::ZERO, page).await;
        }
        // What they asked for goes on, and ends when it can.
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if on_disk() <= 6 << 20 {
                break;
            }
        }
        assert!(on_disk() <= 6 << 20, "{}", on_disk());
        // Nothing is fetched of a page that is too large.
        let large = zip(&[("1.jpg", &repeated((MAX_SENT_MIB as usize + 1) << 20))]);
        let comic = open("g", &large);
        let before = comic.on_disk();
        let page = cache.page(person, std::future::ready(Ok(comic.clone())), 0);
        let refused = page.await.map(|_| ());
        assert!(matches!(
            refused,
            Err(AppError::Rejected("page_too_large", _))
        ));
        assert_eq!(comic.on_disk(), before);
    }

    #[test]
    fn only_some_comics_are_kept_even_small_ones() {
        let cache = ComicCache::default();
        for i in 0..MAX_KEPT + 20 {
            let comic = Comic::open(zip(&[("1.jpg", b"page")])).unwrap();
            cache.insert(&i.to_string(), Arc::new(comic));
        }
        assert_eq!(lock(&cache.open).len(), MAX_KEPT);
        assert!(cache.find("19").is_none());
        assert!(cache.find("20").is_some());
    }

    #[tokio::test]
    async fn pages_on_their_way_take_room_of_one_person() {
        let cache = Arc::new(ComicCache::default());
        let comic = Arc::new(Comic::open(zip(&[("1.jpg", b"page")])).unwrap());
        let open = || std::future::ready(Ok(comic.clone()));
        let (person, other) = ((Uuid::new_v4(), false), (Uuid::new_v4(), false));
        let mut kept = Vec::new();
        // A small one takes little, once its size is known.
        for _ in 0..=2 * PAGE_MIB {
            let page = cache.page(person, open(), 0).await.unwrap().1;
            assert_eq!(&page[..], b"page");
            kept.push(page);
        }
        let full = cache.room(person, 2 * PAGE_MIB);
        assert!(tokio::time::timeout(Duration::from_millis(20), full)
            .await
            .is_err());
        // Nothing is opened for who waits.
        let count = Arc::strong_count(&comic);
        let never = async { unreachable!() };
        let page = cache.page(person, never, 0);
        assert!(tokio::time::timeout(Duration::from_millis(20), page)
            .await
            .is_err());
        assert_eq!(Arc::strong_count(&comic), count);
        assert!(cache.page(other, open(), 0).await.is_ok());
        assert!(cache.cover(other, || Ok(vec![1])).await.is_ok());
        kept.clear();
        assert!(cache.room(person, MAX_SENT_MIB).await.is_ok());
        assert_eq!(cache.rooms.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_comic_is_loaded_once_even_if_the_client_leaves() {
        let dir = std::env::temp_dir().join(format!("rayonne-comic-{}", uuid::Uuid::new_v4()));
        let backend = crate::storage::LocalStore::new(&dir).unwrap();
        let store = Arc::new(EncryptedStore::new(Box::new(backend), [7; 32], None));
        // Encrypted in one piece: they are loaded whole, one at a time.
        let old = |archive: Vec<u8>| {
            let name = EncryptedStore::new_name();
            let object = crate::storage::encrypt_value(&[7; 32], &archive).unwrap();
            std::fs::write(dir.join(&name), object).unwrap();
            name
        };
        let key = old(zip(&[("1.jpg", b"x")]));
        let cache = Arc::new(ComicCache::new(1 << 20, Duration::from_secs(60)));
        let guard = cache.loading.lock().await;
        let (person, other) = ((Uuid::new_v4(), false), (Uuid::new_v4(), false));
        let keys = [(); 2].map(|()| old(zip(&[("2.jpg", b"x")])));
        // The second one of a person waits for the first, and is forgotten.
        for (person, key) in [(person, &key), (person, &keys[0]), (other, &keys[1])] {
            let left = cache.get(person, &store, key);
            assert!(tokio::time::timeout(Duration::from_millis(20), left)
                .await
                .is_err());
        }
        drop(guard);
        for _ in 0..500 {
            if cache.find(&key).is_some() && cache.find(&keys[1]).is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(cache.find(&key).is_some() && cache.find(&keys[1]).is_some());
        assert!(cache.find(&keys[0]).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn idle_comics_leave_memory() {
        let dir = std::env::temp_dir().join(format!("rayonne-comic-{}", uuid::Uuid::new_v4()));
        let backend = crate::storage::LocalStore::new(&dir).unwrap();
        let store = Arc::new(EncryptedStore::new(Box::new(backend), [7; 32], None));
        let key = store.store(&zip(&[("1.jpg", b"x")])).unwrap();
        let cache = Arc::new(ComicCache::new(1 << 20, Duration::from_millis(20)));
        cache
            .get((Uuid::new_v4(), false), &store, &key)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(lock(&cache.open).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_page_that_fails_at_its_end_gives_its_room_back() {
        let person = (Uuid::new_v4(), false);
        let cache = Arc::new(ComicCache::default());
        for size in [1 << 20, (LARGE as usize) + (1 << 20)] {
            let mut data = zip(&[("1.jpg", &noise(size, 7)), ("2.jpg", b"good")]);
            // The last bytes of the first page, which its sum does not match any more.
            let end = memchr::memmem::rfind(&data, b"PK\x03\x04").unwrap();
            data[end - 20] ^= 1;
            let comic = Arc::new(Comic::open(data).unwrap());
            let comic = cache.insert(&size.to_string(), comic);
            let asked = |number| cache.page(person, std::future::ready(Ok(comic.clone())), number);
            assert!(asked(0).await.is_err());
            assert_eq!(asked(1).await.unwrap().1.len(), 4);
            assert!(cache.room(person, MAX_SENT_MIB).await.is_ok());
        }
    }
}
