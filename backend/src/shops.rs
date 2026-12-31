//! Where to find a book: links to the sites of bookshops. A shop is only an address
//! with blanks, so the global administrator can add any, and the rest of Rayonne does
//! not know them. Nothing is sent to a shop until someone follows its link.
//!
//! The sites of Amazon have a page for each book, with an identifier that Calibre keeps.

use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::languages;
use crate::settings::{self, Settings};
use crate::sources::valid_isbn;

const MAX_SHOPS: usize = 20;
const MAX_LANGUAGES: usize = 20;
const BLANKS: [&str; 4] = ["{query}", "{title}", "{author}", "{isbn}"];

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Shop {
    pub name: String,
    /// Address of a search, where these are replaced: `{query}` (title and
    /// author), `{title}`, `{author}` and `{isbn}`.
    pub url: String,
    pub enabled: bool,
    /// It goes first for the books in these languages. When nothing says it, those of the
    /// site are known.
    #[serde(default)]
    pub languages: Option<Vec<String>>,
}

#[derive(Serialize)]
pub struct Offer {
    name: String,
    url: String,
}

/// What a link to a book can be made of.
pub struct Wanted<'a> {
    pub title: &'a str,
    pub author: Option<&'a str>,
    pub isbn: Option<&'a str>,
    /// Their types and their values.
    pub identifiers: &'a [(String, String)],
    /// Codes, the main one first.
    pub languages: &'a [String],
}

/// The sites of Amazon that can be added without typing their address, and their languages.
const AMAZON: [(&str, &[&str]); 9] = [
    ("fr", &["fra"]),
    ("de", &["deu"]),
    ("com", &["eng"]),
    ("co.uk", &["eng"]),
    ("es", &["spa"]),
    ("it", &["ita"]),
    ("nl", &["nld"]),
    ("com.be", &["nld", "fra"]),
    ("ca", &["eng", "fra"]),
];

/// Those that can be added without typing their address.
pub fn known() -> Vec<Shop> {
    let shop = |(site, languages): &(&str, &[&str])| Shop {
        name: format!("Amazon.{site}"),
        url: format!("https://www.amazon.{site}/s?k={{query}}"),
        enabled: true,
        languages: Some(languages.iter().map(|code| code.to_string()).collect()),
    };
    AMAZON.iter().map(shop).collect()
}

/// Until the administrator chooses.
fn defaults() -> Vec<Shop> {
    let kobo = Shop {
        name: "Kobo".to_string(),
        url: "https://www.kobo.com/search?query={query}".to_string(),
        enabled: true,
        languages: Some(Vec::new()),
    };
    // French, German and English.
    let amazon = known().into_iter().take(3);
    [kobo].into_iter().chain(amazon).collect()
}

pub async fn all(s: &Settings) -> Result<Vec<Shop>, AppError> {
    let Some(shops) = s.get_text(settings::SHOPS).await? else {
        return Ok(defaults());
    };
    let mut shops: Vec<Shop> =
        serde_json::from_str(&shops).map_err(|e| AppError::Internal(format!("shops: {e}")))?;
    for shop in &mut shops {
        shop.languages.get_or_insert_with(|| usual(&shop.url));
    }
    Ok(shops)
}

/// The languages of a site, if it is known.
fn usual(url: &str) -> Vec<String> {
    let site = amazon(url);
    let known = AMAZON
        .iter()
        .find(|(known, _)| site.as_deref() == Some(known));
    let codes = known.map_or(&[][..], |(_, codes)| codes);
    codes.iter().map(|code| code.to_string()).collect()
}

/// What follows `amazon.` in the name of the server, if this is a site of Amazon.
fn amazon(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    let host = url.host_str()?;
    let site = host.strip_prefix("www.").unwrap_or(host);
    site.strip_prefix("amazon.").map(str::to_string)
}

/// Links to a book, those to the sites in its language first.
pub fn offers(shops: &[Shop], book: &Wanted) -> Vec<Offer> {
    let place = |shop: &Shop| {
        let suits = |code| shop.languages.iter().flatten().any(|known| known == code);
        let place = book.languages.iter().position(suits);
        place.unwrap_or(usize::MAX)
    };
    let mut shops: Vec<&Shop> = shops.iter().collect();
    // The others keep the order of the administrator.
    shops.sort_by_key(|shop| place(shop));
    shops.iter().filter_map(|shop| shop.offer(book)).collect()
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
        if let Some(texts) = &shop.languages {
            let (codes, unknown) = languages::sort_out(texts);
            if let Some(language) = unknown.first() {
                return Err(AppError::RejectedWith(
                    "book_language_unknown",
                    "not a known language".to_string(),
                    serde_json::json!({ "language": language }),
                ));
            }
            shop.languages = Some(codes.into_iter().take(MAX_LANGUAGES).collect());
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

    /// The page of a book: its own one, or else a search for its ISBN, or else one for its
    /// title and its author.
    fn offer(&self, book: &Wanted) -> Option<Offer> {
        if !self.enabled {
            return None;
        }
        if let Some(url) = self.product(book.identifiers) {
            return Some(self.at(url));
        }
        let isbn = book.isbn.and_then(valid_isbn);
        let author = book.author.unwrap_or_default();
        let words = format!("{} {author}", book.title);
        let words = words.trim();
        let query = isbn.as_deref().unwrap_or(words);
        let isbn = match &isbn {
            Some(isbn) => isbn,
            None if !self.url.contains("{isbn}") => "",
            // Other blanks tell the book. Alone, this one can be what a site searches for, but
            // not a part of the address of a page.
            None if self.asks_only("{isbn}") => words,
            None => return None,
        };
        let values = [query, book.title, author, isbn];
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
        Some(self.at(url))
    }

    fn at(&self, url: String) -> Offer {
        let name = self.name.clone();
        Offer { name, url }
    }

    /// Whether this is the only blank, in the question that ends the address.
    fn asks_only(&self, blank: &str) -> bool {
        let others = BLANKS.iter().filter(|other| **other != blank);
        let question = self
            .url
            .split_once('?')
            .map_or("", |(_, question)| question);
        question.contains(blank) && !others.into_iter().any(|other| self.url.contains(other))
    }

    /// The page of a book on this site of Amazon, by the identifier that Calibre keeps:
    /// `amazon` for amazon.com, `amazon_fr`, `amazon_uk` and so on for the others.
    fn product(&self, identifiers: &[(String, String)]) -> Option<String> {
        let site = amazon(&self.url)?;
        let country = site.rsplit('.').next().filter(|name| *name != "com");
        let kinds = match country {
            Some(country) => vec![format!("amazon_{country}")],
            None => ["amazon", "asin", "mobi-asin"].map(str::to_string).to_vec(),
        };
        let value = |kind: &String| {
            let mut all = identifiers.iter();
            let (_, value) = all.find(|(other, _)| other.eq_ignore_ascii_case(kind))?;
            let value = value.trim();
            let is_one = value.len() == 10 && value.bytes().all(|c| c.is_ascii_alphanumeric());
            is_one.then(|| value.to_ascii_uppercase())
        };
        let id = kinds.iter().find_map(value)?;
        Some(format!("https://www.amazon.{site}/dp/{id}"))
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
            languages: None,
        }
    }

    const NOTHING: Wanted = Wanted {
        title: "Emma",
        author: None,
        isbn: None,
        identifiers: &[],
        languages: &[],
    };

    #[test]
    fn addresses_are_filled_in_safely() {
        let url = |template: &str, title: &str, isbn| {
            let author = Some("Zoé & Co");
            let book = Wanted {
                title,
                author,
                isbn,
                ..NOTHING
            };
            shop(template).offer(&book).map(|offer| offer.url)
        };
        assert_eq!(
            url("https://x.org/s?q={query}&a=1", "Été {isbn}?", None).unwrap(),
            "https://x.org/s?q=%C3%89t%C3%A9%20%7Bisbn%7D%3F%20Zo%C3%A9%20%26%20Co&a=1"
        );
        let by_isbn = "https://x.org/{isbn}/{title}/{x}";
        assert_eq!(url(by_isbn, "../a", None), None);
        assert_eq!(
            url(by_isbn, "../a", Some("978-2-07-036002-4")).unwrap(),
            "https://x.org/9782070360024/..%2Fa/{x}"
        );
        let mut off = shop("https://x.org/{title}");
        off.enabled = false;
        assert!(off.offer(&NOTHING).is_none());
    }

    #[test]
    fn the_most_precise_link_is_given() {
        let id = |kind: &str, value: &str| (kind.to_string(), value.to_string());
        let ids = [id("amazon", "b000000001"), id("amazon_de", "B00DEUTSCH")];
        let wrong = [id("amazon", "../../x?a"), id("amazon_uk", "B00")];
        let isbn = Some("9782070360024");
        let url = |template: &str, identifiers: &[(String, String)], isbn: Option<&str>| {
            let author = Some("Jane Austen");
            let book = Wanted {
                author,
                isbn,
                identifiers,
                ..NOTHING
            };
            shop(template).offer(&book).map(|offer| offer.url)
        };
        for (template, identifiers, isbn, expected) in [
            (
                "https://www.amazon.com/s?k={query}",
                &ids,
                isbn,
                "https://www.amazon.com/dp/B000000001",
            ),
            (
                "https://amazon.de/s?k={query}",
                &ids,
                None,
                "https://www.amazon.de/dp/B00DEUTSCH",
            ),
            // That of another site is not used.
            (
                "https://www.amazon.fr/s?k={query}",
                &ids,
                isbn,
                "https://www.amazon.fr/s?k=9782070360024",
            ),
            (
                "https://www.amazon.com/s?k={query}",
                &wrong,
                None,
                "https://www.amazon.com/s?k=Emma%20Jane%20Austen",
            ),
            (
                "https://www.amazon.co.uk/s?k={query}",
                &wrong,
                isbn,
                "https://www.amazon.co.uk/s?k=9782070360024",
            ),
            // Nor by a site that only looks like Amazon.
            (
                "https://amazon.com.x.org/?q={query}",
                &wrong,
                isbn,
                "https://amazon.com.x.org/?q=9782070360024",
            ),
            (
                "https://x.org/?q={query}",
                &ids,
                Some("9782070360025"),
                "https://x.org/?q=Emma%20Jane%20Austen",
            ),
            (
                "https://x.org/?q={isbn}",
                &ids,
                isbn,
                "https://x.org/?q=9782070360024",
            ),
            (
                "https://x.org/?q={isbn}",
                &ids,
                None,
                "https://x.org/?q=Emma%20Jane%20Austen",
            ),
        ] {
            assert_eq!(url(template, identifiers, isbn).as_deref(), Some(expected));
        }
        // This would be the page of another book, or none.
        assert_eq!(url("https://x.org/isbn/{isbn}", &ids, None), None);
        let nobody = shop("https://x.org/?q={query}").offer(&NOTHING);
        assert_eq!(nobody.unwrap().url, "https://x.org/?q=Emma");
    }

    #[test]
    fn the_sites_in_the_language_of_the_book_go_first() {
        let names = |languages: &[&str]| -> Vec<String> {
            let languages: Vec<String> = languages.iter().map(|code| code.to_string()).collect();
            let book = Wanted {
                languages: &languages,
                ..NOTHING
            };
            let offers = offers(&defaults(), &book);
            offers.into_iter().map(|offer| offer.name).collect()
        };
        let usual = ["Kobo", "Amazon.fr", "Amazon.de", "Amazon.com"];
        assert_eq!(names(&[]), usual);
        assert_eq!(names(&["lat"]), usual);
        assert_eq!(
            names(&["fra"]),
            ["Amazon.fr", "Kobo", "Amazon.de", "Amazon.com"]
        );
        let both = ["Amazon.com", "Amazon.de", "Kobo", "Amazon.fr"];
        assert_eq!(names(&["eng", "deu"]), both);
    }

    #[test]
    fn shops_are_searches_on_the_web() {
        assert!(defaults().iter().chain(&known()).all(Shop::is_valid));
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
