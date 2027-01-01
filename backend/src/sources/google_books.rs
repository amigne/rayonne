//! Google Books. It needs a key.
//!
//! The terms of Google forbid permanent copies of its content, and keeping the
//! answers. So these are asked for each time, and only facts are proposed:
//! neither descriptions nor covers. See docs/metadata.md.

use std::sync::LazyLock;

use reqwest::redirect::Policy;
use reqwest::{Client, ClientBuilder, StatusCode};
use serde_json::Value;

use super::*;
use crate::languages;

pub const URL: &str = "https://www.googleapis.com";

/// The key only goes to the server of this address: a redirection is an error.
static OF_GOOGLE: LazyLock<Client> = LazyLock::new(|| client(outside::only_public(builder())));
/// The administrator can give the address of another server, even of the local network.
static OF_ADMIN: LazyLock<Client> = LazyLock::new(|| client(builder()));

fn client(builder: ClientBuilder) -> Client {
    builder
        .redirect(Policy::none())
        .build()
        .expect("HTTP client")
}

pub async fn find(url: &str, key: &str, lookup: &Lookup<'_>) -> Result<Option<Found>, Failure> {
    let record = lookup.record;
    if let Some(isbn) = record.isbn.as_deref().and_then(valid_isbn) {
        let answer = search(url, key, &format!("isbn:{isbn}"), None).await?;
        // It also answers with books that are only similar.
        let found = volumes(&answer).find(|volume| isbns(volume).any(|i| i == isbn));
        if let Some(volume) = found {
            return Ok(Some(read_volume(volume, true)));
        }
    }

    let quoted = |text: &str| format!("\"{}\"", text.replace('"', " "));
    let mut query = format!("intitle:{}", quoted(main_title(&record.title)));
    if let Some(author) = author(record) {
        query += &format!(" inauthor:{}", quoted(author));
    }
    let language = record
        .languages
        .first()
        .and_then(|code| languages::find(code));
    let short = language.and_then(|language| language.short());
    let answer = search(url, key, &query, short).await?;
    let found = volumes(&answer).find(|volume| {
        let title = volume["title"].as_str().unwrap_or_default();
        same_title(title, &record.title)
    });
    Ok(found.map(|volume| read_volume(volume, false)))
}

async fn search(
    url: &str,
    key: &str,
    query: &str,
    language: Option<&str>,
) -> Result<Value, Failure> {
    let mut parameters = vec![("q", query), ("maxResults", "10"), ("printType", "books")];
    parameters.extend(language.map(|code| ("langRestrict", code)));
    let client = if url == URL { &OF_GOOGLE } else { &OF_ADMIN };
    let response = client
        .get(format!("{url}/books/v1/volumes"))
        // Not in the address, which can end up in logs.
        .header("x-goog-api-key", key)
        .query(&parameters)
        .send()
        .await?;
    let status = response.status();
    let answer = read(response, MAX_ANSWER_BYTES).await?;
    if !status.is_success() {
        let reason = String::from_utf8_lossy(&answer);
        let reason = format!("{status}: {}", reason.chars().take(500).collect::<String>());
        return Err(match status {
            StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                Failure::Key(reason)
            }
            _ if is_busy(status) => Failure::Busy(reason),
            _ => Failure::Other(reason),
        });
    }
    parse(&answer)
}

fn volumes(answer: &Value) -> impl Iterator<Item = &Value> {
    let items = answer["items"].as_array().into_iter().flatten();
    items.map(|item| &item["volumeInfo"])
}

fn isbns(volume: &Value) -> impl Iterator<Item = &str> {
    let identifiers = volume["industryIdentifiers"].as_array();
    identifiers
        .into_iter()
        .flatten()
        .filter_map(|identifier| identifier["identifier"].as_str())
}

fn read_volume(volume: &Value, by_isbn: bool) -> Found {
    let text = |name: &str| volume[name].as_str().map(str::to_string);
    let page = volume["infoLink"].as_str();
    // "Fiction / Science Fiction / General" in some answers.
    let categories = texts(&volume["categories"]).flat_map(|c| c.split(" / "));
    Found {
        matched: Some(Matched {
            by_isbn,
            title: text("title").unwrap_or_default(),
            authors: texts(&volume["authors"]).map(str::to_string).collect(),
            url: page.and_then(link),
        }),
        cover: None,
        cover_is_exact: false,
        usage: Usage::default(),
        facts: Facts {
            tags: categories
                .filter(|category| *category != "General")
                .map(str::to_string)
                .collect(),
            publisher: text("publisher"),
            published: text("publishedDate"),
            language: text("language"),
            isbn: best_isbn(isbns(volume)),
            ..Facts::default()
        },
    }
}
