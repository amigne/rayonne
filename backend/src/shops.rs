//! Where to find a book that no library has. A shop is only an address with
//! blanks, so the global administrator can add any, and the rest of Rayonne does
//! not know them. Nothing is sent to a shop until someone follows its link.

use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::settings::{self, Settings};

const MAX_SHOPS: usize = 20;
const BLANKS: [&str; 4] = ["{query}", "{title}", "{author}", "{isbn}"];

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Shop {
    pub name: String,
    /// Address of a search, where these are replaced: `{query}` (title and
    /// author), `{title}`, `{author}` and `{isbn}`.
    pub url: String,
    pub enabled: bool,
}

#[derive(Serialize)]
pub struct Offer {
    name: String,
    url: String,
}

fn defaults() -> Vec<Shop> {
    let shop = |name: &str, url: &str| Shop {
        name: name.to_string(),
        url: url.to_string(),
        enabled: true,
    };
    vec![
        shop("Kobo", "https://www.kobo.com/search?query={query}"),
        shop("Amazon", "https://www.amazon.com/s?k={query}"),
    ]
}

pub async fn all(s: &Settings) -> Result<Vec<Shop>, AppError> {
    let Some(shops) = s.get_text(settings::SHOPS).await? else {
        return Ok(defaults());
    };
    serde_json::from_str(&shops).map_err(|e| AppError::Internal(format!("shops: {e}")))
}

pub async fn set(s: &Settings, mut shops: Vec<Shop>) -> Result<(), AppError> {
    if shops.len() > MAX_SHOPS {
        return Err(AppError::RejectedWith(
            "too_many_shops",
            format!("{MAX_SHOPS} shops at most"),
            serde_json::json!({ "max": MAX_SHOPS }),
        ));
    }
    for shop in &mut shops {
        shop.name = shop.name.trim().to_string();
        shop.url = shop.url.trim().to_string();
        if !shop.is_valid() {
            return Err(AppError::Rejected(
                "shop_invalid",
                format!("not the address of a search: {}", shop.name),
            ));
        }
    }
    let shops = serde_json::to_string(&shops).map_err(|e| AppError::Internal(e.to_string()))?;
    s.set_text(settings::SHOPS, Some(&shops)).await
}

impl Shop {
    fn is_valid(&self) -> bool {
        let blank = |text: &str| BLANKS.iter().any(|blank| text.contains(blank));
        // Books must not choose the server, only what is searched there.
        let server = |url: reqwest::Url| {
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
        };
        let start = self.url.split_once("://").map(|(_, rest)| rest);
        let host = start.and_then(|rest| rest.split(['/', '?', '#']).next());
        (1..=40).contains(&self.name.chars().count())
            && self.url.len() <= 500
            && blank(&self.url)
            && host.is_some_and(|host| !host.contains(['{', '}']))
            && reqwest::Url::parse(&self.url).is_ok_and(server)
    }

    /// The page of a book, if enough is known of it.
    pub fn offer(&self, title: &str, author: Option<&str>, isbn: Option<&str>) -> Option<Offer> {
        if !self.enabled || (self.url.contains("{isbn}") && isbn.is_none()) {
            return None;
        }
        let author = author.unwrap_or_default();
        let query = format!("{title} {author}");
        let values = [query.trim(), title, author, isbn.unwrap_or_default()];
        // One pass, so that a title that looks like a blank stays as it is.
        let mut url = String::new();
        let mut rest = self.url.as_str();
        while let Some(start) = rest.find('{') {
            url.push_str(&rest[..start]);
            rest = &rest[start..];
            match BLANKS.iter().position(|blank| rest.starts_with(blank)) {
                Some(i) => {
                    encode(values[i], &mut url);
                    rest = &rest[BLANKS[i].len()..];
                }
                None => {
                    url.push('{');
                    rest = &rest[1..];
                }
            }
        }
        url.push_str(rest);
        Some(Offer {
            name: self.name.clone(),
            url,
        })
    }
}

fn encode(text: &str, url: &mut String) {
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                url.push(byte as char)
            }
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shop(url: &str) -> Shop {
        Shop {
            name: "Shop".to_string(),
            url: url.to_string(),
            enabled: true,
        }
    }

    #[test]
    fn addresses_are_filled_in_safely() {
        let url = |template: &str, title: &str, isbn| {
            let offer = shop(template).offer(title, Some("Zoé & Co"), isbn);
            offer.map(|offer| offer.url)
        };
        assert_eq!(
            url("https://x.org/s?q={query}&a=1", "Été {isbn}?", None).unwrap(),
            "https://x.org/s?q=%C3%89t%C3%A9%20%7Bisbn%7D%3F%20Zo%C3%A9%20%26%20Co&a=1"
        );
        let by_isbn = "https://x.org/{isbn}/{title}/{x}";
        assert_eq!(url(by_isbn, "../a", None), None);
        assert_eq!(
            url(by_isbn, "../a", Some("123")).unwrap(),
            "https://x.org/123/..%2Fa/{x}"
        );
        let mut off = shop("https://x.org/{title}");
        off.enabled = false;
        assert!(off.offer("A", None, None).is_none());
    }

    #[test]
    fn shops_are_searches_on_the_web() {
        assert!(defaults().iter().all(Shop::is_valid));
        for url in [
            "https://x.org/",
            "javascript:alert('{title}')",
            "javascript://x.org/%0Aalert({title})",
            "https://{title}.org/",
            "https://x.org{title}/",
            "https://me:pw@x.org/{title}",
            "x.org/{title}",
        ] {
            assert!(!shop(url).is_valid(), "{url}");
        }
    }
}
