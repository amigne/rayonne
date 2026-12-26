//! The languages that documents can have: those that Calibre knows, by their code of
//! three letters. A text that names none of them is never stored as a language.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::sources::plain;

#[derive(Serialize)]
pub struct Language {
    pub code: &'static str,
    en: &'static str,
    fr: &'static str,
    /// Its other codes and names.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    also: Vec<&'static str>,
    #[serde(skip)]
    two: Option<&'static str>,
    #[serde(skip)]
    bibliographic: Option<&'static str>,
}

impl Language {
    /// Its code of two letters, if it has one.
    pub fn short(&self) -> Option<&'static str> {
        self.two
    }

    /// Its code as libraries write it.
    pub fn bibliographic(&self) -> &'static str {
        self.bibliographic.unwrap_or(self.code)
    }
}

pub static LANGUAGES: LazyLock<Vec<Language>> = LazyLock::new(|| {
    include_str!("languages.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let mut fields = line.split('\t');
            let mut next = || fields.next().unwrap_or_default();
            let (code, two, bibliographic) = (next(), next(), next());
            let (en, fr, others) = (next(), next(), next());
            let some = |text: &'static str| (!text.is_empty()).then_some(text);
            let also = [two, bibliographic].into_iter().chain(others.split(';'));
            Language {
                code,
                en,
                fr,
                also: also.filter_map(some).collect(),
                two: some(two),
                bibliographic: some(bibliographic),
            }
        })
        .collect()
});

/// Languages by their codes and by their names.
type Index = HashMap<String, &'static Language>;
static INDEXES: LazyLock<(Index, Index)> = LazyLock::new(|| {
    let (mut codes, mut names) = (Index::new(), Index::new());
    for language in LANGUAGES.iter() {
        let own = [Some(language.code), language.two, language.bibliographic];
        for code in own.into_iter().flatten() {
            codes.insert(code.to_string(), language);
        }
        // The first one that has a name keeps it.
        for name in [language.en, language.fr].iter().chain(&language.also) {
            names.entry(plain(name)).or_insert(language);
        }
    }
    (codes, names)
});

/// The language that a text means: a code, even with a region as in `fr-CA`, or a
/// name in English or in French, whatever its capitals and accents.
pub fn find(text: &str) -> Option<&'static Language> {
    let (codes, names) = &*INDEXES;
    let text = text.trim().to_lowercase();
    let main = text.split(['-', '_', '@']).next()?;
    let found = codes.get(&text).or_else(|| names.get(&plain(&text)));
    found.or_else(|| codes.get(main.trim())).copied()
}

/// The code to store for a text.
pub fn code(text: &str) -> Option<&'static str> {
    find(text).map(|language| language.code)
}

/// The codes of these texts, each one once, and the texts that name no language.
pub fn sort_out(texts: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut codes, mut unknown) = (Vec::new(), Vec::new());
    for text in texts.iter().map(|text| text.trim()) {
        let (list, value) = match code(text) {
            Some(code) => (&mut codes, code),
            None => (&mut unknown, text),
        };
        if !value.is_empty() && !list.iter().any(|v| v == value) {
            list.push(value.to_string());
        }
    }
    (codes, unknown)
}

/// Gives their code to the languages that are stored in another way, and merges those
/// that become the same. Others stay as they are until someone decides. Returns how
/// many changed.
pub async fn convert_stored(pool: &PgPool) -> anyhow::Result<usize> {
    let mut tx = pool.begin().await?;
    // The server and the worker can start together.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('rayonne languages'))")
        .execute(&mut *tx)
        .await?;
    let stored: Vec<(Uuid, Uuid, String)> =
        sqlx::query_as("SELECT id, library_id, code FROM languages ORDER BY code, id")
            .fetch_all(&mut *tx)
            .await?;
    let mut changed = 0;
    for (id, library, old) in stored {
        let Some(new) = code(&old).filter(|new| *new != old) else {
            continue;
        };
        changed += 1;
        let same: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM languages WHERE library_id = $1 AND code = $2")
                .bind(library)
                .bind(new)
                .fetch_optional(&mut *tx)
                .await?;
        match same {
            None => {
                sqlx::query("UPDATE languages SET code = $2 WHERE id = $1")
                    .bind(id)
                    .bind(new)
                    .execute(&mut *tx)
                    .await?;
            }
            Some(kept) => {
                for statement in [
                    // A document that has both keeps the first place.
                    "UPDATE book_languages k SET position = o.position FROM book_languages o \
                     WHERE k.book_id = o.book_id AND k.language_id = $2 AND o.language_id = $1 \
                     AND o.position < k.position",
                    "UPDATE book_languages o SET language_id = $2 WHERE o.language_id = $1 \
                     AND NOT EXISTS (SELECT FROM book_languages k \
                                     WHERE k.book_id = o.book_id AND k.language_id = $2)",
                    "DELETE FROM languages WHERE id = $1 AND id <> $2",
                ] {
                    let query = sqlx::query(statement).bind(id).bind(kept);
                    query.execute(&mut *tx).await?;
                }
            }
        }
        // The search had other rules for a name than for a code.
        let rules: bool = sqlx::query_scalar("SELECT search_language($1) <> search_language($2)")
            .bind(&old)
            .bind(new)
            .fetch_one(&mut *tx)
            .await?;
        if rules {
            for statement in [
                "SELECT refresh_book_search(book_id) FROM book_languages WHERE language_id = $1",
                "UPDATE book_formats f SET text_key = NULL FROM book_languages b \
                 WHERE b.language_id = $1 AND b.book_id = f.book_id AND f.text_language <> \
                   (SELECT search_language(l.code) FROM book_languages bl \
                    JOIN languages l ON l.id = bl.language_id WHERE bl.book_id = f.book_id \
                    ORDER BY bl.position LIMIT 1)",
            ] {
                sqlx::query(statement)
                    .bind(same.unwrap_or(id))
                    .execute(&mut *tx)
                    .await?;
            }
        }
    }

    // Views that filter by language.
    let views: Vec<(Uuid, Vec<String>)> = sqlx::query_as(
        "SELECT id, ARRAY(SELECT jsonb_array_elements_text(settings #> '{filters,language}')) \
         FROM views WHERE jsonb_typeof(settings #> '{filters,language}') = 'array' \
         AND settings #> '{filters,language}' <> '[]'",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (id, old) in views {
        let (mut new, unknown) = sort_out(&old);
        new.extend(unknown);
        if new != old {
            changed += 1;
            sqlx::query(
                "UPDATE views SET settings = jsonb_set(settings, '{filters,language}', to_jsonb($2)) \
                 WHERE id = $1",
            )
            .bind(id)
            .bind(new)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use serde_json::json;

    use super::*;
    use crate::test_support::TestApp;

    #[test]
    fn a_language_is_found_by_its_codes_and_names() {
        for text in [
            "français",
            "Francais",
            "FRANÇAIS",
            "French",
            "fr",
            "fre",
            "fra",
            "FRA",
            " fr ",
            "fr-CA",
            "fr_FR",
            "fra-Latn-FR",
        ] {
            assert_eq!(code(text), Some("fra"), "{text}");
        }
        for (text, expected) in [
            ("grc", "grc"),
            ("Greek", "ell"),
            ("Greek, Modern (1453-)", "ell"),
            ("grec ancien", "grc"),
            ("Chinese", "zho"),
            ("chinois mandarin", "cmn"),
            ("Alumu-Tesu", "aab"),
            ("mongol", "mon"),
            ("Mongol (mgt)", "mgt"),
            ("sh", "hbs"),
        ] {
            assert_eq!(code(text), Some(expected), "{text}");
        }
        for text in [
            "",
            " ",
            "-",
            "qwertzuiop",
            "xx",
            "qqq",
            "und",
            "mul",
            "mis",
            "zxx",
            "fr en",
            "frx",
        ] {
            assert_eq!(code(text), None, "{text}");
        }
    }

    #[test]
    fn the_list_is_sound() {
        assert!(LANGUAGES.len() > 7000);
        let lower = |code: &str| code.bytes().all(|b| b.is_ascii_lowercase());
        for language in LANGUAGES.iter() {
            assert!(language.code.len() == 3 && lower(language.code));
            assert!(language
                .two
                .is_none_or(|code| code.len() == 2 && lower(code)));
            // What the interface shows leads back to the same language, unless a name
            // is the code of another one.
            for name in [language.en, language.fr] {
                let found = find(name).unwrap();
                let taken = found.code == plain(name) || found.also.contains(&&*plain(name));
                assert!(found.code == language.code || taken, "{name}");
            }
        }
        for name in [|l: &Language| l.en, |l: &Language| l.fr] {
            let names: HashSet<String> = LANGUAGES.iter().map(|l| plain(name(l))).collect();
            assert_eq!(names.len(), LANGUAGES.len());
        }
    }

    #[test]
    fn languages_are_sorted_out_in_order_and_once() {
        let texts = ["eng", "??", "français", "en", "", "fr", "??"].map(String::from);
        let (codes, unknown) = sort_out(&texts);
        assert_eq!(
            (codes, unknown),
            (vec!["eng".into(), "fra".into()], vec!["??".into()])
        );
    }

    async fn languages(pool: &PgPool, book: Uuid) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT l.code FROM book_languages b JOIN languages l ON l.id = b.language_id \
             WHERE b.book_id = $1 ORDER BY b.position",
        )
        .bind(book)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test]
    async fn a_file_is_added_whatever_it_says_of_its_language(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let page = crate::test_support::image(image::ImageFormat::Png, 9, 9);
        for (name, expected) in [("fr-CA", &["fra"][..]), ("zorglub", &[])] {
            let info = format!("<ComicInfo><LanguageISO>{name}</LanguageISO></ComicInfo>");
            let files = [("1.png", &page[..]), ("ComicInfo.xml", info.as_bytes())];
            let comic = crate::test_support::zip(&files);
            let file = format!("{name}.cbz");
            let sent = app.upload(&writer, library, &file, &comic);
            assert!(sent.await.is_success());
            let newest = "SELECT id FROM books ORDER BY added_at DESC LIMIT 1";
            let book = sqlx::query_scalar(newest).fetch_one(&pool).await.unwrap();
            assert_eq!(languages(&pool, book).await, expected);
        }
    }

    #[sqlx::test]
    async fn stored_languages_are_converted_and_none_is_lost(pool: PgPool) {
        let app = TestApp::new(pool.clone());
        let library = app.library().await;
        let mut books = Vec::new();
        for (n, list) in [
            &["français", "eng"][..],
            &["qwertzuiop", "fr"],
            &["fra", "en", "fr-CA"],
            &["fr", "eng", "fra"],
            &["und"],
            &[],
        ]
        .into_iter()
        .enumerate()
        {
            let book = app.book(library, "EPUB", format!("{n}").as_bytes()).await;
            for (position, code) in list.iter().enumerate() {
                let id = crate::import::upsert_language(&pool, library, code)
                    .await
                    .unwrap();
                sqlx::query("INSERT INTO book_languages VALUES ($1, $2, $3)")
                    .bind(book)
                    .bind(id)
                    .bind(position as i32)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
            books.push(book);
        }
        // The text of the first one was indexed with a name that the search did not know.
        sqlx::query("UPDATE book_formats SET text_key = 'read', text_language = 'simple'")
            .execute(&pool)
            .await
            .unwrap();
        let reader = app.member(library, "read_write", false).await;
        let view = json!({ "name": "Mine", "settings": { "mode": "grid", "sort": "title",
            "filters": { "language": ["fr", "français", "und", "eng"], "tag": ["Sea"] } } });
        app.post_json(&reader, "/views", view).await;

        assert!(convert_stored(&pool).await.unwrap() > 0);
        let mut now = Vec::new();
        for book in &books {
            now.push(languages(&pool, *book).await);
        }
        let expected: [&[&str]; 6] = [
            &["fra", "eng"],
            &["qwertzuiop", "fra"],
            &["fra", "eng"],
            &["fra", "eng"],
            &["und"],
            &[],
        ];
        assert_eq!(now, expected);
        let codes: Vec<String> = sqlx::query_scalar("SELECT code FROM languages ORDER BY code")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(codes, ["eng", "fra", "qwertzuiop", "und"]);

        let filters = &app.get_json(&reader, "/views").await["views"][0]["settings"]["filters"];
        assert_eq!(filters["language"], json!(["fra", "eng", "und"]));
        assert_eq!(filters["tag"], json!(["Sea"]));

        let rules = |book: Uuid| {
            sqlx::query_as::<_, (String, bool)>(
                "SELECT s.language, f.text_key IS NULL FROM book_search s \
                 JOIN book_formats f ON f.book_id = s.book_id WHERE s.book_id = $1",
            )
            .bind(book)
            .fetch_one(&pool)
        };
        assert_eq!(rules(books[0]).await.unwrap(), ("french".into(), true));
        assert_eq!(rules(books[1]).await.unwrap(), ("simple".into(), false));
        assert_eq!(rules(books[5]).await.unwrap(), ("simple".into(), false));

        assert_eq!(convert_stored(&pool).await.unwrap(), 0);
    }
}
