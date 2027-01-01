//! Books that a user may like and that none of their libraries has.
//!
//! That a book is absent is not written anywhere. It is worked out each time, so
//! a book stops being absent as soon as a library that the user can open has it.
//! When in doubt, for instance about a translated title, it is taken for one that
//! they have.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use futures_util::TryStreamExt;
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::AppError;
use crate::names::Field;
use crate::settings::{self, Settings};
use crate::shops::{self, Offer, Shop, Wanted};
use crate::sources::{main_title, plain, Pace, Question, Source, Topic, Work};
use crate::taste::About;

/// Percentage of the books recommended, unless the administrator chose another.
const SHARE: usize = 25;
/// Authors of the works found, as libraries write them, and their books: far more than
/// usual ones have.
const MAX_AUTHORS: usize = 5000;
const MAX_OWNED: usize = 20_000;
/// Time given to a source to answer all the questions.
const PATIENCE: Duration = Duration::from_secs(60);

/// Where books that the libraries lack are looked for.
pub struct Outside {
    pub source: Source,
    /// Most of them that can be shown, as a percentage of all books recommended.
    pub share: usize,
}

#[derive(Serialize)]
pub struct Absent {
    source: String,
    /// What its source calls it.
    source_id: String,
    #[serde(flatten)]
    pub about: About,
    /// Of the edition found, if it has one.
    cover: Option<String>,
    isbn: Option<String>,
    /// Its page in the source.
    url: Option<String>,
    /// Where it can be found.
    pub offers: Vec<Offer>,
    /// What the public thinks of it, up to 1.
    #[serde(skip)]
    pub quality: f64,
}

impl AsRef<About> for Absent {
    fn as_ref(&self) -> &About {
        &self.about
    }
}

impl Absent {
    pub fn offer(&mut self, shops: &[Shop]) {
        let book = Wanted {
            title: &self.about.title,
            author: self.about.authors.first().map(String::as_str),
            isbn: self.isbn.as_deref(),
            identifiers: &[],
            // Its source knows many editions.
            languages: &[],
        };
        self.offers = shops::offers(shops, &book);
    }
}

pub async fn share(s: &Settings) -> Result<usize, AppError> {
    let share = s.get_text(settings::ABSENT_SHARE).await?;
    let share = share.and_then(|share| share.parse().ok());
    Ok(share.unwrap_or(SHARE).min(100))
}

impl Outside {
    /// Nothing if the administrator does not want such books, or has no source.
    pub async fn new(s: &Settings) -> Result<Option<Self>, AppError> {
        let share = share(s).await?;
        if share == 0 {
            return Ok(None);
        }
        let source = Source::for_discovery(s).await?;
        Ok(source.map(|source| Self { source, share }))
    }

    /// Asks the questions that have no answer yet.
    pub async fn ask(
        &self,
        pool: &PgPool,
        pace: &Pace,
        questions: &[Question],
    ) -> Result<(), AppError> {
        let ask = async {
            let mut outcome = Ok(());
            for question in questions {
                if self.source.answered(pool, question).await?.is_some() {
                    continue;
                }
                // One that fails must not keep the others from being asked.
                let answer = self.source.ask(pool, pace, question).await;
                outcome = outcome.and(answer);
            }
            outcome
        };
        tokio::time::timeout(PATIENCE, ask).await.unwrap_or(Ok(()))
    }

    /// Books in the answers kept that the user neither has, knows nor refused, and
    /// whether some questions have no answer yet.
    pub async fn works(
        &self,
        pool: &PgPool,
        user: Uuid,
        questions: &[Question],
    ) -> sqlx::Result<(Vec<Absent>, bool)> {
        let mut incomplete = false;
        let mut works: HashMap<String, Work> = HashMap::new();
        for question in questions {
            let Some(answer) = self.source.answered(pool, question).await? else {
                incomplete = true;
                continue;
            };
            for mut work in answer {
                if let Topic::Subject(name) = &question.topic {
                    work.subjects.push(name.clone());
                }
                match works.get_mut(&work.id) {
                    Some(known) => known.subjects.append(&mut work.subjects),
                    None => {
                        works.insert(work.id.clone(), work);
                    }
                }
            }
        }
        if works.is_empty() {
            return Ok((Vec::new(), incomplete));
        }

        let shelf = Shelf::load(pool, user, works.values()).await?;
        let refused: Vec<String> = sqlx::query_scalar(
            "SELECT source_id FROM absent_dismissals WHERE user_id = $1 AND source = $2",
        )
        .bind(user)
        .bind(self.source.id())
        .fetch_all(pool)
        .await?;
        for id in refused {
            works.remove(&id);
        }
        // Away from the threads that serve requests: a shelf can be large.
        let compare = move || {
            let mut works: Vec<(Work, Names)> = works
                .into_values()
                .filter(|work| work.cover.is_some() || !work.isbns.is_empty())
                .filter_map(|work| Names::of(&work).map(|names| (work, names)))
                .filter(|(work, names)| !shelf.has(work, names))
                .collect();
            // The order of a map changes each time.
            works.sort_by(|a, b| a.0.id.cmp(&b.0.id));
            shelf.next_volumes(works)
        };
        let works = tokio::task::spawn_blocking(compare).await;
        let works = works.map_err(|e| sqlx::Error::Io(std::io::Error::other(e)))?;
        let absent = works.into_iter().map(|work| self.absent(work)).collect();
        Ok((absent, incomplete))
    }

    fn absent(&self, (work, names): (Work, Names)) -> Absent {
        let quality = quality(&work);
        let (series, series_index) = match names.volume {
            Some((series, number)) => (Some(series), number),
            None => (None, 0.0),
        };
        Absent {
            source: self.source.id().to_string(),
            source_id: work.id,
            about: About {
                title: work.title,
                authors: work.authors,
                series,
                series_index,
                tags: work.subjects,
                vector: None,
            },
            cover: work.cover,
            isbn: work.isbn,
            url: work.url,
            offers: Vec::new(),
            quality,
        }
    }
}

/// A few ratings say little, so that they count along with ten average ones.
fn quality(work: &Work) -> f64 {
    let (average, count) = work.rating;
    let rating = (average * count + 3.5 * 10.0) / (count + 10.0);
    let cover = if work.cover.is_some() { 1.0 } else { 0.7 };
    cover * ((rating - 2.0) / 2.5).clamp(0.2, 1.0)
}

/// How a title is compared: without its subtitle, and with the number of the
/// volume if it tells it.
type Key = (String, Option<i64>);

fn hundredths(number: f64) -> i64 {
    (number * 100.0).round() as i64
}

/// "Saga, tome 2: The End" is volume 2 of "Saga".
fn volume_of(title: &str) -> Option<(String, f64)> {
    const MARKS: [&str; 8] = [
        "tome", "volume", "vol", "book", "livre", "t", "band", "part",
    ];
    let words: Vec<(usize, &str)> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| (word.as_ptr() as usize - title.as_ptr() as usize, word))
        .collect();
    for (i, (start, word)) in words.iter().enumerate().skip(1) {
        let word = word.to_lowercase();
        let next = words.get(i + 1).map(|(_, next)| *next);
        let number = if MARKS.contains(&word.as_str()) {
            next.and_then(number)
        } else {
            // T01
            word.strip_prefix('t').and_then(number)
        };
        if let Some(number) = number {
            let name = title[..*start].trim_end_matches(|c: char| !c.is_alphanumeric());
            return Some((name.to_string(), number));
        }
    }
    None
}

/// In digits, or in Roman numerals.
fn number(word: &str) -> Option<f64> {
    if let Ok(number) = word.parse::<u32>() {
        return Some(number.into());
    }
    let digits = word.chars().map(|c| match c {
        'I' => Some(1),
        'V' => Some(5),
        'X' => Some(10),
        'L' => Some(50),
        _ => None,
    });
    let digits: Vec<i32> = digits.collect::<Option<_>>()?;
    let value = digits.iter().enumerate().map(|(i, digit)| {
        let smaller = digits.get(i + 1).is_some_and(|next| next > digit);
        if smaller {
            -digit
        } else {
            *digit
        }
    });
    Some(value.sum::<i32>().into())
}

fn title_key(title: &str) -> Key {
    match volume_of(title) {
        Some((name, number)) => (plain(&name), Some(hundredths(number))),
        None => (plain(main_title(title)), None),
    }
}

/// Whether one of these titles is in the other. Very short ones are in many.
fn within(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    short.chars().count() >= 6 && long.contains(short)
}

/// What a book found by a source can be called in a library.
struct Names {
    authors: HashSet<String>,
    keys: HashSet<Key>,
    volume: Option<(String, f64)>,
}

impl Names {
    /// Nothing for a book without an author, or that holds several volumes.
    fn of(work: &Work) -> Option<Self> {
        let titles = || [Some(&work.title), work.original_title.as_ref()];
        let mut keys: HashSet<Key> = titles()
            .into_iter()
            .flatten()
            .map(|title| title_key(title))
            .collect();
        let position = match &work.position {
            Some(position) => {
                let position = position.trim().parse::<f64>().ok();
                Some(position.filter(|p| p.is_finite())?)
            }
            None => None,
        };
        let volume = match (&work.series, position) {
            (Some(series), Some(position)) => Some((series.clone(), position)),
            _ => titles().into_iter().flatten().find_map(|t| volume_of(t)),
        };
        // "Saga, tome 3" may be in a book that is only called "Saga".
        let whole = titles().into_iter().flatten().filter_map(|t| volume_of(t));
        let whole: Vec<Key> = whole.map(|(name, _)| (plain(&name), None)).collect();
        if let Some((series, number)) = &volume {
            // The first volume often has the name of the series, which sources
            // may only give in another language.
            let names: Vec<String> = keys.iter().map(|(name, _)| name.clone()).collect();
            let number = Some(hundredths(*number));
            keys.extend(names.into_iter().map(|name| (name, number)));
            keys.insert((plain(series), number));
        }
        keys.extend(whole);
        keys.retain(|(name, _)| !name.is_empty());
        let authors = work.authors.iter().map(|name| Field::Authors.key(name));
        let authors: HashSet<String> = authors.filter(|name| !name.is_empty()).collect();
        (!authors.is_empty() && !keys.is_empty()).then_some(Self {
            authors,
            keys,
            volume,
        })
    }
}

#[derive(sqlx::FromRow)]
struct Owned {
    title: String,
    authors: Vec<String>,
    series: Option<String>,
    series_index: f64,
    /// Whether the user knows it, and is not only able to open it.
    known: bool,
    refused: bool,
}

/// The books that a user can open, and those that they know or refused.
#[derive(Default)]
struct Shelf {
    isbns: HashSet<String>,
    /// By author.
    keys: HashMap<String, HashSet<Key>>,
    /// By author, those that a title alone may stand for.
    series: HashMap<String, HashSet<String>>,
    /// Last volume that the user knows.
    last: HashMap<String, f64>,
    refused_series: HashSet<String>,
}

impl Shelf {
    /// Only what has an author or an ISBN in common with these works.
    async fn load(
        pool: &PgPool,
        user: Uuid,
        works: impl Iterator<Item = &Work> + Clone,
    ) -> sqlx::Result<Self> {
        // Those that they can open, then those that they know in others.
        const AUTHORS: &str = "SELECT v.id, v.name FROM authors v \
             JOIN library_members m ON m.library_id = v.library_id AND m.user_id = $1 \
             UNION SELECT v.id, v.name FROM authors v \
             JOIN book_authors l ON l.author_id = v.id WHERE l.book_id IN (";
        const KNOWN: &str = "SELECT book_id FROM reading_status WHERE user_id = $1 \
             UNION SELECT book_id FROM appreciations WHERE user_id = $1 AND criterion <> 'ebook' \
             UNION SELECT book_id FROM dismissals WHERE user_id = $1";
        let wanted: HashSet<String> = works
            .clone()
            .flat_map(|work| &work.authors)
            .map(|name| Field::Authors.key(name))
            .collect();
        let sql = format!("{AUTHORS}{KNOWN})");
        // One by one: libraries can have more of them than there is memory for.
        let mut all = sqlx::query_as::<_, (Uuid, String)>(sqlx::AssertSqlSafe(sql))
            .bind(user)
            .fetch(pool);
        let mut authors = Vec::new();
        while let Some((id, name)) = all.try_next().await? {
            if authors.len() < MAX_AUTHORS && wanted.contains(&Field::Authors.key(&name)) {
                authors.push(id);
            }
        }
        drop(all);
        let owned: Vec<Owned> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "WITH known AS ({KNOWN}) (SELECT b.title, \
               ARRAY(SELECT v.name FROM book_authors l JOIN authors v ON v.id = l.author_id \
                 WHERE l.book_id = b.id AND v.id = ANY($2)) AS authors, \
               (SELECT v.name FROM series v WHERE v.id = b.series_id) AS series, b.series_index, \
               EXISTS (SELECT 1 FROM known k WHERE k.book_id = b.id) AS known, \
               EXISTS (SELECT 1 FROM dismissals d WHERE d.book_id = b.id AND d.user_id = $1) \
                 AS refused \
             FROM books b \
             WHERE b.id IN (SELECT book_id FROM book_authors WHERE author_id = ANY($2)) AND ( \
               b.id IN (SELECT book_id FROM known) OR b.deleted_at IS NULL AND EXISTS ( \
                 SELECT 1 FROM library_members m \
                 WHERE m.library_id = b.library_id AND m.user_id = $1)) \
             ORDER BY known DESC LIMIT {MAX_OWNED}) \
             UNION ALL SELECT title, authors, series, 0, FALSE, TRUE FROM absent_dismissals \
             WHERE user_id = $1"
        )))
        .bind(user)
        .bind(authors)
        .fetch_all(pool)
        .await?;

        let mut shelf = Self::default();
        for book in owned {
            shelf.add(book);
        }
        let isbns: HashSet<&String> = works.flat_map(|work| &work.isbns).collect();
        let isbns: Vec<&String> = isbns.into_iter().collect();
        let isbns: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "WITH own AS ( \
               SELECT b.id, regexp_replace(upper(i.val), '[^0-9X]', '', 'g') AS isbn \
               FROM book_identifiers i JOIN books b ON b.id = i.book_id \
               WHERE i.type = 'isbn' AND (b.id IN ({KNOWN}) OR b.deleted_at IS NULL AND EXISTS ( \
                 SELECT 1 FROM library_members m \
                 WHERE m.library_id = b.library_id AND m.user_id = $1))) \
             SELECT DISTINCT isbn FROM own WHERE isbn = ANY($2)"
        )))
        .bind(user)
        .bind(isbns)
        .fetch_all(pool)
        .await?;
        shelf.isbns.extend(isbns);
        Ok(shelf)
    }

    fn add(&mut self, book: Owned) {
        let mut keys = vec![title_key(&book.title)];
        if let Some(series) = &book.series {
            let series = plain(series);
            if book.refused {
                self.refused_series.insert(series.clone());
            }
            if book.known {
                let last = self.last.entry(series.clone()).or_insert(f64::MIN);
                *last = last.max(book.series_index);
            }
            keys.push((series, Some(hundredths(book.series_index))));
        }
        for author in &book.authors {
            let author = Field::Authors.key(author);
            if let Some(series) = &book.series {
                let series = plain(series);
                self.series
                    .entry(author.clone())
                    .or_default()
                    .insert(series);
            }
            let known = self.keys.entry(author).or_default();
            known.extend(keys.iter().cloned());
        }
    }

    fn has(&self, work: &Work, names: &Names) -> bool {
        if let Some((series, _)) = &names.volume {
            if self.refused_series.contains(&plain(series)) {
                return true;
            }
        }
        work.isbns.iter().any(|isbn| self.isbns.contains(isbn))
            || names.authors.iter().any(|author| {
                let same = |keys: &HashSet<Key>| !keys.is_disjoint(&names.keys);
                // The title of a series, without a number: one of its volumes, or all.
                let whole = |series: &HashSet<String>| {
                    let mut keys = names.keys.iter();
                    names.volume.is_none() && keys.any(|(name, _)| series.contains(name))
                };
                // "Bilbo le Hobbit" is "Le Hobbit". A volume has more to tell it by.
                let part = |keys: &HashSet<Key>| {
                    names.volume.is_none()
                        && keys
                            .iter()
                            .any(|(a, _)| names.keys.iter().any(|(b, _)| within(a, b)))
                };
                self.keys
                    .get(author)
                    .is_some_and(|keys| same(keys) || part(keys))
                    || self.series.get(author).is_some_and(whole)
            })
    }

    /// Of each series, only the first volume after those that the user knows.
    fn next_volumes(&self, mut works: Vec<(Work, Names)>) -> Vec<(Work, Names)> {
        let place = |names: &Names| {
            let (series, number) = names.volume.as_ref()?;
            Some((plain(series), *number))
        };
        let mut next: HashMap<String, f64> = HashMap::new();
        for (series, number) in works.iter().filter_map(|(_, names)| place(names)) {
            if self.last.get(&series).is_none_or(|last| number > *last) {
                let next = next.entry(series).or_insert(number);
                *next = next.min(number);
            }
        }
        works.retain(|(_, names)| {
            place(names).is_none_or(|(series, number)| next.get(&series) == Some(&number))
        });
        works
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_are_read_in_titles() {
        for (title, expected) in [
            ("L'Assassin royal, tome 3", Some(("L'Assassin royal", 3.0))),
            (
                "L'Assassin royal, tome IV : Le poison",
                Some(("L'Assassin royal", 4.0)),
            ),
            ("Percy Jackson - Tome 3", Some(("Percy Jackson", 3.0))),
            ("Blacksad T02", Some(("Blacksad", 2.0))),
            ("Été (Vol. 12)", Some(("Été", 12.0))),
            ("1984", None),
            ("The Book Thief", None),
            ("Tome 2", None),
            ("Terminator 2", None),
        ] {
            let expected = expected.map(|(name, number): (&str, f64)| (name.to_string(), number));
            assert_eq!(volume_of(title), expected, "{title}");
        }
    }

    fn work(title: &str, original: &str, series: Option<(&str, &str)>) -> Work {
        Work {
            title: title.to_string(),
            original_title: Some(original.to_string()),
            authors: vec!["Frank Herbert".to_string()],
            series: series.map(|(name, _)| name.to_string()),
            position: series.map(|(_, position)| position.to_string()),
            isbns: vec!["9782221249482".to_string()],
            ..Work::default()
        }
    }

    fn owned(title: &str, series: Option<(&str, f64)>) -> Shelf {
        let mut shelf = Shelf::default();
        shelf.add(Owned {
            title: title.to_string(),
            authors: vec!["Herbert, Frank".to_string()],
            series: series.map(|(name, _)| name.to_string()),
            series_index: series.map_or(1.0, |(_, index)| index),
            known: false,
            refused: false,
        });
        shelf
    }

    #[test]
    fn a_book_is_recognised_under_its_other_names() {
        let has = |shelf: &Shelf, work: Work| {
            let names = Names::of(&work).unwrap();
            shelf.has(&work, &names)
        };
        let first = || work("Dune - Collector", "Dune", Some(("Dune", "1")));
        let second = || work("Le Messie de Dune", "Dune Messiah", Some(("Dune", "2")));
        let alone = || work("La Mort blanche", "White Plague", None);

        let dune = owned("Dune: roman", None);
        assert!(has(&dune, first()) && !has(&dune, second()) && !has(&dune, alone()));
        let messiah = owned("Dune Messiah", None);
        assert!(!has(&messiah, first()) && has(&messiah, second()));
        // Under a title that the source does not know.
        let volume = owned("Tome deux", Some(("Dune", 2.0)));
        assert!(!has(&volume, first()) && has(&volume, second()));
        assert!(has(&volume, work("Dune", "Dune", None)));
        let volume = owned("Dune, tome 2", None);
        assert!(!has(&volume, first()) && has(&volume, second()));

        let whole = owned("La Mort blanche : roman", None);
        assert!(has(&whole, work("La Mort blanche, tome 2", "x", None)));
        assert!(has(&whole, work("Le Livre de la mort blanche", "x", None)));

        let mut other = Shelf::default();
        assert!(!has(&other, alone()));
        other.isbns.insert("9782221249482".to_string());
        assert!(has(&other, alone()));
        // Several volumes in one.
        assert!(Names::of(&work("Dune", "Dune", Some(("Dune", "1-3")))).is_none());
    }

    #[test]
    fn a_word_is_not_a_volume() {
        assert_eq!(volume_of("Saga T02"), Some(("Saga".to_string(), 2.0)));
        for title in ["Saga Tinf", "Saga Tnan", "Saga T1e3", "Saga Tiv"] {
            assert_eq!(volume_of(title), None, "{title}");
        }
        assert!(Names::of(&work("Dune", "Dune", Some(("Dune", "inf")))).is_none());
    }

    #[test]
    fn only_the_next_volume_is_left() {
        let volumes = || {
            let all = ["2", "3", "5"].map(|n| work(n, n, Some(("Dune", n))));
            let named = all.into_iter().map(|w| {
                let names = Names::of(&w).unwrap();
                (w, names)
            });
            named.collect::<Vec<_>>()
        };
        let mut shelf = Shelf::default();
        let next = |shelf: &Shelf| shelf.next_volumes(volumes())[0].0.title.clone();
        assert_eq!(next(&shelf), "2");
        shelf.last.insert("dune".to_string(), 3.0);
        assert_eq!(next(&shelf), "5");
        assert_eq!(shelf.next_volumes(volumes()).len(), 1);
    }
}
