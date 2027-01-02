//! Checks uploaded files, and reads what they say about themselves.

use std::collections::HashSet;
use std::io::{Cursor, Read};
use std::time::Duration;

use anyhow::{anyhow, ensure, Result};
use axum::body::Bytes;
use roxmltree::Node;
use tokio::sync::Semaphore;

use crate::apart::{self, Task};
use crate::archive::{damaged, open_zip};
use crate::clean::images;
use crate::comic::{blocking, Comic};
use crate::content::Content;
use crate::cover;
use crate::error::AppError;
use crate::isbn;
use crate::issues;
use crate::kindle::{self, Kindle};
use crate::poppler::{self, PdfError};
use crate::roles::{self, Role, Roles};
use crate::style;
use crate::text::{self, resolve};
use crate::xml;

const OPF_NS: &str = "http://www.idpf.org/2007/opf";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const FORMATS: [&str; 8] = ["EPUB", "PDF", "CBZ", "CBR", "AZW3", "AZW", "MOBI", "PRC"];
const PDF_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_NAME_CHARS: usize = 500;
const MAX_TAGS: usize = 50;
/// Authors, or any other list.
const MAX_NAMES: usize = 500;
const MAX_DESCRIPTION_CHARS: usize = 100_000;
/// Files that are inspected at the same time. Others wait.
static INSPECTIONS: Semaphore = Semaphore::const_new(4);

#[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExtractedMeta {
    pub title: String,
    /// It has no title of its own: this one is the name of the file.
    #[serde(default)]
    pub title_is_file_name: bool,
    pub authors: Vec<String>,
    pub roles: Roles,
    pub language: Option<String>,
    pub publisher: Option<String>,
    pub description: Option<String>,
    /// Others than ISBNs.
    pub identifiers: Vec<(String, String)>,
    /// If only one is declared. The text of the file can then tell more.
    pub isbn: Option<String>,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    /// `YYYY-MM-DD`
    pub pubdate: Option<String>,
    pub tags: Vec<String>,
    /// A comic says that it is a manga.
    #[serde(default)]
    pub is_manga: bool,
    /// JPEG image.
    pub cover: Option<Vec<u8>>,
}

/// Of the names of a file together, as for the records that people write.
const MAX_NAMES_BYTES: usize = 64 << 10;

impl ExtractedMeta {
    /// Leaves out the names that go beyond the limit.
    fn bound(&mut self) {
        let mut left = MAX_NAMES_BYTES;
        let mut fits = |name: &String| {
            let fits = name.len() <= left;
            left -= if fits { name.len() } else { 0 };
            fits
        };
        self.authors.retain(&mut fits);
        self.tags.retain(&mut fits);
        self.roles
            .values_mut()
            .for_each(|names| names.retain(&mut fits));
        self.roles.retain(|_, names| !names.is_empty());
    }
}

fn reject<T>(code: &'static str, message: String) -> Result<T, AppError> {
    Err(AppError::Rejected(code, message))
}

/// The format a file claims to have, if it is accepted.
pub fn supported(format: &str) -> Result<&'static str, AppError> {
    match FORMATS.iter().find(|f| f.eq_ignore_ascii_case(format)) {
        Some(format) => Ok(format),
        None => reject(
            "unsupported_format",
            format!("format not accepted, use one of: {}", FORMATS.join(", ")),
        ),
    }
}

/// Checks that a file is what it claims to be and reads its metadata. Returns
/// its real format too: many `.cbr` files are in fact CBZ, and are accepted.
pub async fn inspect(
    claimed: &'static str,
    filename: &str,
    data: Content,
) -> Result<(&'static str, ExtractedMeta), AppError> {
    let filename = filename.to_string();
    // Goes on when the client leaves: what was started cannot be stopped, and must count.
    let work = tokio::spawn(async move {
        let _place = INSPECTIONS.acquire().await;
        inspect_now(claimed, &filename, data).await
    });
    work.await.map_err(|e| AppError::Internal(e.to_string()))?
}

async fn inspect_now(
    claimed: &'static str,
    filename: &str,
    data: Content,
) -> Result<(&'static str, ExtractedMeta), AppError> {
    let content = data.clone();
    let format = blocking(move || content_format(&content)).await?;
    // Their names say little of which one it is.
    let format = format.map(
        |format| match format == KINDLE && kindle::is_format(claimed) {
            true => claimed,
            false => format,
        },
    );
    let is_comic = |format: &str| matches!(format, "CBZ" | "CBR");
    let format = match format {
        Some(format) if format == claimed || (is_comic(format) && is_comic(claimed)) => format,
        _ => {
            return reject(
                "wrong_content",
                format!("the content of the file is not {claimed}"),
            )
        }
    };
    let mut meta = match format {
        "PDF" => pdf(&data).await?,
        _ => apart::read_json(Task::Metadata(format), &data).await?,
    };
    if meta.title.is_empty() {
        meta.title = title_from_filename(filename);
        meta.title_is_file_name = true;
    }
    let meta = blocking(move || {
        meta.bound();
        style::of_file(&mut meta);
        // Names can be written a little longer.
        meta.bound();
        Ok(meta)
    });
    Ok((format, meta.await?))
}

/// The metadata of any file but a PDF, before they have limits.
pub fn of_archive(format: &str, data: Bytes) -> Result<ExtractedMeta, AppError> {
    match format {
        "EPUB" => of_epub(&data),
        format if kindle::is_format(format) => of_kindle(&data),
        _ => comic(data),
    }
}

fn content_format(data: &[u8]) -> Result<Option<&'static str>, AppError> {
    if data.starts_with(b"Rar!\x1a\x07") {
        return Ok(Some("CBR"));
    }
    if kindle::is_kindle(data) {
        return Ok(Some(KINDLE));
    }
    if data.starts_with(b"PK\x03\x04") {
        let is_epub = open_zip(data)?.index_for_name(CONTAINER).is_some();
        return Ok(Some(if is_epub { "EPUB" } else { "CBZ" }));
    }
    // Readers accept a PDF that starts a little further, but a program can hide
    // one there.
    let start = &data[..data.len().min(1024)];
    let is_program = [&b"MZ"[..], b"\x7fELF", b"#!"]
        .iter()
        .any(|m| data.starts_with(m));
    let is_pdf = !is_program && start.windows(5).any(|w| w == b"%PDF-");
    Ok(is_pdf.then_some("PDF"))
}

/// What a file for Kindle is, before its name says which one.
const KINDLE: &str = "KINDLE";

pub fn title_from_filename(filename: &str) -> String {
    let stem = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let stem = stem.rsplit_once('.').map(|(s, _)| s).unwrap_or(stem);
    // Nobody knows here in which language to say that it has none.
    clean(&stem.replace(['_', '.'], " "))
        .or_else(|| clean(filename))
        .unwrap_or_else(|| "?".to_string())
}

/// Text on one line, without control characters, of a reasonable length.
fn clean(text: &str) -> Option<String> {
    let text = text.replace(char::is_control, " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let text: String = words.join(" ").chars().take(MAX_NAME_CHARS).collect();
    (!text.is_empty()).then_some(text)
}

/// Cleans names, and drops the repeated ones.
fn names<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = HashSet::new();
    let names = texts.into_iter().filter_map(clean);
    let names = names.filter(|name| seen.insert(name.clone()));
    names.take(MAX_NAMES).collect()
}

/// Calibre writes this one when it knows none.
const NO_DATE: &str = "0101-01-01";

/// A day, a month or a year, with anything after it: only what is told.
fn date(text: &str) -> Option<String> {
    let text = text.trim();
    if let Some(next) = next_midnight(text) {
        return Some(next);
    }
    [10, 7, 4]
        .into_iter()
        .filter_map(|length| text.get(..length))
        .find(|date| issues::read_date(date).is_some())
        .filter(|date| !NO_DATE.starts_with(date))
        .map(str::to_string)
}

/// Programs such as Calibre write a day as its start, where the book was described, but in
/// universal time: east of Greenwich, this is the evening of the day before. A moment with minutes
/// or seconds is only what it says.
fn next_midnight(text: &str) -> Option<String> {
    let (day, time) = text.split_once('T')?;
    let zones = ["Z", "+00:00", "+0000"];
    let time = zones.iter().find_map(|zone| time.strip_suffix(zone))?;
    let hour: u32 = time.get(..2)?.parse().ok()?;
    let rest = time.get(2..)?.split('.').next()?;
    // India is half an hour away from the others. Noon is the middle of a day, and not its start.
    let is_start = matches!(rest, ":00" | ":00:00" | ":30" | ":30:00");
    if !is_start || !(13..24).contains(&hour) {
        return None;
    }
    let (day, precision) = issues::read_date(day)?;
    (precision == issues::Precision::Day).then(|| issues::next_day(&day))?
}

pub fn node_text(n: Node) -> String {
    // Only text nodes: `text()` of roxmltree also gives the text of an element (its
    // first child), which would double the content.
    n.descendants()
        .filter(|d| d.is_text())
        .filter_map(|d| d.text())
        .collect::<String>()
        .trim()
        .to_string()
}

/// Description, where paragraphs matter.
fn description(text: &str) -> Option<String> {
    let text = text.replace(|c: char| c.is_control() && c != '\n', " ");
    let text: String = text.trim().chars().take(MAX_DESCRIPTION_CHARS).collect();
    (!text.is_empty()).then_some(text)
}

// ----- Kindle -----------------------------------------------------------

/// What a file for Kindle says about itself, protected or not. Its fields have numbers.
fn of_kindle(data: &[u8]) -> Result<ExtractedMeta, AppError> {
    let book = Kindle::open(data)?;
    book.check()?;
    let first = |field| book.texts(field).into_iter().next();
    // A name can hold several, such as "Dumas, Alexandre; Maquet, Auguste".
    let split = |field| {
        let texts = book.texts(field).into_iter();
        let texts = texts.flat_map(|text| text.split(';').map(str::to_string).collect::<Vec<_>>());
        texts.collect::<Vec<String>>()
    };
    let isbns: Vec<String> = book
        .texts(104)
        .iter()
        .map(|n| format!("ISBN {n}"))
        .collect();
    let tags = names(split(105).iter().map(String::as_str));
    Ok(ExtractedMeta {
        title: book.title().as_deref().and_then(clean).unwrap_or_default(),
        authors: names(split(100).iter().map(String::as_str)),
        language: book.language().as_deref().and_then(clean),
        publisher: first(101).as_deref().and_then(clean),
        description: first(103).as_deref().and_then(description),
        isbn: isbn::find("AZW3", &isbns, &isbn::Texts::default()).sure,
        pubdate: first(106).as_deref().and_then(date),
        tags: tags.into_iter().take(MAX_TAGS).collect(),
        cover: book.cover().and_then(cover::from_image),
        ..Default::default()
    })
}

// ----- EPUB -------------------------------------------------------------

const CONTAINER: &str = "META-INF/container.xml";

pub type Zip<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

/// Largest entry read for metadata.
const MAX_ENTRY_BYTES: u64 = 64 << 20;
/// A page that only shows a cover is far shorter.
const MAX_PAGE_BYTES: usize = 1 << 20;

/// Reads one entry of an archive, up to `max` bytes once decompressed.
pub fn zip_entry(zip: &mut Zip, name: &str, max: u64) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    zip.by_name(name)?.take(max + 1).read_to_end(&mut buf)?;
    ensure!(buf.len() as u64 <= max, "{name} is too large");
    Ok(buf)
}

/// As `zip_entry`, for many entries: what they have in total is limited, and what is
/// read in vain counts too.
pub fn zip_entry_within(zip: &mut Zip, name: &str, budget: &mut u64) -> Result<Vec<u8>> {
    let max = *budget;
    let entry = zip.by_name(name)?;
    ensure!(entry.size() <= max, "{name} is too large");
    let mut buf = Vec::new();
    let read = entry.take(max + 1).read_to_end(&mut buf);
    *budget = max.saturating_sub(buf.len() as u64);
    read?;
    ensure!(buf.len() as u64 <= max, "{name} is too large");
    Ok(buf)
}

/// Finds the package document (OPF) of an EPUB. Returns its folder and content.
pub fn open_package(zip: &mut Zip) -> Result<(String, String)> {
    let container = zip_entry(zip, CONTAINER, MAX_ENTRY_BYTES)?;
    let container = xml::decoded(container)?;
    let opf_path = {
        let container = xml::simple(&container)?;
        let doc = xml::parse(&container)?;
        doc.descendants()
            .find(|n| n.has_tag_name("rootfile"))
            .and_then(|n| n.attribute("full-path"))
            .ok_or_else(|| anyhow!("no rootfile in container.xml"))?
            .to_string()
    };
    // Each file that it lists is kept with this folder.
    let is_short = opf_path.len() <= crate::text::MAX_HREF_BYTES;
    ensure!(is_short, "the path of the package document is too long");
    let opf_dir = opf_path
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default();
    let opf = xml::decoded(zip_entry(zip, &opf_path, MAX_ENTRY_BYTES)?)?;
    Ok((opf_dir, xml::simple(&opf)?))
}

/// What an EPUB says about itself.
pub fn of_epub(data: &[u8]) -> Result<ExtractedMeta, AppError> {
    let mut zip = open_zip(data)?;
    let (folder, package) = open_package(&mut zip).map_err(|_| damaged())?;
    let mut meta = ExtractedMeta::default();
    let Ok(package) = xml::parse(&package) else {
        return Ok(meta);
    };

    let mut cover_id = None;
    let mut subjects = Vec::new();
    // Of the last element whose text was read: one inside it would give the same again.
    let mut end = 0;
    for n in package.descendants().filter(|n| n.is_element()) {
        let text = || clean(&node_text(n));
        if matches!(
            n.tag_name().name(),
            "title"
                | "creator"
                | "language"
                | "publisher"
                | "description"
                | "subject"
                | "date"
                | "identifier"
        ) {
            if n.range().start < end {
                continue;
            }
            end = n.range().end;
        }
        match n.tag_name().name() {
            "title" if meta.title.is_empty() => meta.title = text().unwrap_or_default(),
            "creator" => meta.authors.extend(text()),
            "language" if meta.language.is_none() => meta.language = text(),
            "publisher" if meta.publisher.is_none() => meta.publisher = text(),
            "description" if meta.description.is_none() => {
                meta.description = description(&node_text(n));
            }
            "subject" => subjects.extend(text()),
            "date" if meta.pubdate.is_none() => {
                let event = n.attribute((OPF_NS, "event"));
                if event.is_none_or(|e| e.contains("publication")) {
                    meta.pubdate = date(&node_text(n));
                }
            }
            "identifier" => {
                let scheme = n
                    .attribute((OPF_NS, "scheme"))
                    .or_else(|| n.attribute("scheme"))
                    .unwrap_or("unknown")
                    .to_lowercase();
                let identifier = text().map(|val| (scheme, val));
                // The database keeps an index of them, where long ones do not fit.
                let identifier =
                    identifier.filter(|(scheme, val)| scheme.len() <= 100 && !is_isbn(scheme, val));
                if meta.identifiers.len() < MAX_TAGS {
                    meta.identifiers.extend(identifier);
                }
            }
            "meta" => {
                let content = n.attribute("content").unwrap_or_default();
                match n.attribute("name") {
                    Some("cover") => cover_id = Some(content.to_string()),
                    Some("calibre:series") => meta.series = clean(content),
                    Some("calibre:series_index") => meta.series_index = number(content),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    meta.isbn = isbn::find("EPUB", &package_isbns(&package), &isbn::Texts::default()).sure;
    meta.authors = names(meta.authors.iter().map(String::as_str));
    meta.tags = names(subjects.iter().map(String::as_str));
    meta.tags.truncate(MAX_TAGS);

    meta.cover = epub_cover(&mut zip, &folder, &package, cover_id.as_deref());
    Ok(meta)
}

/// What a package gives as its cover: an image, or a page that shows it. `named` is the content
/// of its `meta` element with this name.
pub fn cover_addresses<'a>(
    package: &'a roxmltree::Document,
    named: Option<&'a str>,
) -> Vec<&'a str> {
    let items = || {
        let items = package.descendants().filter(|n| n.is_element());
        let items = items.filter(|n| n.tag_name().name() == "item");
        items.filter_map(|n| Some((n, n.attribute("href")?)))
    };
    let declared = items().find(|(n, _)| {
        let properties = n.attribute("properties").unwrap_or_default();
        properties.split(' ').any(|p| p == "cover-image")
    });
    // Some give its address instead of its identifier, or name its page.
    let named = named.filter(|name| !name.is_empty()).map(|name| {
        let item = items().find(|(n, _)| n.attribute("id") == Some(name));
        item.map_or(name, |(_, href)| href)
    });
    let declared = declared.map(|(_, href)| href);
    declared.into_iter().chain(named).collect()
}

/// The page that the `guide` of a package gives as the cover.
pub fn cover_of_guide<'a>(package: &'a roxmltree::Document) -> Option<&'a str> {
    let references = package.descendants().filter(|n| n.is_element());
    let mut references = references.filter(|n| n.tag_name().name() == "reference");
    let cover = references.find(|n| {
        let kind = n.attribute("type").unwrap_or_default();
        kind.eq_ignore_ascii_case("cover")
    });
    cover?.attribute("href")
}

/// The cover that an EPUB names, or else the image that is clearly its cover. See
/// docs/metadata.md.
fn epub_cover(
    zip: &mut Zip,
    folder: &str,
    package: &roxmltree::Document,
    named: Option<&str>,
) -> Option<Vec<u8>> {
    let elements = |name: &'static str| {
        let nodes = package.descendants();
        nodes.filter(move |n| n.is_element() && n.tag_name().name() == name)
    };
    let items = || elements("item").filter_map(|n| Some((n, n.attribute("href")?)));
    let mut read = |href: &str| {
        let path = resolve(folder, href);
        let content = zip_entry(zip, &path, MAX_ENTRY_BYTES).ok()?;
        Some((path, content))
    };

    let mut pages = Vec::new();
    for href in cover_addresses(package, named) {
        let Some((path, content)) = read(href) else {
            continue;
        };
        if images::kind(&content).is_none() {
            pages.push((path, content, true));
        } else if let Some(cover) = cover::from_image(&content) {
            return Some(cover);
        }
    }

    // What follows is a guess: a logo or an ornament is not a cover.
    let good = |image: &[u8]| {
        let is_good = cover::flaw(image).is_none();
        is_good.then(|| cover::from_image(image)).flatten()
    };
    pages.extend(
        cover_of_guide(package)
            .and_then(&mut read)
            .map(|(path, page)| (path, page, true)),
    );
    let first = elements("itemref").find_map(|n| n.attribute("idref"));
    let first = first.and_then(|id| items().find(|(n, _)| n.attribute("id") == Some(id)));
    pages.extend(
        first
            .and_then(|(_, href)| read(href))
            .map(|(path, page)| (path, page, false)),
    );
    for (path, page, may_have_text) in pages {
        if images::kind(&page).is_some() {
            if let Some(cover) = good(&page) {
                return Some(cover);
            }
            continue;
        }
        let Some(image) = only_image(&path, &page, may_have_text) else {
            continue;
        };
        let image = zip_entry(zip, &image, MAX_ENTRY_BYTES).ok();
        if let Some(cover) = image.and_then(|image| good(&image)) {
            return Some(cover);
        }
    }

    let (_, href) = items().find(|(n, href)| {
        let kind = n.attribute("media-type").unwrap_or_default();
        let name = href.rsplit('/').next().unwrap_or(href);
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        let id = n.attribute("id").unwrap_or_default();
        kind.starts_with("image/") && [id, stem].iter().any(|n| n.eq_ignore_ascii_case("cover"))
    })?;
    let image = zip_entry(zip, &resolve(folder, href), MAX_ENTRY_BYTES).ok()?;
    good(&image)
}

/// The place of the image that a page of an EPUB shows, if it is the only one.
pub fn only_image(path: &str, page: &[u8], may_have_text: bool) -> Option<String> {
    if page.len() > MAX_PAGE_BYTES {
        return None;
    }
    let (html, _, _) = encoding_rs::UTF_8.decode(page);
    if !may_have_text && text::visible_chars(&text::plain(&html)) > 0 {
        return None;
    }
    let shown = text::attribute_values(&html, &[("img", "src"), ("image", "href")]);
    let image = shown.first()?;
    let is_alone = shown.iter().all(|other| other == image);
    if !is_alone || image.len() > text::MAX_HREF_BYTES {
        return None;
    }
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    Some(resolve(folder, image))
}

fn is_isbn(scheme: &str, value: &str) -> bool {
    scheme.contains("isbn") || value.to_lowercase().contains("isbn")
}

/// The identifiers of a package that can be an ISBN. Its source is often the edition on
/// paper.
fn package_isbns(package: &roxmltree::Document) -> Vec<String> {
    let nodes = package.descendants();
    // One inside another would give the same text again.
    let mut end = 0;
    let identifiers = nodes.filter(|n| {
        let is_new = n.tag_name().name() == "identifier" && n.range().start >= end;
        end = if is_new { n.range().end } else { end };
        is_new
    });
    identifiers
        .filter_map(|n| {
            let scheme = n.attribute((OPF_NS, "scheme")).or(n.attribute("scheme"));
            let text = clean(&node_text(n))?;
            let named = is_isbn(&scheme.unwrap_or_default().to_lowercase(), &text);
            let is_uuid = text.to_lowercase().contains("uuid");
            (!is_uuid).then(|| if named { format!("ISBN {text}") } else { text })
        })
        .collect()
}

/// The package document of an EPUB, which describes it.
pub fn package(data: &[u8]) -> Option<String> {
    let mut zip = open_zip(data).ok()?;
    open_package(&mut zip).ok().map(|(_, package)| package)
}

pub fn epub_isbns(data: &[u8]) -> Vec<String> {
    let Some(package) = package(data) else {
        return Vec::new();
    };
    xml::parse(&package)
        .map(|package| package_isbns(&package))
        .unwrap_or_default()
}

/// From the number that some programs write in `ComicInfo.xml`.
pub fn comic_isbns(xml: &[u8]) -> Vec<String> {
    let (xml, _, _) = encoding_rs::UTF_8.decode(xml);
    let Ok(document) = xml::parse(&xml) else {
        return Vec::new();
    };
    let nodes = document.root_element().children();
    let numbers = nodes.filter(|n| matches!(n.tag_name().name(), "GTIN" | "ISBN"));
    numbers.map(|n| format!("ISBN {}", node_text(n))).collect()
}

// ----- Comics -----------------------------------------------------------

fn comic(data: Bytes) -> Result<ExtractedMeta, AppError> {
    let comic = match Comic::open(data) {
        Ok(comic) => comic,
        // Cannot be read online, but it is a comic, that other programs can open.
        Err(AppError::Rejected("encrypted" | "unsupported_archive", _)) => {
            return Ok(ExtractedMeta::default())
        }
        Err(e) => return Err(e),
    };
    let mut meta = comic.info().map(|xml| comic_info(&xml)).unwrap_or_default();
    meta.cover = comic
        .page(0)
        .ok()
        .and_then(|(_, image)| cover::from_image(&image));
    Ok(meta)
}

/// Whether a comic says that it is a manga. One that cannot be read says nothing.
pub fn is_manga(data: Bytes) -> bool {
    let info = Comic::open(data).ok().and_then(|comic| comic.info());
    info.is_some_and(|xml| comic_info(&xml).is_manga)
}

/// Reads `ComicInfo.xml`, written by ComicRack and most comic managers.
fn comic_info(xml: &[u8]) -> ExtractedMeta {
    let (xml, _, _) = encoding_rs::UTF_8.decode(xml);
    let Ok(document) = xml::parse(&xml) else {
        return ExtractedMeta::default();
    };
    let field = |name: &str| {
        let mut fields = document.root_element().children();
        let text = node_text(fields.find(|n| n.has_tag_name(name))?);
        (!text.is_empty()).then_some(text)
    };
    let list = |fields: &[&str]| {
        let texts: Vec<String> = fields.iter().filter_map(|name| field(name)).collect();
        names(texts.iter().flat_map(|text| text.split(',')))
    };
    let one = |name| clean(&field(name)?);

    let series = one("Series");
    let issue = one("Number");
    let title = one("Title").or_else(|| match (&series, &issue) {
        (Some(series), Some(issue)) => Some(format!("{series} #{issue}")),
        _ => series.clone(),
    });
    let part = |name| field(name).and_then(|n| n.parse::<u32>().ok());
    let pubdate = field("Year").and_then(|year| {
        let mut text = format!("{year:0>4}");
        if let Some(month) = part("Month") {
            text += &format!("-{month:02}");
            if let Some(day) = part("Day") {
                text += &format!("-{day:02}");
            }
        }
        date(&text)
    });
    let mut tags = list(&["Genre", "Tags"]);
    tags.truncate(MAX_TAGS);
    let roles: Roles = Role::ALL
        .into_iter()
        .map(|role| (role, list(&[role.element()])))
        .filter(|(_, names)| !names.is_empty())
        .collect();
    ExtractedMeta {
        isbn: isbn::find("CBZ", &comic_isbns(xml.as_bytes()), &isbn::Texts::default()).sure,
        title: title.unwrap_or_default(),
        authors: roles::with_main(Vec::new(), &roles),
        roles,
        language: one("LanguageISO"),
        publisher: one("Publisher"),
        description: field("Summary").and_then(|text| description(&text)),
        series_index: issue.as_deref().and_then(number),
        series,
        pubdate,
        tags,
        is_manga: matches!(field("Manga").as_deref(), Some("Yes" | "YesAndRightToLeft")),
        ..ExtractedMeta::default()
    }
}

fn number(text: &str) -> Option<f64> {
    let number = text.trim().parse::<f64>().ok()?;
    (number.is_finite() && (0.0..1e6).contains(&number)).then_some(number)
}

// ----- PDF --------------------------------------------------------------

/// Reads a PDF with Poppler. A file it cannot open, for instance because it asks
/// for a password, has no metadata. Fails if the system stopped what reads them.
async fn pdf(data: &Content) -> Result<ExtractedMeta, AppError> {
    let run = |tool, arguments, max| told(tool, arguments, data, max);
    let (info, xmp, page) = tokio::join!(
        run("pdfinfo", &["-enc", "UTF-8", "-"], 1 << 20),
        run("pdfinfo", &["-meta", "-"], 4 << 20),
        first_page(data),
    );
    let (info, xmp) = (info?, xmp?);
    let page = match page {
        Ok(page) => page,
        // The others have ended since. The book can do without a cover, not with a part of it.
        Err(_) => first_page(data).await.unwrap_or_default(),
    };
    let read = blocking(move || {
        let xmp = String::from_utf8_lossy(&xmp);
        let (title, authors) = pdf_info(&String::from_utf8_lossy(&info), &xmp);
        Ok(ExtractedMeta {
            isbn: isbn::find("PDF", &xmp_isbns(&xmp), &isbn::Texts::default()).sure,
            title: title.unwrap_or_default(),
            authors,
            cover: cover::from_image(&page),
            ..ExtractedMeta::default()
        })
    });
    Ok(read.await.unwrap_or_default())
}

/// The first page of a PDF, as JPEG.
pub async fn first_page(data: &Content) -> Result<Vec<u8>, AppError> {
    let arguments = "-q -jpeg -singlefile -f 1 -l 1 -scale-to 1600 -";
    let arguments: Vec<&str> = arguments.split(' ').collect();
    told("pdftoppm", &arguments, data, MAX_ENTRY_BYTES).await
}

/// What a tool says of a PDF, or nothing if it cannot read it. Fails if the system stopped it.
pub async fn told(
    tool: &str,
    arguments: &[&str],
    data: &Content,
    max: u64,
) -> Result<Vec<u8>, AppError> {
    match poppler::run(tool, arguments, data, max, PDF_TIMEOUT).await {
        Ok(output) => Ok(output),
        Err(PdfError::NoTool) => {
            tracing::warn!("{tool} (poppler-utils) is not installed: no metadata from PDFs");
            Ok(Vec::new())
        }
        Err(PdfError::File(e)) if e.is::<std::io::Error>() => {
            Err(AppError::Internal(format!("{tool}: {e:#}")))
        }
        Err(PdfError::File(e)) => {
            tracing::debug!(error = %e, "{tool}");
            Ok(Vec::new())
        }
    }
}

/// The ISBNs in the properties of a PDF.
pub async fn pdf_isbns(data: &Content) -> Result<Vec<String>, AppError> {
    let (info, xmp) = tokio::join!(
        told("pdfinfo", &["-enc", "UTF-8", "-"], data, 4 << 20),
        told("pdfinfo", &["-meta", "-"], data, 4 << 20),
    );
    let (info, xmp) = (info?, xmp?);
    let (info, xmp) = (
        String::from_utf8_lossy(&info),
        String::from_utf8_lossy(&xmp),
    );
    let mut found = xmp_isbns(&xmp);
    let lines = info.lines().filter(|line| is_isbn("", line));
    found.extend(lines.map(str::to_string));
    Ok(found)
}

fn xmp_isbns(xmp: &str) -> Vec<String> {
    let Ok(xmp) = xml::parse(xmp.trim()) else {
        return Vec::new();
    };
    let named = |name: &str| name.to_lowercase().contains("isbn");
    let mut found = Vec::new();
    // Of the last element that was taken.
    let mut end = 0;
    for node in xmp.descendants().filter(Node::is_element) {
        // One inside another has a text that is there already.
        if named(node.tag_name().name()) && node.range().start >= end {
            end = node.range().end;
            found.push(format!("ISBN {}", node_text(node)));
        }
        let attributes = node.attributes().filter(|a| named(a.name()));
        found.extend(attributes.map(|a| format!("ISBN {}", a.value())));
    }
    found
}

/// Title and authors, from what `pdfinfo` prints and from the XMP metadata,
/// which is more precise.
fn pdf_info(info: &str, xmp: &str) -> (Option<String>, Vec<String>) {
    let line = |name| info.lines().find_map(|line| line.strip_prefix(name));
    let xmp = xml::parse(xmp.trim()).ok();
    let list = |name: &'static str| -> Vec<String> {
        let is_item = |n: &Node| n.tag_name().name() == "li";
        let is_list = |n: &Node| n.has_tag_name((DC_NS, name));
        let nodes = xmp.iter().flat_map(|xmp| xmp.descendants());
        // One inside another would give the same text again.
        let items = nodes.filter(is_item).filter(|n| {
            let around: Vec<Node> = n.ancestors().skip(1).collect();
            around.iter().any(is_list) && !around.iter().any(is_item)
        });
        items.take(MAX_NAMES).map(node_text).collect()
    };
    let title = list("title")
        .into_iter()
        .chain(line("Title:").map(str::to_string))
        .find_map(|title| real_title(&title));
    let mut authors = names(list("creator").iter().flat_map(|text| split_authors(text)));
    if authors.is_empty() {
        authors = names(line("Author:").into_iter().flat_map(split_authors));
    }
    (title, authors)
}

/// Programs often put the name of the source file in place of the title.
fn real_title(title: &str) -> Option<String> {
    const SOURCES: [&str; 14] = [
        ".doc", ".docx", ".odt", ".rtf", ".txt", ".dvi", ".tex", ".ps", ".pdf", ".indd", ".qxd",
        ".qxp", ".ppt", ".pptx",
    ];
    let title = clean(title)?;
    let lower = title.to_lowercase();
    let useless = matches!(lower.as_str(), "untitled" | "sans titre" | "(anonymous)")
        || lower.starts_with("microsoft word - ")
        || SOURCES.iter().any(|extension| lower.ends_with(extension));
    (!useless).then_some(title)
}

/// PDFs often have all authors in one text.
fn split_authors(text: &str) -> Vec<&str> {
    let authors: Vec<&str> = text
        .split([';', '&'])
        .flat_map(|part| part.split(" and "))
        .collect();
    // "Jane Doe, John Smith", but not "Dumas, Alexandre".
    let several =
        |text: &str| text.contains(',') && text.split(',').all(|name| name.trim().contains(' '));
    authors
        .into_iter()
        .flat_map(|text| match several(text) {
            true => text.split(',').collect(),
            false => vec![text],
        })
        .collect()
}

/// Whether a text is a real date, as `YYYY-MM-DD`.
pub fn is_date(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    let [year, month, day] = parts[..] else {
        return false;
    };
    let number = |s: &str, len: usize| {
        (s.len() == len && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let (Some(year), Some(month), Some(day)) = (number(year, 4), number(month, 2), number(day, 2))
    else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    year > 0 && (1..=days).contains(&day)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use image::ImageFormat;
    use serde_json::Value;
    use sqlx::PgPool;

    use super::*;
    use crate::archive::MAX_ENTRIES;
    use crate::test_support::{epub as sample_epub, image, pdf as sample_pdf, rar, zip, TestApp};

    async fn check(name: &str, data: Vec<u8>) -> Result<(&'static str, ExtractedMeta), String> {
        let claimed = name.rsplit('.').next().unwrap();
        let checked = match supported(claimed) {
            Ok(claimed) => inspect(claimed, name, data.into()).await,
            Err(e) => Err(e),
        };
        checked.map_err(|e| match e {
            AppError::Rejected(code, _) => code.to_string(),
            other => panic!("{other:?}"),
        })
    }

    const JPEG: &[u8] = b"not a real image";

    #[tokio::test]
    async fn only_books_that_are_what_they_claim_are_accepted() {
        let comic = || zip(&[("1.jpg", JPEG)]);
        let program = |rest: &[u8]| [b"MZ\x90\0".as_slice(), rest].concat();
        for (name, data, expected) in [
            ("a.epub", sample_epub(&["x"]), Ok("EPUB")),
            ("a.pdf", sample_pdf(&["x"]), Ok("PDF")),
            ("a.pdf", b"\n%PDF-1.4 damaged".to_vec(), Ok("PDF")),
            ("a.CBZ", comic(), Ok("CBZ")),
            ("a.cbr", rar(&[("1.jpg", JPEG)]), Ok("CBR")),
            // Common mistakes, which readers put up with.
            ("a.cbr", comic(), Ok("CBZ")),
            ("a.cbz", rar(&[("1.jpg", JPEG)]), Ok("CBR")),
            ("a.exe", program(b""), Err("unsupported_format")),
            ("a.mobi", b"BOOKMOBI".to_vec(), Err("wrong_content")),
            ("a.kfx", b"CONT".to_vec(), Err("unsupported_format")),
            ("a", sample_pdf(&["x"]), Err("unsupported_format")),
            ("a.epub", program(b""), Err("wrong_content")),
            ("a.pdf", program(b"%PDF-1.4"), Err("wrong_content")),
            ("a.cbz", program(&comic()), Err("wrong_content")),
            ("a.cbr", b"\x7fELF".to_vec(), Err("wrong_content")),
            ("a.pdf", Vec::new(), Err("wrong_content")),
            ("a.pdf", sample_epub(&["x"]), Err("wrong_content")),
            ("a.cbz", sample_epub(&["x"]), Err("wrong_content")),
            ("a.epub", comic(), Err("wrong_content")),
            ("a.cbz", zip(&[("a.txt", b"x")]), Err("no_images")),
            ("a.epub", b"PK\x03\x04 cut".to_vec(), Err("damaged")),
            ("a.epub", zip(&[(CONTAINER, b"<x/>")]), Err("damaged")),
        ] {
            let found = check(name, data).await.map(|(format, _)| format);
            assert_eq!(found, expected.map_err(str::to_string), "{name}");
        }
    }

    #[tokio::test]
    async fn archives_with_too_many_files_are_refused() {
        let names: Vec<String> = (0..=MAX_ENTRIES).map(|i| format!("{i}.jpg")).collect();
        let mut files: Vec<(&str, &[u8])> = names.iter().map(|n| (&**n, JPEG)).collect();
        let code = "archive_limits".to_string();
        assert_eq!(check("a.cbz", zip(&files)).await.unwrap_err(), code);
        files.pop();
        assert!(check("a.cbz", zip(&files)).await.is_ok());
    }

    /// An EPUB with these parts of its package document, and these files.
    fn with_cover(meta: &str, manifest: &str, rest: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
        let package = format!(
            "<package xmlns='http://www.idpf.org/2007/opf'><metadata>{meta}</metadata>\
             <manifest>{manifest}</manifest>{rest}</package>"
        );
        let container = b"<container><rootfile full-path='OPS/a.opf'/></container>";
        let mut all: Vec<(&str, &[u8])> =
            vec![(CONTAINER, container), ("OPS/a.opf", package.as_bytes())];
        all.extend_from_slice(files);
        zip(&all)
    }

    #[test]
    fn a_package_with_a_document_type_and_entities_is_read() {
        let container = "<?xml version='1.0'?><!DOCTYPE container>\
            <container><rootfile full-path='a.opf'/></container>";
        let package = "<?xml version='1.0'?><!DOCTYPE package PUBLIC \
            '+//ISBN 0-9673008-1-9//DTD OEB 1.2 Package//EN' 'http://openebook.org/oebpkg12.dtd'>\
            <package xmlns:dc='http://purl.org/dc/elements/1.1/'><metadata>\
            <dc:title>L&rsquo;&Eacute;t&eacute; &amp; l&#8217;hiver</dc:title>\
            <dc:date>0101-01-01T00:00:00+00:00</dc:date></metadata>\
            <manifest><item id='c' href='c.html'/></manifest>\
            <spine><itemref idref='c'/></spine></package>";
        let book = zip(&[
            (CONTAINER, container.as_bytes()),
            ("a.opf", package.as_bytes()),
            ("c.html", b"<p>Some text</p>"),
        ]);
        let meta = of_epub(&book).unwrap();
        assert_eq!(meta.title, "L\u{2019}Été & l\u{2019}hiver");
        assert_eq!(meta.pubdate, None, "Calibre knew none");
        assert_eq!(crate::text::epub(&book).unwrap()[0].text, "Some text");
    }

    #[test]
    fn a_day_is_that_of_the_place_where_it_was_written() {
        for (written, expected) in [
            ("2009-12-31T23:00:00+00:00", Some("2010-01-01")),
            ("2024-02-28T22:00:00Z", Some("2024-02-29")),
            ("2023-06-30T18:30:00+00:00", Some("2023-07-01")),
            // West of Greenwich, and in the middle of a day.
            ("2010-01-01T05:00:00+00:00", Some("2010-01-01")),
            ("2010-01-01T12:00:00Z", Some("2010-01-01")),
            // A moment, and a place that is told.
            ("2010-01-01T21:14:07Z", Some("2010-01-01")),
            ("2010-01-01T23:00:00+01:00", Some("2010-01-01")),
            ("2010-01-01", Some("2010-01-01")),
            ("2010-01", Some("2010-01")),
            ("0101-01-01T00:00:00+00:00", None),
            ("2010-13-01T23:00:00Z", Some("2010")),
        ] {
            assert_eq!(date(written).as_deref(), expected, "{written}");
        }
    }

    #[test]
    fn a_package_in_an_old_encoding_is_read() {
        let container = "<?xml version='1.0' encoding='ISO-8859-1'?><!-- \u{e9} -->\
            <container><rootfile full-path='a.opf'/></container>";
        let package = |encoding: &str| {
            format!(
                "<?xml version='1.0'{encoding}?>\
                 <package xmlns:dc='http://purl.org/dc/elements/1.1/'><metadata>\
                 <dc:title>\u{c9}t\u{e9}</dc:title></metadata>\
                 <manifest><item id='c' href='c.html'/></manifest>\
                 <spine><itemref idref='c'/></spine></package>"
            )
        };
        let latin = |text: &str| -> Vec<u8> { text.chars().map(|c| c as u8).collect() };
        let wide = |text: &str| -> Vec<u8> {
            let units = text.encode_utf16().flat_map(u16::to_le_bytes);
            [0xFF, 0xFE].into_iter().chain(units).collect()
        };
        let title = |package: Vec<u8>| {
            let files: [(&str, &[u8]); 3] = [
                (CONTAINER, &latin(container)),
                ("a.opf", &package),
                ("c.html", b"<p>Some text</p>"),
            ];
            of_epub(&zip(&files)).map(|meta| meta.title).ok()
        };
        let summer = Some("\u{c9}t\u{e9}".to_string());
        assert_eq!(title(latin(&package(" encoding=\"ISO-8859-1\""))), summer);
        assert_eq!(title(wide(&package(" encoding='UTF-16'"))), summer);
        assert_eq!(title(package(" encoding='utf-8'").into_bytes()), summer);
        // Nothing tells what it is.
        assert_eq!(title(latin(&package(""))), None);
    }

    #[test]
    fn a_file_without_a_title_has_a_name_in_no_language() {
        assert_eq!(title_from_filename("My_book.v2.epub"), "My book v2");
        assert_eq!(title_from_filename("___.epub"), "___.epub");
        assert_eq!(title_from_filename(""), "?");
    }

    #[test]
    fn the_cover_of_an_epub_is_found_when_it_is_not_named() {
        let good = image(ImageFormat::Jpeg, 600, 800);
        let other = image(ImageFormat::Jpeg, 640, 800);
        let logo = image(ImageFormat::Png, 60, 60);
        let page = |body: &str| {
            format!(
                "<?xml version='1.0'?><!DOCTYPE html PUBLIC '-//W3C//DTD XHTML 1.1//EN' 'x.dtd'>\
                 <html><head><title>Cover</title></head><body>{body}</body></html>"
            )
        };
        let alone = page("<div><img src='../images/a%20b.jpg' alt='Cover'/></div>&nbsp;");
        let drawn = page("<svg><image xlink:href='../images/a%20b.jpg'/></svg>");
        let with_text = page("<h1>Chapter 1</h1><img src='../images/a%20b.jpg'/>");
        let two = page("<img src='../images/a%20b.jpg'/><img src='../images/o.jpg'/>");
        let small = page("<img src='../images/logo.png'/>");
        let items = "<item id='p' href='text/p.xhtml' media-type='application/xhtml+xml'/>\
             <item id='i' href='images/a%20b.jpg' media-type='image/jpeg'/>\
             <item id='o' href='images/o.jpg' media-type='image/jpeg'/>";
        let spine = "<spine><itemref idref='p'/></spine>";
        let guide = "<guide><reference type='cover' href='text/p.xhtml#top'/></guide>";
        let named = |id: &str| format!("<meta name='cover' content='{id}'/>");
        let cover = |meta: &str, manifest: &str, rest: &str, page: &str| {
            let files: [(&str, &[u8]); 5] = [
                ("OPS/text/p.xhtml", page.as_bytes()),
                ("OPS/images/a b.jpg", &good),
                ("OPS/images/o.jpg", &other),
                ("OPS/images/logo.png", &logo),
                ("OPS/images/damaged.jpg", &good[..200]),
            ];
            let found = of_epub(&with_cover(meta, manifest, rest, &files)).unwrap();
            found.cover.map(|cover| cover == good)
        };

        // The first page, if it shows nothing else.
        assert_eq!(cover("", items, spine, &alone), Some(true));
        assert_eq!(cover("", items, spine, &drawn), Some(true));
        for page in [&with_text, &two, &small, &page("<p>Text</p>")] {
            assert_eq!(cover("", items, spine, page), None, "{page}");
        }
        // The page that the guide names can have a title.
        assert_eq!(cover("", items, guide, &with_text), Some(true));
        for page in [&two, &small] {
            assert_eq!(cover("", items, guide, page), None, "{page}");
        }
        // The name of an image.
        let called = items.replace("id='i'", "id='Cover'");
        assert_eq!(cover("", &called, spine, &with_text), Some(true));
        // What the package names comes first.
        let declared = named("o");
        assert_eq!(cover(&declared, items, spine, &alone), Some(false));
        let declared = items.replace("id='o'", "id='o' properties='cover-image'");
        assert_eq!(cover("", &declared, spine, &alone), Some(false));
        // Common mistakes: an address, and the page of the cover.
        let mistake = named("images/a%20b.jpg");
        assert_eq!(cover(&mistake, items, spine, &two), Some(true));
        assert_eq!(cover(&named("p"), items, "", &with_text), Some(true));
        // What cannot be read does not stop the search, nor the book.
        let broken = "<item id='d' href='images/damaged.jpg' media-type='image/jpeg'/>\
             <item id='gone' href='gone.jpg' properties='cover-image'/>";
        let broken = format!("{broken}{items}");
        assert_eq!(cover(&named("d"), &broken, spine, &alone), Some(true));
        let lost = page("<img src='../gone.jpg'/>");
        assert_eq!(cover(&named("d"), &broken, spine, &lost), None);
    }

    #[tokio::test]
    async fn an_epub_gives_its_metadata() {
        let package = "<package xmlns='http://www.idpf.org/2007/opf' \
             xmlns:opf='http://www.idpf.org/2007/opf' \
             xmlns:dc='http://purl.org/dc/elements/1.1/'><metadata>\
             <dc:title> A  book\n</dc:title><dc:creator>Ada</dc:creator><dc:creator>Bob</dc:creator>\
             <dc:language>en</dc:language><dc:subject>Maths</dc:subject><dc:subject>Maths</dc:subject>\
             <dc:date opf:event='modification'>2020-01-01</dc:date><dc:date>1843-10</dc:date>\
             <meta name='calibre:series' content='Notes'/><meta name='calibre:series_index' content='2.5'/>\
             </metadata><manifest><item id='c' href='my%20cover.png' properties='cover-image'/>\
             </manifest></package>";
        let container = "<container><rootfile full-path='OPS/a.opf'/></container>";
        let png = image(ImageFormat::Png, 30, 40);
        let data = zip(&[
            (CONTAINER, container.as_bytes()),
            ("OPS/a.opf", package.as_bytes()),
            ("OPS/my cover.png", &png),
        ]);
        let (_, mut meta) = check("file.epub", data).await.unwrap();
        assert!(meta.cover.take().unwrap().starts_with(&[0xFF, 0xD8]));
        let expected = ExtractedMeta {
            title: "A book".into(),
            authors: vec!["Ada".into(), "Bob".into()],
            language: Some("en".into()),
            series: Some("Notes".into()),
            series_index: Some(2.5),
            pubdate: Some("1843-10".into()),
            tags: vec!["Maths".into()],
            ..ExtractedMeta::default()
        };
        assert_eq!(meta, expected);
    }

    #[tokio::test]
    async fn a_comic_gives_its_metadata() {
        let info = "\u{feff}<?xml version='1.0' encoding='utf-8'?><ComicInfo>\
            <Series>Tintin</Series><Number>4</Number><Year>1934</Year><Month>10</Month>\
            <Writer>Hergé, Ada</Writer><Penciller>Hergé</Penciller><Genre>Adventure, Travel</Genre>\
            <Publisher>Casterman</Publisher><LanguageISO>fr</LanguageISO>\
            <Summary>One.\nTwo.</Summary></ComicInfo>";
        let page = image(ImageFormat::Jpeg, 30, 40);
        let files: &[(&str, &[u8])] = &[
            ("2.jpg", b"second"),
            ("1.jpg", &page),
            ("ComicInfo.xml", info.as_bytes()),
        ];
        for (name, data) in [("a.cbz", zip(files)), ("a.cbr", rar(files))] {
            let (_, meta) = check(name, data).await.unwrap();
            let expected = ExtractedMeta {
                title: "Tintin #4".into(),
                authors: vec!["Hergé".into(), "Ada".into()],
                roles: Roles::from([
                    (Role::Writer, vec!["Hergé".into(), "Ada".into()]),
                    (Role::Artist, vec!["Hergé".into()]),
                ]),
                language: Some("fr".into()),
                publisher: Some("Casterman".into()),
                description: Some("One.\nTwo.".into()),
                series: Some("Tintin".into()),
                series_index: Some(4.0),
                pubdate: Some("1934-10".into()),
                tags: vec!["Adventure".into(), "Travel".into()],
                cover: Some(page.clone()),
                ..ExtractedMeta::default()
            };
            assert_eq!(meta, expected);
        }
        // Neither a damaged description nor a damaged page prevents the upload.
        let data = zip(&[("1.jpg", JPEG), ("ComicInfo.xml", b"<oops")]);
        let (_, meta) = check("My_comic.cbz", data).await.unwrap();
        assert_eq!((&*meta.title, meta.cover), ("My comic", None));
    }

    #[test]
    fn pdf_titles_and_authors_are_sorted_out() {
        let info = |title: &str, author: &str| format!("Title:    {title}\nAuthor:   {author}\n");
        let read = |info: &str| {
            let (title, authors) = pdf_info(info, "");
            (title.unwrap_or_default(), authors.join("|"))
        };
        for (title, author, expected) in [
            ("A title", "Ada Lovelace", ("A title", "Ada Lovelace")),
            ("Microsoft Word - a.doc", "", ("", "")),
            ("thesis.dvi", "A B; C D & E F", ("", "A B|C D|E F")),
            ("Untitled", "A B, C D and E F", ("", "A B|C D|E F")),
            ("T", "Dumas, Alexandre", ("T", "Dumas, Alexandre")),
        ] {
            let found = read(&info(title, author));
            assert_eq!((&*found.0, &*found.1), expected);
        }
        let xmp = "<?xpacket begin='' id='x'?><x:xmpmeta xmlns:x='adobe:ns:meta/' \
            xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#' \
            xmlns:dc='http://purl.org/dc/elements/1.1/'><rdf:RDF><rdf:Description>\
            <dc:title><rdf:Alt><rdf:li xml:lang='x-default'>Real</rdf:li></rdf:Alt></dc:title>\
            <dc:creator><rdf:Seq><rdf:li>Lovelace, Ada</rdf:li><rdf:li>Bob</rdf:li></rdf:Seq></dc:creator>\
            </rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end='w'?>\n";
        assert_eq!(
            pdf_info(&info("a.doc", "Someone"), xmp),
            (
                Some("Real".into()),
                vec!["Lovelace, Ada".into(), "Bob".into()]
            )
        );
        // Each level would give the whole text again.
        let deep = |name: &str| {
            let (starts, ends) = (
                format!("<{name}>").repeat(30),
                format!("</{name}>").repeat(30),
            );
            let text = "a".repeat(1 << 20);
            format!("<x xmlns:dc='{DC_NS}'>{starts}{text}{ends}</x>")
        };
        let found = xmp_isbns(&deep("isbn"));
        assert_eq!(found.len(), 1);
        let title = deep("li")
            .replace("<x xmlns", "<dc:title xmlns")
            .replace("</x>", "</dc:title>");
        assert!(pdf_info("", &title).0.is_some());
    }

    /// Needs Poppler; without it, checks that the PDF is accepted all the same.
    #[tokio::test]
    async fn a_pdf_gives_its_metadata() {
        let text = String::from_utf8(sample_pdf(&["x"])).unwrap();
        let information = "9 0 obj<</Title(On engines)/Author(Ada Lovelace; Bob)>>endobj\ntrailer";
        let data = text.replacen("trailer", information, 1).replacen(
            "trailer<<",
            "trailer<</Info 9 0 R",
            1,
        );
        let (_, meta) = check("some_file.pdf", data.into_bytes()).await.unwrap();
        if std::process::Command::new("pdfinfo")
            .arg("-v")
            .output()
            .is_ok()
        {
            assert_eq!(meta.title, "On engines");
            assert_eq!(meta.authors, ["Ada Lovelace", "Bob"]);
            assert!(meta.cover.unwrap().starts_with(&[0xFF, 0xD8]));
        } else {
            assert_eq!(meta.title, "some file");
        }
        let (_, meta) = check("some_file.pdf", sample_pdf(&["x"])).await.unwrap();
        assert_eq!((&*meta.title, meta.authors.len()), ("some file", 0));
    }

    #[sqlx::test]
    async fn uploads_are_checked_and_described(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let refused = app.upload(&writer, library, "a.epub", b"MZ program").await;
        assert_eq!(refused, StatusCode::BAD_REQUEST);
        let count = "SELECT count(*) FROM books";
        let books: i64 = sqlx::query_scalar(count).fetch_one(&pool).await.unwrap();
        assert_eq!(books, 0);

        let info = "<ComicInfo><Title>Le Lotus bleu</Title><Series>Tintin</Series>\
            <Number>5</Number><Year>1936</Year><Writer>Hergé</Writer><Genre>Adventure</Genre>\
            </ComicInfo>";
        let page = image(ImageFormat::Png, 30, 40);
        let data = zip(&[("1.png", &page), ("ComicInfo.xml", info.as_bytes())]);
        let status = app.upload(&writer, library, "scan.cbr", &data).await;
        assert_eq!(status, StatusCode::OK);
        let list = app
            .get_json(&writer, &format!("/libraries/{library}/books"))
            .await;
        let id = list["books"][0]["id"].as_str().unwrap();
        let book: Value = app.get_json(&writer, &format!("/books/{id}")).await;
        assert_eq!(book["title"], "Le Lotus bleu");
        assert_eq!(book["authors"], serde_json::json!(["Hergé"]));
        assert_eq!(book["series"], "Tintin");
        assert_eq!(book["series_index"], 5.0);
        assert_eq!(book["tags"], serde_json::json!(["Adventure"]));
        assert_eq!(book["formats"][0]["format"], "CBZ");
        assert_eq!(book["pubdate"], "1936");
        let (status, cover) = app.get(&writer, &format!("/books/{id}/cover")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(cover.starts_with(&[0xFF, 0xD8]));
    }

    #[test]
    fn a_file_does_not_give_too_many_names() {
        let names = |n: usize| (0..n).map(|i| format!("{i:0500}")).collect::<Vec<_>>();
        let mut meta = ExtractedMeta {
            authors: names(100),
            tags: names(50),
            roles: Roles::from([(Role::Writer, names(500))]),
            ..ExtractedMeta::default()
        };
        meta.bound();
        assert_eq!((meta.authors.len(), meta.tags.len()), (100, 31));
        assert!(meta.roles.is_empty());
    }
}
