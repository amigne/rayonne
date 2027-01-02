//! What Rayonne and a source module say to each other, version 1. It is described for those
//! who write modules in `docs/source-modules/openapi-v1.json`.
//!
//! Nothing that a module says is trusted: what is wrong or too long is refused here.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kind::Kind;
use crate::languages;
use crate::sources::sru::is_same_person;
use crate::sources::{author, date, isbn13, link, same_title, valid_isbn};
use crate::sources::{Facts, Found, Matched, Record};
use crate::text;

/// The only version so far.
pub const VERSION: u64 = 1;
pub const MAX_ANSWER_BYTES: usize = 1 << 20;
pub const MAX_COVER_BYTES: usize = 10 << 20;

const MAX_NAME: usize = 80;
const MAX_TEXT: usize = 300;
const MAX_URL: usize = 500;
const MAX_SUMMARY: usize = 5000;
const MAX_NAMES: usize = 50;
const MAX_TAGS: usize = 20;
const MAX_RESULTS: usize = 20;
const MAX_SECONDS: f64 = 60.0;

/// Why an answer is not one: the field that is wrong, for whoever wrote the module.
#[derive(Debug, PartialEq)]
pub enum Wrong {
    /// It speaks another version, that it names.
    Version(String),
    Field(String),
}

impl Wrong {
    fn field(name: &str) -> Self {
        Self::Field(name.to_string())
    }
}

/// What a module says of itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Description {
    pub id: String,
    pub name: String,
    pub types: Vec<Kind>,
    /// Those of the books that it knows best, as ISO 639-3 codes. Empty for all.
    pub languages: Vec<String>,
    pub fields: Vec<String>,
    pub may_be_kept: bool,
    pub seconds_between_requests: f64,
    pub attribution: Option<Attribution>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attribution {
    pub text: String,
    pub url: Option<String>,
}

const FIELDS: [&str; 10] = [
    "title",
    "authors",
    "summary",
    "tags",
    "series",
    "publisher",
    "published",
    "language",
    "isbn",
    "cover",
];

fn short(text: &str, max: usize) -> Option<String> {
    let text = text.trim();
    let is_right = !text.is_empty() && text.chars().count() <= max;
    (is_right && !text.contains(char::is_control)).then(|| text.to_string())
}

fn list<'a>(value: &'a Value, name: &str) -> Result<Vec<&'a str>, Wrong> {
    let wrong = || Wrong::field(name);
    let list = value.as_array().ok_or_else(wrong)?;
    list.iter().map(|v| v.as_str().ok_or_else(wrong)).collect()
}

impl Description {
    pub fn read(said: &Value) -> Result<Self, Wrong> {
        let version = &said["contract"];
        if version.is_null() {
            return Err(Wrong::field("contract"));
        }
        if version.as_u64() != Some(VERSION) {
            let version = version.to_string().chars().take(20).collect();
            return Err(Wrong::Version(version));
        }
        let text = |name: &str, max| {
            let text = said[name].as_str().and_then(|text| short(text, max));
            text.ok_or_else(|| Wrong::field(name))
        };
        let id = text("id", 60)?;
        let is_id = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        if !id.chars().all(is_id) {
            return Err(Wrong::field("id"));
        }
        let name = text("name", MAX_NAME)?;
        // A later version may know other types and other fields.
        let types: Vec<Kind> = list(&said["types"], "types")?
            .into_iter()
            .filter_map(Kind::from_name)
            .filter(|kind| matches!(kind, Kind::Book | Kind::Comic))
            .collect();
        if types.is_empty() {
            return Err(Wrong::field("types"));
        }
        let languages = match &said["languages"] {
            Value::Null => Vec::new(),
            some => {
                let codes = list(some, "languages")?.into_iter();
                let codes = codes.map(|c| languages::code(c).map(str::to_string));
                let codes: Option<Vec<_>> = codes.collect();
                codes.ok_or_else(|| Wrong::field("languages"))?
            }
        };
        let fields = list(&said["fields"], "fields")?
            .into_iter()
            .filter(|field| FIELDS.contains(field))
            .map(str::to_string)
            .collect();
        // Whoever forgets it did not think of it.
        let may_be_kept = said["may_be_kept"]
            .as_bool()
            .ok_or_else(|| Wrong::field("may_be_kept"))?;
        let seconds = match &said["seconds_between_requests"] {
            Value::Null => Some(1.0),
            some => some.as_f64().filter(|s| (0.0..=MAX_SECONDS).contains(s)),
        };
        let attribution = match &said["attribution"] {
            Value::Null => None,
            some => {
                let text = some["text"].as_str().and_then(|text| short(text, MAX_TEXT));
                let text = text.ok_or_else(|| Wrong::field("attribution.text"))?;
                let url = match &some["url"] {
                    Value::Null => None,
                    url => {
                        let url = url.as_str().and_then(page);
                        Some(url.ok_or_else(|| Wrong::field("attribution.url"))?)
                    }
                };
                Some(Attribution { text, url })
            }
        };
        Ok(Self {
            id,
            name,
            types,
            languages,
            fields,
            may_be_kept,
            seconds_between_requests: seconds
                .ok_or_else(|| Wrong::field("seconds_between_requests"))?,
            attribution,
        })
    }
}

/// A question about one document. The modules receive nothing else.
#[derive(Debug, Serialize)]
pub struct Question<'a> {
    #[serde(rename = "type")]
    pub kind: Kind,
    pub isbn: Option<String>,
    pub title: &'a str,
    pub authors: &'a [String],
    pub series: Option<&'a str>,
    pub number: Option<f64>,
    pub language: Option<&'a str>,
}

impl<'a> Question<'a> {
    pub fn about(record: &'a Record) -> Self {
        let codes = record.languages.iter();
        Self {
            kind: record.kind.in_sources(),
            isbn: record.isbn.as_deref().and_then(isbn13),
            title: &record.title,
            authors: &record.authors,
            series: record.series.as_deref(),
            number: record.number,
            language: codes.filter_map(|text| languages::code(text)).next(),
        }
    }
}

/// One of the books that a module proposes, as it came.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Proposed {
    matched_by: String,
    url: Option<String>,
    title: String,
    authors: Vec<String>,
    summary: Option<String>,
    tags: Vec<String>,
    series: Option<String>,
    series_number: Option<f64>,
    publisher: Option<String>,
    published: Option<String>,
    language: Option<String>,
    isbn: Option<String>,
    cover: Option<Cover>,
}

#[derive(Debug, Deserialize)]
struct Cover {
    id: String,
    #[serde(default)]
    is_exact: bool,
}

/// The page of a book, that people can safely open.
fn page(url: &str) -> Option<String> {
    let url = link(url.trim()).filter(|url| url.len() <= MAX_URL)?;
    let is_right = reqwest::Url::parse(&url).is_ok_and(|url| url.has_host());
    is_right.then_some(url)
}

/// What can be in the path of an address as it is.
pub fn is_cover_id(id: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"-_.~".contains(&b);
    (1..=200).contains(&id.len()) && id.bytes().all(allowed) && !id.starts_with('.')
}

impl Proposed {
    /// What is wrong in it, and would be left out.
    fn faults(&self) -> Vec<&'static str> {
        let long = |text: &Option<String>| {
            let is_wrong = |text: &String| short(text, MAX_TEXT).is_none();
            text.as_ref().is_some_and(is_wrong)
        };
        let names = |list: &[String], max| {
            list.len() > max || list.iter().any(|name| short(name, MAX_TEXT).is_none())
        };
        let refused = |text: &Option<String>, read: &dyn Fn(&str) -> bool| {
            text.as_ref().is_some_and(|text| !read(text))
        };
        let cover = self.cover.as_ref();
        [
            (
                "matched_by",
                !["isbn", "title"].contains(&&*self.matched_by),
            ),
            ("url", refused(&self.url, &|url| page(url).is_some())),
            ("title", short(&self.title, MAX_TEXT).is_none()),
            ("authors", names(&self.authors, MAX_NAMES)),
            (
                "summary",
                refused(&self.summary, &|text| text.chars().count() <= MAX_SUMMARY),
            ),
            ("tags", names(&self.tags, MAX_TAGS)),
            ("series", long(&self.series)),
            (
                "series_number",
                self.series_number.is_some_and(|n| !is_number(n)),
            ),
            ("publisher", long(&self.publisher)),
            (
                "published",
                refused(&self.published, &|text| is_partial_date(text)),
            ),
            (
                "language",
                refused(&self.language, &|code| languages::code(code).is_some()),
            ),
            (
                "isbn",
                refused(&self.isbn, &|isbn| valid_isbn(isbn).is_some()),
            ),
            ("cover.id", cover.is_some_and(|c| !is_cover_id(&c.id))),
        ]
        .into_iter()
        .filter_map(|(name, is_wrong)| is_wrong.then_some(name))
        .collect()
    }

    /// Whether it is about this book, whatever the module says.
    fn is_by_isbn(&self, record: &Record) -> bool {
        let asked = record.isbn.as_deref().and_then(isbn13);
        let given = self.isbn.as_deref().and_then(isbn13);
        self.matched_by == "isbn"
            && asked.is_some()
            && given.is_none_or(|given| Some(given) == asked)
    }

    fn found(self, by_isbn: bool) -> Option<Found> {
        let text = |text: Option<String>| text.and_then(|text| short(&text, MAX_TEXT));
        let names = |list: Vec<String>, max| -> Vec<String> {
            let names = list.iter().filter_map(|name| short(name, MAX_TEXT));
            names.take(max).collect()
        };
        let cover = self.cover.filter(|cover| is_cover_id(&cover.id));
        let summary = self
            .summary
            .map(|html| text::plain(&html))
            .filter(|text| !text.is_empty() && text.chars().count() <= MAX_SUMMARY);
        let published = self.published.filter(|text| is_partial_date(text));
        let language = self.language.as_deref().and_then(languages::code);
        Some(Found {
            matched: Some(Matched {
                by_isbn,
                title: short(&self.title, MAX_TEXT)?,
                authors: names(self.authors, MAX_NAMES),
                url: self.url.as_deref().and_then(page),
            }),
            cover_is_exact: by_isbn && cover.as_ref().is_some_and(|cover| cover.is_exact),
            cover: cover.map(|cover| cover.id),
            facts: Facts {
                summary,
                tags: names(self.tags, MAX_TAGS),
                series: text(self.series),
                series_number: self.series_number.filter(|n| is_number(*n)),
                publisher: text(self.publisher),
                published: published.as_deref().and_then(date),
                language: language.map(str::to_string),
                isbn: self.isbn.as_deref().and_then(valid_isbn),
                ..Facts::default()
            },
            ..Found::default()
        })
    }
}

fn is_number(number: f64) -> bool {
    (0.0..100_000.0).contains(&number)
}

/// `YYYY`, `YYYY-MM` or `YYYY-MM-DD`.
fn is_partial_date(text: &str) -> bool {
    let has_form = matches!(text.len(), 4 | 7 | 10)
        && text.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        });
    has_form && date(text).is_some()
}

fn proposed(answer: &Value) -> Result<Vec<Result<Proposed, Wrong>>, Wrong> {
    let results = answer["results"].as_array();
    let results = results.ok_or_else(|| Wrong::field("results"))?.iter();
    let read = |(n, one): (usize, &Value)| {
        Proposed::deserialize(one).map_err(|e| Wrong::Field(format!("results[{n}]: {e}")))
    };
    Ok(results.take(MAX_RESULTS).enumerate().map(read).collect())
}

/// The first book of an answer that is the one asked for. A result that cannot be read is left out,
/// unless there is no other.
pub fn found(answer: &Value, record: &Record) -> Result<Option<Found>, Wrong> {
    let mut results = proposed(answer)?;
    if !results.is_empty() && results.iter().all(Result::is_err) {
        return Err(results.swap_remove(0).map(drop).expect_err("a fault"));
    }
    for one in results.into_iter().flatten() {
        let by_isbn = one.is_by_isbn(record);
        // Many books share a title.
        let same_author = author(record).is_none_or(|own| {
            one.authors.is_empty() || one.authors.iter().any(|name| is_same_person(name, own))
        });
        if by_isbn || same_author && same_title(&one.title, &record.title) {
            if let Some(found) = one.found(by_isbn) {
                return Ok(Some(found));
            }
        }
    }
    Ok(None)
}

/// All that is wrong in an answer, even what is only left out, and the covers it names.
pub fn check(answer: &Value) -> Result<(Vec<String>, Vec<String>), Wrong> {
    let (mut faults, mut covers) = (Vec::new(), Vec::new());
    for (n, one) in proposed(answer)?.into_iter().enumerate() {
        let one = one?;
        let named = one.faults().into_iter();
        faults.extend(named.map(|name| format!("results[{n}].{name}")));
        covers.extend(one.cover.map(|cover| cover.id));
    }
    Ok((faults, covers))
}

#[cfg(test)]
pub(super) mod tests {
    use serde_json::json;

    use super::*;

    pub fn record(title: &str, isbn: Option<&str>) -> Record {
        Record {
            kind: Kind::Book,
            title: title.to_string(),
            authors: vec!["Ada Example".to_string()],
            series: None,
            number: None,
            publisher: None,
            published: None,
            languages: vec!["fra".to_string()],
            tags: Vec::new(),
            isbn: isbn.map(str::to_string),
            description: Some("Never sent".to_string()),
            roles: Default::default(),
        }
    }

    #[test]
    fn a_title_alone_is_not_enough_when_the_authors_differ() {
        let record = record("Poems", None);
        let is_found = |authors: Value| {
            let answer = json!({ "results": [{ "title": "Poems", "authors": authors,
                "publisher": "Example" }] });
            found(&answer, &record).unwrap().is_some()
        };
        assert!(is_found(json!(["Ada Example"])));
        assert!(is_found(json!(["Bob Other", "A. Example"])));
        assert!(!is_found(json!(["Bob Other"])));
        // It does not say who wrote it.
        assert!(is_found(json!([])));
    }

    fn description() -> Value {
        json!({ "contract": 1, "id": "example", "name": "Example", "types": ["book", "scroll"],
            "languages": ["fr"], "fields": ["title", "smell"], "may_be_kept": true, "more": 1 })
    }

    #[test]
    fn modules_say_what_they_are() {
        let read = Description::read(&description()).unwrap();
        assert_eq!(read.languages, ["fra"]);
        assert_eq!(read.types, [Kind::Book]);
        // Manga are asked about as comics, which all modules know.
        let record = Record {
            kind: Kind::Manga,
            ..record("Ghosts", None)
        };
        assert_eq!(json!(Question::about(&record))["type"], "comic");
        assert_eq!(read.fields, ["title"]);
        assert_eq!(read.seconds_between_requests, 1.0);
        for (field, value) in [
            ("id", json!("Not an id")),
            ("name", json!("")),
            ("name", json!("a".repeat(100))),
            ("types", json!(["newspaper"])),
            ("languages", json!(["klingonese"])),
            ("fields", json!("title")),
            ("may_be_kept", json!("yes")),
            ("may_be_kept", Value::Null),
            ("seconds_between_requests", json!(-1)),
            ("seconds_between_requests", json!(3600)),
        ] {
            let mut said = description();
            said[field] = value;
            assert_eq!(Description::read(&said), Err(Wrong::field(field)));
        }
        let mut said = description();
        said["attribution"] = json!({ "text": "x", "url": "javascript:alert(1)" });
        let wrong = Wrong::field("attribution.url");
        assert_eq!(Description::read(&said), Err(wrong));
        said["contract"] = json!(2);
        let wrong = Wrong::Version("2".to_string());
        assert_eq!(Description::read(&said), Err(wrong));
        assert!(Description::read(&json!([])).is_err());
    }

    #[test]
    fn wrong_values_are_left_out() {
        let answer = json!({ "results": [{
            "matched_by": "isbn", "title": "Another title", "url": "javascript:alert(1)",
            "summary": "<p>A <b>whale</b>.</p><script>alert(1)</script>",
            "tags": ["Sea", "", "a".repeat(1000)], "series": "a".repeat(1000), "series_number": -4,
            "published": "yesterday", "language": "klingonese", "isbn": "9780000000003",
            "cover": { "id": "../../secrets" }, "unknown": {},
        }] });
        let record = record("A title", Some("9780000000002"));
        let found = found(&answer, &record).unwrap().unwrap();
        let matched = found.matched.unwrap();
        assert!(matched.by_isbn);
        assert_eq!(matched.url, None);
        let facts = found.facts;
        assert_eq!(facts.summary.as_deref(), Some("A whale."));
        assert_eq!(facts.tags, ["Sea"]);
        assert_eq!((facts.series, facts.series_number), (None, None));
        let rest = (facts.published, facts.language, facts.isbn, found.cover);
        assert_eq!(rest, (None, None, None, None));
        // The others are still read.
        let title = json!({ "matched_by": "title", "title": "A title" });
        let mixed = json!({ "results": [{ "title": 3 }, title] });
        assert!(super::found(&mixed, &record).unwrap().is_some());
        assert!(check(&mixed).is_err());
        let (faults, _) = check(&answer).unwrap();
        assert_eq!(faults.len(), 8, "{faults:?}");
        assert!(faults.contains(&"results[0].cover.id".to_string()));
    }

    #[test]
    fn another_book_is_not_taken() {
        let one = |by: &str, title: &str, isbn: &str| json!({ "results": [{ "matched_by": by, "title": title, "isbn": isbn }] });
        let record = record("A title", Some("9780000000002"));
        let is_found = |answer: &Value| found(answer, &record).unwrap().is_some();
        assert!(!is_found(&json!({ "results": [] })));
        assert!(!is_found(&one("title", "Another", "9780000000002")));
        // It claims an ISBN that is not the one asked for.
        assert!(!is_found(&one("isbn", "Another", "9782070360024")));
        assert!(is_found(&one("isbn", "Another", "9780000000002")));
        let answer = found(&one("isbn", "A title", "9782070360024"), &record).unwrap();
        assert!(!answer.unwrap().matched.unwrap().by_isbn);
        for wrong in [
            json!({}),
            json!({ "results": {} }),
            json!({ "results": [{ "title": 3 }] }),
            json!({ "results": ["a"] }),
        ] {
            assert!(found(&wrong, &record).is_err(), "{wrong}");
        }
    }
}
