//! The national libraries of France, Germany and Spain.
//!
//! They answer without a key through the same protocol, SRU, with records in MARC:
//! UNIMARC in France, MARC 21 elsewhere. No format separates the parts of a record
//! better. The metadata of the BnF are under the French Open Licence, which asks to
//! name the source; those of the DNB and of the BNE are under CC0. None of them tells
//! how many requests it accepts, so each gets as few as Open Library.

use std::collections::{BTreeSet, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::Url;
use roxmltree::Node;
use unicode_normalization::UnicodeNormalization;

use super::*;
use crate::languages;
use crate::names::Field as Names;
use crate::roles::{Role, Roles};
use crate::xml;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Format {
    Unimarc,
    Marc21,
}

pub struct Library {
    /// Also the name of the setting that turns it on or off.
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub url_setting: &'static str,
    pub url_variable: &'static str,
    /// Of what is published in its country, as an ISO 639-3 code.
    pub language: &'static str,
    version: &'static str,
    schema: &'static str,
    pub(super) format: Format,
    /// Queries, where `{}` is what is looked for.
    isbn: &'static str,
    title: &'static str,
    author: &'static str,
    pub(super) spoken: &'static str,
    /// Address of the page of a record, from its number.
    page: &'static str,
    /// Queries about publications, by ISSN then by name, if it knows them.
    pub(super) periodicals: Option<(&'static str, &'static str)>,
}

pub static LIBRARIES: [Library; 3] = [
    Library {
        id: settings::BNF,
        name: "Bibliothèque nationale de France",
        url: "https://catalogue.bnf.fr/api/SRU",
        url_setting: "bnf_url",
        url_variable: "RAYONNE_BNF_URL",
        language: "fra",
        version: "1.2",
        schema: "unimarcxchange",
        format: Format::Unimarc,
        isbn: "bib.isbn all \"{}\"",
        title: "bib.doctype any \"a\" and bib.title all \"{}\"",
        author: "bib.author all \"{}\"",
        spoken: "bib.language any \"{}\"",
        page: "https://catalogue.bnf.fr/",
        periodicals: Some((
            "bib.issn all \"{}\"",
            "bib.recordtype any \"per\" and bib.title adj \"{}\"",
        )),
    },
    Library {
        id: settings::DNB,
        name: "Deutsche Nationalbibliothek",
        url: "https://services.dnb.de/sru/dnb",
        url_setting: "dnb_url",
        url_variable: "RAYONNE_DNB_URL",
        language: "deu",
        version: "1.1",
        schema: "MARC21-xml",
        format: Format::Marc21,
        isbn: "num=\"{}\"",
        title: "tit=\"{}\"",
        author: "per=\"{}\"",
        spoken: "spr=\"{}\"",
        page: "https://d-nb.info/",
        // They are in the ZDB.
        periodicals: None,
    },
    Library {
        id: settings::BNE,
        name: "Biblioteca Nacional de España",
        url: "https://catalogo.bne.es/view/sru/34BNE_INST",
        url_setting: "bne_url",
        url_variable: "RAYONNE_BNE_URL",
        language: "spa",
        version: "1.2",
        schema: "marcxml",
        format: Format::Marc21,
        isbn: "alma.isbn=\"{}\"",
        title: "alma.title=\"{}\"",
        author: "alma.creator=\"{}\"",
        spoken: "alma.language=\"{}\"",
        page: "https://catalogo.bne.es/discovery/fulldisplay?context=L&vid=34BNE_INST:CATALOGO&docid=alma",
        periodicals: Some((
            "alma.issn=\"{}\"",
            "alma.bib_level=\"s\" and alma.title==\"{}\"",
        )),
    },
];

/// The newspapers and magazines of the world that German libraries have, not only those
/// of Germany. It has no books.
pub static ZDB: Library = Library {
    id: settings::ZDB,
    name: "Zeitschriftendatenbank",
    url: "https://services.dnb.de/sru/zdb",
    url_setting: "zdb_url",
    url_variable: "RAYONNE_ZDB_URL",
    language: "deu",
    version: "1.1",
    schema: "MARC21-xml",
    format: Format::Marc21,
    isbn: "",
    title: "",
    author: "",
    spoken: "spr=\"{}\"",
    page: "https://d-nb.info/",
    periodicals: Some(("iss=\"{}\"", "tst=\"{}\"")),
};

/// Of a record, in each list: it cannot have more.
const MAX_NAMES: usize = 500;
const MAX_RECORDS: usize = 10;
/// The BnF often needs more than ten seconds.
const TIMEOUT: Duration = Duration::from_secs(45);
const MAX_SUMMARY_CHARS: usize = 5000;

pub async fn find(
    library: &Library,
    url: &str,
    lookup: &Lookup<'_>,
) -> Result<Option<Found>, Failure> {
    let record = lookup.record;
    let code = record.languages.first().and_then(|l| languages::find(l));
    let language = code.map(|language| language.code);
    let comic = record.kind == Kind::Comic;

    if let Some(isbn) = record.isbn.as_deref().and_then(isbn13) {
        // Older books often have the short one only.
        let forms = [Some(isbn.clone()), isbn10(&isbn)];
        let forms = forms
            .iter()
            .flatten()
            .map(|i| library.isbn.replace("{}", i));
        let query = forms.collect::<Vec<_>>().join(" or ");
        let entries = search(library, url, lookup, &query).await?;
        let same = entries
            .into_iter()
            .rev()
            .filter(|entry| entry.isbns.contains(&isbn))
            .max_by_key(|entry| (entry.speaks(language), entry.is_titled(&record.title)));
        if let Some(entry) = same {
            return Ok(Some(entry.found(true, comic)));
        }
    }

    let title = quotable(main_title(&record.title));
    if plain(&title).is_empty() {
        return Ok(None);
    }
    let mut query = vec![library.title.replace("{}", &title)];
    let author = author(record);
    // First names are not written everywhere in the same way.
    let last = author.map(|name| quotable(last_name(name)));
    if let Some(last) = last.filter(|last| !last.is_empty()) {
        query.push(library.author.replace("{}", &last));
    }
    query.extend(code.map(|code| library.spoken.replace("{}", code.bibliographic())));
    let mut entries = search(library, url, lookup, &query.join(" and ")).await?;
    let this_year = this_year();
    entries.retain(|entry| {
        // Publishers announce books long before.
        let is_out = entry.year.as_ref().is_none_or(|year| *year <= this_year);
        let people = entry.wrote.iter().chain(&entry.drew);
        is_out
            && entry.is_titled(&record.title)
            && (language.is_none() || entry.speaks(language))
            && author.is_none_or(|author| people.into_iter().any(|p| is_same_person(p, author)))
    });
    if author.is_none() {
        // Nothing tells which one it is when several authors chose this title.
        let authors = entries.iter().map(|entry| entry.wrote.first());
        let authors: BTreeSet<_> = authors.map(|a| a.map(|a| plain(last_name(a)))).collect();
        if authors.len() > 1 {
            return Ok(None);
        }
    }
    let year = record.published.as_deref().and_then(|date| date.get(..4));
    let publisher = record.publisher.as_deref().map(plain);
    let best = entries.into_iter().rev().max_by_key(|entry| {
        (
            publisher.is_some() && entry.publisher.as_deref().map(plain) == publisher,
            year.is_some() && entry.year.as_deref() == year,
            // Special editions often add something to the title.
            plain(&entry.title) == plain(&record.title),
            !entry.isbns.is_empty(),
        )
    });
    Ok(best.map(|entry| entry.found(false, comic)))
}

/// In UTC, to a day.
fn this_year() -> String {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let years = since.map_or(0, |since| since.as_secs() / 31_556_952);
    (1970 + years).to_string()
}

/// A text that stays between its quotes, whatever it holds, and has no wildcard.
pub(super) fn quotable(text: &str) -> String {
    let special = |c: char| matches!(c, '"' | '\\' | '*' | '?' | '^') || c.is_control();
    let text: String = text
        .chars()
        .map(|c| if special(c) { ' ' } else { c })
        .take(100)
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

async fn search(
    library: &Library,
    url: &str,
    lookup: &Lookup<'_>,
    query: &str,
) -> Result<Vec<Entry>, Failure> {
    let read = |answer: &str| read_answer(library, answer);
    let (pool, pace) = (lookup.pool, lookup.pace);
    ask(library, url, (pool, pace), (query, MAX_RECORDS), read).await
}

/// Sends a query, and reads the answer with `read`.
pub(super) async fn ask<T>(
    library: &Library,
    url: &str,
    (pool, pace): (&PgPool, &Pace),
    (query, most): (&str, usize),
    read: impl Fn(&str) -> Result<Vec<T>, Failure>,
) -> Result<Vec<T>, Failure> {
    let mut address =
        Url::parse(url).map_err(|e| Failure::Other(format!("address of {}: {e}", library.name)))?;
    address
        .query_pairs_mut()
        .append_pair("version", library.version)
        .append_pair("operation", "searchRetrieve")
        .append_pair("recordSchema", library.schema)
        .append_pair("maximumRecords", &most.to_string())
        .append_pair("query", query);
    let request = Request {
        source: library.id,
        address: address.as_str(),
        timeout: TIMEOUT,
        gate: None,
    };
    let read = |answer: &str| {
        let entries = read(answer)?;
        let is_empty = entries.is_empty();
        Ok((entries, is_empty))
    };
    request.get(pool, pace, read).await
}

/// The books of an answer.
fn read_answer(library: &Library, answer: &str) -> Result<Vec<Entry>, Failure> {
    read_records(answer, |record| Entry::read(library, record))
}

/// The records of an answer that `read` accepts.
pub(super) fn read_records<T>(
    answer: &str,
    read: impl Fn(Node) -> Option<T>,
) -> Result<Vec<T>, Failure> {
    let answer = answer.trim_start_matches('\u{feff}');
    // Documents that declare entities are refused.
    let document = xml::parse(answer).map_err(|e| Failure::Other(e.to_string()))?;
    let root = document.root_element();
    let named = |name: &'static str| {
        let all = root.descendants();
        all.filter(move |n| n.tag_name().name() == name)
    };
    if root.tag_name().name() != "searchRetrieveResponse" {
        return Err(Failure::Other("not an answer to a search".to_string()));
    }
    // One with several leaders is read once.
    let mut seen = HashSet::new();
    let records = named("leader").filter_map(|leader| leader.parent());
    let records = records.filter(|record| seen.insert(record.id().get()));
    let entries: Vec<T> = records.filter_map(read).collect();
    if entries.is_empty() {
        if let Some(problem) = named("diagnostic").next() {
            let texts = problem.descendants().filter_map(|n| n.text());
            let reason: String = texts.collect::<Vec<_>>().join(" ");
            return Err(Failure::Other(reason.chars().take(300).collect()));
        }
    }
    Ok(entries)
}

/// A record, as it comes.
pub(super) struct Marc<'a> {
    pub leader: &'a str,
    controls: Vec<(&'a str, &'a str)>,
    pub fields: Vec<Field>,
}

impl<'a> Marc<'a> {
    pub fn read(record: Node<'a, '_>) -> Self {
        let mut marc = Self {
            leader: "",
            controls: Vec::new(),
            fields: Vec::new(),
        };
        for node in record.children().filter(Node::is_element) {
            let tag = node.attribute("tag").unwrap_or_default();
            match node.tag_name().name() {
                "leader" => marc.leader = node.text().unwrap_or_default(),
                "controlfield" => marc.controls.push((tag, node.text().unwrap_or_default())),
                "datafield" => {
                    let parts = node.children().filter(Node::is_element).map(|part| {
                        let code = part.attribute("code").unwrap_or_default();
                        (code.to_string(), clean(part.text().unwrap_or_default()))
                    });
                    marc.fields.push(Field {
                        tag: tag.to_string(),
                        first_indicator: node.attribute("ind1").unwrap_or_default().to_string(),
                        indicator: node.attribute("ind2").unwrap_or_default().to_string(),
                        parts: parts.collect(),
                    });
                }
                _ => {}
            }
        }
        marc
    }

    pub fn control(&self, tag: &str) -> Option<&'a str> {
        let mut all = self.controls.iter();
        all.find(|(t, _)| *t == tag).map(|(_, text)| *text)
    }

    /// The address of its page.
    pub fn page(&self, library: &Library) -> Option<String> {
        match library.format {
            Format::Unimarc => (self.control("003"))
                .and_then(|page| page.split_once("/ark:/"))
                .filter(|(_, ark)| ark.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/'))
                .map(|(_, ark)| format!("{}ark:/{ark}", library.page)),
            Format::Marc21 => (self.control("001"))
                .filter(|id| is_number(id))
                .map(|id| format!("{}{id}", library.page)),
        }
    }
}

/// A field of a record, such as its title, in parts named by a character.
pub(super) struct Field {
    pub tag: String,
    pub first_indicator: String,
    /// The second one.
    pub indicator: String,
    parts: Vec<(String, String)>,
}

impl Field {
    pub fn all<'a>(&'a self, code: &'a str) -> impl Iterator<Item = &'a str> {
        let parts = self.parts.iter().filter(move |(c, _)| c == code);
        parts
            .map(|(_, text)| text.as_str())
            .filter(|t| !t.is_empty())
    }

    pub fn get(&self, code: &str) -> Option<&str> {
        self.parts
            .iter()
            .find(|(c, text)| c == code && !text.is_empty())
            .map(|(_, text)| text.as_str())
    }
}

/// What people did for a book, of what matters here.
#[derive(Clone, Copy, PartialEq)]
enum Did {
    Wrote,
    Drew,
    Colored,
    Translated,
}

/// A book, in plain values.
#[derive(Default, Debug)]
struct Entry {
    title: String,
    /// Other titles under which it can be known.
    titles: Vec<String>,
    wrote: Vec<String>,
    drew: Vec<String>,
    colored: Vec<String>,
    translated: Vec<String>,
    publisher: Option<String>,
    year: Option<String>,
    language: Option<&'static str>,
    /// Always with 13 digits.
    isbns: Vec<String>,
    /// Certain to be a series, and not a collection of the publisher.
    series: Option<(String, Option<f64>)>,
    /// What can be either.
    collection: Option<(String, Option<f64>)>,
    summary: Option<String>,
    page: Option<String>,
}

impl Entry {
    fn read(library: &Library, record: Node) -> Option<Self> {
        let record = Marc::read(record);
        // Printed text, published at once: neither a film, a recording nor a review.
        if record.leader.get(6..8) != Some("am") {
            return None;
        }
        let Marc { fields, .. } = &record;
        let mut entry = match library.format {
            Format::Unimarc => Self::from_unimarc(fields),
            Format::Marc21 => Self::from_marc21(fields, record.control("008").unwrap_or_default()),
        };
        if plain(&entry.title).is_empty() {
            return None;
        }
        entry.page = record.page(library);
        Some(entry)
    }

    fn from_unimarc(fields: &[Field]) -> Self {
        let first = |tag: &str| fields.iter().find(|field| field.tag == tag);
        let mut entry = Self::default();
        if let Some(title) = first("200") {
            entry.set_title(title, "e", "h", "i");
        }
        // Coded, since what is printed can be "DL 2018" or "[ca 1950]".
        let dates = first("100").and_then(|field| field.get("a"));
        entry.year = dates.and_then(|dates| dates.get(9..13)).and_then(year);
        let published = |field: &&Field| {
            field.tag == "210" || field.tag == "214" && matches!(&*field.indicator, "0" | " " | "")
        };
        let publisher = fields.iter().filter(published).find_map(|f| f.get("c"));
        entry.publisher = publisher.and_then(publisher_name);
        entry.language = spoken(first("101"));
        entry.set_isbns(fields, "010", "b");
        // The whole that this book is a part of.
        if let Some(whole) = first("461") {
            let number = whole.get("v").and_then(number);
            let own = || first("200").and_then(|f| f.get("h")).and_then(self::number);
            let name = whole.get("t").map(str::to_string);
            entry.series = name.map(|name| (name, number.or_else(own)));
        }
        entry.collection = first("225").and_then(|f| {
            let name = f.get("a")?.to_string();
            Some((name, f.get("v").and_then(number)))
        });
        entry.set_people(fields, &["700", "701"], &["702"]);
        entry.set_summary(first("330"));
        entry
    }

    fn from_marc21(fields: &[Field], coded: &str) -> Self {
        let first = |tag: &str| fields.iter().find(|field| field.tag == tag);
        let mut entry = Self::default();
        if let Some(title) = first("245") {
            entry.set_title(title, "b", "n", "p");
        }
        let imprint = fields
            .iter()
            .find(|f| f.tag == "264" && f.indicator == "1")
            .or(first("260"));
        let printed = imprint.and_then(|field| field.get("c"));
        entry.year = coded.get(7..11).and_then(year);
        entry.year = entry.year.take().or(printed.and_then(year));
        let publisher = imprint.and_then(|field| field.get("b"));
        entry.publisher = publisher.and_then(publisher_name);
        let language = coded.get(35..38).and_then(languages::code);
        entry.language = spoken(first("041")).or(language);
        entry.set_isbns(fields, "020", "q");
        let named = |field: &Field, name: &str| {
            let name = field.get(name)?.to_string();
            Some((name, field.get("v").and_then(number)))
        };
        // The series of an author is not a collection of the publisher.
        let own = first("800").and_then(|field| named(field, "t"));
        entry.series = entry.series.take().or(own);
        entry.collection = first("490").and_then(|field| named(field, "a"));
        entry.set_people(fields, &["100"], &["700"]);
        entry.set_summary(first("520"));
        entry
    }

    /// From the field of the title, with the names of its parts for a subtitle, and
    /// for the number and the title of a volume.
    fn set_title(&mut self, field: &Field, subtitle: &str, volume: &str, part: &str) {
        // The author can follow a slash.
        let bare = |text: &str| clean(text.split(" / ").next().unwrap_or_default());
        let main = field.get("a").map(bare).unwrap_or_default();
        let part = field.get(part).map(bare).filter(|part| !part.is_empty());
        let volume = field.get(volume);
        self.titles = vec![main.clone()];
        self.titles.extend(part.clone());
        if part.is_some() || volume.is_some() {
            self.series = Some((main.clone(), volume.and_then(number)));
        }
        self.title = match (part, volume, field.get(subtitle)) {
            (Some(part), ..) => part,
            (None, Some(volume), _) => format!("{main}, {}", volume.trim_matches(['[', ']'])),
            (None, None, Some(subtitle)) => format!("{main} : {}", bare(subtitle)),
            (None, None, None) => main,
        };
    }

    fn set_isbns(&mut self, fields: &[Field], tag: &str, note: &str) {
        for field in fields.iter().filter(|field| field.tag == tag) {
            // That of all the volumes together is not the one of this book.
            let note = plain(field.get(note).unwrap_or_default());
            let whole = ["complet", "ensemble", "gesamt"];
            if whole.iter().any(|word| note.contains(word)) {
                continue;
            }
            if let Some(isbn) = field.get("a").and_then(isbn13) {
                if self.isbns.len() < MAX_NAMES && !self.isbns.contains(&isbn) {
                    self.isbns.push(isbn);
                }
            }
        }
    }

    /// `main` are the fields of those who made the book, `others` those of people
    /// whose role has to be given.
    fn set_people(&mut self, fields: &[Field], main: &[&str], others: &[&str]) {
        for field in fields {
            let is_main = main.contains(&&*field.tag);
            // With a title, it is another work.
            if !is_main && !others.contains(&&*field.tag) || field.get("t").is_some() {
                continue;
            }
            let Some(name) = field.get("a").and_then(|a| person(a, field.get("b"))) else {
                continue;
            };
            let codes: Vec<_> = field.all("4").chain(field.all("e")).collect();
            let mut did: Vec<Did> = codes.iter().filter_map(|code| role(code)).collect();
            if codes.is_empty() && is_main {
                did.push(Did::Wrote);
            }
            for did in did {
                let names = match did {
                    Did::Wrote => &mut self.wrote,
                    Did::Drew => &mut self.drew,
                    Did::Colored => &mut self.colored,
                    Did::Translated => &mut self.translated,
                };
                if names.len() < MAX_NAMES && !names.contains(&name) {
                    names.push(name.clone());
                }
            }
        }
    }

    fn set_summary(&mut self, field: Option<&Field>) {
        let text = field.and_then(|field| field.get("a"));
        let fits = |text: &&str| text.chars().count() <= MAX_SUMMARY_CHARS;
        self.summary = text.filter(fits).map(str::to_string);
    }

    fn speaks(&self, language: Option<&str>) -> bool {
        self.language.is_none() || self.language == language
    }

    fn is_titled(&self, title: &str) -> bool {
        self.titles.iter().any(|own| same_title(own, title))
    }

    fn found(self, by_isbn: bool, comic: bool) -> Found {
        let mut authors = self.wrote.clone();
        let mut roles = Roles::new();
        if comic {
            let drew = self.drew.iter().filter(|name| !self.wrote.contains(name));
            authors.extend(drew.cloned());
            // Someone alone may have done everything: their role is then not told.
            if !self.wrote.is_empty() && !self.drew.is_empty() {
                roles.insert(Role::Writer, self.wrote);
                roles.insert(Role::Artist, self.drew);
            }
            for (role, names) in [
                (Role::Colorist, self.colored),
                (Role::Translator, self.translated),
            ] {
                if !names.is_empty() {
                    roles.insert(role, names);
                }
            }
        }
        let title = plain(&self.title);
        let collection = self
            .collection
            .filter(|(name, _)| comic || title.contains(&plain(name)) && !plain(name).is_empty());
        let (series, series_number) = match self.series.or(collection) {
            Some((name, number)) => (Some(name), number),
            None => (None, None),
        };
        Found {
            matched: Some(Matched {
                by_isbn,
                title: self.title,
                authors,
                url: self.page,
            }),
            cover: None,
            cover_is_exact: false,
            usage: Usage::default(),
            facts: Facts {
                roles,
                summary: self.summary,
                series,
                series_number,
                publisher: self.publisher,
                published: self.year,
                language: self.language.map(str::to_string),
                isbn: self.isbns.into_iter().next(),
                ..Facts::default()
            },
        }
    }
}

/// A text without the marks for sorting, nor the punctuation between two parts.
pub(super) fn clean(text: &str) -> String {
    let text: String = text.nfc().filter(|c| !is_mark(*c)).collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = |c: char| c == ' ' || matches!(c, '/' | ':' | ';' | ',' | '=');
    text.trim_end_matches(end).to_string()
}

fn is_mark(c: char) -> bool {
    c.is_control() && !c.is_whitespace()
}

fn is_number(id: &str) -> bool {
    (1..=30).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// `Camus` and `Albert`, or `Camus, Albert (1913-1960). Auteur du texte`.
fn person(name: &str, first: Option<&str>) -> Option<String> {
    let end = [" (", " ["].iter().filter_map(|mark| name.find(mark)).min();
    let name = clean(&name[..end.unwrap_or(name.len())]);
    let name = match first {
        Some(first) => format!("{first} {name}"),
        None => match name.split_once(", ") {
            Some((last, first)) => format!("{first} {last}"),
            None => name,
        },
    };
    is_someone(&name).then_some(name)
}

/// `Gallimard (Paris)`, or `[Gallimard]`.
pub(super) fn publisher_name(name: &str) -> Option<String> {
    let name = name.trim_start_matches('[');
    let name = name.split([']', '[', '(']).next().unwrap_or_default();
    let name = clean(name);
    // "sine nomine"
    let unknown = ["", "sn"].contains(&&*plain(&name));
    (!unknown).then_some(name)
}

fn year(text: &str) -> Option<String> {
    let mut numbers = text.split(|c: char| !c.is_ascii_digit());
    let year = numbers.find(|number| number.len() == 4)?;
    (1400..=2200)
        .contains(&year.parse::<u32>().ok()?)
        .then(|| year.to_string())
}

/// The number in `[1]` or `Tome 2`.
fn number(text: &str) -> Option<f64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let text = &text[start..];
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    let (whole, rest) = text.split_at(digits(text));
    let part = rest
        .strip_prefix(['.', ','])
        .map(|part| &part[..digits(part)]);
    let number = match part.filter(|part| !part.is_empty()) {
        Some(part) => format!("{whole}.{part}"),
        None => whole.to_string(),
    };
    number.parse().ok().filter(|number| *number < 100_000.0)
}

pub(super) fn spoken(field: Option<&Field>) -> Option<&'static str> {
    field?.get("a").and_then(languages::code)
}

/// From the codes of UNIMARC and of MARC 21, or from their names in Spanish when
/// there is no code.
fn role(code: &str) -> Option<Did> {
    Some(match code {
        "070" | "690" | "aut" | "autor" | "guionista" => Did::Wrote,
        "440" | "art" | "ill" | "dibujante" | "ilustrador" => Did::Drew,
        "clr" | "colorista" => Did::Colored,
        "730" | "trl" | "traductor" => Did::Translated,
        _ => return None,
    })
}

fn last_name(name: &str) -> &str {
    match name.split_once(',') {
        Some((last, _)) => last.split_whitespace().last().unwrap_or(last),
        None => name.split_whitespace().last().unwrap_or(name),
    }
}

/// Whether two names can be those of one person, when one has initials only.
pub(super) fn is_same_person(a: &str, b: &str) -> bool {
    if Names::Authors.key(a) == Names::Authors.key(b) {
        return true;
    }
    let first = |name: &str| {
        let first = match name.split_once(',') {
            Some((_, first)) => first,
            None => name.split_whitespace().next().unwrap_or_default(),
        };
        plain(first).chars().next()
    };
    let last = plain(last_name(a));
    !last.is_empty() && last == plain(last_name(b)) && first(a) == first(b)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Recorded answers, less what is only for librarians.
    pub const SAMPLES: [&str; 3] = [
        include_str!("samples/bnf.xml"),
        include_str!("samples/dnb.xml"),
        include_str!("samples/bne.xml"),
    ];

    fn sample(id: &str) -> Vec<Entry> {
        let index = LIBRARIES.iter().position(|l| l.id == id).unwrap();
        read_answer(&LIBRARIES[index], SAMPLES[index]).unwrap()
    }

    fn found(id: &str, title: &str, comic: bool) -> Found {
        let mut entries = sample(id).into_iter();
        let entry = entries.find(|entry| entry.is_titled(title)).unwrap();
        entry.found(true, comic)
    }

    #[test]
    fn a_record_is_read_once() {
        let record = format!("<r>{}<r><leader/></r><leader/></r>", "<leader/>".repeat(50));
        let answer = format!("<searchRetrieveResponse>{record}{record}</searchRetrieveResponse>");
        assert_eq!(read_records(&answer, |_| Some(())).unwrap().len(), 4);
    }

    #[test]
    fn records_are_turned_into_plain_values() {
        for (id, title, full, author, publisher, year, isbn, page) in [
            (
                "bnf",
                "l'etranger",
                "L'Étranger",
                "Albert Camus",
                "Gallimard",
                "1971",
                "9782070360024",
                "https://catalogue.bnf.fr/ark:/12148/cb35224436w",
            ),
            (
                "dnb",
                "Das Parfum",
                "Das Parfum : die Geschichte eines Mörders",
                "Patrick Süskind",
                "Diogenes",
                "1994",
                "9783257228007",
                "https://d-nb.info/940993260",
            ),
            (
                "bne",
                "Cien años de soledad",
                "Cien años de soledad",
                "Gabriel García Márquez",
                "Cátedra",
                "1984",
                "9788437604947",
                "https://catalogo.bne.es/discovery/fulldisplay?context=L&vid=34BNE_INST:CATALOGO&docid=alma991011948849708606",
            ),
        ] {
            let Found { matched, facts, .. } = found(id, title, false);
            let matched = matched.unwrap();
            assert_eq!(matched.title, full);
            assert_eq!(matched.authors, [author]);
            assert_eq!(matched.url.as_deref(), Some(page));
            assert_eq!(facts.publisher.as_deref(), Some(publisher));
            assert_eq!(facts.published.as_deref(), Some(year));
            assert_eq!(facts.isbn.as_deref(), Some(isbn));
            let library = LIBRARIES.iter().find(|l| l.id == id).unwrap();
            assert_eq!(facts.language.as_deref(), Some(library.language));
            // A collection of the publisher is not a series.
            assert_eq!(facts.series, None, "{full}");
        }
    }

    #[test]
    fn volumes_and_comics_have_their_series_and_people() {
        let volume = found("bnf", "Le mystère J. Holloway", false);
        assert_eq!(
            volume.matched.unwrap().title,
            "Le mystère J. Holloway, Tome 2"
        );
        assert_eq!(
            volume.facts.series.as_deref(),
            Some("Le mystère J. Holloway")
        );
        assert_eq!(volume.facts.series_number, Some(2.0));

        let comic = found("bnf", "Astérix le Gaulois", true);
        assert_eq!(comic.facts.series.as_deref(), Some("Astérix"));
        let authors = comic.matched.unwrap().authors;
        assert_eq!(authors, ["René Goscinny", "Albert Uderzo"]);
        assert_eq!(comic.facts.roles[&Role::Writer], ["René Goscinny"]);
        assert_eq!(comic.facts.roles[&Role::Artist], ["Albert Uderzo"]);
        // Only for comics.
        let book = found("bnf", "Astérix le Gaulois", false);
        assert!(book.facts.roles.is_empty());
        assert_eq!(book.matched.unwrap().authors, ["René Goscinny"]);

        let comic = found("dnb", "Asterix der Gallier", true).facts;
        assert_eq!(
            comic.roles[&Role::Translator],
            ["Gudrun Penndorf", "Klaus Jöken"]
        );
        let potter = found("dnb", "Harry Potter und der Stein der Weisen", false);
        assert_eq!(potter.facts.series.as_deref(), Some("Harry Potter"));
        assert_eq!(potter.facts.series_number, Some(1.0));
        let comic = found("bne", "¡A golpe y porrazo!", true).facts;
        assert_eq!(comic.series.as_deref(), Some("Mortadelo y Filemón"));
        // That of the complete works is left out.
        assert_eq!(comic.isbn.as_deref(), Some("9788447124459"));
    }

    #[test]
    fn films_recordings_and_reviews_are_left_out() {
        for (id, all) in [("bnf", 6), ("dnb", 5), ("bne", 3)] {
            let index = LIBRARIES.iter().position(|l| l.id == id).unwrap();
            let left_out = match id {
                "bnf" => 2,
                "dnb" => 1,
                _ => 0,
            };
            assert_eq!(SAMPLES[index].matches("<leader>").count().max(all), all);
            assert_eq!(sample(id).len(), all - left_out, "{id}");
        }
    }

    #[test]
    fn conventions_of_librarians_are_understood() {
        for (text, name) in [
            ("Camus, Albert (1913-1960). Auteur du texte", "Albert Camus"),
            ("Süskind, Patrick [Verfasser]", "Patrick Süskind"),
            ("Hergé", "Hergé"),
        ] {
            assert_eq!(person(text, None).as_deref(), Some(name));
        }
        assert_eq!(
            publisher_name("Gallimard (Paris)").as_deref(),
            Some("Gallimard")
        );
        assert_eq!(publisher_name("[Citel [éd.]]").as_deref(), Some("Citel"));
        assert_eq!(publisher_name("[s.n.]"), None);
        assert_eq!(clean("\u{98}Das\u{9c} Parfum :"), "Das Parfum");
        assert_eq!(clean("e\u{301}te\u{301} /"), "été");
        assert_eq!(number("[1]"), Some(1.0));
        assert_eq!(number("Tome 2.5"), Some(2.5));
        assert_eq!(number("2,5"), Some(2.5));
        assert_eq!(number("2. 1998"), Some(2.0));
        assert_eq!(number("none"), None);
        assert_eq!(year("[199.?]"), None);
        assert!(is_same_person("J.K. Rowling", "Rowling, Joanne K."));
        assert!(is_same_person("Francisco Ibáñez", "F. Ibáñez"));
        assert!(!is_same_person("Alexandre Dumas", "Jean Dumas"));
        assert_eq!(quotable("a\" or b*\\"), "a or b");
    }

    #[test]
    fn hostile_answers_are_refused() {
        let library = &LIBRARIES[0];
        let entity = "<!DOCTYPE x [<!ENTITY e SYSTEM \"file:///etc/passwd\">]>\
            <searchRetrieveResponse>&e;</searchRetrieveResponse>";
        let deep = "<searchRetrieveResponse>".repeat(5000);
        let refused = "<searchRetrieveResponse><diagnostics><diagnostic><message>Unsupported\
            </message></diagnostic></diagnostics></searchRetrieveResponse>";
        for answer in [entity, &deep, refused, "<html/>", "", "{}"] {
            assert!(read_answer(library, answer).is_err());
        }
        let page = SAMPLES[0].replace("/ark:/12148/", "/ark:/\"onclick/");
        assert!(read_answer(library, &page).unwrap()[0].page.is_none());
    }
}
