//! The newer format (KF8, AZW3): pages of HTML cut into pieces, with their styles and fonts.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;

use super::container::{part, u32_at, Header, Records};
use super::epub::{Book, File, Line};
use super::index::{self, Chapter, Index, Place};
use super::tidy::{self, Tag};
use crate::archive::{damaged, too_large, MAX_ENTRIES};
use crate::error::AppError;

const MAX_FONT: u64 = 64 << 20;
/// Pieces of a page are put into each other: each one moves those after it.
const MAX_MOVED: usize = 4 << 30;

struct Page {
    /// Where it starts and ends in the text, once its pieces are together.
    start: usize,
    end: usize,
    html: String,
}

struct Reader<'a> {
    pages: Vec<Page>,
    /// Where each fragment is in the text.
    fragments: Vec<usize>,
    /// Styles and drawings: the text without the pages.
    flows: Vec<&'a [u8]>,
    resources: Vec<Option<File>>,
}

pub fn read(records: &Records, header: &Header) -> Result<Book, AppError> {
    let text = header.read_text(records)?;
    let flows = flows(records, header, &text)?;
    let (pages, fragments) = pages(records, header, flows[0])?;
    let reader = Reader {
        pages,
        fragments,
        flows,
        resources: resources(records, header)?,
    };
    let chapters = index::chapters(records, header);
    Ok(reader.book(header, chapters))
}

fn flows<'a>(
    records: &Records,
    header: &Header,
    text: &'a [u8],
) -> Result<Vec<&'a [u8]>, AppError> {
    let table = match header.flows {
        Some(n) => records.get(header.first + n)?,
        None => return Ok(vec![text]),
    };
    if !table.starts_with(b"FDST") {
        return Ok(vec![text]);
    }
    let count = u32_at(table, 8)? as usize;
    let mut flows = Vec::new();
    for n in 0..count.min(MAX_ENTRIES) {
        let (start, end) = (u32_at(table, 12 + 8 * n)?, u32_at(table, 16 + 8 * n)?);
        // The last one can say more than there is.
        let end = (end as usize).min(text.len());
        flows.push(text.get(start as usize..end).ok_or_else(damaged)?);
    }
    match flows.is_empty() {
        true => Ok(vec![text]),
        false => Ok(flows),
    }
}

/// Puts the pages together again: a skeleton, and pieces to insert in it.
fn pages(
    records: &Records,
    header: &Header,
    text: &[u8],
) -> Result<(Vec<Page>, Vec<usize>), AppError> {
    let Some(skeletons) = header.skeletons else {
        let html = header.decode(text);
        let page = Page {
            start: 0,
            end: text.len(),
            html,
        };
        return Ok((vec![page], Vec::new()));
    };
    let skeletons = Index::read(records, header, skeletons)?;
    let pieces = match header.fragments {
        Some(fragments) => Index::read(records, header, fragments)?.entries,
        None => Vec::new(),
    };
    if skeletons.entries.len() > MAX_ENTRIES {
        return Err(damaged());
    }
    let mut left = pieces.iter();
    let mut fragments = Vec::with_capacity(pieces.len());
    let mut pages = Vec::new();
    let mut moved = 0;
    for skeleton in &skeletons.entries {
        let value = |tag, number| skeleton.value(tag, number).ok_or_else(damaged);
        let (count, start, len) = (value(1, 0)?, value(6, 0)?, value(6, 1)?);
        let mut html = part(text, start, len)?.to_vec();
        let mut at = start + len;
        for piece in left.by_ref().take(count) {
            let place = std::str::from_utf8(&piece.name).ok();
            let place: usize = place
                .and_then(|n| n.trim().parse().ok())
                .ok_or_else(damaged)?;
            let len = piece.value(6, 1).ok_or_else(damaged)?;
            let content = part(text, at, len)?;
            let inside = place.checked_sub(start).filter(|n| *n <= html.len());
            let inside = inside.ok_or_else(damaged)?;
            moved += html.len() - inside;
            if moved > MAX_MOVED {
                return Err(too_large());
            }
            html.splice(inside..inside, content.iter().copied());
            fragments.push(place);
            at += len;
        }
        let html = header.decode(&html);
        pages.push(Page {
            start,
            end: at,
            html,
        });
    }
    match pages.is_empty() {
        true => Err(damaged()),
        false => Ok((pages, fragments)),
    }
}

/// Images and fonts, by the number that the pages give: one that is something else counts too.
fn resources(records: &Records, header: &Header) -> Result<Vec<Option<File>>, AppError> {
    let mut numbers = Vec::new();
    if header.first > 0 {
        // Those of a file that holds both formats are with the older one.
        if let Some(first) = Header::read(records, 0)?.images {
            numbers.extend(first..header.first - 1);
        }
    }
    if let Some(first) = header.images {
        numbers.extend(header.first + first..records.len());
    }
    let mut unpacked = 0;
    let mut files = Vec::new();
    for (n, number) in numbers.into_iter().enumerate() {
        let file = resource(records.get(number)?, n + 1);
        unpacked += file.as_ref().map_or(0, |file| file.content.len());
        if unpacked > super::MAX_FILES {
            return Err(too_large());
        }
        files.push(file);
    }
    Ok(files)
}

pub fn image_kind(data: &[u8]) -> Option<(&'static str, &'static str)> {
    Some(match data {
        [0xff, 0xd8, 0xff, ..] => ("jpg", "image/jpeg"),
        [0x89, b'P', b'N', b'G', ..] => ("png", "image/png"),
        [b'G', b'I', b'F', b'8', ..] => ("gif", "image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => ("webp", "image/webp"),
        // Two letters alone could be anything.
        [b'B', b'M', a, b, c, d, ..]
            if u32::from_le_bytes([*a, *b, *c, *d]) as usize <= data.len() + 3 =>
        {
            ("bmp", "image/bmp")
        }
        _ => return None,
    })
}

fn resource(data: &[u8], number: usize) -> Option<File> {
    if data.starts_with(b"FONT") {
        let content = font(data)?;
        let (extension, kind) = match content.get(..4)? {
            b"OTTO" => ("otf", "font/otf"),
            b"wOFF" => ("woff", "font/woff"),
            _ => ("ttf", "font/ttf"),
        };
        let name = format!("fonts/{number:05}.{extension}");
        return Some(File {
            name,
            kind,
            content,
        });
    }
    let (extension, kind) = image_kind(data)?;
    let name = format!("images/{number:05}.{extension}");
    Some(File {
        name,
        kind,
        content: data.to_vec(),
    })
}

/// Fonts are packed, and their start is hidden with a key that comes with them. That is no
/// protection: Amazon does it to all of them.
fn font(data: &[u8]) -> Option<Vec<u8>> {
    let number = |at| u32_at(data, at).ok().map(|n| n as usize);
    let (size, flags, start) = (number(4)?, number(8)?, number(12)?);
    let mut content = data.get(start..)?.to_vec();
    if flags & 2 != 0 {
        let (len, at) = (number(16)?, number(20)?);
        let key = part(data, at, len).ok().filter(|key| !key.is_empty())?;
        let key = key.iter().cycle();
        content
            .iter_mut()
            .take(1040)
            .zip(key)
            .for_each(|(byte, key)| *byte ^= key);
    }
    if flags & 1 != 0 {
        let mut font = Vec::new();
        let packed = flate2::read::ZlibDecoder::new(&content[..]);
        let limit = (size as u64).min(MAX_FONT);
        packed.take(limit).read_to_end(&mut font).ok()?;
        content = font;
    }
    Some(content)
}

/// A number written with the digits and the first letters.
fn base32(text: &str) -> Option<usize> {
    usize::from_str_radix(text, 32).ok()
}

/// What these files have for addresses.
enum Address {
    Position(usize, usize),
    Flow(usize, bool),
    Resource(usize),
}

fn address(url: &str) -> Option<Address> {
    let mut parts = url.strip_prefix("kindle:")?.split([':', '?']);
    Some(match parts.next()? {
        "pos" => {
            parts.next().filter(|word| *word == "fid")?;
            let fragment = base32(parts.next()?)?;
            parts.next().filter(|word| *word == "off")?;
            Address::Position(fragment, base32(parts.next()?)?)
        }
        "flow" => Address::Flow(base32(parts.next()?)?, url.contains("mime=text/css")),
        "embed" => Address::Resource(base32(parts.next()?)?),
        _ => return None,
    })
}

fn page_name(number: usize) -> String {
    format!("page{number:05}.xhtml")
}

/// Gives a name to the elements that links lead to. One that has none gets one.
pub struct Targets {
    /// The places that are wanted, and the name of what is there.
    names: BTreeMap<usize, Option<String>>,
    last: Option<(usize, String)>,
}

impl Targets {
    pub fn new(wanted: impl IntoIterator<Item = usize>) -> Self {
        Self {
            names: wanted.into_iter().map(|at| (at, None)).collect(),
            last: None,
        }
    }

    /// To call with each opening tag, in order, and always in the same way. A place in a text is
    /// that of the element that started before it.
    pub fn see(&mut self, tag: &mut Tag) {
        let is_shown = !matches!(
            tag.name.as_str(),
            "html" | "head" | "body" | "title" | "meta" | "link" | "style" | ""
        ) && !tag.name.contains(':');
        if !is_shown {
            return;
        }
        let given = tag.get("id").map(str::to_string);
        let given = given.unwrap_or_else(|| format!("at{}", tag.at));
        let from = self.last.as_ref().map_or(0, |(at, _)| at + 1);
        for (at, found) in self.names.range_mut(from..=tag.at) {
            *found = match &self.last {
                Some((_, last)) if *at < tag.text_end => Some(last.clone()),
                // It is before all that is shown: the page itself.
                None if *at < tag.text_end => None,
                _ => Some(given.clone()),
            };
        }
        self.last = Some((tag.at, given));
    }

    /// The places after the last element.
    pub fn end(&mut self) {
        if let Some((at, name)) = &self.last {
            for (_, found) in self.names.range_mut(at + 1..) {
                *found = Some(name.clone());
            }
        }
    }

    pub fn get(&self, at: usize) -> Option<&str> {
        self.names.get(&at)?.as_deref()
    }

    /// The names that were given to elements without any.
    pub fn given(&self) -> impl Iterator<Item = &str> {
        self.names.values().flatten().map(String::as_str)
    }
}

impl Reader<'_> {
    fn book(mut self, header: &Header, chapters: Vec<Chapter>) -> Book {
        let title = header.title().unwrap_or_default();
        // First, all the places that something leads to.
        let mut wanted: Vec<Vec<usize>> = self.pages.iter().map(|_| Vec::new()).collect();
        for page in &self.pages {
            tidy::page(&page.html, false, "", |tag| {
                for (_, value) in &tag.attributes {
                    if let Some((page, at)) = self.place(value) {
                        wanted[page].push(at);
                    }
                }
            });
        }
        fn all<'a>(chapters: &'a [Chapter], found: &mut Vec<&'a Place>) {
            for chapter in chapters {
                found.push(&chapter.place);
                all(&chapter.chapters, found);
            }
        }
        let mut places = Vec::new();
        all(&chapters, &mut places);
        for place in places {
            if let Some((page, at)) = self.find(*place) {
                wanted[page].push(at);
            }
        }
        let targets: Vec<Targets> = (self.pages.iter().zip(wanted))
            .map(|(page, wanted)| {
                let mut targets = Targets::new(wanted);
                tidy::page(&page.html, false, "", |tag| targets.see(tag));
                targets.end();
                targets
            })
            .collect();

        let mut used: HashMap<usize, String> = HashMap::new();
        let mut pages = Vec::new();
        for (n, page) in self.pages.iter().enumerate() {
            let given: std::collections::HashSet<&str> = targets[n].given().collect();
            let html = tidy::page(&page.html, false, &title, |tag| {
                tag.take("aid");
                let name = format!("at{}", tag.at);
                if tag.get("id").is_none() && given.contains(name.as_str()) {
                    tag.set("id", name);
                }
                for (_, value) in &mut tag.attributes {
                    if value.starts_with("kindle:") {
                        *value = self.href(value, &targets, &mut used).unwrap_or_default();
                    } else if value.contains("kindle:") {
                        *value = self.style(value, &targets, &mut used);
                    }
                }
            });
            pages.push((page_name(n), self.style(&html, &targets, &mut used)));
        }

        let mut files = Vec::new();
        // A style can ask for another one.
        let mut done = 0;
        while let Some((number, name)) = {
            let mut left: Vec<_> = used.iter().filter(|(_, name)| !name.is_empty()).collect();
            left.sort();
            left.first().map(|(n, name)| (**n, name.to_string()))
        } {
            used.insert(number, String::new());
            done += 1;
            if done > MAX_ENTRIES {
                break;
            }
            let content = header.decode(self.flows[number]);
            let is_style = name.ends_with(".css");
            let mut asked = HashMap::new();
            let content = self.style(&content, &targets, &mut asked);
            for (n, name) in asked {
                used.entry(n).or_insert(name);
            }
            files.push(File {
                name,
                kind: if is_style {
                    "text/css"
                } else {
                    "image/svg+xml"
                },
                content: content.into_bytes(),
            });
        }
        let contents = self.lines(chapters, &targets);
        files.extend(self.resources.drain(..).flatten());
        Book {
            title,
            isbns: Vec::new(),
            language: header.language(),
            is_rtl: header.text(527).as_deref() == Some("rtl"),
            pages,
            files,
            contents,
        }
    }

    fn find(&self, place: Place) -> Option<(usize, usize)> {
        let at = match place {
            Place::Text(at) => at,
            Place::Fragment(fragment, after) => self.fragments.get(fragment)?.checked_add(after)?,
        };
        let page = self.pages.partition_point(|page| page.end <= at);
        let start = self.pages.get(page).filter(|page| page.start <= at)?.start;
        Some((page, at - start))
    }

    fn place(&self, url: &str) -> Option<(usize, usize)> {
        match address(url)? {
            Address::Position(fragment, after) => self.find(Place::Fragment(fragment, after)),
            _ => None,
        }
    }

    fn href(
        &self,
        url: &str,
        targets: &[Targets],
        used: &mut HashMap<usize, String>,
    ) -> Option<String> {
        match address(url)? {
            Address::Position(..) => {
                let (page, at) = self.place(url)?;
                Some(link(&page_name(page), targets[page].get(at)))
            }
            Address::Flow(number, is_style) => {
                self.flows.get(number).filter(|_| number > 0)?;
                let extension = if is_style { "css" } else { "svg" };
                let name = format!("flow{number:05}.{extension}");
                used.entry(number).or_insert_with(|| name.clone());
                Some(name)
            }
            Address::Resource(number) => {
                let file = self.resources.get(number.checked_sub(1)?)?.as_ref()?;
                Some(file.name.clone())
            }
        }
    }

    /// Replaces the addresses in a style, which has them between brackets or quotes.
    fn style(&self, css: &str, targets: &[Targets], used: &mut HashMap<usize, String>) -> String {
        let mut out = String::with_capacity(css.len());
        let mut rest = css;
        while let Some(at) = rest.find("kindle:") {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            let is_part = |c: char| c.is_ascii_alphanumeric() || ":?=/+-._".contains(c);
            let len = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
            let url = &rest[..len];
            match address(url) {
                Some(_) => out.push_str(&self.href(url, targets, used).unwrap_or_default()),
                None => out.push_str(url),
            }
            rest = &rest[len..];
        }
        out.push_str(rest);
        out
    }

    fn lines(&self, chapters: Vec<Chapter>, targets: &[Targets]) -> Vec<Line> {
        let mut lines = Vec::new();
        for chapter in chapters {
            let below = self.lines(chapter.chapters, targets);
            match self.find(chapter.place) {
                Some((page, at)) => lines.push(Line {
                    title: chapter.title,
                    href: link(&page_name(page), targets[page].get(at)),
                    lines: below,
                }),
                None => lines.extend(below),
            }
        }
        lines
    }
}

pub fn link(page: &str, id: Option<&str>) -> String {
    match id {
        Some(id) => format!("{page}#{id}"),
        None => page.to_string(),
    }
}
