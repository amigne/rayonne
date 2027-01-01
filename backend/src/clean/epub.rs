//! What can be left out of an EPUB, or made smaller.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::Range;

use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use super::log::{Code, Log};
use super::refs::{self, Ref};
use super::{
    images, is_epub, is_junk, png_name, read, Change, Entry, Hidden, Kept, Plan, Reason, Source,
    MAX_HIDDEN,
};
use crate::text::resolve;

/// All the pages, style sheets and other texts of a book, which stay in memory.
pub(super) const MAX_TEXTS: usize = 128 << 20;
/// Tags and attributes of these texts, which take many times more room once read.
const MAX_MARKS: usize = 4_000_000;
/// In the lists of all the packages together.
const MAX_LISTED: usize = 500_000;
/// Fonts can be read by anyone who has the book: this is no protection.
const FONTS_ONLY: [&str; 2] = [
    "http://www.idpf.org/2008/embedding",
    "http://ns.adobe.com/pdf/enc#RC",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Class {
    Markup,
    Css,
    Image,
    Font,
    Media,
    Script,
    /// Anything else, which can name files in its own way.
    Other,
}

pub(super) fn class(name: &str, content: &[u8]) -> Class {
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let extension = extension.unwrap_or_default();
    if images::kind(content).is_some() {
        return Class::Image;
    }
    let fonts: [&[u8]; 6] = [b"\0\x01\0\0", b"OTTO", b"wOFF", b"wOF2", b"ttcf", b"true"];
    if fonts.iter().any(|start| content.starts_with(start)) {
        return Class::Font;
    }
    match extension.as_str() {
        "css" => return Class::Css,
        "js" | "mjs" => return Class::Script,
        "xhtml" | "html" | "htm" | "xml" | "opf" | "ncx" | "svg" | "smil" | "pls" => {
            return Class::Markup
        }
        // Protected fonts have no known start.
        "otf" | "ttf" | "woff" | "woff2" => return Class::Font,
        "mp3" | "m4a" | "m4b" | "mp4" | "m4v" | "ogg" | "oga" | "ogv" | "opus" | "webm" | "wav"
        | "aac" => return Class::Media,
        _ => {}
    }
    let start = content.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(content);
    match start.iter().find(|b| !b.is_ascii_whitespace()) {
        Some(b'<') => Class::Markup,
        _ => Class::Other,
    }
}

/// A page, a style sheet or another text.
pub(super) struct Doc {
    pub class: Class,
    /// Where its addresses start from.
    pub folder: String,
    pub text: String,
    pub refs: Vec<Ref>,
    pub scripts: Vec<String>,
    loose: Vec<String>,
    /// Its addresses do not start from its folder.
    pub based: bool,
}

impl Doc {
    pub fn new(name: &str, class: Class, content: &[u8]) -> Self {
        let (text, editable) = match (utf_16(content), std::str::from_utf8(content)) {
            (Some(encoding), _) => (encoding.decode(content).0.into_owned(), false),
            (None, Ok(text)) => (text.to_string(), !declares_other(text)),
            // Another encoding, which the start of the file may give.
            (None, Err(_)) => (encoding_rs::UTF_8.decode(content).0.into_owned(), false),
        };
        let folder = match name.rsplit_once('/') {
            // There, addresses start from the root.
            Some(("META-INF", _)) | None => String::new(),
            Some((folder, _)) => folder.to_string(),
        };
        let mut found = match class {
            Class::Markup => refs::in_markup(&text),
            Class::Css => refs::Found {
                refs: refs::in_css(&text),
                ..Default::default()
            },
            _ => refs::Found::default(),
        };
        if found.based || !editable {
            found.refs.iter_mut().for_each(|r| r.exact = false);
        }
        Self {
            class,
            folder,
            text,
            refs: found.refs,
            scripts: found.scripts,
            loose: found.loose,
            based: found.based,
        }
    }

    fn has_script(&self) -> bool {
        self.class == Class::Script || !self.scripts.is_empty()
    }

    /// Texts where a file can be named in any way, in small letters.
    fn free_texts(&self) -> Vec<String> {
        let whole = matches!(self.class, Class::Script | Class::Other) || self.based;
        let whole = whole.then(|| self.text.to_lowercase());
        let scripts = self.scripts.iter().chain(&self.loose);
        let scripts = scripts.map(|s| s.to_lowercase());
        whole.into_iter().chain(scripts).collect()
    }
}

/// Whether a content is in UTF-16 without saying so: every other byte of its Latin letters is null.
fn utf_16(content: &[u8]) -> Option<&'static encoding_rs::Encoding> {
    let start = &content[..content.len().min(4096)];
    let count = |first: usize| start.iter().skip(first).step_by(2).filter(|b| **b == 0);
    let (even, odd) = (count(0).count(), count(1).count());
    let is_most = |some: usize, others: usize| some * 6 > start.len() && some > others * 8;
    if start.starts_with(b"<\0") || is_most(odd, even) {
        Some(encoding_rs::UTF_16LE)
    } else if start.starts_with(b"\0<") || is_most(even, odd) {
        Some(encoding_rs::UTF_16BE)
    } else {
        None
    }
}

fn declares_other(text: &str) -> bool {
    let mut start = text.trim_start_matches('\u{feff}').trim_start();
    if !start.starts_with("<?xml") {
        return false;
    }
    start = &start[..start.find("?>").unwrap_or(0)];
    let start = start.to_ascii_lowercase();
    let given = start.split_once("encoding").map(|(_, rest)| rest);
    given.is_some_and(|rest| {
        let value = rest.trim_start_matches(|c: char| c.is_whitespace() || "='\"".contains(c));
        !["utf-8", "utf8", "us-ascii"]
            .iter()
            .any(|e| value.starts_with(e))
    })
}

/// Files whose names only differ by capitals or accents: an address can lead to all of them.
const MAX_ALIKE: usize = 4;

/// Finds files by the addresses that lead to them.
pub(super) struct Names {
    exact: HashMap<String, usize>,
    loose: HashMap<String, Vec<usize>>,
    /// Those whose names are not only in ASCII.
    rough: HashMap<String, Vec<usize>>,
}

fn loosely(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

/// An address as browsers read it: programs for Windows can write `\` for `/`.
fn turned(path: &str) -> String {
    path.replace('\\', "/")
        .replace("%5C", "/")
        .replace("%5c", "/")
}

/// A name whose letters depend on an encoding that nobody tells, less these letters.
fn roughly(name: &str) -> String {
    let mut rough = String::new();
    for c in loosely(name).chars() {
        if c.is_ascii() {
            rough.push(c);
        } else if !rough.ends_with(char::REPLACEMENT_CHARACTER) {
            rough.push(char::REPLACEMENT_CHARACTER);
        }
    }
    rough
}

impl Names {
    pub fn new<'a>(names: impl Iterator<Item = (usize, &'a str)>) -> Self {
        let (mut exact, mut loose) = (HashMap::new(), HashMap::<_, Vec<usize>>::new());
        let mut rough = HashMap::<_, Vec<usize>>::new();
        for (i, name) in names {
            exact.insert(name.to_string(), i);
            loose.entry(loosely(name)).or_default().push(i);
            if !name.is_ascii() {
                rough.entry(roughly(name)).or_default().push(i);
            }
        }
        Self {
            exact,
            loose,
            rough,
        }
    }

    /// The files that a reader may find at an address, and whether it is surely the one.
    pub fn find(&self, folder: &str, r: &Ref) -> (Vec<usize>, bool) {
        let Some((path, sure)) = refs::local(&r.value) else {
            return (Vec::new(), false);
        };
        let wanted = resolve(folder, path);
        if let Some(i) = self.exact.get(&wanted) {
            return (vec![*i], sure && r.exact);
        }
        // Some readers accept what is not quite right.
        let undecoded = resolve(folder, &path.replace('%', "%25"));
        let turned = turned(path);
        let ways = [
            wanted,
            undecoded,
            resolve("", path),
            resolve(folder, &turned),
            resolve("", &turned),
        ];
        for wanted in ways {
            if let Some(found) = self.loose.get(&loosely(&wanted)) {
                return (found.clone(), false);
            }
        }
        (Vec::new(), false)
    }

    /// The files that may be at an address where [`Names::find`] sees none, because it is
    /// written in another encoding, and what they have in common.
    fn guess(&self, folder: &str, r: &Ref) -> Option<(&String, &[usize])> {
        let (path, _) = refs::local(&r.value)?;
        let path = &turned(path);
        [resolve(folder, path), resolve("", path)]
            .iter()
            .filter(|wanted| !wanted.is_ascii())
            .find_map(|wanted| self.rough.get_key_value(&roughly(wanted)))
            .map(|(name, files)| (name, files.as_slice()))
    }
}

/// Attributes of an item that lead to others.
const LEADING: [&str; 3] = ["fallback", "fallback-style", "media-overlay"];

/// The names of items that a value can give, also as anchors.
fn ids_in(value: &str) -> Vec<String> {
    let words = value.split_whitespace();
    words
        .map(|w| w.rsplit('#').next().unwrap_or(w).to_string())
        .collect()
}

/// Where a file is listed in a package document.
struct Item {
    doc: usize,
    range: Range<usize>,
    /// Where its address starts.
    href: usize,
    media_type: Option<(Range<usize>, String)>,
    /// Something else depends on it.
    has_role: bool,
    need: Need,
    /// Items that take its place, or go with it.
    needs: Vec<String>,
}

/// Whether the package document alone makes a file part of the book.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Need {
    /// It is in the reading order, or it is the cover or a table of contents.
    Yes,
    /// Its line says more than usual, or cannot be removed.
    Maybe,
    No,
}

struct Book<'a> {
    entries: &'a [Entry],
    docs: BTreeMap<usize, Doc>,
    classes: Vec<Class>,
    hashes: Vec<[u8; 32]>,
    names: Names,
    items: HashMap<usize, Vec<Item>>,
    /// The files of each item, by its name.
    ids: HashMap<String, Vec<usize>>,
    protected: HashSet<usize>,
    /// EPUB files, which are other books.
    hidden: BTreeSet<usize>,
    /// Files in the book.
    used: HashSet<usize>,
    /// Where each file is referred to: a text, a reference, and whether it is sure.
    places: HashMap<usize, Vec<(usize, usize, bool)>>,
}

/// How many tags and attributes a text can have.
fn count_marks(content: &[u8]) -> usize {
    content.iter().filter(|b| matches!(b, b'<' | b'=')).count()
}

pub(super) fn plan(
    zip: &mut Source,
    entries: &[Entry],
    kept: &Kept,
    log: &mut Log,
) -> Result<Plan, Reason> {
    let protected = protections(zip, entries)?;
    let mut docs = BTreeMap::new();
    let (mut classes, mut hashes) = (Vec::new(), Vec::new());
    let (mut size, mut marks, mut found) = (0, 0, 0);
    let mut hidden = BTreeSet::new();
    for (i, entry) in entries.iter().enumerate() {
        let content = match entry.folder {
            true => Vec::new(),
            false => read(zip, i)?,
        };
        let is_other = !protected.contains(&entry.name) && is_epub(&content);
        if is_other {
            hidden.insert(i);
        }
        let class = match entry.folder || is_other || protected.contains(&entry.name) {
            true => Class::Media,
            false => class(&entry.name, &content),
        };
        if matches!(
            class,
            Class::Markup | Class::Css | Class::Script | Class::Other
        ) {
            size += content.len();
            marks += count_marks(&content);
            if size > MAX_TEXTS || marks > MAX_MARKS {
                return Err(Reason::TooLarge);
            }
            let doc = Doc::new(&entry.name, class, &content);
            found += doc.refs.len();
            // Letters of another encoding take more room once they are read.
            size += doc.text.len().saturating_sub(content.len());
            if found > refs::MAX_REFS || size > MAX_TEXTS {
                return Err(Reason::TooLarge);
            }
            docs.insert(i, doc);
        }
        classes.push(class);
        hashes.push(Sha256::digest(&content).into());
    }
    let files = entries.iter().enumerate().filter(|(_, e)| !e.folder);
    let names = Names::new(files.map(|(i, e)| (i, e.name.as_str())));
    if names.loose.values().any(|same| same.len() > MAX_ALIKE) {
        return Err(Reason::TooLarge);
    }
    let protected = protected
        .iter()
        .filter_map(|name| names.exact.get(name).copied())
        .collect();
    let mut book = Book {
        entries,
        docs,
        classes,
        hashes,
        names,
        items: HashMap::new(),
        ids: HashMap::new(),
        protected,
        hidden,
        used: HashSet::new(),
        places: HashMap::new(),
    };
    let packages = book.packages()?;
    book.follow(&packages, log);
    let mut plan = Plan::default();
    let mut taken = 0;
    for i in book.hidden.clone() {
        let mut stays = book.used.contains(&i) || kept.all || kept.some.contains(&i);
        // Those that are too many stay too.
        taken += usize::from(!stays);
        stays |= taken > MAX_HIDDEN;
        if stays {
            book.used.insert(i);
        } else {
            plan.changes.insert(i, Change::Remove);
        }
        plan.hidden.push(Hidden {
            index: i,
            name: entries[i].name.clone(),
            packed: entries[i].packed,
            stays,
        });
    }
    if kept.just_look {
        return Ok(plan);
    }
    for (i, entry) in entries.iter().enumerate() {
        let folder_of_junk = entry.folder && is_junk(&entry.name);
        let is_left = entry.folder || book.used.contains(&i) || book.hidden.contains(&i);
        if folder_of_junk || !is_left {
            let code = match is_junk(&entry.name) {
                true => Code::RemovedJunk,
                false => Code::RemovedUnused,
            };
            if !entry.folder {
                log.add(code, &entry.name, None, Some((entry.packed, 0)));
            }
            plan.changes.insert(i, Change::Remove);
        }
    }
    let scripts = book.has_scripts();
    book.merge(&mut plan, scripts, log);
    book.shrink(zip, &mut plan, scripts, log)?;
    book.rewrite(&mut plan)?;
    Ok(plan)
}

/// Refuses what is signed or protected. Returns the files that are only disguised.
fn protections(zip: &mut Source, entries: &[Entry]) -> Result<HashSet<String>, Reason> {
    let has = |name: &str| entries.iter().any(|e| e.name.eq_ignore_ascii_case(name));
    if has("META-INF/signatures.xml") {
        return Err(Reason::Signed);
    }
    if has("META-INF/rights.xml") || has("META-INF/sinf.xml") {
        return Err(Reason::Protected);
    }
    let mut files = HashSet::new();
    let name = "META-INF/encryption.xml";
    let Some(index) = entries
        .iter()
        .position(|e| e.name.eq_ignore_ascii_case(name))
    else {
        return Ok(files);
    };
    let content = read(zip, index)?;
    if count_marks(&content) > MAX_MARKS {
        return Err(Reason::TooLarge);
    }
    let text = std::str::from_utf8(&content).map_err(|_| Reason::Protected)?;
    let mut waiting = 0;
    for tag in refs::tags(text) {
        match tag.name.as_str() {
            "encrypteddata" => waiting += 1,
            "encryptionmethod" => {
                let algorithm = tag.get("Algorithm").map(|a| a.decoded());
                if !algorithm.is_some_and(|a| FONTS_ONLY.contains(&a.as_str())) {
                    return Err(Reason::Protected);
                }
                waiting -= 1;
            }
            "cipherreference" => {
                let address = tag.get("URI").ok_or(Reason::Protected)?.decoded();
                files.insert(resolve("", &address));
            }
            _ => {}
        }
    }
    match waiting {
        0 => Ok(files),
        _ => Err(Reason::Protected),
    }
}

impl Book<'_> {
    fn name(&self, index: usize) -> &str {
        &self.entries[index].name
    }

    /// Reads the package documents: usually one.
    fn packages(&mut self) -> Result<Vec<usize>, Reason> {
        let container = self.names.exact.get("META-INF/container.xml");
        let container = container.and_then(|i| self.docs.get(i));
        let container = container.ok_or(Reason::Damaged)?;
        let mut packages = Vec::new();
        for tag in refs::tags(&container.text) {
            if tag.name == "rootfile" {
                let path = tag.get("full-path").ok_or(Reason::Damaged)?.decoded();
                let index = self.names.exact.get(&path).ok_or(Reason::Damaged)?;
                if self.docs.get(index).map(|d| d.class) != Some(Class::Markup) {
                    // Another kind of book in the same archive, such as a PDF.
                    continue;
                }
                if !packages.contains(index) {
                    packages.push(*index);
                }
            }
        }
        if packages.is_empty() {
            return Err(Reason::Damaged);
        }
        let mut listed_files = 0;
        for index in &packages {
            let doc = &self.docs[index];
            // Both must see the same thing.
            let parsed = crate::xml::parse_lenient(&doc.text).map_err(|_| Reason::Damaged)?;
            let hrefs = parsed
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "item")
                .map(|n| n.attribute("href").unwrap_or_default().trim().to_string());
            let tags = refs::tags(&doc.text);
            let listed = tags.iter().filter(|t| t.name == "item");
            let seen = listed.clone().map(|t| {
                let href = t.get("href");
                href.map(|a| a.decoded()).unwrap_or_default()
            });
            if !hrefs.eq(seen) {
                return Err(Reason::Damaged);
            }
            // Words that may be the name of an item.
            let (mut words, mut outside) = (HashSet::new(), HashSet::new());
            for tag in &tags {
                for a in &tag.attributes {
                    if !matches!(a.name, "id" | "href" | "media-type")
                        && !a.name.starts_with("xmlns")
                    {
                        let found = ids_in(&a.decoded());
                        if tag.name != "item" {
                            outside.extend(found.iter().cloned());
                        }
                        words.extend(found);
                    }
                }
            }
            for (at, tag) in tags.iter().enumerate().filter(|(_, t)| t.name == "item") {
                let Some(href) = tag.get("href") else {
                    continue;
                };
                let r = Ref {
                    range: href.range(),
                    value: href.decoded(),
                    exact: true,
                    typed: false,
                };
                let mut end = Some(tag.range.end);
                if !tag.closed {
                    let next = tags.get(at + 1).filter(|t| t.name == "/item");
                    let next = next.filter(|t| {
                        let between = &doc.text[tag.range.end..t.range.start];
                        between.trim().is_empty()
                    });
                    end = next.map(|t| t.range.end);
                }
                let id = tag.get("id").map(|a| a.decoded()).unwrap_or_default();
                let depends = tag.attributes.iter().any(|a| {
                    !matches!(a.name, "id" | "href" | "media-type") && !a.value.trim().is_empty()
                });
                let given = |name: &str| tag.get(name).map(|a| a.decoded()).unwrap_or_default();
                let media_type = given("media-type").trim().to_ascii_lowercase();
                let stem = r.value.rsplit('/').next().unwrap_or_default();
                let stem = stem.rsplit_once('.').map_or(stem, |(stem, _)| stem);
                // Readers take it when none is declared.
                let is_cover = media_type.starts_with("image/")
                    && [&*id, stem].iter().any(|n| n.eq_ignore_ascii_case("cover"));
                let properties = given("properties");
                let is_first = properties
                    .split_whitespace()
                    .any(|p| matches!(p, "nav" | "cover-image"));
                // These only say what is in it.
                let has_role = properties.split_whitespace().any(|p| {
                    let content = ["svg", "mathml", "scripted", "remote-resources", "switch"];
                    !content.contains(&p)
                });
                let unusual = tag.attributes.iter().any(|a| {
                    let usual = ["id", "href", "media-type", "properties"];
                    let is_usual = usual.contains(&a.name) || LEADING.contains(&a.name);
                    !is_usual && !a.value.trim().is_empty()
                });
                let need = if outside.contains(&id)
                    || is_first
                    || is_cover
                    || media_type == "application/x-dtbncx+xml"
                    || r.value.to_ascii_lowercase().ends_with(".ncx")
                {
                    Need::Yes
                } else if unusual || has_role || end.is_none() {
                    Need::Maybe
                } else {
                    Need::No
                };
                let needs: Vec<String> = LEADING.iter().flat_map(|a| ids_in(&given(a))).collect();
                let start = doc.text[..tag.range.start].trim_end().len();
                for file in self.names.find(&doc.folder, &r).0 {
                    listed_files += 1;
                    if listed_files > MAX_LISTED {
                        return Err(Reason::TooLarge);
                    }
                    let media_type = tag.get("media-type");
                    self.ids.entry(id.clone()).or_default().push(file);
                    self.items.entry(file).or_default().push(Item {
                        doc: *index,
                        range: start..end.unwrap_or(tag.range.end),
                        href: r.range.start,
                        media_type: media_type.map(|a| (a.range(), a.decoded())),
                        has_role: depends || end.is_none() || words.contains(&id),
                        need,
                        needs: needs.clone(),
                    });
                }
            }
        }
        Ok(packages)
    }

    /// Finds the files that belong to the book, from those that readers open first.
    fn follow(&mut self, packages: &[usize], log: &mut Log) {
        let mut waiting: VecDeque<usize> = VecDeque::new();
        for (i, entry) in self.entries.iter().enumerate() {
            let first = entry.name == "mimetype" || entry.name.starts_with("META-INF/");
            if first && !entry.folder && !is_junk(&entry.name) {
                waiting.push_back(i);
            }
        }
        waiting.extend(packages);
        // To list a file is not to use it.
        let mut doubtful: BTreeSet<usize> = BTreeSet::new();
        for (i, items) in &self.items {
            let needs = |need| items.iter().any(|item| item.need == need);
            if needs(Need::Yes) || self.protected.contains(i) {
                waiting.push_back(*i);
            } else if needs(Need::Maybe) {
                doubtful.insert(*i);
            }
        }
        // Something other than the list of the files leads there.
        let mut led: HashSet<usize> = waiting.iter().copied().collect();
        waiting.extend(&doubtful);
        let mut scripted: Option<BTreeSet<usize>> = None;
        let mut named: HashSet<usize> = HashSet::new();
        let mut guessed: HashSet<&String> = HashSet::new();
        let items = self.items.values().flatten();
        let lines: HashSet<(usize, usize)> = items.map(|item| (item.doc, item.href)).collect();
        loop {
            while let Some(i) = waiting.pop_front() {
                if !self.used.insert(i) {
                    continue;
                }
                let needs = self
                    .items
                    .get(&i)
                    .into_iter()
                    .flatten()
                    .flat_map(|x| &x.needs);
                for file in needs.filter_map(|id| self.ids.get(id)).flatten() {
                    led.insert(*file);
                    waiting.push_back(*file);
                }
                let Some(doc) = self.docs.get(&i) else {
                    continue;
                };
                let is_package = packages.contains(&i);
                for (number, r) in doc.refs.iter().enumerate() {
                    let (mut files, exact) = self.names.find(&doc.folder, r);
                    if files.is_empty() {
                        // Once is enough: there may be many.
                        let guess = self.names.guess(&doc.folder, r);
                        let guess = guess.filter(|(name, _)| guessed.insert(name));
                        files.extend(guess.into_iter().flat_map(|(_, files)| files));
                    }
                    let listing = is_package && lines.contains(&(i, r.range.start));
                    for file in files {
                        let places = self.places.entry(file).or_default();
                        places.push((i, number, exact));
                        if listing && exact {
                            continue;
                        }
                        if listing {
                            // Its line can only go if it is surely that of this file.
                            doubtful.insert(file);
                        } else if file != i {
                            led.insert(file);
                        }
                        waiting.push_back(file);
                    }
                }
            }
            // A script can build the name of any file that is listed.
            let listed = self.items.keys().filter_map(|i| self.docs.get(i));
            if scripted.is_none() && (self.has_scripts() || listed.clone().any(Doc::has_script)) {
                let others = self.items.keys().filter(|i| !self.used.contains(i));
                let others: BTreeSet<usize> = others.copied().collect();
                waiting.extend(&others);
                scripted = Some(others);
                continue;
            }
            // Then those that a script or an unknown file could name.
            let texts: Vec<String> = self
                .used
                .iter()
                .filter_map(|i| self.docs.get(i))
                .flat_map(Doc::free_texts)
                .collect();
            for (i, entry) in self.entries.iter().enumerate() {
                if entry.folder || self.used.contains(&i) {
                    continue;
                }
                if texts.iter().any(|text| mentions(text, &entry.name)) {
                    named.insert(i);
                    waiting.push_back(i);
                }
            }
            if waiting.is_empty() {
                break;
            }
        }
        let scripted = scripted.unwrap_or_default();
        for (i, entry) in self.entries.iter().enumerate() {
            if self.hidden.contains(&i) || led.contains(&i) {
                continue;
            }
            let code = if named.contains(&i) {
                Code::KeptNamed
            } else if doubtful.contains(&i) {
                Code::KeptListed
            } else if scripted.contains(&i) {
                Code::KeptScript
            } else {
                continue;
            };
            log.add(code, &entry.name, None, None);
        }
    }

    fn has_scripts(&self) -> bool {
        self.used.iter().any(|i| {
            let doc = self.docs.get(i);
            doc.is_some_and(Doc::has_script)
        })
    }

    /// Why the name of a file cannot be changed, if so.
    fn fixed(&self, index: usize, scripts: bool) -> Option<Code> {
        if scripts {
            return Some(Code::CopyScript);
        }
        let sure = |places: &Vec<(usize, usize, bool)>| places.iter().all(|(.., exact)| *exact);
        if !self.places.get(&index).is_none_or(sure) {
            return Some(Code::CopyReference);
        }
        let texts = self.used.iter().filter_map(|i| self.docs.get(i));
        let named = texts
            .flat_map(Doc::free_texts)
            .any(|text| mentions(&text, self.name(index)));
        named.then_some(Code::CopyReference)
    }

    /// Leaves one file out of those with the same content.
    fn merge(&self, plan: &mut Plan, scripts: bool, log: &mut Log) {
        let mut groups: BTreeMap<[u8; 32], Vec<usize>> = BTreeMap::new();
        for i in 0..self.entries.len() {
            let drawing = self.classes[i] == Class::Markup && self.name(i).ends_with(".svg");
            let can = matches!(self.classes[i], Class::Image | Class::Font | Class::Css) || drawing;
            if can && self.used.contains(&i) && !self.protected.contains(&i) {
                groups.entry(self.hashes[i]).or_default().push(i);
            }
        }
        let mut groups: Vec<Vec<usize>> = groups.into_values().filter(|g| g.len() > 1).collect();
        groups.sort();
        for group in groups {
            let role = |i: usize| self.items.get(&i).into_iter().flatten().any(|x| x.has_role);
            let rank = |i: &usize| (!self.items.contains_key(i), !role(*i), *i);
            let first = *group.iter().min_by_key(|i| rank(i)).expect("at least two");
            for copy in group.into_iter().filter(|i| *i != first) {
                let types = |i| -> HashSet<_> {
                    let items = self.items.get(&i).into_iter().flatten();
                    items.map(|x| x.media_type.as_ref().map(|m| &m.1)).collect()
                };
                let listed = self.items.get(&copy).map_or(0, Vec::len);
                let refuse =
                    if role(copy) || listed > 1 || (listed == 1 && types(copy) != types(first)) {
                        Some(Code::CopyRole)
                    } else if self.leads_elsewhere(first, copy) {
                        Some(Code::CopyRelative)
                    } else {
                        self.fixed(copy, scripts)
                    };
                let (name, to) = (self.name(copy), self.name(first));
                match refuse {
                    Some(code) => log.add(code, name, Some(to), None),
                    None => {
                        let sizes = (self.entries[copy].packed, 0);
                        log.add(Code::Merged, name, Some(to), Some(sizes));
                        plan.changes.insert(copy, Change::Merge(first));
                    }
                }
            }
        }
    }

    /// Whether the references of two identical files do not lead to the same places.
    fn leads_elsewhere(&self, a: usize, b: usize) -> bool {
        let (Some(a), Some(b)) = (self.docs.get(&a), self.docs.get(&b)) else {
            return false;
        };
        let outside = |r: &Ref| refs::local(&r.value).is_none();
        a.folder != b.folder && !a.refs.iter().all(outside)
    }

    fn shrink(
        &self,
        zip: &mut Source,
        plan: &mut Plan,
        scripts: bool,
        log: &mut Log,
    ) -> Result<(), Reason> {
        let mut copies: HashMap<usize, Vec<usize>> = HashMap::new();
        for (copy, change) in &plan.changes {
            if let Change::Merge(first) = change {
                copies.entry(*first).or_default().push(*copy);
            }
        }
        let mut used = self.entries.iter().map(|e| e.name.to_lowercase()).collect();
        let time = images::Time::start();
        for (i, entry) in self.entries.iter().enumerate() {
            if entry.folder || plan.changes.contains_key(&i) {
                continue;
            }
            if self.protected.contains(&i) {
                log.add(Code::KeptProtected, &entry.name, None, None);
                continue;
            }
            if self.classes[i] != Class::Image {
                continue;
            }
            let all = [&[i][..], copies.get(&i).map_or(&[], Vec::as_slice)].concat();
            let typed = |i: &usize| {
                let places = self.places.get(i).into_iter().flatten();
                let mut refs = places.map(|(doc, number, _)| &self.docs[doc].refs[*number]);
                refs.any(|r| r.typed)
            };
            let items = self.items.get(&i).into_iter().flatten();
            let movable = !all.iter().any(typed)
                && all.iter().all(|i| self.fixed(*i, scripts).is_none())
                && items.clone().all(|item| item.media_type.is_some());
            let data = read(zip, i)?;
            match time.smaller(&data, entry.packed, movable) {
                images::Smaller::Same(content) => {
                    let sizes = (entry.packed, images::packed(&content));
                    log.add(Code::Compressed, &entry.name, None, Some(sizes));
                    let name = entry.name.clone();
                    plan.write_image(i, name, content)?;
                }
                images::Smaller::Png(content) => {
                    let name = png_name(&entry.name, &mut used);
                    let sizes = (entry.packed, images::packed(&content));
                    log.add(Code::Converted, &entry.name, Some(&name), Some(sizes));
                    plan.write_image(i, name, content)?;
                }
                images::Smaller::No(code) => log.add(code, &entry.name, None, None),
            }
        }
        Ok(())
    }

    /// Writes the new addresses where the former ones were.
    fn rewrite(&self, plan: &mut Plan) -> Result<(), Reason> {
        // A new name can be much longer than the former one, at each place.
        let mut added = 0;
        let mut edits: BTreeMap<usize, BTreeMap<usize, (Range<usize>, String)>> = BTreeMap::new();
        let mut edit = |doc: usize, range: Range<usize>, text: String| {
            let edits = edits.entry(doc).or_default();
            edits.insert(range.start, (range, text));
        };
        for (i, entry) in self.entries.iter().enumerate() {
            let last = match plan.changes.get(&i) {
                Some(Change::Remove) => {
                    for item in self.items.get(&i).into_iter().flatten() {
                        edit(item.doc, item.range.clone(), String::new());
                    }
                    continue;
                }
                Some(Change::Merge(first)) => *first,
                _ => i,
            };
            let name = match plan.changes.get(&last) {
                Some(Change::Write { name, .. }) => name,
                Some(_) => continue,
                None => self.name(last),
            };
            if *name == entry.name {
                continue;
            }
            for item in self.items.get(&i).into_iter().flatten() {
                match (&item.media_type, last == i) {
                    (_, false) => edit(item.doc, item.range.clone(), String::new()),
                    (Some((range, _)), true) => {
                        edit(item.doc, range.clone(), "image/png".to_string());
                    }
                    (None, true) => {}
                }
            }
            for (doc, number, _) in self.places.get(&i).into_iter().flatten() {
                let text = &self.docs[doc];
                let r = &text.refs[*number];
                let items = self.items.get(&i).into_iter().flatten();
                let mut items = items.filter(|item| item.doc == *doc);
                if last != i && items.any(|item| item.range.contains(&r.range.start)) {
                    // Gone with its line.
                    continue;
                }
                let anchor = r.value.find('#').map_or("", |at| &r.value[at..]);
                let address = refs::relative(&text.folder, name) + anchor;
                added += address.len();
                if added > MAX_TEXTS {
                    return Err(Reason::TooLarge);
                }
                edit(*doc, r.range.clone(), address);
            }
        }
        for (doc, edits) in edits {
            if plan.changes.contains_key(&doc) {
                // A copy that is left out.
                continue;
            }
            let text = &self.docs[&doc].text;
            let mut out = String::with_capacity(text.len());
            let mut at = 0;
            for (range, new) in edits.into_values() {
                out.push_str(&text[at..range.start]);
                out.push_str(&new);
                at = range.end;
            }
            out.push_str(&text[at..]);
            let name = self.name(doc).to_string();
            let content = out.into_bytes();
            plan.changes.insert(doc, Change::Write { name, content });
        }
        Ok(())
    }
}

/// Whether a text in small letters has the name of a file, without its folder.
fn mentions(text: &str, name: &str) -> bool {
    let file = name.rsplit('/').next().unwrap_or(name);
    text.contains(&file.to_lowercase()) || text.contains(&refs::relative("", file).to_lowercase())
}
