//! Finds the ISBN of a book in its file: only an ISBN tells which edition it is.
//!
//! Files often name several: those of the paper edition, of other formats, or of other
//! books by the same author. The words around each one tell them apart. When they do
//! not, all are candidates and none is sure.

use axum::body::Bytes;
use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::apart::{self, Task};
use crate::comic::Comic;
use crate::content::Content;
use crate::error::AppError;
use crate::metadata;
use crate::sources::{isbn13, plain};

/// Passages read at each end of a text: the copyright page is there.
pub const PASSAGES: i64 = 20;
/// Far more than these passages have.
const MAX_CHARS: usize = 100_000;
const MAX_CANDIDATES: usize = 10;
/// How far from an ISBN the words that describe it can be.
const NEAR: usize = 60;

/// Which edition an ISBN is that of, from what the file says of it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edition {
    /// On paper, or in another format.
    Other,
    Unknown,
    Digital,
    /// In the format of the file.
    Same,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Candidate {
    /// With 13 digits.
    pub isbn: String,
    pub edition: Edition,
}

/// Metadata name a few ISBNs, not thousands.
const MAX_DECLARED: usize = 100;
const MAX_DECLARED_CHARS: usize = 1000;

/// What a file says of its ISBN.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Found {
    pub sure: Option<String>,
    pub candidates: Vec<Candidate>,
}

impl Found {
    fn of(mut candidates: Vec<Candidate>) -> Self {
        let best = candidates.iter().map(|c| c.edition).max();
        let best = best.filter(|edition| *edition > Edition::Other);
        let mut likely = candidates.iter().filter(|c| Some(c.edition) == best);
        let sure = match (likely.next(), likely.next()) {
            (Some(only), None) => Some(only.isbn.clone()),
            _ => None,
        };
        candidates.truncate(MAX_CANDIDATES);
        Self { sure, candidates }
    }
}

/// The start and the end of a text, then the same for what was recognised from images.
#[derive(Default)]
pub struct Texts([String; 4]);

impl Texts {
    pub fn add(&mut self, is_start: bool, recognised: bool, text: &str) {
        let place = 2 * usize::from(recognised) + usize::from(!is_start);
        self.0[place].push_str(text);
        self.0[place].push('\n');
    }
}

/// Reads the metadata of a file and the ends of its text. What was only recognised from an
/// image is never sure: a digit can be taken for another one.
pub fn find(format: &str, declared: &[String], texts: &Texts) -> Found {
    let mut all: Vec<Candidate> = Vec::new();
    let mut add = |found: Candidate| match all.iter_mut().find(|c| c.isbn == found.isbn) {
        // What tells more wins, whether it is this edition or another one.
        Some(known) if known.edition == Edition::Unknown => known.edition = found.edition,
        Some(_) => {}
        None => all.push(found),
    };
    for text in declared.iter().take(MAX_DECLARED) {
        let end = text.char_indices().nth(MAX_DECLARED_CHARS);
        for (_, _, isbn) in numbers(&text[..end.map_or(text.len(), |(i, _)| i)]) {
            let edition = Edition::Unknown;
            add(Candidate { isbn, edition });
        }
    }
    let [start, end, recognised @ ..] = &texts.0;
    for text in [start, end] {
        in_text(text, format).into_iter().for_each(&mut add);
    }
    let certain = all.len();
    for text in recognised {
        let found = in_text(text, format).into_iter();
        found.for_each(|found| match all.iter().any(|c| c.isbn == found.isbn) {
            true => {}
            false => all.push(found),
        });
    }
    let doubtful: Vec<String> = all[certain..].iter().map(|c| c.isbn.clone()).collect();
    let mut found = Found::of(all);
    found.sure = found.sure.filter(|isbn| !doubtful.contains(isbn));
    found
}

/// Those of a text, less those of other books.
fn in_text(text: &str, format: &str) -> Vec<Candidate> {
    let mut found = Vec::new();
    let end = text.char_indices().nth(MAX_CHARS).map(|(i, _)| i);
    let mut elsewhere = false;
    let mut above = "";
    for line in text[..end.unwrap_or(text.len())].lines() {
        let words = words(line);
        if is_list(&words) {
            elsewhere = true;
        } else if is_copyright(line, &words) {
            elsewhere = false;
        }
        let isbns = numbers(line);
        if !elsewhere {
            describe(line, &isbns, above, format, &mut found);
        }
        above = if isbns.is_empty() && line.chars().count() <= NEAR {
            line
        } else {
            ""
        };
    }
    found
}

/// Tells what the words of a line say of each of its ISBNs.
fn describe(
    line: &str,
    isbns: &[(usize, usize, String)],
    above: &str,
    format: &str,
    found: &mut Vec<Candidate>,
) {
    // "ePub: 978…, PDF: 978…", or "978… (ePub), 978… (PDF)".
    let mut before_them = None;
    for (i, (start, end, isbn)) in isbns.iter().enumerate() {
        let previous = i.checked_sub(1).map_or(0, |i| isbns[i].1);
        let next = isbns.get(i + 1).map_or(line.len(), |next| next.0);
        let before = last_chars(&line[previous..*start]);
        let after = first_chars(&line[*end..next]);
        let in_brackets = |text: &str| text.trim_start().starts_with(['(', '[']);
        // What is in brackets describes the number before them.
        let before = match before.find([')', ']']) {
            Some(close) if i > 0 && in_brackets(before) => &before[close..],
            _ => before,
        };
        let edition = if in_brackets(after) && edition(after, format) != Edition::Unknown {
            edition(after, format)
        } else {
            let first = edition(before, format);
            let is_before = *before_them.get_or_insert(first != Edition::Unknown);
            match is_before {
                true => first,
                false => edition(after, format),
            }
        };
        let edition = match edition {
            // On the line above, like a title.
            Edition::Unknown if isbns.len() == 1 => self::edition(above, format),
            edition => edition,
        };
        let isbn = isbn.clone();
        found.push(Candidate { isbn, edition });
    }
}

fn first_chars(text: &str) -> &str {
    let end = text.char_indices().nth(NEAR).map_or(text.len(), |(i, _)| i);
    &text[..end]
}

fn last_chars(text: &str) -> &str {
    let start = text.char_indices().rev().take(NEAR).last();
    let start = start.map_or(text.len(), |(i, _)| i);
    &text[start..]
}

/// The words of a text, without capitals or accents.
fn words(text: &str) -> Vec<String> {
    let words = text.split(|c: char| !c.is_alphanumeric());
    words.map(plain).filter(|word| !word.is_empty()).collect()
}

fn edition(text: &str, format: &str) -> Edition {
    const PAPER: &[&str] = &[
        "papier",
        "imprime",
        "imprimee",
        "broche",
        "brochee",
        "relie",
        "reliee",
        "poche",
        "paper",
        "print",
        "printed",
        "paperback",
        "hardcover",
        "hardback",
        "softcover",
        "cloth",
        "pbk",
        "hbk",
        "druck",
        "gedruckte",
        "druckausgabe",
        "printausgabe",
        "gebunden",
        "gebundene",
        "taschenbuch",
        "broschiert",
        "kartoniert",
        "papel",
        "impreso",
        "impresa",
        "rustica",
        "tapa",
        "cartone",
        "audio",
        "audiobook",
        "horbuch",
        "audiolibro",
        "cd",
    ];
    const DIGITAL: &[&str] = &[
        "ebook",
        "ebooks",
        "eisbn",
        "numerique",
        "numeriques",
        "digital",
        "digitale",
        "digitales",
        "electronique",
        "electronic",
        "electronico",
        "electronica",
        "elektronisch",
        "elektronische",
        "online",
    ];
    const FORMATS: &[(&str, &[&str])] = &[
        ("EPUB", &["epub", "epub2", "epub3"]),
        ("PDF", &["pdf", "epdf", "webpdf"]),
        ("", &["mobi", "prc", "kindle", "azw", "azw3", "kf8"]),
    ];
    let mut words = words(text);
    // "e-book", "e-ISBN", "e-Pub"
    let joined = words.windows(2).filter(|pair| pair[0] == "e");
    let joined: Vec<String> = joined.map(|pair| pair.concat()).collect();
    words.extend(joined);
    let has = |list: &[&str]| words.iter().any(|word| list.contains(&word.as_str()));
    let mut formats = FORMATS.iter().filter(|(_, names)| has(names));
    let (first, second) = (formats.next(), formats.next());
    match (has(PAPER), first, second) {
        // They are about more than this ISBN.
        (true, Some(_), _) | (_, Some(_), Some(_)) => Edition::Unknown,
        (false, Some((_, names)), None) if names.contains(&&*format.to_lowercase()) => {
            Edition::Same
        }
        (false, Some(_), None) => Edition::Other,
        (true, None, _) if has(DIGITAL) => Edition::Unknown,
        (true, None, _) => Edition::Other,
        (false, None, _) if has(DIGITAL) => Edition::Digital,
        _ => Edition::Unknown,
    }
}

/// Whether other books follow this line.
fn is_list(words: &[String]) -> bool {
    const STARTS: [&str; 22] = [
        "du meme auteur",
        "de la meme autrice",
        "des memes auteurs",
        "dans la meme collection",
        "dans la meme serie",
        "chez le meme editeur",
        "egalement disponible",
        "vous aimerez aussi",
        "deja parus",
        "also by",
        "also available",
        "other books by",
        "other titles",
        "by the same author",
        "in the same series",
        "more from",
        "weitere bucher",
        "weitere titel",
        "vom selben autor",
        "del mismo autor",
        "otros titulos",
        "otros libros",
    ];
    // A sentence of the book can have these words.
    let line = words.join(" ");
    words.len() <= 12 && STARTS.iter().any(|start| line.starts_with(start))
}

/// Whether a line is about the book itself, and not about one of a list.
fn is_copyright(line: &str, words: &[String]) -> bool {
    const RIGHTS: [&str; 7] = [
        "copyright",
        "all rights reserved",
        "tous droits reserves",
        "depot legal",
        "alle rechte vorbehalten",
        "todos los derechos reservados",
        "deposito legal",
    ];
    let text = words.join(" ");
    line.contains('©') || RIGHTS.iter().any(|right| text.contains(right))
}

/// The valid ISBNs of a text, with where they start and end. A number of 10 digits is
/// one by chance too often: it needs the word before it.
fn numbers(text: &str) -> Vec<(usize, usize, String)> {
    let mut found: Vec<(usize, usize, String)> = Vec::new();
    let mut previous = ' ';
    let mut skip_to = 0;
    for (start, c) in text.char_indices() {
        let is_start = c.is_ascii_digit() && !previous.is_alphanumeric();
        previous = c;
        if !is_start || start < skip_to {
            continue;
        }
        let Some((end, isbn, short)) = number(&text[start..]) else {
            continue;
        };
        let named = || words(last_chars(&text[..start])).concat().contains("isbn");
        if short && !named() {
            continue;
        }
        skip_to = start + end;
        found.push((start, skip_to, isbn));
    }
    found
}

/// The ISBN at the start of a text: its length there, its form of 13 digits, and
/// whether it is written with 10.
fn number(text: &str) -> Option<(usize, String, bool)> {
    let mut digits = String::new();
    let mut separated = false;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let is_check = matches!(c, 'x' | 'X') && digits.len() == 9;
        if c.is_ascii_digit() || is_check {
            digits.push(c.to_ascii_uppercase());
            separated = false;
            let is_end = chars.peek().is_none_or(|(_, next)| !next.is_alphanumeric());
            let short = digits.len() == 10;
            let long = digits.len() == 13 && ["978", "979"].contains(&&digits[..3]);
            if is_end && (short || long) {
                if let Some(isbn) = isbn13(&digits) {
                    return Some((i + c.len_utf8(), isbn, short));
                }
            }
            if digits.len() >= 13 {
                return None;
            }
        } else if !separated && is_separator(c) {
            separated = true;
        } else {
            return None;
        }
    }
    None
}

fn is_separator(c: char) -> bool {
    matches!(c, '-' | '.' | '\u{2010}'..='\u{2015}' | '\u{2212}') || c.is_whitespace()
}

/// What the metadata of a file say of ISBNs.
/// Fails if the file cannot be read for now.
pub async fn declared(format: &str, bytes: Content) -> Result<Vec<String>, AppError> {
    if format == "PDF" {
        return metadata::pdf_isbns(&bytes).await;
    }
    let is_epub = !matches!(format, "CBZ" | "CBR");
    let isbns = apart::read_or_tell(Task::Isbns { is_epub }, &bytes).await?;
    Ok(isbns.unwrap_or_default())
}

/// Those of an EPUB or of a comic.
pub fn of_archive(is_epub: bool, bytes: Bytes) -> Vec<String> {
    if is_epub {
        return metadata::epub_isbns(&bytes);
    }
    let info = Comic::open(bytes).ok().and_then(|c| c.info());
    info.map(|xml| metadata::comic_isbns(&xml))
        .unwrap_or_default()
}

/// The ISBN of a book `b`. Imports from Calibre left some only among the identifiers.
pub const OF_BOOK: &str = "COALESCE(NULLIF(b.isbn, ''), \
    (SELECT NULLIF(i.val, '') FROM book_identifiers i WHERE i.book_id = b.id AND i.type = 'isbn'))";

/// Keeps what a file says, then gives the book the ISBN that is sure in its files,
/// unless someone wrote or removed it.
pub async fn save(
    pool: &PgPool,
    book: Uuid,
    format: &str,
    object_key: &str,
    found: Found,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    // As everything that changes a book.
    let isbn: Option<Option<String>> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT {OF_BOOK} FROM books b WHERE id = $1 FOR NO KEY UPDATE"
    )))
    .bind(book)
    .fetch_optional(&mut *tx)
    .await?;
    let current = sqlx::query(
        "UPDATE book_formats SET isbn_key = object_key, isbns = $4 \
         WHERE book_id = $1 AND format = $2 AND object_key = $3",
    )
    .bind(book)
    .bind(format)
    .bind(object_key)
    .bind(Json(found))
    .execute(&mut *tx)
    .await?
    .rows_affected();
    // Replaced or deleted in the meantime.
    let (Some(isbn), true) = (isbn, current > 0) else {
        return Ok(());
    };
    let origin: Option<(String, bool)> = sqlx::query_as(
        "SELECT origin, confirmed FROM book_origins WHERE book_id = $1 AND field = 'isbn'",
    )
    .bind(book)
    .fetch_optional(&mut *tx)
    .await?;
    let ours = match origin {
        Some((origin, confirmed)) => origin == "file" && !confirmed,
        // Nobody knows where an older one comes from.
        None => isbn.is_none(),
    };
    if ours {
        let sure: Option<String> = sqlx::query_scalar(
            "SELECT isbns->>'sure' FROM book_formats \
             WHERE book_id = $1 AND isbns->>'sure' IS NOT NULL \
             ORDER BY array_position(ARRAY['EPUB', 'PDF'], format) NULLS LAST, format LIMIT 1",
        )
        .bind(book)
        .fetch_optional(&mut *tx)
        .await?;
        if sure != isbn {
            set(&mut tx, book, sure.as_deref()).await?;
        }
    }
    tx.commit().await
}

/// Writes the ISBN that comes from the file of a book.
pub async fn set(db: &mut sqlx::PgConnection, book: Uuid, isbn: Option<&str>) -> sqlx::Result<()> {
    sqlx::query("UPDATE books SET isbn = $2, last_modified = now() WHERE id = $1")
        .bind(book)
        .bind(isbn)
        .execute(&mut *db)
        .await?;
    match isbn {
        Some(isbn) => {
            sqlx::query(
                "INSERT INTO book_identifiers (book_id, type, val) VALUES ($1, 'isbn', $2) \
                 ON CONFLICT (book_id, type) DO UPDATE SET val = EXCLUDED.val",
            )
            .bind(book)
            .bind(isbn)
            .execute(&mut *db)
            .await?
        }
        None => {
            sqlx::query("DELETE FROM book_identifiers WHERE book_id = $1 AND type = 'isbn'")
                .bind(book)
                .execute(&mut *db)
                .await?
        }
    };
    sqlx::query(
        "INSERT INTO book_origins (book_id, field, origin) VALUES ($1, 'isbn', 'file') \
         ON CONFLICT (book_id, field) DO UPDATE SET origin = EXCLUDED.origin",
    )
    .bind(book)
    .execute(&mut *db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    use super::*;

    fn own(start: &str, end: &str) -> Texts {
        let mut texts = Texts::default();
        texts.add(true, false, start);
        texts.add(false, false, end);
        texts
    }

    #[test]
    fn what_is_recognised_is_never_sure() {
        let isbn = "9782070612758";
        let line = "ISBN 978-2-07-061275-8";
        let mut texts = Texts::default();
        texts.add(true, true, line);
        let found = find("PDF", &[], &texts);
        assert_eq!((found.sure, found.candidates.len()), (None, 1));
        // A wrong digit.
        let mut wrong = Texts::default();
        wrong.add(true, true, "ISBN 978-2-07-061275-3");
        assert_eq!(find("PDF", &[], &wrong), Found::default());
        // Something else says the same.
        let found = find("PDF", &[isbn.to_string()], &texts);
        assert_eq!(found.sure.as_deref(), Some(isbn));
        texts.add(false, false, line);
        assert_eq!(find("PDF", &[], &texts).sure.as_deref(), Some(isbn));
    }
    use crate::test_support::{index, zip, TestApp};

    const PAPER: &str = "9782070360024";
    const EPUB: &str = "9782072376429";
    const PDF: &str = "9780142437247";

    fn sure(format: &str, text: &str) -> Option<String> {
        find(format, &[], &own(text, "")).sure
    }

    #[test]
    fn isbns_are_read_however_they_are_written() {
        for text in [
            "ISBN 978-2-07-036002-4",
            "ISBN : 978 2 07 036002 4.",
            "ISBN-13: 9782070360024",
            "ISBN 13 978-2-07-036002-4",
            "I.S.B.N. 2-07-036002-4",
            "ISBN-10 2‑07‑036002‑4",
            "© Gallimard, 1942. 9782070360024",
        ] {
            assert_eq!(sure("EPUB", text).as_deref(), Some(PAPER), "{text}");
        }
        for text in [
            "ISBN 978-2-07-036002-5",
            "2070360024",
            "Tel. 9782070360024123",
            "ISBN 1234567890",
            "ISBN",
            "12 978",
            "ISBN 97820703600é4",
        ] {
            assert_eq!(
                find("EPUB", &[], &own(text, "")),
                Found::default(),
                "{text}"
            );
        }
    }

    #[test]
    fn the_words_around_them_tell_editions_apart() {
        for text in [
            format!("ISBN papier : {PAPER}\nISBN ePub : {EPUB}\nISBN PDF : {PDF}"),
            format!("{PAPER} (paperback), {EPUB} (EPUB), {PDF} (PDF)"),
            format!("ISBN {PAPER} (broché)\nISBN {EPUB} (e-book)"),
            format!("Print ISBN: {PAPER}, eBook ISBN: {EPUB}"),
            format!("Elle repose sur l'édition papier du même ouvrage (ISBN : {PAPER} - Numéro d'édition : 180506). Code Sodis : N01255 - ISBN : {EPUB} - Numéro d'édition : 195557"),
            format!("Gebundene Ausgabe\nISBN {PAPER}\nE-Book\nISBN {EPUB}"),
            format!("ISBN {EPUB}\nDu même auteur\nUn autre livre, ISBN {PAPER}\nEncore un, {PDF}"),
            format!("Also by Someone\nA book, {PAPER}\nCopyright © 2020 Someone\nISBN {EPUB}"),
        ] {
            assert_eq!(sure("EPUB", &text).as_deref(), Some(EPUB), "{text}");
        }
        let all = format!("ISBN ePub : {EPUB}\nISBN PDF : {PDF}");
        assert_eq!(sure("PDF", &all).as_deref(), Some(PDF));

        for (text, candidates) in [
            (format!("ISBN {PAPER}\nISBN {EPUB}"), 2),
            (format!("ISBN {PAPER} (broché)"), 1),
            (format!("ISBN ebook {EPUB}\nISBN ebook {PDF}"), 2),
        ] {
            let found = find("EPUB", &[], &own(&text, ""));
            assert_eq!((found.sure, found.candidates.len()), (None, candidates));
        }
    }

    #[test]
    fn metadata_and_text_are_compared() {
        let declared = [format!("ISBN urn:isbn:{PAPER}")];
        let found = |text: &str| find("EPUB", &declared, &own(text, "")).sure;
        assert_eq!(found("").as_deref(), Some(PAPER));
        // It is that of the paper edition.
        assert_eq!(found(&format!("ISBN {PAPER} (broché)")), None);
        let both = format!("ISBN papier {PAPER}, ISBN numérique {EPUB}");
        assert_eq!(found(&both).as_deref(), Some(EPUB));
        assert_eq!(found(&format!("ISBN {EPUB}")), None);
        // At the end of the book too.
        let end = find("EPUB", &[], &own("", &format!("ISBN {EPUB}")));
        assert_eq!(end.sure.as_deref(), Some(EPUB));
    }

    #[test]
    fn long_texts_are_not_read_whole() {
        let digits = "9782070360024 ".repeat(200_000);
        assert_eq!(
            find("EPUB", &[], &own(&digits, &digits)).candidates.len(),
            1
        );
        let far = format!("{}ISBN {EPUB}", "x ".repeat(MAX_CHARS));
        assert_eq!(sure("EPUB", &far), None);
    }

    fn book(identifier: &str, text: &str) -> Vec<u8> {
        let package = format!(
            "<package xmlns='http://www.idpf.org/2007/opf' \
             xmlns:dc='http://purl.org/dc/elements/1.1/'><metadata>\
             <dc:title>Book</dc:title><dc:identifier>{identifier}</dc:identifier>\
             <dc:source>urn:isbn:{PDF}</dc:source></metadata>\
             <manifest><item id='c' href='c.xhtml'/></manifest>\
             <spine><itemref idref='c'/></spine></package>"
        );
        let page = format!("<html><body>{text}</body></html>");
        zip(&[
            (
                "META-INF/container.xml",
                b"<container><rootfile full-path='p.opf'/></container>",
            ),
            ("p.opf", package.as_bytes()),
            ("c.xhtml", page.as_bytes()),
        ])
    }

    #[sqlx::test]
    async fn a_new_book_gets_its_isbn_unless_someone_wrote_it(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let add = |name: &'static str, data: Vec<u8>| {
            let (app, writer) = (&app, &writer);
            async move {
                let sent = app.upload(writer, library, name, &data).await;
                assert_eq!(sent, StatusCode::OK);
                let id: Uuid =
                    sqlx::query_scalar("SELECT id FROM books ORDER BY added_at DESC, id LIMIT 1")
                        .fetch_one(&app.pool)
                        .await
                        .unwrap();
                format!("/books/{id}")
            }
        };
        let isbn = |path: &str| {
            let path = path.to_string();
            let (app, writer) = (&app, &writer);
            async move {
                let book = app.get_json(writer, &path).await;
                (book["isbn"].clone(), book["identifiers"].clone())
            }
        };
        let is = |isbn: &str| (json!(isbn), json!([{ "type": "isbn", "val": isbn }]));

        // Declared at once, then corrected by the text.
        let paper = format!("urn:isbn:{PAPER}");
        let text = format!("<p>ISBN papier {PAPER}</p><p>ISBN epub 978-2-07-237642-9</p>");
        let first = add("a.epub", book(&paper, &text)).await;
        assert_eq!(isbn(&first).await, is(PAPER));
        // Several, none of which is clearly its own.
        let text = format!("<p>ISBN {PAPER}</p><p>ISBN {EPUB}</p>");
        let doubtful = add("b.epub", book(&paper, &text)).await;
        // Written, or removed, by someone.
        let text = format!("<p>ISBN {EPUB}</p>");
        let written = add("c.epub", book("x", &text)).await;
        let mine = json!({ "identifiers": [{ "type": "isbn", "val": "9780441172719" }] });
        app.patch(&writer, &written, mine).await;
        let text = format!("<p>ISBN {EPUB} epub</p>");
        let removed = add("d.epub", book(&paper, &text)).await;
        app.patch(&writer, &removed, json!({ "identifiers": [] }))
            .await;
        // An edit of something else changes nothing to that.
        app.patch(&writer, &first, json!({ "title": "Other" }))
            .await;
        let same = json!({ "identifiers": [{ "type": "isbn", "val": PAPER }] });
        app.patch(&writer, &first, same).await;

        index(&app).await.unwrap();
        assert_eq!(isbn(&first).await, is(EPUB));
        assert_eq!(isbn(&doubtful).await, (Value::Null, json!([])));
        let found: Json<Found> =
            sqlx::query_scalar("SELECT isbns FROM book_formats WHERE book_id = $1::text::uuid")
                .bind(doubtful.trim_start_matches("/books/"))
                .fetch_one(&app.pool)
                .await
                .unwrap();
        assert_eq!((found.0.sure, found.0.candidates.len()), (None, 2));
        assert_eq!(isbn(&written).await, is("9780441172719"));
        assert_eq!(isbn(&removed).await.0, Value::Null);

        // A file that replaces another one is read too.
        let replaced = book("x", &format!("<p>ISBN {PAPER}</p>"));
        let path = format!("{first}/formats?replace=true");
        app.send_file(&writer, &path, "e.epub", &replaced).await;
        index(&app).await.unwrap();
        assert_eq!(isbn(&first).await, is(PAPER));
    }

    #[sqlx::test]
    async fn that_of_calibre_is_kept(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let book = app.book(library, "PDF", b"%PDF-").await;
        sqlx::query("INSERT INTO book_identifiers (book_id, type, val) VALUES ($1, 'isbn', $2)")
            .bind(book)
            .bind(PAPER)
            .execute(&app.pool)
            .await
            .unwrap();
        // As older imports left it.
        sqlx::query("UPDATE books SET isbn = '' WHERE id = $1")
            .bind(book)
            .execute(&app.pool)
            .await
            .unwrap();
        let key: String =
            sqlx::query_scalar("SELECT object_key FROM book_formats WHERE book_id = $1")
                .bind(book)
                .fetch_one(&app.pool)
                .await
                .unwrap();
        let found = Found {
            sure: Some("9782070000000".to_string()),
            ..Found::default()
        };
        save(&app.pool, book, "PDF", &key, found).await.unwrap();
        let kept: String =
            sqlx::query_scalar("SELECT val FROM book_identifiers WHERE book_id = $1")
                .bind(book)
                .fetch_one(&app.pool)
                .await
                .unwrap();
        assert_eq!(kept, PAPER);
        let record = crate::proposals::record(&app.pool, book).await.unwrap();
        assert_eq!(record.isbn.as_deref(), Some(PAPER));
    }

    #[sqlx::test]
    async fn comics_have_theirs_in_their_description(pool: PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let page = crate::test_support::image(image::ImageFormat::Png, 4, 4);
        let info = format!("<ComicInfo><Title>T</Title><GTIN>{PAPER}</GTIN></ComicInfo>");
        let comic = zip(&[("1.png", &page), ("ComicInfo.xml", info.as_bytes())]);
        app.upload(&writer, library, "a.cbz", &comic).await;
        index(&app).await.unwrap();
        let list = app.get_json(&writer, "/books").await;
        let id = list["books"][0]["id"].as_str().unwrap();
        let book = app.get_json(&writer, &format!("/books/{id}")).await;
        assert_eq!(book["isbn"], PAPER);
    }

    #[test]
    fn endless_metadata_are_read_in_part() {
        let start = std::time::Instant::now();
        let declared = vec![format!("ISBN {}", "2070612759 ".repeat(1 << 20)); 200];
        let found = find("CBZ", &declared, &Texts::default());
        assert_eq!(found.candidates.len(), 1);
        assert!(start.elapsed() < std::time::Duration::from_secs(20));
    }
}
