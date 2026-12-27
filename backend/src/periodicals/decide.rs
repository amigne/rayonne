//! Tells whether a document is an issue of a newspaper or a magazine, and which one. The
//! rules are those of `docs/metadata.md`.

use serde_json::{json, Value};
use uuid::Uuid;

use super::clues::{Clues, FILE_NAME, FIRST_PAGE, METADATA};
use super::reading::Reading;
use crate::complete::decide::{Case, Change, Choice, Decision, Doubt, Field, Origin, Reason};
use crate::issues::{span, Frequency, Precision};
use crate::kind::Kind;
use crate::names;
use crate::sources::periodicals::{Answer, Publication};
use crate::sources::plain;

/// A publication of the library.
#[derive(Debug, Default, sqlx::FromRow)]
pub struct Known {
    pub id: Uuid,
    pub name: String,
    pub frequency: Option<Frequency>,
    pub issn: Option<String>,
    pub other_issns: Vec<String>,
    /// That of most of its issues.
    pub kind: Option<Kind>,
    pub editions: Vec<String>,
    /// Whether another document is one of its issues.
    pub has_others: bool,
}

/// How a document was attached to a publication of the library.
#[derive(Debug, PartialEq)]
pub struct Match {
    /// Its place among those that are known.
    pub place: usize,
    pub by_issn: bool,
    /// What follows its name, if it is one of its editions.
    pub edition: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Nature {
    Issue,
    /// Something suggests it, which is not enough.
    Maybe,
    Book,
}

/// Another issue of the same publication.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Sibling {
    pub id: Uuid,
    pub title: String,
    pub number: Option<String>,
    /// As [`crate::issues::read_date`] takes it.
    pub date: Option<String>,
    pub edition: Option<String>,
}

/// The publication of an issue, once found.
#[derive(Default)]
pub struct Found<'a> {
    pub known: Option<&'a Known>,
    pub edition: Option<String>,
    /// If the library does not have it.
    pub answer: Answer,
}

impl Clues {
    /// The names that it can have, the most reliable first.
    fn publications(&self) -> impl Iterator<Item = &str> {
        let declared = self.declared.publication.as_deref();
        let names = self.names.iter().map(|(_, reading)| &*reading.name);
        declared
            .into_iter()
            .chain(names)
            .filter(|name| !plain(name).is_empty())
    }

    /// The name to look for.
    pub fn publication(&self) -> Option<&str> {
        // A name alone can be anything.
        let tells = |reading: &Reading| {
            reading.date.is_some() || reading.number.is_some() || reading.is_special
        };
        let mut named = self.names.iter().filter(|(_, reading)| tells(reading));
        let named = named.find(|(_, reading)| !plain(&reading.name).is_empty());
        let named = named.map(|(_, reading)| &*reading.name);
        let declared = self.declared.publication.as_deref();
        declared.or(named).or_else(|| self.publications().next())
    }

    /// The year of the issue, to choose between publications with the same name.
    pub fn year(&self) -> Option<i64> {
        let names = self.names.iter().map(|(_, reading)| reading);
        let mut dates = names
            .chain(&self.page)
            .filter_map(|reading| reading.date.as_ref());
        dates.find_map(|date| date.text.get(..4)?.parse().ok())
    }
}

/// Finds the publication among those of the library.
pub fn attach(clues: &Clues, known: &[Known]) -> Option<Match> {
    let found = |place, by_issn| Match {
        place,
        by_issn,
        edition: None,
    };
    for issn in &clues.issns {
        let has = |k: &Known| k.issn.as_ref() == Some(issn) || k.other_issns.contains(issn);
        if let Some(place) = known.iter().position(has) {
            return Some(found(place, true));
        }
    }
    let same = |a: &str, b: &str| plain(a) == plain(b);
    let alike = |a: &str, b: &str| names::alike(names::Field::Series, a, b);
    for name in clues.publications() {
        let exact = known.iter().position(|k| same(&k.name, name));
        let place = exact.or_else(|| known.iter().position(|k| alike(&k.name, name)));
        if let Some(place) = place {
            return Some(found(place, false));
        }
        // "24 heures Lausanne", if it has such an edition.
        let whole = plain(name);
        for (place, k) in known.iter().enumerate() {
            let rest = whole.strip_prefix(&plain(&k.name)).unwrap_or_default();
            let edition = k.editions.iter().find(|edition| plain(edition) == rest);
            if let Some(edition) = edition.filter(|_| !rest.is_empty()) {
                return Some(Match {
                    edition: Some(edition.clone()),
                    ..found(place, false)
                });
            }
        }
    }
    // On its first page. Short names are also words.
    let shown = known
        .iter()
        .enumerate()
        .filter(|(_, k)| plain(&k.name).chars().count() >= 4 && clues.shows(&k.name));
    let longest = shown.max_by_key(|(_, k)| k.name.len());
    longest.map(|(place, _)| found(place, false))
}

pub fn nature(clues: &Clues, attached: Option<&Match>, has_isbn: bool) -> Nature {
    let is_sure = |reading: &Reading| {
        let date = reading.date.as_ref().filter(|date| !date.unsure);
        date.filter(|date| matches!(date.precision, Precision::Day | Precision::Week))
            .map(|date| date.text.clone())
    };
    let dates = clues
        .names
        .iter()
        .filter_map(|(_, reading)| is_sure(reading));
    let dates: Vec<String> = dates.collect();
    let is_dated = !dates.is_empty();
    if clues.declared.kind.is_some() {
        return Nature::Issue;
    }
    if clues.is_article {
        return Nature::Book;
    }
    // Books have another kind of barcode.
    if clues.has_barcode {
        return Nature::Issue;
    }
    // An issue has none, and the collections of publishers have an ISSN.
    if has_isbn {
        return match attached.is_some() && is_dated {
            true => Nature::Issue,
            false => Nature::Book,
        };
    }
    if clues.declared.publication.is_some() {
        return Nature::Issue;
    }
    let has_issn = !clues.issns.is_empty();
    let is_numbered = (clues.names.iter()).any(|(_, r)| r.number.is_some() || r.date.is_some());
    let is_known = attached.is_some();
    let signs = [
        has_issn,
        is_known,
        is_dated || is_numbered,
        !clues.page.is_empty(),
    ];
    let signs = signs.iter().filter(|sign| **sign).count();
    if (has_issn || is_known) && signs > 1 {
        return Nature::Issue;
    }
    // The first page says the same as the name of the file.
    let mut names = clues
        .names
        .iter()
        .filter_map(|(_, r)| Some((r, is_sure(r)?)));
    let is_confirmed = names.any(|(reading, date)| {
        clues.shows(&reading.name)
            && clues
                .page
                .iter()
                .any(|r| is_sure(r).as_ref() == Some(&date))
    });
    if is_confirmed {
        return Nature::Issue;
    }
    match has_issn || is_known || is_dated {
        true => Nature::Maybe,
        false => Nature::Book,
    }
}

/// The doubt about a book that can be an issue.
pub fn suspicion(clues: &Clues) -> Doubt {
    let is_daily = clues.declared.kind == Some(Kind::Newspaper);
    let kinds = match is_daily {
        true => [Kind::Newspaper, Kind::Magazine],
        false => [Kind::Magazine, Kind::Newspaper],
    };
    let choices = kinds.map(|kind| Choice {
        value: json!(kind),
        sources: Vec::new(),
    });
    Doubt {
        field: Field::Type,
        reason: Reason::Periodical,
        choices: choices.to_vec(),
        can_be_settled: false,
    }
}

/// A value, and where it was read.
struct Said {
    from: &'static str,
    value: String,
    /// It can also be another one.
    unsure: bool,
}

/// What was read of a field.
#[derive(Default)]
struct Picked {
    value: Option<String>,
    doubt: Option<(Reason, Vec<Choice>)>,
}

/// Chooses between values. Those of the names and of the metadata win over those of the
/// first page, which can be about something else.
fn pick(said: Vec<Said>, is_same: impl Fn(&str, &str) -> bool) -> Picked {
    let mut groups: Vec<Vec<Said>> = Vec::new();
    for one in said {
        let fits = |group: &&mut Vec<Said>| group.iter().all(|o| is_same(&o.value, &one.value));
        match groups.iter_mut().find(fits) {
            Some(group) => group.push(one),
            None => groups.push(vec![one]),
        }
    }
    let is_sure = |group: &Vec<Said>| group.iter().any(|one| !one.unsure);
    if groups.iter().any(is_sure) {
        groups.retain(is_sure);
    }
    // The most precise way of saying the same.
    let best = |group: &Vec<Said>| {
        let longest = group.iter().rev().max_by_key(|one| one.value.len());
        longest.map(|one| one.value.clone()).unwrap_or_default()
    };
    if let [only] = &groups[..] {
        if is_sure(only) {
            return Picked {
                value: Some(best(only)),
                doubt: None,
            };
        }
    }
    let choices = groups.iter().map(|group| {
        let mut sources: Vec<String> = Vec::new();
        for one in group {
            if !sources.iter().any(|from| from == one.from) {
                sources.push(one.from.to_string());
            }
        }
        Choice {
            value: json!(best(group)),
            sources,
        }
    });
    let choices: Vec<Choice> = choices.collect();
    if choices.is_empty() {
        return Picked::default();
    }
    let named = groups
        .iter()
        .find(|group| is_sure(group) && group.iter().any(|one| one.from != FIRST_PAGE));
    Picked {
        value: named.map(best),
        doubt: Some(match named {
            Some(_) => (Reason::Disagree, choices),
            None => (Reason::Several, choices),
        }),
    }
}

/// All the readings, with their origin.
fn readings(clues: &Clues) -> impl Iterator<Item = (&'static str, &Reading)> {
    let names = clues.names.iter().map(|(from, reading)| (*from, reading));
    names.chain(clues.page.iter().map(|reading| (FIRST_PAGE, reading)))
}

fn date(clues: &Clues, frequency: Option<Frequency>) -> Picked {
    let suits = |precision| frequency.is_none_or(|f| f.suits(precision));
    let mut said = Vec::new();
    let mut add = |from, value: String, unsure| {
        said.push(Said {
            from,
            value,
            unsure,
        });
    };
    let declared = clues.declared.date.as_deref().and_then(|date| {
        let day = date.get(..10).unwrap_or(date);
        let (_, precision) = crate::issues::read_date(day)?;
        suits(precision).then(|| day.to_string())
    });
    if let Some(date) = declared {
        add(METADATA, date, false);
    }
    for (from, reading) in readings(clues) {
        let Some(when) = &reading.date else { continue };
        match when.precision {
            Precision::Month if when.unsure => {
                // Otherwise it is the number of the issue in the year.
                if frequency == Some(Frequency::Monthly) {
                    add(from, when.text.clone(), false);
                }
            }
            precision if !suits(precision) => {}
            _ => {
                add(from, when.text.clone(), when.unsure);
                if when.unsure {
                    let (year, rest) = when.text.split_at(4);
                    let (month, day) = (&rest[1..3], &rest[4..6]);
                    add(from, format!("{year}-{day}-{month}"), true);
                }
            }
        }
    }
    pick(said, |a, b| {
        let both = span(a).zip(span(b));
        both.is_some_and(|((a, b), (c, d))| a <= c && d <= b || c <= a && b <= d)
    })
}

fn number(clues: &Clues, frequency: Option<Frequency>, is_named: bool) -> Picked {
    let mut said = Vec::new();
    let mut add = |from, value: &str| {
        said.push(Said {
            from,
            value: value.to_string(),
            unsure: false,
        });
    };
    if let Some(number) = &clues.declared.number {
        add(METADATA, number);
    }
    for (from, reading) in readings(clues) {
        if let Some(number) = &reading.number {
            add(from, number);
        } else if let Some(when) = &reading.date {
            let is_number = when.unsure && when.precision == Precision::Month;
            if is_number && frequency != Some(Frequency::Monthly) {
                let (year, number) = when.text.split_at(4);
                let number = number.trim_start_matches(['-', '0']);
                add(from, &format!("{year}/{number}"));
            }
        }
    }
    if said.is_empty() && is_named {
        let bare = clues
            .names
            .iter()
            .find_map(|(from, r)| Some((*from, r.bare.clone()?)));
        said.extend(bare.map(|(from, value)| Said {
            from,
            value,
            unsure: false,
        }));
    }
    pick(said, |a, b| {
        let last = |text: &str| text.rsplit('/').next().unwrap_or_default().to_string();
        let (a, b) = (last(a), last(b));
        let starts = |a: &str, b: &str| b.strip_prefix(a).is_some_and(|b| b.starts_with('-'));
        a == b || starts(&a, &b) || starts(&b, &a)
    })
}

/// What to write about an issue, and what is doubtful.
pub fn decide(
    case: &Case,
    kind: Kind,
    clues: &Clues,
    found: &Found,
    siblings: &[Sibling],
) -> Decision {
    let mut decision = Decision::default();
    let doubt = |field, reason, choices: Vec<Choice>| Doubt {
        field,
        reason,
        can_be_settled: choices.len() > 1,
        choices,
    };
    let mut change = |field, value: Value, sources: Vec<String>| {
        if case.is_open(field) && case.current.get(&field) != Some(&value).filter(|v| !v.is_null())
        {
            let origin = match sources.is_empty() {
                true => Origin::File,
                false => Origin::Source,
            };
            decision.changes.push(Change {
                field,
                value,
                sources,
                origin,
            });
        }
    };

    // The publication.
    let best = found.answer.found.first();
    let is_new_type = !kind.is_periodical();
    let guessed = || match found
        .known
        .and_then(|k| k.kind)
        .or(best.and_then(|p| p.kind))
    {
        Some(kind) => kind,
        None => match (clues.declared.kind, best.and_then(|p| p.frequency)) {
            (Some(kind), _) => kind,
            (None, Some(Frequency::Daily)) => Kind::Newspaper,
            _ => Kind::Magazine,
        },
    };
    let mut doubts = Vec::new();
    // Also when it was recognised before, and nobody confirmed it.
    let is_unconfirmed = case.origins.contains_key(&Field::Type) && case.is_open(Field::Type);
    if is_new_type || is_unconfirmed {
        let own = match is_new_type {
            true => guessed(),
            false => kind,
        };
        change(Field::Type, json!(own), Vec::new());
        if !found.known.is_some_and(|known| known.has_others) {
            let choices = vec![Choice {
                value: json!(own),
                sources: Vec::new(),
            }];
            doubts.push(doubt(Field::Type, Reason::Periodical, choices));
        }
    }
    let settled = || {
        case.current
            .get(&Field::Series)
            .filter(|_| !case.is_open(Field::Series))
    };
    let mut has_publication = settled().is_some();
    if !has_publication {
        has_publication = publication(clues, found, &mut change, &mut doubts);
    }
    let (publisher, language) = (
        best.and_then(|p| p.publisher.as_ref()),
        best.and_then(|p| p.language),
    );
    let sources = |p: &Publication| {
        p.sources
            .iter()
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>()
    };
    if let Some(best) = best.filter(|_| found.answer.found.len() == 1) {
        for (field, value) in [
            (Field::Publisher, publisher.map(|name| json!(name))),
            (Field::Languages, language.map(|code| json!([code]))),
        ] {
            if let (Some(value), None) = (value, case.current.get(&field)) {
                change(field, value, sources(best));
            }
        }
    }

    // The issue.
    let known = found.known.and_then(|known| known.frequency);
    let only = best.filter(|_| found.answer.found.len() == 1);
    let frequency = known.or(only.and_then(|p| p.frequency));
    let new_frequency = frequency.filter(|_| found.known.is_none());
    let is_named = has_publication;
    let edition = clues
        .names
        .iter()
        .find_map(|(_, reading)| reading.edition.clone());
    let edition = edition.or_else(|| found.edition.clone());
    let mut own = Sibling {
        id: Uuid::nil(),
        title: String::new(),
        number: None,
        date: None,
        edition: None,
    };
    for (field, picked, own) in [
        (
            Field::Number,
            number(clues, frequency, is_named),
            &mut own.number,
        ),
        (Field::Pubdate, date(clues, frequency), &mut own.date),
        (
            Field::Edition,
            Picked {
                value: edition,
                doubt: None,
            },
            &mut own.edition,
        ),
    ] {
        let current = case.current.get(&field).and_then(Value::as_str);
        if !case.is_open(field) {
            *own = current.map(str::to_string);
            continue;
        }
        *own = picked.value.clone();
        // What the file says of its date is often that of its making.
        match &picked.value {
            Some(value) => change(field, json!(value), Vec::new()),
            None => change(field, Value::Null, Vec::new()),
        }
        if let Some((reason, choices)) = picked.doubt {
            doubts.push(doubt(field, reason, choices));
        } else if field == Field::Pubdate && picked.value.is_none() {
            doubts.push(doubt(field, Reason::Missing, Vec::new()));
        }
    }
    if has_publication && !case.title_built {
        change(Field::Title, json!(""), Vec::new());
    }
    // Those of the program that made the file.
    change(Field::Authors, Value::Null, Vec::new());

    // Among the others.
    let twin = siblings.iter().find(|other| is_duplicate(&own, other));
    // Someone may have said that both are right.
    if let Some(other) = twin.filter(|_| case.is_open(Field::Record)) {
        let choices = vec![Choice {
            value: json!({ "book": other.id, "title": other.title }),
            sources: Vec::new(),
        }];
        doubts.push(doubt(Field::Record, Reason::Duplicate, choices));
    } else if twin.is_none() && !in_order(&own, siblings) {
        for field in [Field::Number, Field::Pubdate] {
            if !doubts.iter().any(|doubt| doubt.field == field) && case.is_open(field) {
                doubts.push(doubt(field, Reason::Order, Vec::new()));
            }
        }
    }
    decision.frequency = new_frequency;
    decision.doubts = doubts;
    decision
}

/// Writes the publication, and tells whether there is one.
fn publication(
    clues: &Clues,
    found: &Found,
    change: &mut impl FnMut(Field, Value, Vec<String>),
    doubts: &mut Vec<Doubt>,
) -> bool {
    let named = |name: &str| json!({ "name": name, "index": null });
    let mut add = |reason, choices: Vec<Choice>| {
        doubts.push(Doubt {
            field: Field::Series,
            reason,
            can_be_settled: choices.len() > 1,
            choices,
        });
    };
    if let Some(known) = found.known {
        change(Field::Series, named(&known.name), Vec::new());
        return true;
    }
    let own = clues.publication();
    let of_file = |name: &str| Choice {
        value: named(name),
        sources: vec![FILE_NAME.to_string()],
    };
    let of_catalogue = |p: &Publication| Choice {
        value: json!({ "name": p.name, "index": null, "issn": p.issn }),
        sources: p.sources.iter().map(|(id, _)| id.clone()).collect(),
    };
    let all: Vec<Choice> = found.answer.found.iter().map(of_catalogue).collect();
    match (&found.answer.found[..], own) {
        ([only], own) => {
            let differs = |own: &&str| !names::alike(names::Field::Series, own, &only.name);
            change(Field::Series, named(&only.name), all[0].sources.clone());
            match own.filter(differs) {
                Some(own) => add(Reason::Disagree, vec![all[0].clone(), of_file(own)]),
                None if !found.answer.by_issn => add(Reason::Alone, all),
                None => {}
            }
            true
        }
        ([first, ..], _) => {
            // They have the same name, and nothing tells which one it is.
            change(Field::Series, named(&first.name), all[0].sources.clone());
            add(Reason::Publications, all);
            true
        }
        ([], Some(own)) => {
            change(Field::Series, named(own), Vec::new());
            let reason = match found.answer.failed {
                true => Reason::Unanswered,
                false => Reason::NotFound,
            };
            add(reason, Vec::new());
            true
        }
        ([], None) => {
            add(Reason::Missing, Vec::new());
            false
        }
    }
}

fn is_duplicate(own: &Sibling, other: &Sibling) -> bool {
    let is_told = own.number.is_some() || own.date.is_some();
    let edition = |edition: &Option<String>| edition.as_deref().map(plain);
    is_told
        && own.number == other.number
        && own.date == other.date
        && edition(&own.edition) == edition(&other.edition)
}

/// Whether a number and a date follow the order of the closest issues. Numbers can start
/// again each year.
fn in_order(own: &Sibling, others: &[Sibling]) -> bool {
    /// The year of the number if it has one, and the number.
    fn number(issue: &Sibling) -> Option<(Option<i64>, i64)> {
        let text = issue.number.as_deref()?;
        let (year, rest) = match text.split_once('/') {
            Some((year, rest)) => (Some(year.parse().ok()?), rest),
            None => (None, text),
        };
        let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
        Some((year, digits.parse().ok()?))
    }
    let when = |issue: &Sibling| span(issue.date.as_deref()?);
    let year = |issue: &Sibling| issue.date.as_ref()?.get(..4)?.parse::<i64>().ok();
    let (Some(at), Some(own_number)) = (when(own), number(own)) else {
        return true;
    };
    let follows = |a: &Sibling, b: &Sibling| {
        let (Some((of_a, a_number)), Some((of_b, b_number))) = (number(a), number(b)) else {
            return true;
        };
        match (of_a, of_b) {
            (Some(of_a), Some(of_b)) => (of_a, a_number) < (of_b, b_number),
            (None, None) => a_number < b_number || year(a) < year(b) && b_number <= 366,
            _ => true,
        }
    };
    let same_edition = others.iter().filter(|other| {
        let edition = |issue: &Sibling| issue.edition.as_deref().map(plain);
        edition(own) == edition(other)
            && number(other).is_some_and(|n| n.0.is_some() == own_number.0.is_some())
    });
    let mut before: Option<((i64, i64), &Sibling)> = None;
    let mut after: Option<((i64, i64), &Sibling)> = None;
    for other in same_edition {
        let Some(then) = when(other) else { continue };
        if then.1 < at.0 {
            if before.is_none_or(|(known, _)| known < then) {
                before = Some((then, other));
            }
        } else if then.0 > at.1 {
            if after.is_none_or(|(known, _)| known > then) {
                after = Some((then, other));
            }
        } else if at == then && at.0 == at.1 && number(other) != Some(own_number) {
            // Two numbers on the same day.
            return false;
        }
    }
    before.is_none_or(|(_, other)| follows(other, own))
        && after.is_none_or(|(_, other)| follows(own, other))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(number: &str, date: &str) -> Sibling {
        let text = |text: &str| (!text.is_empty()).then(|| text.to_string());
        Sibling {
            id: Uuid::nil(),
            title: String::new(),
            number: text(number),
            date: text(date),
            edition: None,
        }
    }

    #[test]
    fn numbers_and_dates_follow_each_other() {
        let known = [
            issue("51", "2025-12-18"),
            issue("10", "2026-03-05"),
            issue("12", "2026-03-19"),
        ];
        for (number, date, expected) in [
            ("11", "2026-03-12", true),
            ("13", "2026-03-26", true),
            ("1", "2026-01-01", true),
            ("52", "2025-12-25", true),
            ("9", "2026-03-12", false),
            ("12", "2026-03-12", false),
            ("12-13", "2026-03-12", false),
            ("14", "2026-03-19", false),
            ("11", "2026-W11", true),
            ("14", "2026-W11", false),
            ("", "2026-03-12", true),
            ("99", "", true),
            ("2026/99", "2026-03-12", true),
        ] {
            assert_eq!(
                in_order(&issue(number, date), &known),
                expected,
                "{number} {date}"
            );
        }
        let of_years = [
            issue("2025/52", "2025-12-25"),
            issue("2026/2", "2026-01-08"),
        ];
        assert!(in_order(&issue("2026/1", "2026-01-01"), &of_years));
        assert!(!in_order(&issue("2025/51", "2026-01-01"), &of_years));
    }

    #[test]
    fn another_edition_is_not_a_duplicate() {
        let one = issue("12", "2026-03-19");
        assert!(is_duplicate(&one, &one));
        let mut other = one.clone();
        other.edition = Some("Lausanne".to_string());
        assert!(!is_duplicate(&one, &other));
        assert!(!is_duplicate(&issue("", ""), &issue("", "")));
        assert!(!is_duplicate(&one, &issue("12", "")));
    }
}
