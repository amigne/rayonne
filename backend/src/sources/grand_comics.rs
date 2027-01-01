//! The Grand Comics Database, for comics.
//!
//! Its data are under CC BY-SA 4.0, which asks to name it with a link: see
//! docs/metadata.md. Only facts are taken, since its summaries, notes and covers can
//! have other rights. It accepts few requests: see [`super::quota`].

use std::time::Duration;

use reqwest::Url;
use serde_json::Value;

use super::quota::{Quota, ANONYMOUS, WITH_TOKEN};
use super::sru::is_same_person;
use super::*;
use crate::languages::{self, Language};
use crate::roles::{Role, Roles};

pub const URL: &str = "https://www.comics.org/api/v2";
/// Of the requests that a comic takes, on average.
pub const REQUESTS: i64 = 4;

/// What was found is looked at one by one: no more than this.
const MAX_SERIES: usize = 3;
const MAX_ISSUES: usize = 3;
/// Of the list of the series with a common name. Each has 200 of them.
const MAX_PAGES: usize = 3;
const TIMEOUT: Duration = Duration::from_secs(45);

/// Names and other texts that stand for nobody.
const NOBODY: [&str; 12] = [
    "",
    "various",
    "divers",
    "diverse",
    "varios",
    "typeset",
    "computer",
    "none",
    "na",
    "uncredited",
    "nocredit",
    "seeindividualstories",
];
/// What notes on translators have, in several languages.
const TRANSLATION: [&str; 4] = ["transl", "trad", "bersetz", "vertal"];

pub fn quota(token: Option<&str>) -> Quota {
    match token {
        Some(_) => WITH_TOKEN,
        None => ANONYMOUS,
    }
}

struct Client<'a> {
    url: &'a str,
    token: Option<&'a str>,
    lookup: &'a Lookup<'a>,
}

pub async fn find(
    url: &str,
    token: Option<&str>,
    lookup: &Lookup<'_>,
) -> Result<Option<Found>, Failure> {
    let client = Client { url, token, lookup };
    if let Some(isbn) = lookup.record.isbn.as_deref().and_then(isbn13) {
        if let Some(found) = client.by_isbn(&isbn).await? {
            return Ok(Some(found));
        }
    }
    if let Some(found) = client.by_number().await? {
        return Ok(Some(found));
    }
    client.by_story().await
}

impl Client<'_> {
    async fn get(&self, path: &str, parameters: &[(&str, &str)]) -> Result<Value, Failure> {
        let mut address = Url::parse(&format!("{}/{path}/", self.url))
            .map_err(|e| Failure::Other(format!("address of the Grand Comics Database: {e}")))?;
        if !parameters.is_empty() {
            address.query_pairs_mut().extend_pairs(parameters);
        }
        let request = Request {
            source: "grand_comics",
            address: address.as_str(),
            timeout: TIMEOUT,
            gate: Some(Gate {
                quota: quota(self.token),
                token: self.token,
                by_hand: self.lookup.by_hand,
            }),
        };
        let read = |answer: &str| {
            let answer = parse(answer.as_bytes())?;
            if !answer.is_object() {
                return Err(Failure::Other("not the answer of this source".into()));
            }
            let is_empty = answer["results"].as_array().is_some_and(Vec::is_empty);
            Ok((answer, is_empty))
        };
        request.get(self.lookup.pool, self.lookup.pace, read).await
    }

    fn language(&self) -> Option<&'static Language> {
        let mut all = self.lookup.record.languages.iter();
        all.find_map(|language| languages::find(language))
    }

    fn year(&self) -> Option<i64> {
        year(self.lookup.record.published.as_deref()?)
    }

    async fn by_isbn(&self, isbn: &str) -> Result<Option<Found>, Failure> {
        for form in [Some(isbn.to_string()), isbn10(isbn)].iter().flatten() {
            let answer = self.get("issues", &[("isbn", form)]).await?;
            let same = results(&answer).filter(|issue| isbn_of(issue).as_deref() == Some(isbn));
            // Other covers of the same comic come after it.
            if let Some(issue) = same.min_by_key(|issue| !issue["variant_of"].is_null()) {
                let mut issue = self.get(&format!("issues/{}", id(issue)?), &[]).await?;
                // Other printings and covers of a comic do not say again who made it.
                let is_whole = stories(&issue).next().is_some();
                if let Some(first) = issue["variant_of"].as_i64().filter(|_| !is_whole) {
                    let mut first = self.get(&format!("issues/{first}"), &[]).await?;
                    issue["stories"] = first["stories"].take();
                }
                let series = self.series_of(&issue).await?;
                return self.found(&issue, &series, true).await.map(Some);
            }
        }
        Ok(None)
    }

    /// By series and number.
    async fn by_number(&self) -> Result<Option<Found>, Failure> {
        let record = self.lookup.record;
        let (Some(name), Some(number)) = (record.series.as_deref(), record.number) else {
            return Ok(None);
        };
        let candidates = self.series_named(name).await?;
        let title = own_title(&record.title, name);
        let is_alone = candidates.len() == 1;
        for series in candidates.iter().take(MAX_SERIES) {
            let query = [
                ("series", &*id(series)?.to_string()),
                ("number", &*number.to_string()),
                ("variant_of", "false"),
            ];
            let answer = self.get("issues", &query).await?;
            for issue in results(&answer).take(MAX_ISSUES) {
                let known = text(issue, "title");
                let same_year = self.year().is_some()
                    && date_of(issue).as_deref().and_then(year) == self.year();
                let is_it = match (&title, &known) {
                    (Some(title), Some(known)) => same_title(title, known),
                    // Nothing else tells apart the series with the same name.
                    (None, _) => is_alone || same_year,
                    // Its story may have it.
                    (Some(_), None) => true,
                };
                if !is_it {
                    continue;
                }
                let issue = self.get(&format!("issues/{}", id(issue)?), &[]).await?;
                if let (Some(title), None) = (&title, &known) {
                    let mut stories = stories(&issue).filter_map(|story| text(story, "title"));
                    if !same_year && !stories.any(|story| same_title(&story, title)) {
                        continue;
                    }
                }
                return self.found(&issue, series, false).await.map(Some);
            }
        }
        Ok(None)
    }

    /// Those with this name in the language of the comic, the most likely first.
    async fn series_named(&self, name: &str) -> Result<Vec<Value>, Failure> {
        let record = self.lookup.record;
        let language = self.language();
        let code = language.map(|language| language.short().unwrap_or(language.code));
        // Articles are not written everywhere.
        let bare = without_article(name);
        let mut same: Vec<Value> = Vec::new();
        for page in 1..=MAX_PAGES {
            let page = page.to_string();
            let mut query = vec![("name", bare), ("page_size", "200")];
            query.extend(code.map(|code| ("language", code)));
            // The first page has no number: it is asked for most.
            query.extend((page != "1").then_some(("page", &*page)));
            let mut answer = self.get("series", &query).await?;
            let all = answer["results"].as_array_mut().map(std::mem::take);
            same.extend(all.into_iter().flatten().filter(|series| {
                let own = text(series, "name").unwrap_or_default();
                plain(without_article(&own)) == plain(bare)
            }));
            if !same.is_empty() || answer["next"].is_null() {
                break;
            }
        }
        // By its number alone, a comic would be taken for its translation.
        let mut spoken = same.iter().map(|series| text(series, "language"));
        let first = spoken.next();
        if language.is_none() && spoken.any(|other| Some(other) != first) {
            return Ok(Vec::new());
        }
        let publisher = record.publisher.as_deref().map(plain);
        let ran = |series: &Value| {
            let year = self.year()?;
            let began = series["year_began"].as_i64()?;
            let ended = series["year_ended"].as_i64().unwrap_or(i64::MAX);
            Some((began..=ended).contains(&year))
        };
        // Those of its years, whose publisher is also its own if possible.
        same.sort_by_key(|series| {
            let own = publisher_of(series).as_deref().map(plain);
            let has_name =
                |(a, b): (&String, &String)| a.contains(b.as_str()) || b.contains(a.as_str());
            let is_same = own.as_ref().zip(publisher.as_ref()).is_some_and(has_name);
            let country = text(series, "country");
            let is_home = country.is_some()
                && (country.as_deref() == code || country.as_deref() == Some("us"));
            let issues = series["issue_count"].as_i64().unwrap_or(0);
            std::cmp::Reverse((ran(series).unwrap_or(false), is_same, is_home, issues))
        });
        Ok(same)
    }

    /// By the title of a story, when nothing better is known.
    async fn by_story(&self) -> Result<Option<Found>, Failure> {
        let record = self.lookup.record;
        let title = main_title(&record.title);
        // Without an author, many comics have the same title.
        let Some(author) = author(record).filter(|_| plain(title).chars().count() > 3) else {
            return Ok(None);
        };
        let query = [("title", title), ("page_size", "100")];
        let answer = self.get("stories", &query).await?;
        let mut issues: Vec<i64> = Vec::new();
        for story in results(&answer) {
            let is_it = text(story, "title").is_some_and(|own| same_title(&own, title));
            let issue = story["issue"]["id"].as_i64().filter(|_| is_it);
            if let Some(issue) = issue.filter(|issue| !issues.contains(issue)) {
                issues.push(issue);
            }
        }
        for issue in issues.into_iter().take(MAX_ISSUES) {
            let issue = self.get(&format!("issues/{issue}"), &[]).await?;
            let mut people = people(&issue).into_values().flatten();
            if !people.any(|name| is_same_person(&name, author)) {
                continue;
            }
            let series = self.series_of(&issue).await?;
            let own = text(&series, "language");
            let own = own.as_deref().and_then(languages::code);
            if self.language().is_none_or(|l| Some(l.code) == own) {
                return self.found(&issue, &series, false).await.map(Some);
            }
        }
        Ok(None)
    }

    async fn found(&self, issue: &Value, series: &Value, by_isbn: bool) -> Result<Found, Failure> {
        let mut roles = people(issue);
        let translators = self.translators(issue, &roles).await?;
        for name in translators {
            if let Some(writers) = roles.get_mut(&Role::Writer) {
                writers.retain(|writer| *writer != name);
            }
            roles.entry(Role::Translator).or_default().push(name);
        }
        Ok(found(issue, series, roles, by_isbn))
    }

    /// The database counts translators as writers, without telling. Those that the
    /// original story does not have are translators.
    async fn translators(&self, issue: &Value, roles: &Roles) -> Result<Vec<String>, Failure> {
        let writers = roles.get(&Role::Writer).cloned().unwrap_or_default();
        let known = self.lookup.record.roles.get(&Role::Translator);
        let is_known =
            |name: &&String| known.is_some_and(|k| k.iter().any(|k| plain(k) == plain(name)));
        let named: Vec<String> = writers.iter().filter(is_known).cloned().collect();
        let mut all = stories(issue);
        let (Some(story), None) = (all.next(), all.next()) else {
            return Ok(named);
        };
        if writers.len() < 2 || !named.is_empty() {
            return Ok(named);
        }
        let story = self.get(&format!("stories/{}", id(story)?), &[]).await?;
        let Some(original) = story["reprint_origins"][0]["origin_story"]["id"].as_i64() else {
            return Ok(Vec::new());
        };
        let original = self.get(&format!("stories/{original}"), &[]).await?;
        let credits = original["credits"].as_array().into_iter().flatten();
        let wrote: Vec<String> = credits
            .filter(|credit| credit["role"] == "script")
            .filter_map(|credit| text(&credit["creator"], "name"))
            .map(|name| plain(&name))
            .collect();
        let is_original = |name: &String| wrote.contains(&plain(name));
        Ok(match writers.iter().any(is_original) {
            true => writers
                .into_iter()
                .filter(|name| !is_original(name))
                .collect(),
            false => Vec::new(),
        })
    }

    /// It has the language and the publisher of the issue.
    async fn series_of(&self, issue: &Value) -> Result<Value, Failure> {
        self.get(&format!("series/{}", id(&issue["series"])?), &[])
            .await
    }
}

fn results(answer: &Value) -> impl Iterator<Item = &Value> {
    answer["results"].as_array().into_iter().flatten()
}

fn id(value: &Value) -> Result<i64, Failure> {
    let id = value["id"].as_i64();
    id.ok_or_else(|| Failure::Other("an answer without an identifier".to_string()))
}

/// A text that says something.
fn text(value: &Value, name: &str) -> Option<String> {
    let text = value[name].as_str()?.trim();
    // Those in brackets were made up for the database.
    (!text.is_empty() && text != "?" && !text.starts_with('[')).then(|| text.to_string())
}

fn isbn_of(issue: &Value) -> Option<String> {
    ["isbn", "barcode"]
        .iter()
        .find_map(|name| isbn13(issue[name].as_str()?))
}

fn publisher_of(series: &Value) -> Option<String> {
    text(&series["publisher"], "name").map(|name| bare(&name).0)
}

fn year(date: &str) -> Option<i64> {
    date.get(..4)?.parse().ok()
}

/// When it went on sale, or else the date printed on it. What is not known is 00.
fn date_of(issue: &Value) -> Option<String> {
    let read = |name| {
        let text = text(issue, name)?;
        let known = text.trim_end_matches("-00").to_string();
        date(&known).is_some().then_some(known)
    };
    let (sale, key) = (read("on_sale_date"), read("key_date"));
    match (&sale, &key) {
        (Some(a), Some(b)) if b.len() > a.len() => key,
        _ => sale.or(key),
    }
}

fn without_article(name: &str) -> &str {
    const ARTICLES: [&str; 12] = [
        "le ", "la ", "les ", "l'", "l’", "the ", "der ", "die ", "das ", "el ", "los ", "las ",
    ];
    let name = name.trim();
    let article = ARTICLES.into_iter().find(|article| {
        let start = name.get(..article.len());
        start.is_some_and(|start| start.to_lowercase() == *article)
    });
    name[article.map_or(0, str::len)..].trim()
}

/// The title of a comic, unless it only says its series and its number.
fn own_title<'a>(title: &'a str, series: &str) -> Option<&'a str> {
    const VOLUME: [&str; 10] = [
        "tome", "t", "volume", "vol", "v", "n", "no", "band", "issue", "tomo",
    ];
    let whole = plain(title);
    let rest = whole.strip_prefix(&plain(series)).unwrap_or(&whole);
    let word: String = rest.chars().take_while(|c| c.is_alphabetic()).collect();
    let after = &rest[word.len()..];
    let is_number = after.chars().all(|c| c.is_ascii_digit() || c == '#');
    let is_generic = is_number && (word.is_empty() || VOLUME.contains(&&*word));
    (!is_generic).then_some(title)
}

/// A text without its notes in brackets, and these notes.
fn bare(text: &str) -> (String, String) {
    let (mut kept, mut notes) = (String::new(), String::new());
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth > 0 => notes.push(c),
            '?' => {}
            _ => kept.push(c),
        }
    }
    let kept = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    (kept, notes.to_lowercase())
}

/// Those that make the comic, without its covers, its games or its letters.
fn stories(issue: &Value) -> impl Iterator<Item = &Value> {
    let all = issue["stories"].as_array().into_iter().flatten();
    all.filter(|story| story["type"]["name"] == "comic story")
}

/// In each role: a record cannot have more.
const MAX_NAMES: usize = 500;

/// The people of all the stories, each one once in a role.
fn people(issue: &Value) -> Roles {
    let mut roles = Roles::new();
    let mut add = |role: Role, credits: &Value| {
        for credit in texts(credits) {
            let (name, notes) = bare(credit);
            if NOBODY.contains(&&*plain(&name)) || !is_someone(&name) {
                continue;
            }
            let translated = TRANSLATION.iter().any(|word| notes.contains(word));
            let role = match role {
                Role::Writer if translated => Role::Translator,
                role => role,
            };
            let names: &mut Vec<String> = roles.entry(role).or_default();
            if names.len() < MAX_NAMES && !names.contains(&name) {
                names.push(name);
            }
        }
    };
    for story in stories(issue) {
        for (role, name) in [
            (Role::Writer, "script"),
            (Role::Artist, "pencils"),
            (Role::Inker, "inks"),
            (Role::Colorist, "colors"),
            (Role::Letterer, "letters"),
        ] {
            add(role, &story[name]);
        }
    }
    let all = issue["stories"].as_array().into_iter().flatten();
    for cover in all.filter(|story| story["type"]["name"] == "cover") {
        add(Role::CoverArtist, &cover["pencils"]);
    }
    // Who inks their own drawings is their artist.
    let drew = roles.get(&Role::Artist).cloned().unwrap_or_default();
    if let Some(inkers) = roles.get_mut(&Role::Inker) {
        inkers.retain(|name| !drew.contains(name));
        if inkers.is_empty() {
            roles.remove(&Role::Inker);
        }
    }
    roles
}

fn found(issue: &Value, series: &Value, roles: Roles, by_isbn: bool) -> Found {
    let mut authors: Vec<String> = Vec::new();
    for role in [Role::Writer, Role::Artist] {
        for name in roles.get(&role).into_iter().flatten() {
            if !authors.contains(name) {
                authors.push(name.clone());
            }
        }
    }
    let name = text(series, "name");
    let number = text(issue, "number").and_then(|number| number.parse::<f64>().ok());
    let number = number.filter(|number| (0.0..100_000.0).contains(number));
    let mut stories = stories(issue);
    // A comic published alone is a series of its own.
    let alone = name.clone().filter(|_| number.is_none());
    let title = text(issue, "title").or(alone).or_else(|| {
        let (only, more) = (stories.next()?, stories.next());
        more.is_none().then(|| text(only, "title"))?
    });
    let page = issue["id"].as_i64();
    Found {
        matched: Some(Matched {
            by_isbn,
            title: title.unwrap_or_default(),
            authors,
            url: page.map(|id| format!("https://www.comics.org/issue/{id}/")),
        }),
        cover: None,
        cover_is_exact: false,
        usage: Usage::default(),
        facts: Facts {
            roles,
            series: name.filter(|_| number.is_some()),
            series_number: number,
            publisher: publisher_of(series),
            published: date_of(issue),
            language: text(series, "language"),
            isbn: isbn_of(issue),
            ..Facts::default()
        },
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::{Arc, Mutex as Guarded};

    use axum::extract::{OriginalUri, State};
    use axum::http::{header, HeaderMap as Headers, StatusCode as Status};
    use axum::response::{IntoResponse, Response};
    use axum::{Json, Router};

    use super::*;

    /// Recorded answers, with facts only.
    const SAMPLE: &str = include_str!("samples/grand_comics.json");

    /// Stands in for the database.
    #[derive(Clone, Default)]
    pub struct Fake {
        pub asked: Arc<Guarded<Vec<String>>>,
        /// The token that came with the last request.
        pub token: Arc<Guarded<Option<String>>>,
        /// What it answers instead, with a `Retry-After`.
        pub refuses: Arc<Guarded<Option<(u16, &'static str)>>>,
    }

    impl Fake {
        /// Returns its address too.
        pub async fn start() -> (Self, String) {
            let fake = Self::default();
            let router = Router::new().fallback(answer).with_state(fake.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            (fake, url)
        }

        /// The requests since the last time.
        pub fn asked(&self) -> Vec<String> {
            std::mem::take(&mut self.asked.lock().unwrap())
        }
    }

    async fn answer(
        State(fake): State<Fake>,
        OriginalUri(uri): OriginalUri,
        headers: Headers,
    ) -> Response {
        let address = uri.to_string();
        fake.asked.lock().unwrap().push(address.clone());
        let token = headers.get(header::AUTHORIZATION);
        *fake.token.lock().unwrap() = token.map(|v| v.to_str().unwrap().to_string());
        if let Some((status, after)) = *fake.refuses.lock().unwrap() {
            let status = Status::from_u16(status).unwrap();
            return (status, [(header::RETRY_AFTER, after)]).into_response();
        }
        if headers
            .get(header::IF_NONE_MATCH)
            .is_some_and(|v| v == "\"one\"")
        {
            return Status::NOT_MODIFIED.into_response();
        }
        let sample: Value = serde_json::from_str(SAMPLE).unwrap();
        let url = Url::parse(&format!("http://localhost{address}")).unwrap();
        let asked = |name: &str| {
            let mut all = url.query_pairs();
            all.find(|(n, _)| n == name).map(|(_, v)| v.to_string())
        };
        let mut path = url.path().trim_matches('/').split('/');
        let (kind, id) = (path.next().unwrap(), path.next());
        let all = |kind: &str| sample[kind].as_array().unwrap().clone().into_iter();
        let found = match id {
            Some(id) => {
                // The whole of a story is not in its list.
                let kind = if kind == "stories" { "credits" } else { kind };
                match all(kind).find(|one| one["id"].as_i64() == id.parse().ok()) {
                    Some(one) => one,
                    None => return Status::NOT_FOUND.into_response(),
                }
            }
            None => {
                let has = |name: &str, field: &Value| {
                    asked(name).is_none_or(|v| {
                        plain(field.as_str().unwrap_or_default()).contains(&plain(&v))
                    })
                };
                let results: Vec<Value> = all(kind)
                    .filter(|one| match kind {
                        "series" => {
                            has("name", &one["name"])
                                && asked("language").is_none_or(|l| one["language"] == *l)
                        }
                        "issues" => {
                            asked("isbn").is_none_or(|isbn| one["isbn"] == *isbn)
                                && asked("series")
                                    .is_none_or(|s| one["series"]["id"].as_i64() == s.parse().ok())
                                && asked("number").is_none_or(|n| one["number"] == *n)
                                && (asked("variant_of").is_none() || one["variant_of"].is_null())
                        }
                        _ => has("title", &one["title"]),
                    })
                    .collect();
                serde_json::json!({ "count": results.len(), "next": null, "results": results })
            }
        };
        ([(header::ETAG, "\"one\"")], Json(found)).into_response()
    }

    fn comic(title: &str) -> Record {
        Record {
            kind: Kind::Comic,
            title: title.to_string(),
            authors: Vec::new(),
            series: None,
            number: None,
            publisher: None,
            published: None,
            languages: Vec::new(),
            tags: Vec::new(),
            isbn: None,
            description: None,
            roles: Default::default(),
        }
    }

    async fn ask(pool: &PgPool, url: &str, record: &Record) -> Result<Option<Found>, Failure> {
        let lookup = Lookup {
            pool,
            user: None,
            by_hand: true,
            pace: &Pace::default(),
            record,
            language: "",
            extent: Extent::Missing,
        };
        find(url, None, &lookup).await
    }

    #[sqlx::test]
    async fn a_series_and_a_number_give_the_comic_in_its_language(pool: PgPool) {
        let (fake, url) = Fake::start().await;
        let mut record = comic("Blacksad #1");
        record.series = Some("Blacksad".to_string());
        record.number = Some(1.0);
        // The same number is another comic in each language.
        assert!(ask(&pool, &url, &record).await.unwrap().is_none());
        fake.asked();

        record.languages = vec!["fra".to_string()];
        let found = ask(&pool, &url, &record).await.unwrap().unwrap();
        let matched = found.matched.unwrap();
        assert!(!matched.by_isbn);
        assert_eq!(matched.title, "Quelque part entre les ombres");
        assert_eq!(matched.authors, ["Juan Díaz Canales", "Juanjo Guarnido"]);
        let page = "https://www.comics.org/issue/767946/";
        assert_eq!(matched.url.as_deref(), Some(page));
        let facts = found.facts;
        assert_eq!(facts.roles[&Role::Writer], ["Juan Díaz Canales"]);
        assert_eq!(facts.roles[&Role::Artist], ["Juanjo Guarnido"]);
        assert_eq!(facts.roles[&Role::Colorist], ["Juanjo Guarnido"]);
        // They ink their own drawings, and nobody knows who made the letters.
        assert!(!facts.roles.contains_key(&Role::Inker));
        assert!(!facts.roles.contains_key(&Role::Letterer));
        assert_eq!(facts.series.as_deref(), Some("Blacksad"));
        assert_eq!(facts.series_number, Some(1.0));
        assert_eq!(facts.publisher.as_deref(), Some("Dargaud"));
        assert_eq!(facts.published.as_deref(), Some("2000"));
        assert_eq!(facts.language.as_deref(), Some("fr"));
        assert_eq!(facts.isbn.as_deref(), Some("9782205049657"));
        assert!(facts.summary.is_none() && facts.tags.is_empty() && found.cover.is_none());
        assert_eq!(fake.asked().len(), 3);

        // Translators are told from the writers of the original.
        record.languages = vec!["deu".to_string()];
        let found = ask(&pool, &url, &record).await.unwrap().unwrap().facts;
        assert_eq!(found.roles[&Role::Writer], ["Juan Díaz Canales"]);
        assert_eq!(found.roles[&Role::Translator], ["Harald Sachse"]);
        assert_eq!(found.publisher.as_deref(), Some("Carlsen Comics"));
        assert_eq!(found.published.as_deref(), Some("2001-02"));

        // The title says that it is another comic.
        record.languages = vec!["fra".to_string()];
        record.title = "Arctic-Nation".to_string();
        assert!(ask(&pool, &url, &record).await.unwrap().is_none());
    }

    #[sqlx::test]
    async fn a_comic_is_found_by_isbn_then_by_its_story(pool: PgPool) {
        let (fake, url) = Fake::start().await;
        // This printing only refers to the first one.
        let mut record = comic("Watchmen");
        record.isbn = Some("978-0-930289-23-2".to_string());
        let found = ask(&pool, &url, &record).await.unwrap().unwrap();
        let matched = found.matched.unwrap();
        assert!(matched.by_isbn);
        assert_eq!(matched.title, "Watchmen");
        assert_eq!(matched.authors, ["Alan Moore", "Dave Gibbons"]);
        assert_eq!(found.facts.roles[&Role::Colorist], ["John Higgins"]);
        assert_eq!(found.facts.roles[&Role::CoverArtist], ["Dave Gibbons"]);
        // It has no number: it is not a series.
        assert_eq!(found.facts.series, None);

        // The short form is looked for too.
        record.isbn = Some("9782012100046".to_string());
        fake.asked();
        let found = ask(&pool, &url, &record).await.unwrap().unwrap();
        assert_eq!(found.matched.unwrap().title, "Astérix gladiateur");
        assert_eq!(found.facts.publisher.as_deref(), Some("Hachette"));
        assert_eq!(fake.asked()[1], "/issues/?isbn=201210004X");

        // A title alone is not enough: an author has to be the same.
        let mut record = comic("Astérix gladiateur");
        record.languages = vec!["fra".to_string()];
        assert!(ask(&pool, &url, &record).await.unwrap().is_none());
        record.authors = vec!["Jean Dupont".to_string()];
        assert!(ask(&pool, &url, &record).await.unwrap().is_none());
        record.authors = vec!["R. Goscinny".to_string()];
        let found = ask(&pool, &url, &record).await.unwrap().unwrap();
        assert!(!found.matched.unwrap().by_isbn);
        assert_eq!(found.facts.series_number, Some(4.0));
        record.languages = vec!["deu".to_string()];
        assert!(ask(&pool, &url, &record).await.unwrap().is_none());
    }

    #[sqlx::test]
    async fn answers_are_kept_and_checked_again(pool: PgPool) {
        let (fake, url) = Fake::start().await;
        let mut record = comic("Watchmen");
        record.isbn = Some("9780930289232".to_string());
        let first = ask(&pool, &url, &record).await.unwrap().unwrap();
        let sent = fake.asked().len();
        ask(&pool, &url, &record).await.unwrap().unwrap();
        assert!(fake.asked().is_empty());
        let left = ANONYMOUS.left(&pool).await.unwrap();
        assert_eq!(left, ANONYMOUS.most - sent as i64);

        sqlx::query("UPDATE source_answers SET expires_at = now() - interval '1 day'")
            .execute(&pool)
            .await
            .unwrap();
        let again = ask(&pool, &url, &record).await.unwrap().unwrap();
        assert_eq!(serde_json::json!(first), serde_json::json!(again));
        assert_eq!(fake.asked().len(), sent);
        // They are good for another month.
        ask(&pool, &url, &record).await.unwrap().unwrap();
        assert!(fake.asked().is_empty());
    }

    #[sqlx::test]
    async fn it_is_left_alone_when_it_says_so(pool: PgPool) {
        let (fake, url) = Fake::start().await;
        let mut record = comic("Watchmen");
        record.isbn = Some("9780930289232".to_string());
        *fake.refuses.lock().unwrap() = Some((429, "1200"));
        let refused = ask(&pool, &url, &record).await;
        assert!(matches!(refused, Err(Failure::Limit)));
        *fake.refuses.lock().unwrap() = None;
        fake.asked();
        // Even after a restart.
        let refused = ask(&pool, &url, &record).await;
        assert!(matches!(refused, Err(Failure::Limit)));
        assert!(fake.asked().is_empty());
        let minutes: f64 = sqlx::query_scalar(
            "SELECT (extract(epoch FROM until - now()) / 60)::float8 FROM source_pauses",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!((19.0..=20.0).contains(&minutes), "{minutes}");
    }

    #[sqlx::test]
    async fn a_token_goes_with_the_requests(pool: PgPool) {
        let (fake, url) = Fake::start().await;
        let mut record = comic("Watchmen");
        record.isbn = Some("9780930289232".to_string());
        let lookup = Lookup {
            pool: &pool,
            user: None,
            by_hand: false,
            pace: &Pace::default(),
            record: &record,
            language: "",
            extent: Extent::Missing,
        };
        *fake.refuses.lock().unwrap() = Some((401, ""));
        let refused = find(&url, Some("t0k3n"), &lookup).await;
        assert!(matches!(refused, Err(Failure::Key(_))));
        *fake.refuses.lock().unwrap() = None;
        find(&url, Some("t0k3n"), &lookup).await.unwrap().unwrap();
        assert_eq!(fake.token.lock().unwrap().as_deref(), Some("Token t0k3n"));
        // Those without an account are counted apart.
        assert_eq!(ANONYMOUS.left(&pool).await.unwrap(), ANONYMOUS.most);
        assert!(WITH_TOKEN.left(&pool).await.unwrap() < WITH_TOKEN.most);
        assert!(find(&url, Some("no\ntoken"), &lookup).await.is_ok(), "kept");
    }

    /// Tells how many known comics the real database finds, with the right people. It takes
    /// a few hours without `RAYONNE_GRAND_COMICS_TOKEN`.
    ///
    /// `cargo test measure_known_comics -- --ignored --nocapture`
    #[sqlx::test]
    #[ignore = "asks the real database"]
    async fn measure_known_comics(pool: PgPool) {
        let token = std::env::var("RAYONNE_GRAND_COMICS_TOKEN").ok();
        let known: Vec<Value> = serde_json::from_str(include_str!("known_comics.json")).unwrap();
        // For each language: found with the right people, found with others, not found.
        let mut counts = HashMap::<String, [usize; 3]>::new();
        let pace = Pace::default();
        for one in &known {
            let text = |name: &str| one[name].as_str().map(str::to_string);
            let mut record = comic(&text("title").unwrap());
            record.authors.extend(text("author"));
            record.languages.extend(text("language"));
            record.series = text("series");
            record.number = one["number"].as_f64();
            record.publisher = text("publisher");
            record.published = text("published");
            record.isbn = text("isbn");
            let lookup = Lookup {
                pool: &pool,
                user: None,
                by_hand: true,
                pace: &pace,
                record: &record,
                language: "",
                extent: Extent::Missing,
            };
            let found = loop {
                match find(URL, token.as_deref(), &lookup).await {
                    Ok(found) => break found,
                    Err(e) => {
                        println!("  waits: {e:?}");
                        tokio::time::sleep(Duration::from_secs(120)).await;
                    }
                }
            };
            let result = match &found {
                None => 2,
                Some(found) => {
                    let has = |role: Role, name: &str| {
                        let names = found.facts.roles.get(&role);
                        let name = text(name).unwrap();
                        names.is_some_and(|all| all.iter().any(|n| n.contains(&name)))
                    };
                    let is_right = has(Role::Writer, "writer") && has(Role::Artist, "artist");
                    usize::from(!is_right)
                }
            };
            counts.entry(text("language").unwrap()).or_default()[result] += 1;
            println!("{result} {} {}", record.title, serde_json::json!(found));
        }
        let requests: i64 = sqlx::query_scalar("SELECT count(*) FROM source_requests")
            .fetch_one(&pool)
            .await
            .unwrap();
        println!("right, other people, not found: {counts:#?}, {requests} requests");
    }

    #[test]
    fn names_and_titles_lose_what_is_not_theirs() {
        let name = |text: &str| bare(text).0;
        assert_eq!(name("Stan Lee ?"), "Stan Lee");
        assert_eq!(name("Jean Giraud [as Moebius] (signed)"), "Jean Giraud");
        assert_eq!(name("[Untitled"), "");
        let issue = serde_json::json!({ "stories": [
            { "type": { "name": "comic story" }, "script": ["?", "Various", "Ana Ruiz (traducción)"],
                "pencils": ["A. One", "B. Two"], "letters": ["typeset"] },
            { "type": { "name": "comic story" }, "script": ["Stan Lee ?"], "pencils": ["A. One"] },
            { "type": { "name": "advertisement" }, "script": ["Nobody Else"] } ] });
        let people = people(&issue);
        assert_eq!(people[&Role::Writer], ["Stan Lee"]);
        assert_eq!(people[&Role::Translator], ["Ana Ruiz"]);
        assert_eq!(people[&Role::Artist], ["A. One", "B. Two"]);
        assert!(!people.contains_key(&Role::Letterer));

        for title in [
            "Blacksad",
            "Blacksad #1",
            "Blacksad, tome 1",
            "Blacksad T01",
            "3",
        ] {
            assert_eq!(own_title(title, "Blacksad"), None, "{title}");
        }
        assert_eq!(
            own_title("Arctic-Nation", "Blacksad"),
            Some("Arctic-Nation")
        );
        assert_eq!(without_article("L’Incal"), "Incal");
        assert_eq!(without_article("Les Schtroumpfs"), "Schtroumpfs");
        assert_eq!(without_article("Lestrange"), "Lestrange");
    }
}
