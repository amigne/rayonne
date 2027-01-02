//! Catalogues of newspapers and magazines.
//!
//! They know publications, not their issues: the exact name, the ISSN, the publisher, the
//! language and how often it comes out. The BnF and the BNE have them with their books,
//! and the German libraries in a catalogue of their own, the ZDB. Wikidata only tells how
//! often a publication comes out when none of them does. The data of all but the BnF are
//! under CC0, and those of the BnF under the French Open Licence.

use reqwest::Url;
use roxmltree::Node;
use serde_json::Value;

use super::sru::{self, clean, publisher_name, quotable, spoken, Format, Library, Marc, ZDB};
use super::*;
use crate::issues::Frequency;
use crate::names;
use crate::periodicals::reading::issn;

const WIKIDATA_API: &str = "https://www.wikidata.org/w/api.php";
/// Many publications have names that start in the same way.
const MAX_RECORDS: usize = 50;

pub enum Catalogue {
    Library {
        library: &'static Library,
        url: String,
    },
    Wikidata {
        url: String,
    },
}

/// What is known of the publication that is looked for.
pub struct Wanted<'a> {
    pub issns: &'a [String],
    pub name: &'a str,
    /// ISO 639-3 code.
    pub language: Option<&'a str>,
    /// That of the issue.
    pub year: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Publication {
    pub name: String,
    pub issn: Option<String>,
    /// Those of its other forms, such as the one that is read online.
    pub others: Vec<String>,
    pub publisher: Option<String>,
    pub language: Option<&'static str>,
    pub frequency: Option<Frequency>,
    /// A newspaper or a magazine.
    pub kind: Option<Kind>,
    /// It is made of books, such as "Que sais-je ?".
    pub is_collection: bool,
    /// Identifiers of the catalogues that know it, with its page in each one.
    pub sources: Vec<(String, Option<String>)>,
}

/// What the catalogues say.
#[derive(Debug, Default)]
pub struct Answer {
    /// Several when they have the same name.
    pub found: Vec<Publication>,
    pub by_issn: bool,
    /// One of them gave no answer.
    pub failed: bool,
}

/// A publication in a catalogue.
#[derive(Debug, Default)]
struct Entry {
    publication: Publication,
    from: Option<i64>,
    /// Absent while it still comes out.
    to: Option<i64>,
    is_online: bool,
    is_website: bool,
    /// It comes with another one, or it is one of its regional editions.
    is_part: bool,
}

impl Catalogue {
    /// Those that can be used now.
    pub async fn all(s: &Settings) -> Result<Vec<Self>, AppError> {
        let mut all = Vec::new();
        let libraries = sru::LIBRARIES.iter().chain([&ZDB]);
        for library in libraries.filter(|library| library.periodicals.is_some()) {
            if s.get_bool(library.id, true).await? {
                let url = s
                    .text_or_env(library.url_setting, library.url_variable)
                    .await?;
                let url = url.unwrap_or_else(|| library.url.to_string());
                all.push(Self::Library { library, url });
            }
        }
        if s.get_bool(settings::WIKIDATA, true).await? {
            let url = s
                .text_or_env(settings::WIKIDATA_URL, "RAYONNE_WIKIDATA_URL")
                .await?;
            let url = url.unwrap_or_else(|| WIKIDATA_API.to_string());
            all.push(Self::Wikidata { url });
        }
        Ok(all)
    }

    pub fn describe(&self) -> Value {
        let (id, name, url) = match self {
            Self::Library { library, url } => (library.id, library.name, url),
            Self::Wikidata { url } => (settings::WIKIDATA, "Wikidata", url),
        };
        let parsed = Url::parse(url).ok();
        let host = parsed.as_ref().and_then(|url| url.host_str());
        json!({ "id": id, "name": name, "server": host.unwrap_or(url) })
    }
}

/// Looks for a publication, by ISSN if there is one, then by name.
pub async fn find(
    pool: &PgPool,
    pace: &Pace,
    catalogues: &[Catalogue],
    wanted: &Wanted<'_>,
) -> Answer {
    let mut answer = Answer::default();
    let mut libraries: Vec<(&'static Library, &str)> = Vec::new();
    for catalogue in catalogues {
        if let Catalogue::Library { library, url } = catalogue {
            libraries.push((library, url));
        }
    }
    // The country of the language knows it best, then the ZDB, which has the most.
    libraries.sort_by_key(|(library, _)| {
        (
            Some(library.language) != wanted.language,
            library.id != ZDB.id,
        )
    });
    let ask = |library: &'static Library, url: &str, query: String| {
        let url = url.to_string();
        async move {
            // Of an answer that has more than what was asked for, the start.
            let read = |answer: &str| {
                read_answer(library, answer).map(|mut entries| {
                    entries.truncate(MAX_RECORDS);
                    entries
                })
            };
            let asked = sru::ask(library, &url, (pool, pace), (&query, MAX_RECORDS), read).await;
            asked.map_err(|failure| {
                tracing::warn!(?failure, source = library.id, "no answer from a catalogue");
            })
        }
    };
    let queries = |library: &Library| library.periodicals.unwrap_or_default();

    for wanted_issn in wanted.issns {
        for (library, url) in &libraries {
            let query = queries(library).0.replace("{}", wanted_issn);
            let Ok(entries) = ask(library, url, query).await else {
                answer.failed = true;
                continue;
            };
            if let Some(publication) = of_issn(entries, wanted_issn) {
                answer.by_issn = true;
                add(&mut answer.found, publication);
            }
            // The others only say the same, unless something is missing.
            if answer.found.iter().any(|p| p.frequency.is_some()) {
                break;
            }
        }
        if answer.by_issn {
            // Those that do not answer would only say the same.
            answer.failed = false;
            break;
        }
    }

    let name = quotable(wanted.name);
    if answer.found.is_empty() && !plain(&name).is_empty() {
        let mut entries = Vec::new();
        for (library, url) in &libraries {
            // Those of other countries only when this one does not know it.
            let is_first = library.id == ZDB.id || Some(library.language) == wanted.language;
            if wanted.language.is_some() && !is_first && !entries.is_empty() {
                continue;
            }
            let mut query = queries(library).1.replace("{}", &name);
            if let Some(code) = wanted.language.and_then(languages::find) {
                query += " and ";
                query += &library.spoken.replace("{}", code.bibliographic());
            }
            match ask(library, url, query).await {
                Ok(found) => entries.extend(of_name(found, wanted)),
                Err(()) => answer.failed = true,
            }
        }
        entries.sort_by_key(rank);
        for entry in entries {
            add(&mut answer.found, entry.publication);
        }
        // One without an ISSN can be any of the others.
        if answer.found.iter().any(|p| p.issn.is_some()) {
            answer.found.retain(|p| p.issn.is_some());
        }
    }

    let wikidata = catalogues.iter().find_map(|catalogue| match catalogue {
        Catalogue::Wikidata { url } => Some(url),
        Catalogue::Library { .. } => None,
    });
    if let (Some(url), [only]) = (wikidata, &mut answer.found[..]) {
        if let (None, Some(issn)) = (only.frequency, &only.issn) {
            match frequency(pool, pace, url, issn).await {
                Ok(None) => {}
                Ok(found) => {
                    only.frequency = found;
                    only.sources.push((settings::WIKIDATA.to_string(), None));
                }
                // It is not worth waiting for.
                Err(failure) => tracing::warn!(?failure, "no answer from Wikidata"),
            }
        }
    }
    answer
}

/// Adds a publication, unless it is one of those that are known: they are then completed.
fn add(all: &mut Vec<Publication>, new: Publication) {
    let issns =
        |p: &Publication| -> Vec<String> { p.issn.iter().chain(&p.others).cloned().collect() };
    let own = issns(&new);
    let known = all.iter_mut().find(|known| {
        let theirs = issns(known);
        theirs.iter().any(|issn| own.contains(issn)) || theirs.is_empty() && own.is_empty()
    });
    let Some(known) = known else {
        return all.push(new);
    };
    if known.issn.is_none() {
        known.issn = own.first().cloned();
    }
    for issn in own {
        if known.issn.as_ref() != Some(&issn) && !known.others.contains(&issn) {
            known.others.push(issn);
        }
    }
    known.publisher = known.publisher.take().or(new.publisher);
    known.language = known.language.or(new.language);
    known.frequency = known.frequency.or(new.frequency);
    known.kind = known.kind.or(new.kind);
    for source in new.sources {
        if !known.sources.iter().any(|(id, _)| *id == source.0) {
            known.sources.push(source);
        }
    }
}

/// A search by ISSN also finds the supplements and the website of a publication.
fn of_issn(entries: Vec<Entry>, issn: &str) -> Option<Publication> {
    let own = |entry: &Entry| entry.publication.issn.as_deref() == Some(issn);
    let main = entries
        .iter()
        .find(|entry| own(entry))
        .filter(|entry| entry.is_website);
    let main = main.map(|website| website.publication.others.clone());
    let main = main.unwrap_or_default();
    let is_main = |entry: &Entry| {
        let own = entry.publication.issn.as_ref();
        own.is_some_and(|own| main.contains(own)) && !entry.is_website
    };
    let place = entries
        .iter()
        .position(is_main)
        .or_else(|| entries.iter().position(own))?;
    entries
        .into_iter()
        .nth(place)
        .map(|entry| entry.publication)
}

/// Those that have this name, and came out at that time.
fn of_name(entries: Vec<Entry>, wanted: &Wanted) -> Vec<Entry> {
    let is_it = |entry: &Entry| {
        let language = entry.publication.language;
        let is_open = match wanted.year {
            Some(year) => {
                entry.from.is_none_or(|from| from <= year) && entry.to.is_none_or(|to| year <= to)
            }
            None => true,
        };
        is_open
            && !entry.is_part
            && !entry.publication.is_collection
            && !entry.is_website
            && language.zip(wanted.language).is_none_or(|(a, b)| a == b)
            && names::alike(names::Field::Series, &entry.publication.name, wanted.name)
    };
    let mut entries: Vec<Entry> = entries.into_iter().filter(is_it).collect();
    let is_same = |entry: &Entry| plain(&entry.publication.name) == plain(wanted.name);
    if entries.iter().any(is_same) {
        entries.retain(is_same);
    }
    entries.sort_by_key(rank);
    entries
}

/// The one on paper comes first, and what says more.
fn rank(entry: &Entry) -> (bool, bool) {
    (entry.is_online, entry.publication.frequency.is_none())
}

fn read_answer(library: &Library, answer: &str) -> Result<Vec<Entry>, Failure> {
    sru::read_records(answer, |record| Entry::read(library, record))
}

impl Entry {
    fn read(library: &Library, record: Node) -> Option<Self> {
        let marc = Marc::read(record);
        let level = marc.leader.chars().nth(7)?;
        // What comes out in parts, or is updated without end.
        if !matches!(level, 's' | 'i') {
            return None;
        }
        let mut entry = match library.format {
            Format::Unimarc => Self::from_unimarc(&marc),
            Format::Marc21 => Self::from_marc21(&marc),
        };
        entry.is_website = level == 'i';
        let own = entry.publication.issn.clone();
        let others = &mut entry.publication.others;
        others.retain(|other| Some(other) != own.as_ref());
        let mut seen = HashSet::new();
        others.retain(|other| seen.insert(other.clone()));
        others.truncate(MAX_RECORDS);
        if plain(&entry.publication.name).is_empty() {
            return None;
        }
        if entry.publication.frequency == Some(Frequency::Daily) {
            entry.publication.kind.get_or_insert(Kind::Newspaper);
        }
        let page = marc.page(library);
        entry.publication.sources = vec![(library.id.to_string(), page)];
        Some(entry)
    }

    fn from_unimarc(marc: &Marc) -> Self {
        let all = |tag: &'static str| marc.fields.iter().filter(move |field| field.tag == tag);
        let first = |tag: &'static str| all(tag).next();
        let mut entry = Self::default();
        let publication = &mut entry.publication;
        if let Some(title) = first("200") {
            publication.name = bare(title.get("a").unwrap_or_default());
            entry.is_part = title.get("h").is_some() || title.get("i").is_some();
            let form = title.get("b").map(plain).unwrap_or_default();
            entry.is_online = form.contains("electronique");
        }
        // That of a supplement leads to the publication that it comes with.
        entry.is_part |= first("422").is_some();
        for field in all("011") {
            set_issn(publication, field.get("a"));
            publication.others.extend(field.get("f").and_then(issn));
        }
        // The latest one is the last.
        let mut publishers = all("210")
            .chain(all("214"))
            .filter_map(|field| field.get("c"));
        publication.publisher = publishers.next_back().and_then(publisher_name);
        publication.language = spoken(first("101"));
        let dates = first("100")
            .and_then(|field| field.get("a"))
            .unwrap_or_default();
        entry.from = dates.get(9..13).and_then(year);
        entry.to = dates.get(13..17).and_then(year);
        let coded = first("110")
            .and_then(|field| field.get("a"))
            .unwrap_or_default();
        publication.is_collection = coded.starts_with('b');
        publication.kind = match coded.chars().next() {
            Some('c') => Some(Kind::Newspaper),
            Some('a') => Some(Kind::Magazine),
            _ => None,
        };
        publication.frequency = match coded.chars().nth(1) {
            Some('a') => Some(Frequency::Daily),
            Some('c') => Some(Frequency::Weekly),
            Some('f') => Some(Frequency::Monthly),
            Some('b' | 'd' | 'e' | 'g'..='t') => Some(Frequency::Other),
            _ => first("326").and_then(|field| said(field.get("a")?)),
        };
        entry
    }

    fn from_marc21(marc: &Marc) -> Self {
        let all = |tag: &'static str| marc.fields.iter().filter(move |field| field.tag == tag);
        let first = |tag: &'static str| all(tag).next();
        let mut entry = Self::default();
        let publication = &mut entry.publication;
        if let Some(title) = first("245") {
            publication.name = bare(title.get("a").unwrap_or_default());
            entry.is_part = title.get("n").is_some() || title.get("p").is_some();
        }
        entry.is_part |= first("772").is_some();
        for field in all("022") {
            set_issn(publication, field.get("a"));
            publication.others.extend(field.get("l").and_then(issn));
        }
        for field in all("776") {
            publication.others.extend(field.all("x").filter_map(issn));
        }
        let imprints = all("264").filter(|f| f.indicator == "1").chain(all("260"));
        let mut imprints: Vec<_> = imprints.filter(|f| f.get("b").is_some()).collect();
        // The one of today is marked, or else it is the last one.
        imprints.sort_by_key(|field| field.first_indicator == "3");
        let publisher = imprints.last().and_then(|field| field.get("b"));
        publication.publisher = publisher.and_then(publisher_name);
        let coded = marc.control("008").unwrap_or_default();
        let language = coded.get(35..38).and_then(languages::code);
        publication.language = spoken(first("041")).or(language);
        entry.from = coded.get(7..11).and_then(year);
        entry.to = coded.get(11..15).and_then(year);
        entry.is_online = matches!(coded.chars().nth(23), Some('o' | 's'));
        publication.is_collection = coded.chars().nth(21) == Some('m');
        publication.kind = match coded.chars().nth(21) {
            // German libraries also say it of weekly magazines.
            Some('n') if coded.chars().nth(18) == Some('d') => Some(Kind::Newspaper),
            Some('p') => Some(Kind::Magazine),
            _ => None,
        };
        publication.frequency = match coded.chars().nth(18) {
            Some('d') => Some(Frequency::Daily),
            Some('w') => Some(Frequency::Weekly),
            Some('m') => Some(Frequency::Monthly),
            Some('a'..='c' | 'e'..='j' | 'q' | 's' | 't') => Some(Frequency::Other),
            _ => first("310").and_then(|field| said(field.get("a")?)),
        };
        entry
    }
}

/// Without the brackets of what librarians added.
fn bare(name: &str) -> String {
    clean(name.trim_matches(['[', ']', ' ']))
}

fn set_issn(publication: &mut Publication, text: Option<&str>) {
    let Some(issn) = text.and_then(issn) else {
        return;
    };
    match publication.issn {
        None => publication.issn = Some(issn),
        Some(_) => publication.others.push(issn),
    }
}

fn year(text: &str) -> Option<i64> {
    // "9999" is for those that still come out, and "19uu" for what nobody knows.
    text.parse().ok().filter(|year| (1600..2200).contains(year))
}

/// How often, as librarians write it.
fn said(text: &str) -> Option<Frequency> {
    let text = plain(text);
    let starts = |words: &[&str]| words.iter().any(|word| text.starts_with(word));
    if starts(&["quotidien", "diari", "taglich", "daily"]) {
        Some(Frequency::Daily)
    } else if starts(&["hebd", "semanal", "wochentlich", "weekly"]) {
        Some(Frequency::Weekly)
    } else if starts(&["mens", "monatlich", "monthly"]) {
        Some(Frequency::Monthly)
    } else {
        let others = ["bi", "tri", "sem", "ann", "anual", "quarterly", "irr"];
        starts(&others).then_some(Frequency::Other)
    }
}

// ----- Wikidata ---------------------------------------------------------

/// How often a publication comes out. Its statements are read, never its texts.
async fn frequency(
    pool: &PgPool,
    pace: &Pace,
    url: &str,
    issn: &str,
) -> Result<Option<Frequency>, Failure> {
    let ask = |parameters: Vec<(&'static str, String)>| async move {
        let address = Url::parse_with_params(url, parameters)
            .map_err(|e| Failure::Other(format!("address of Wikidata: {e}")))?;
        let request = Request {
            source: settings::WIKIDATA,
            address: address.as_str(),
            timeout: Duration::from_secs(20),
            gate: None,
        };
        let read = |answer: &str| {
            let answer: Value =
                serde_json::from_str(answer).map_err(|e| Failure::Other(e.to_string()))?;
            let is_empty = answer["query"]["search"] == json!([]);
            Ok((answer, is_empty))
        };
        request.get(pool, pace, read).await
    };
    let found = ask(vec![
        ("action", "query".to_string()),
        ("list", "search".to_string()),
        ("srsearch", format!("haswbstatement:P236={issn}")),
        ("srlimit", "5".to_string()),
        ("format", "json".to_string()),
    ])
    .await?;
    let titles = found["query"]["search"].as_array().into_iter().flatten();
    let is_item = |id: &&str| {
        let number = id.strip_prefix('Q').unwrap_or_default();
        (1..=12).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit())
    };
    let ids: Vec<&str> = titles
        .filter_map(|t| t["title"].as_str())
        .filter(is_item)
        .collect();
    if ids.is_empty() {
        return Ok(None);
    }
    let items = ask(vec![
        ("action", "wbgetentities".to_string()),
        ("ids", ids.join("|")),
        ("props", "claims".to_string()),
        ("format", "json".to_string()),
    ])
    .await?;
    let mut all = ids
        .iter()
        .filter_map(|id| interval(&items["entities"][id]["claims"]["P2896"]));
    let first = all.next();
    // The website can come out more often.
    Ok(first.filter(|first| all.all(|other| other == *first)))
}

/// From the statements about the interval between two issues.
fn interval(statements: &Value) -> Option<Frequency> {
    let of_rank = |rank: &'static str| {
        let all = statements.as_array().into_iter().flatten();
        all.filter(move |s| s["rank"] == rank).filter_map(|s| {
            let value = &s["mainsnak"]["datavalue"]["value"];
            let amount: f64 = value["amount"]
                .as_str()?
                .trim_start_matches('+')
                .parse()
                .ok()?;
            let unit = value["unit"].as_str()?.rsplit('/').next()?;
            let (daily, weekly, monthly) =
                (Frequency::Daily, Frequency::Weekly, Frequency::Monthly);
            Some(match (unit, amount) {
                ("Q573", 1.0) => daily,
                ("Q573", 7.0) | ("Q23387", 1.0) => weekly,
                ("Q5151", 1.0) => monthly,
                ("Q573" | "Q23387" | "Q5151" | "Q577", _) => Frequency::Other,
                _ => return None,
            })
        })
    };
    let mut all = of_rank("preferred").chain(of_rank("normal"));
    let first = all.next()?;
    let is_preferred = of_rank("preferred").count() == 1;
    (is_preferred || all.all(|other| other == first)).then_some(first)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Recorded answers, less what is only for librarians, by catalogue.
    pub const SAMPLES: [(&str, &str); 4] = [
        ("bnf", include_str!("samples/periodicals_bnf.xml")),
        ("zdb", include_str!("samples/periodicals_zdb.xml")),
        ("bne", include_str!("samples/periodicals_bne.xml")),
        ("wikidata", include_str!("samples/wikidata.json")),
    ];

    fn sample(id: &str) -> Vec<Entry> {
        let library = sru::LIBRARIES.iter().chain([&ZDB]).find(|l| l.id == id);
        let (_, text) = SAMPLES.iter().find(|(name, _)| *name == id).unwrap();
        read_answer(library.unwrap(), text).unwrap()
    }

    fn named<'a>(name: &'a str, year: Option<i64>) -> Wanted<'a> {
        Wanted {
            issns: &[],
            name,
            language: None,
            year,
        }
    }

    #[test]
    fn publications_are_found_by_issn() {
        for (id, issn, name, publisher, language, frequency, kind) in [
            (
                "bnf",
                "0395-2037",
                "Le Monde",
                "Société éditrice du Monde",
                "fra",
                Some(Frequency::Daily),
                Some(Kind::Newspaper),
            ),
            (
                "bnf",
                "0014-5270",
                "L'Express",
                "",
                "fra",
                Some(Frequency::Weekly),
                None,
            ),
            (
                "zdb",
                "0038-7452",
                "Der Spiegel",
                "Spiegel-Verlag Rudolf Augstein",
                "deu",
                Some(Frequency::Weekly),
                None,
            ),
            (
                "bne",
                "1134-6582",
                "El País",
                "Ediciones EL PAIS, S.L.",
                "spa",
                Some(Frequency::Daily),
                Some(Kind::Newspaper),
            ),
        ] {
            let found = of_issn(sample(id), issn).unwrap();
            assert_eq!(found.name, name);
            assert_eq!(found.issn.as_deref(), Some(issn), "{name}");
            if !publisher.is_empty() {
                assert_eq!(found.publisher.as_deref(), Some(publisher), "{name}");
            }
            assert_eq!(found.language, Some(language), "{name}");
            assert_eq!(found.frequency, frequency, "{name}");
            assert_eq!(found.kind, kind, "{name}");
            let (source, page) = &found.sources[0];
            assert_eq!(source, id);
            assert!(page.as_ref().unwrap().starts_with("https://"), "{name}");
        }
        assert_eq!(of_issn(sample("bnf"), "1111-1119"), None);
        // The website leads to the newspaper.
        assert_eq!(of_issn(sample("bne"), "1576-3757").unwrap().name, "El País");
    }

    #[test]
    fn publications_with_the_same_name_are_told_apart() {
        let all = |id, name, year| {
            let mut all = Vec::new();
            for entry in of_name(sample(id), &named(name, year)) {
                add(&mut all, entry.publication);
            }
            all.into_iter().filter_map(|p| p.issn).collect::<Vec<_>>()
        };
        // Neither the supplements, nor the special issues, nor the website.
        let express = all("bnf", "L'Express", Some(2026));
        assert!(express.contains(&"0014-5270".to_string()), "{express:?}");
        for other in ["1760-4192", "2271-0795", "2430-7890", "0753-1281"] {
            assert!(
                !express.contains(&other.to_string()),
                "{other}: {express:?}"
            );
        }
        assert_eq!(all("zdb", "Der Spiegel", Some(2026)), ["0038-7452"]);
        assert_eq!(all("zdb", "Spiegel", Some(2026)), ["0038-7452"]);
        assert!(!all("bne", "El País", Some(2026)).contains(&"2487-6291".to_string()));
        assert!(all("bnf", "Le Mondial", None).is_empty());
    }

    #[test]
    fn wikidata_tells_how_often() {
        let (_, text) = SAMPLES[3];
        let items: Value = serde_json::from_str(text).unwrap();
        let claims = &items["entities"]["Q131478"]["claims"]["P2896"];
        assert_eq!(interval(claims), Some(Frequency::Weekly));
        let said = |all: &[(&str, &str, &str)]| {
            let all = all.iter().map(|(rank, amount, unit)| {
                json!({ "rank": rank, "mainsnak": { "datavalue": { "value": {
                    "amount": amount, "unit": format!("http://www.wikidata.org/entity/{unit}") } } } })
            });
            interval(&Value::Array(all.collect()))
        };
        assert_eq!(said(&[("normal", "+1", "Q573")]), Some(Frequency::Daily));
        assert_eq!(said(&[("normal", "+3", "Q5151")]), Some(Frequency::Other));
        assert_eq!(said(&[("normal", "+1", "Q1")]), None);
        assert_eq!(
            said(&[("normal", "+1", "Q573"), ("normal", "+1", "Q23387")]),
            None
        );
        let changed = [("normal", "+1", "Q23387"), ("preferred", "+1", "Q5151")];
        assert_eq!(said(&changed), Some(Frequency::Monthly));
        assert_eq!(said(&[]), None);
    }
}
