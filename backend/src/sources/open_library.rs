//! Open Library, by the Internet Archive.
//!
//! It asks applications to identify themselves, to send one request per second
//! at most, and to keep the answers. See <https://openlibrary.org/developers/api>.

use reqwest::Url;
use serde_json::Value;

use super::*;
use crate::languages;

pub const URL: &str = "https://openlibrary.org";
const COVERS_URL: &str = "https://covers.openlibrary.org";

const FIELDS: &str = "key,title,author_name,subject,cover_i,series_name,series_position,\
    editions,editions.key,editions.title,editions.publisher,editions.publish_date,\
    editions.language,editions.isbn,editions.cover_i";
const MAX_TAGS: usize = 8;

pub async fn find(url: &str, lookup: &Lookup<'_>) -> Result<Option<Found>, Failure> {
    let record = lookup.record;
    if let Some(isbn) = record.isbn.as_deref().and_then(valid_isbn) {
        let answer = search(url, lookup, &[("isbn", &isbn)]).await?;
        if let Some(work) = answer["docs"].get(0) {
            let work = of_edition(work, &isbn);
            return found(url, lookup, &work, true).await.map(Some);
        }
    }

    let mut query = vec![("title", main_title(&record.title))];
    query.extend(author(record).map(|author| ("author", author)));
    let language = record.languages.first().and_then(|code| own_code(code));
    query.extend(language.map(|code| ("language", code)));
    let answer = search(url, lookup, &query).await?;
    let works = answer["docs"].as_array().into_iter().flatten();
    let work = works.into_iter().find(|work| {
        let titles = [&work["editions"]["docs"][0]["title"], &work["title"]];
        let mut titles = titles.into_iter().filter_map(Value::as_str);
        titles.any(|title| same_title(title, &record.title))
    });
    match work {
        Some(work) => found(url, lookup, work, false).await.map(Some),
        None => Ok(None),
    }
}

/// The same work, without what its edition says when that is another one than that of this ISBN.
fn of_edition(work: &Value, isbn: &str) -> Value {
    let mut work = work.clone();
    let isbns = || texts(&work["editions"]["docs"][0]["isbn"]).filter_map(isbn13);
    if isbns().next().is_some() && !isbns().any(|own| Some(own) == isbn13(isbn)) {
        work["editions"] = Value::Null;
    }
    work
}

fn own_code(code: &str) -> Option<&'static str> {
    languages::find(code).map(|language| language.bibliographic())
}

const WORK_FIELDS: &str = "key,title,author_name,subject,cover_i,ratings_average,ratings_count,\
    series_name,series_position,isbn,editions,editions.key,editions.title,editions.isbn,\
    editions.cover_i";
/// Works looked at for each question.
const MAX_WORKS: &str = "20";

fn address(url: &str, question: &Question) -> Result<Url, Failure> {
    let (field, name) = match &question.topic {
        Topic::Author(name) => ("author", name),
        Topic::Subject(name) => ("subject", name),
    };
    // Whatever it holds, the name stays between the quotes.
    let name: String = name
        .chars()
        .filter(|c| !matches!(c, '"' | '\\') && !c.is_control())
        .take(100)
        .collect();
    let mut query = format!("{field}:\"{}\"", name.trim());
    if let Some(code) = question.language.as_deref().and_then(own_code) {
        query.push_str(&format!(" language:{code}"));
    }
    let mut address = Url::parse(&format!("{url}/search.json"))
        .map_err(|e| Failure::Other(format!("address of Open Library: {e}")))?;
    address
        .query_pairs_mut()
        .append_pair("q", &query)
        .append_pair("sort", "rating")
        .append_pair("limit", MAX_WORKS)
        .append_pair("fields", WORK_FIELDS);
    Ok(address)
}

pub async fn ask(
    url: &str,
    pool: &PgPool,
    pace: &Pace,
    question: &Question,
) -> Result<(), Failure> {
    let address = address(url, question)?;
    get(pool, pace, address.as_str()).await.map(drop)
}

pub async fn answered(
    url: &str,
    pool: &PgPool,
    question: &Question,
) -> sqlx::Result<Option<Vec<Work>>> {
    let Ok(address) = address(url, question) else {
        return Ok(None);
    };
    let answer = request(address.as_str()).kept(pool).await?;
    let answer = answer.and_then(|answer| parse(answer.as_bytes()).ok());
    Ok(answer.map(|answer| {
        let works = answer["docs"].as_array().into_iter().flatten();
        works.filter_map(|work| read_work(url, work)).collect()
    }))
}

fn read_work(url: &str, work: &Value) -> Option<Work> {
    let edition = &work["editions"]["docs"][0];
    let first = |list: &Value| texts(list).next().map(str::to_string);
    let text = |value: &Value| value.as_str().map(|text| text.trim().to_string());
    let key = work["key"].as_str()?;
    let id = key.strip_prefix("/works/").filter(|id| is_id(id))?;
    let original_title = text(&work["title"]).filter(|title| !title.is_empty());
    let title = text(&edition["title"]).filter(|title| !title.is_empty());
    let isbns = texts(&work["isbn"]).chain(texts(&edition["isbn"]));
    let cover = edition["cover_i"].as_u64().or(work["cover_i"].as_u64());
    let page = edition["key"].as_str().unwrap_or(key);
    Some(Work {
        id: id.to_string(),
        title: title.or(original_title.clone())?,
        original_title,
        authors: texts(&work["author_name"]).map(str::to_string).collect(),
        subjects: tags(texts(&work["subject"])),
        series: first(&work["series_name"]),
        position: first(&work["series_position"]),
        isbns: isbns.filter_map(valid_isbn).collect(),
        isbn: best_isbn(texts(&edition["isbn"])),
        cover: cover.map(|id| id.to_string()),
        url: link(&format!("{url}{page}")),
        rating: (
            work["ratings_average"].as_f64().unwrap_or(0.0),
            work["ratings_count"].as_f64().unwrap_or(0.0),
        ),
    })
}

pub fn is_id(id: &str) -> bool {
    (1..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

async fn search(url: &str, lookup: &Lookup<'_>, query: &[(&str, &str)]) -> Result<Value, Failure> {
    let mut address = Url::parse(&format!("{url}/search.json"))
        .map_err(|e| Failure::Other(format!("address of Open Library: {e}")))?;
    address
        .query_pairs_mut()
        .extend_pairs(query)
        .append_pair("limit", "5")
        .append_pair("fields", FIELDS);
    get(lookup.pool, lookup.pace, address.as_str()).await
}

fn request(url: &str) -> Request<'_> {
    Request {
        source: "open_library",
        address: url,
        timeout: Duration::from_secs(20),
        gate: None,
    }
}

/// Gets an answer, from those that were kept if possible.
async fn get(pool: &PgPool, pace: &Pace, url: &str) -> Result<Value, Failure> {
    let read = |answer: &str| {
        let value = parse(answer.as_bytes())?;
        let is_empty = value["numFound"] == 0;
        Ok((value, is_empty))
    };
    request(url).get(pool, pace, read).await
}

async fn found(
    url: &str,
    lookup: &Lookup<'_>,
    work: &Value,
    by_isbn: bool,
) -> Result<Found, Failure> {
    let edition = &work["editions"]["docs"][0];
    let first = |list: &Value| texts(list).next().map(str::to_string);
    let key = work["key"].as_str().unwrap_or_default();
    // The description is worth another request, but the rest is good without it.
    let summary = match key.strip_prefix("/works/") {
        Some(id) if is_id(id) => {
            match get(lookup.pool, lookup.pace, &format!("{url}{key}.json")).await {
                Ok(work) => description(&work["description"]),
                Err(reason) => {
                    tracing::warn!(?reason, "no description from Open Library");
                    None
                }
            }
        }
        _ => None,
    };
    let title = edition["title"].as_str().or(work["title"].as_str());
    let page = edition["key"].as_str().unwrap_or(key);
    let cover = edition["cover_i"].as_u64().or(work["cover_i"].as_u64());
    Ok(Found {
        matched: Some(Matched {
            by_isbn,
            title: title.unwrap_or_default().to_string(),
            authors: texts(&work["author_name"]).map(str::to_string).collect(),
            url: link(&format!("{url}{page}")),
        }),
        cover: cover.map(|id| format!("open_library/{id}")),
        cover_is_exact: by_isbn && edition["cover_i"].is_u64(),
        usage: Usage::default(),
        facts: Facts {
            summary,
            tags: tags(texts(&work["subject"])),
            series: first(&work["series_name"]),
            series_number: first(&work["series_position"]).and_then(|n| n.trim().parse().ok()),
            publisher: first(&edition["publisher"]),
            published: first(&edition["publish_date"]),
            language: first(&edition["language"]),
            isbn: best_isbn(texts(&edition["isbn"])),
            ..Facts::default()
        },
    })
}

/// A text, or an object with one, followed at times by sources and links.
fn description(value: &Value) -> Option<String> {
    let text = value.as_str().or(value["value"].as_str())?;
    let end = ["\n----", "\r\n----", "([source", "[source"];
    let end = end.iter().filter_map(|mark| text.find(mark)).min();
    let text = text[..end.unwrap_or(text.len())].trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Subjects that make good tags. Many are notes for librarians, or prizes.
fn tags<'a>(subjects: impl Iterator<Item = &'a str>) -> Vec<String> {
    const NOTES: [&str; 6] = [
        "translations",
        "language materials",
        "reviewed",
        "bestseller",
        "winner",
        "reading level",
    ];
    subjects
        .filter(|subject| {
            let lower = subject.to_lowercase();
            subject.chars().count() <= 30
                && !subject.contains([':', '=', '_', '(', ',', '/'])
                && !subject.contains("--")
                && !NOTES.iter().any(|note| lower.contains(note))
        })
        .take(MAX_TAGS)
        .map(str::to_string)
        .collect()
}

pub async fn cover(url: &str, id: &str) -> Option<Vec<u8>> {
    if id.is_empty() || id.len() > 12 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Covers have a server of their own.
    let server = if url == URL { COVERS_URL } else { url };
    let address = format!("{server}/b/id/{id}-L.jpg?default=false");
    let response = CLIENT.send(CLIENT.get(address)).await.ok()?;
    let response = response.error_for_status().ok()?;
    read(response, MAX_COVER_BYTES).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_edition_says_nothing_of_this_one() {
        let work = |isbn: Value| {
            json!({ "title": "L'étranger", "author_name": ["Albert Camus"],
                "editions": { "docs": [{ "publisher": ["Gallimard"], "isbn": isbn }] } })
        };
        let publisher = |isbn: Value| {
            let work = of_edition(&work(isbn), "9782070360024");
            assert_eq!(work["title"], "L'étranger");
            work["editions"]["docs"][0]["publisher"][0] == "Gallimard"
        };
        assert!(publisher(json!(["9782070360024"])));
        // The same one, in its form of 10 digits, and nothing to compare.
        assert!(publisher(json!(["2070360024"])));
        assert!(publisher(json!([])));
        assert!(!publisher(json!(["9782072376429"])));
    }

    #[test]
    fn descriptions_end_before_their_sources() {
        let text = serde_json::json!({ "value": "A whale.\r\n\r\n([source][1])\r\n\r\n [1]: x" });
        assert_eq!(description(&text).unwrap(), "A whale.");
        let text = Value::from("A whale.\n----------\nAlso contained in: x");
        assert_eq!(description(&text).unwrap(), "A whale.");
        assert_eq!(description(&Value::Null), None);
    }

    #[test]
    fn notes_for_librarians_are_not_tags() {
        let subjects = [
            "series:Harry_Potter",
            "Fantasy fiction",
            "Nestlé Smarties Book Prize winner",
            "Dune (Imaginary place)",
            "Reading Level-Grade 7",
            "Whales",
        ];
        assert_eq!(tags(subjects.into_iter()), ["Fantasy fiction", "Whales"]);
    }
}
