//! Chooses the values of a record among those of its file and of the sources, and tells
//! which ones are doubtful. The rules are those of `docs/metadata.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::covers::Proposed;
use crate::issues::Frequency;
use crate::languages;
use crate::names;
use crate::sources::{main_title, plain};

/// What the procedure looks after, in the order in which it is shown.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Field {
    /// The book as a whole, that no source knows.
    Record,
    Type,
    Title,
    Authors,
    Roles,
    /// With the number of the book: `{"name", "index"}`. It is the publication of an
    /// issue.
    Series,
    /// Of an issue, as is the edition.
    Number,
    Edition,
    Publisher,
    Pubdate,
    Languages,
    Isbn,
    Comments,
    Tags,
    /// Not a value: see `covers`.
    Cover,
}

impl Field {
    /// Those that have a value to compare.
    pub const ALL: [Self; 13] = [
        Self::Type,
        Self::Title,
        Self::Authors,
        Self::Roles,
        Self::Series,
        Self::Number,
        Self::Edition,
        Self::Publisher,
        Self::Pubdate,
        Self::Languages,
        Self::Isbn,
        Self::Comments,
        Self::Tags,
    ];

    /// Whether sources tell it about books.
    fn is_of_book(self) -> bool {
        !matches!(self, Self::Type | Self::Number | Self::Edition)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Record => "record",
            Self::Type => "type",
            Self::Title => "title",
            Self::Authors => "authors",
            Self::Roles => "roles",
            Self::Series => "series",
            Self::Number => "number",
            Self::Edition => "edition",
            Self::Publisher => "publisher",
            Self::Pubdate => "pubdate",
            Self::Languages => "languages",
            Self::Isbn => "isbn",
            Self::Comments => "comments",
            Self::Tags => "tags",
            Self::Cover => "cover",
        }
    }

    /// Whether it changes from an edition of the book to another.
    fn is_of_edition(self) -> bool {
        matches!(self, Self::Publisher | Self::Pubdate | Self::Isbn)
    }

    /// Whether a record without it is worth a look.
    fn is_expected(self) -> bool {
        matches!(
            self,
            Self::Authors | Self::Publisher | Self::Pubdate | Self::Languages
        )
    }
}

/// Values by field. Those that are empty are absent.
pub type Values = BTreeMap<Field, Value>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Origin {
    File,
    Source,
    Ai,
    /// Written by the AI about a document that no source knows.
    AiAlone,
    Person,
}

/// What a source says of the book.
#[derive(Clone, Debug)]
pub struct Said {
    pub source: String,
    /// Otherwise by title and author, and it can be another edition.
    pub by_isbn: bool,
    pub values: Values,
    pub cover: Option<Proposed>,
}

#[derive(Default)]
pub struct Case {
    pub current: Values,
    /// Where the current values come from, and whether someone confirmed them. Nobody
    /// knows for those that are absent, such as those of Calibre.
    pub origins: BTreeMap<Field, (Origin, bool)>,
    pub said: Vec<Said>,
    /// ISBNs that the file names, without telling which one is its own.
    pub candidates: Vec<String>,
    /// Some sources gave no answer, even later.
    pub unanswered: bool,
    /// The title of an issue is already made from the rest.
    pub title_built: bool,
    /// The title is only the name of the file.
    pub title_is_file_name: bool,
    /// What the file of an issue says of it, for the AI.
    pub about: Option<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Reason {
    /// Sources give different values.
    Disagree,
    /// It can be that of another edition.
    Edition,
    /// Only one source has it, and it was found by its title.
    Alone,
    /// The file names several.
    Several,
    /// Nobody has it.
    Missing,
    NotFound,
    Unanswered,
    /// It can be an issue of a newspaper or a magazine.
    Periodical,
    /// Several publications have this name.
    Publications,
    /// The number and the date do not follow those of the other issues.
    Order,
    /// The library already has this issue.
    Duplicate,
    /// The AI wrote it, and no source knows the document.
    AiAlone,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub value: Value,
    /// `file`, or identifiers of sources.
    pub sources: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct Change {
    pub field: Field,
    pub value: Value,
    pub sources: Vec<String>,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Doubt {
    pub field: Field,
    pub reason: Reason,
    pub choices: Vec<Choice>,
    /// The AI may choose: whatever it does, the value is not about another edition.
    pub can_be_settled: bool,
}

#[derive(Debug, Default, PartialEq)]
pub struct Decision {
    pub changes: Vec<Change>,
    pub doubts: Vec<Doubt>,
    /// The fields whose value the AI chose, with those between which it did.
    pub chosen: BTreeMap<Field, Vec<Choice>>,
    /// The best ones first.
    pub covers: Vec<Proposed>,
    /// Of the publication of an issue, if nobody told it.
    pub frequency: Option<Frequency>,
}

/// Values that do not contradict each other.
struct Group<'a> {
    members: Vec<Member<'a>>,
}

#[derive(Clone, Copy)]
struct Member<'a> {
    source: &'a str,
    by_isbn: bool,
    value: &'a Value,
}

pub const FILE: &str = "file";

/// Whether a value comes from the document, and not from a source.
pub fn is_own(source: &str) -> bool {
    use crate::periodicals::clues;
    [
        FILE,
        clues::FILE_NAME,
        clues::TITLE,
        clues::METADATA,
        clues::FIRST_PAGE,
    ]
    .contains(&source)
}

impl Case {
    fn is_settled(&self, field: Field) -> bool {
        let origin = self.origins.get(&field);
        origin.is_some_and(|(origin, confirmed)| *origin == Origin::Person || *confirmed)
    }

    /// Whether the procedure can write a field.
    pub fn is_open(&self, field: Field) -> bool {
        !self.is_settled(field)
            && (self.origins.contains_key(&field)
                || !self.current.contains_key(&field)
                // Those of Calibre are only guessed.
                || field == Field::Type)
    }

    pub fn decide(&self) -> Decision {
        let mut decision = Decision::default();
        let mut exact = self.said.iter().filter(|said| said.by_isbn);
        let language = self
            .current
            .get(&Field::Languages)
            .or_else(|| exact.find_map(|said| said.values.get(&Field::Languages)));
        // By its title, a translation is another book.
        let same_language = |said: &&Said| {
            let own = said.values.get(&Field::Languages);
            said.by_isbn
                || own
                    .zip(language)
                    .is_none_or(|(a, b)| same(Field::Languages, a, b))
        };
        let said: Vec<&Said> = self.said.iter().filter(same_language).collect();
        let suspect = self.is_suspect(&said);
        if said.is_empty() && !self.is_settled(Field::Record) {
            let reason = match self.unanswered {
                true => Reason::Unanswered,
                false => Reason::NotFound,
            };
            decision.doubts.push(Doubt {
                field: Field::Record,
                reason,
                choices: Vec::new(),
                can_be_settled: false,
            });
        }
        // The cover of another book is worse than none.
        if !suspect {
            decision.covers = said.iter().filter_map(|said| said.cover.clone()).collect();
            decision.covers.sort_by_key(|cover| !cover.is_exact);
        }
        for field in Field::ALL {
            if !field.is_of_book() || !self.is_open(field) {
                continue;
            }
            match field {
                Field::Isbn => decision.doubts.extend(self.isbn(&said)),
                // Without roles, these people are among the authors.
                Field::Authors if self.takes_roles(&said) => {}
                _ => self.settle(field, &said, suspect, &mut decision),
            }
        }
        decision
    }

    fn takes_roles(&self, said: &[&Said]) -> bool {
        !self.current.contains_key(&Field::Authors)
            && self.is_open(Field::Roles)
            && said.iter().any(|s| s.values.contains_key(&Field::Roles))
    }

    /// Whether the sources that have this ISBN speak of another book than the file: one
    /// of the two is wrong, however many they are.
    fn is_suspect(&self, said: &[&Said]) -> bool {
        let own = |field| self.current.get(&field);
        let differs = |said: &Said, field| {
            let both = own(field).zip(said.values.get(&field));
            both.is_some_and(|(own, other)| !same(field, own, other))
        };
        let agrees = |said: &Said, field| {
            let both = own(field).zip(said.values.get(&field));
            both.is_some_and(|(own, other)| same(field, own, other))
        };
        // Another source knows the book of the file, such as another one of the series.
        let is_known = said.iter().any(|said| {
            !said.by_isbn && agrees(said, Field::Title) && agrees(said, Field::Authors)
        });
        let mut exact = said.iter().filter(|said| said.by_isbn).peekable();
        exact.peek().is_some()
            && exact.all(|said| {
                differs(said, Field::Title) && (is_known || differs(said, Field::Authors))
            })
    }

    /// An ISBN that is not sure is never written.
    fn isbn(&self, said: &[&Said]) -> Option<Doubt> {
        if self.current.contains_key(&Field::Isbn) {
            return None;
        }
        let mut choices: Vec<Choice> = Vec::new();
        let named = self.candidates.iter().map(|isbn| (FILE, json!(isbn)));
        let found = said.iter().filter_map(|said| {
            let isbn = said.values.get(&Field::Isbn)?;
            Some((said.source.as_str(), isbn.clone()))
        });
        for (source, value) in named.chain(found) {
            match choices.iter_mut().find(|choice| choice.value == value) {
                Some(choice) => choice.sources.push(source.to_string()),
                None => choices.push(Choice {
                    value,
                    sources: vec![source.to_string()],
                }),
            }
        }
        let reason = match self.candidates.is_empty() {
            true => Reason::Edition,
            false => Reason::Several,
        };
        (!choices.is_empty()).then_some(Doubt {
            field: Field::Isbn,
            reason,
            choices,
            can_be_settled: false,
        })
    }

    fn settle(&self, field: Field, said: &[&Said], suspect: bool, decision: &mut Decision) {
        let current = self.current.get(&field);
        let mut members: Vec<Member> = said
            .iter()
            .filter_map(|said| {
                Some(Member {
                    source: &said.source,
                    by_isbn: said.by_isbn,
                    value: said.values.get(&field)?,
                })
            })
            .collect();
        members.sort_by_key(|member| !member.by_isbn);
        let mut change = |member: &Member, sources: Vec<String>| {
            if current.is_none_or(|current| !is_alike(field, current, member.value)) {
                decision.changes.push(Change {
                    field,
                    value: member.value.clone(),
                    sources,
                    origin: Origin::Source,
                });
            }
        };
        let Some(first) = members.first() else {
            if current.is_none() && field.is_expected() && !said.is_empty() {
                decision.doubts.push(Doubt {
                    field,
                    reason: Reason::Missing,
                    choices: Vec::new(),
                    can_be_settled: false,
                });
            }
            return;
        };
        // They tell about the book whatever its edition, and cannot be compared.
        if matches!(field, Field::Comments | Field::Tags) {
            // What the AI wrote was only for want of a source.
            let is_from_ai = matches!(
                self.origins.get(&field),
                Some((Origin::Ai | Origin::AiAlone, false))
            );
            if (current.is_none() || is_from_ai) && !suspect {
                change(first, vec![first.source.to_string()]);
            }
            return;
        }

        let exact = members.iter().any(|member| member.by_isbn);
        if field.is_of_edition() && exact {
            members.retain(|member| member.by_isbn);
        }
        let mut groups: Vec<Group> = Vec::new();
        for member in members {
            let fits = |group: &&mut Group| {
                let mut all = group.members.iter();
                all.all(|other| same(field, other.value, member.value))
            };
            match groups.iter_mut().find(fits) {
                Some(group) => group.members.push(member),
                None => groups.push(Group {
                    members: vec![member],
                }),
            }
        }
        let agrees = |group: &Group| {
            let own = |current| group.members.iter().all(|m| same(field, m.value, current));
            current.is_some_and(own)
        };
        // The first ones win when all is equal: sort is stable.
        groups.sort_by_key(|group| {
            let exact = group.members.iter().filter(|m| m.by_isbn).count();
            std::cmp::Reverse((exact, group.members.len(), agrees(group)))
        });
        let best = &groups[0];
        let others = &groups[1..];
        let several = best.members.len() > 1 && others.iter().all(|g| g.members.len() < 2);
        let sure = !suspect
            && match (field.is_of_edition(), exact) {
                (true, true) => others.is_empty() || several,
                // The file knows its own edition better.
                (true, false) => current.is_some(),
                (false, true) => others.is_empty() || several,
                (false, false) => several || others.is_empty() && agrees(best),
            };
        // What the file says is better than what may be about another book.
        let of_another = field.is_of_edition() && !agrees(best);
        let keeps = current.is_some() && (suspect || !exact && (!several || of_another));
        if !keeps {
            let sources = best.members.iter().map(|m| m.source.to_string());
            change(&best.best(field, current), sources.collect());
        }
        if sure {
            return;
        }
        let mut choices: Vec<Choice> = groups
            .iter()
            .map(|group| Choice {
                value: group.best(field, None).value.clone(),
                sources: group.members.iter().map(|m| m.source.to_string()).collect(),
            })
            .collect();
        if let Some(current) = current {
            match choices.iter_mut().find(|c| same(field, &c.value, current)) {
                Some(choice) => {
                    // To choose it takes nothing away, such as the day of a date.
                    if is_alike(field, current, &choice.value) {
                        choice.value = current.clone();
                    }
                    choice.sources.push(FILE.to_string());
                }
                None => choices.push(Choice {
                    value: current.clone(),
                    sources: vec![FILE.to_string()],
                }),
            }
        }
        // Nothing to choose between: the file and the source say the same.
        if choices.len() == 1 && current.is_some() {
            return;
        }
        let reason = match (choices.len() > 1, field.is_of_edition()) {
            (true, _) => Reason::Disagree,
            (false, true) => Reason::Edition,
            (false, false) => Reason::Alone,
        };
        let is_edition_known = exact || !field.is_of_edition();
        decision.doubts.push(Doubt {
            field,
            reason,
            can_be_settled: choices.len() > 1 && is_edition_known && !suspect,
            choices,
        });
    }
}

impl<'a> Group<'a> {
    /// The value that says the most, among those that say the same.
    fn best(&self, field: Field, current: Option<&Value>) -> Member<'a> {
        let detail = |value: &Value| match field {
            // A subtitle, a whole date, a number in the series.
            Field::Title => usize::from(has_subtitle(value)),
            // A day says more than a month, and a month than a year.
            Field::Pubdate => text(value).len(),
            Field::Series => usize::from(value["index"].is_number()),
            _ => 0,
        };
        let count = |value: &Value| {
            let mut same = self.members.iter().map(|m| m.value).chain(current);
            same.by_ref().filter(|other| *other == value).count()
        };
        let mut best = self.members[0];
        for member in &self.members[1..] {
            let key = |m: &Member| (m.by_isbn, detail(m.value), count(m.value));
            if key(member) > key(&best) {
                best = *member;
            }
        }
        best
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn texts(value: &Value) -> impl Iterator<Item = &str> + Clone {
    let list = value.as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter().map(text)
}

fn has_subtitle(value: &Value) -> bool {
    text(value).contains(": ")
}

/// Whether one is only another way of writing the other, so that nothing has to change.
fn is_alike(field: Field, current: &Value, other: &Value) -> bool {
    match field {
        Field::Title | Field::Publisher => plain(text(current)) == plain(text(other)),
        Field::Authors => {
            let keys = |value| texts(value).map(plain).collect::<Vec<_>>();
            keys(current) == keys(other)
        }
        Field::Series => {
            plain(text(&current["name"])) == plain(text(&other["name"]))
                && (other["index"].is_null() || current["index"] == other["index"])
        }
        Field::Languages => same(field, current, other),
        // What says less of the same year does not replace what says more.
        Field::Pubdate => {
            current == other
                || same(field, current, other) && text(other).len() < text(current).len()
        }
        _ => current == other,
    }
}

/// Whether two values can both be right.
fn same(field: Field, a: &Value, b: &Value) -> bool {
    match field {
        Field::Title => {
            let main = |value| plain(main_title(text(value)));
            plain(text(a)) == plain(text(b))
                || main(a) == main(b) && !(has_subtitle(a) && has_subtitle(b))
        }
        Field::Authors => same_people(&texts(a).collect::<Vec<_>>(), &texts(b).collect::<Vec<_>>()),
        Field::Roles => {
            let main = |value: &Value| -> Vec<String> {
                let roles = ["writer", "artist"]
                    .iter()
                    .flat_map(|role| texts(&value[role]));
                roles.map(str::to_string).collect()
            };
            let (a, b) = (main(a), main(b));
            let list = |names: &[String]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
            let (a, b) = (list(&a), list(&b));
            same_people(
                &a.iter().map(String::as_str).collect::<Vec<_>>(),
                &b.iter().map(String::as_str).collect::<Vec<_>>(),
            )
        }
        Field::Series => {
            let (own, other) = (&a["index"], &b["index"]);
            names::alike(names::Field::Series, text(&a["name"]), text(&b["name"]))
                && (own.as_f64() == other.as_f64() || own.is_null() || other.is_null())
        }
        Field::Publisher => names::alike(names::Field::Publishers, text(a), text(b)),
        // Sources often only have the year: one is then the start of the other.
        Field::Pubdate => text(a).starts_with(text(b)) || text(b).starts_with(text(a)),
        Field::Languages => {
            let codes = |value| texts(value).filter_map(languages::code);
            let other: Vec<_> = codes(b).collect();
            codes(a).any(|code| other.contains(&code))
        }
        _ => a == b,
    }
}

/// Whether everyone in the shorter list is in the other one.
fn same_people(a: &[&str], b: &[&str]) -> bool {
    let (few, many) = if a.len() < b.len() { (a, b) } else { (b, a) };
    !few.is_empty()
        && few
            .iter()
            .all(|name| many.iter().any(|n| same_person(name, n)))
}

/// "J. R. R. Tolkien" and "John Ronald Reuel Tolkien" are the same.
pub fn same_person(a: &str, b: &str) -> bool {
    if names::alike(names::Field::Authors, a, b) {
        return true;
    }
    let words = |name: &str| -> Vec<String> {
        let words = name.split(|c: char| !c.is_alphanumeric()).map(plain);
        words.filter(|word| !word.is_empty()).collect()
    };
    let (a, b) = (words(a), words(b));
    let ([first_a @ .., last_a], [first_b @ .., last_b]) = (&a[..], &b[..]) else {
        return false;
    };
    // One has an initial where the other has a whole name, or fewer first names.
    let fits = |(a, b): (&String, &String)| {
        a == b
            || (a.chars().count() == 1 || b.chars().count() == 1)
                && a.chars().next() == b.chars().next()
    };
    let (few, many) = match first_a.len() < first_b.len() {
        true => (first_a, first_b),
        false => (first_b, first_a),
    };
    // In the same order, the first one included.
    let mut left = many.iter();
    last_a == last_b
        && few.iter().zip(many).next().is_some_and(fits)
        && few.iter().all(|name| left.any(|other| fits((name, other))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(value: Value) -> Values {
        serde_json::from_value(value).unwrap()
    }

    fn said(source: &str, by_isbn: bool, value: Value) -> Said {
        Said {
            source: source.to_string(),
            by_isbn,
            values: values(value),
            cover: None,
        }
    }

    /// A book whose values all come from its file.
    fn case(current: Value, said: Vec<Said>) -> Case {
        let current = values(current);
        let origins = current.keys().map(|field| (*field, (Origin::File, false)));
        Case {
            origins: origins.collect(),
            current,
            said,
            ..Case::default()
        }
    }

    fn changed(decision: &Decision) -> Value {
        let changes = decision.changes.iter();
        json!(changes
            .map(|c| (c.field, c.value.clone()))
            .collect::<BTreeMap<_, _>>())
    }

    fn doubted(decision: &Decision) -> Vec<(&'static str, Reason)> {
        let doubts = decision.doubts.iter();
        doubts.map(|d| (d.field.name(), d.reason)).collect()
    }

    fn whole(publisher: &str, date: &str) -> Value {
        json!({ "title": "L'Étranger", "authors": ["Albert Camus"], "publisher": publisher,
            "pubdate": date, "languages": ["fra"], "isbn": "9782070360024" })
    }

    #[test]
    fn the_isbn_tells_the_language_if_the_file_does_not() {
        let own = json!({ "title": "Maus", "authors": ["Art Spiegelman"] });
        let maus = |title: &str, language: &str| json!({ "title": title, "authors": ["Art Spiegelman"], "languages": [language] });
        let said = vec![
            said("bnf", false, maus("Maus : Un survivant raconte", "fra")),
            said("open_library", true, maus("The Complete Maus", "eng")),
            said("bne", false, maus("Maus : Un survivant raconte", "spa")),
        ];
        let decision = case(own, said).decide();
        assert_eq!(
            changed(&decision),
            json!({ "title": "The Complete Maus", "languages": ["eng"] })
        );
        let own = [("publisher", Reason::Missing), ("pubdate", Reason::Missing)];
        assert_eq!(doubted(&decision), own);
    }

    #[test]
    fn a_source_with_the_same_isbn_is_enough() {
        let own = json!({ "title": "etranger-camus", "isbn": "9782070360024" });
        let decision = case(own, vec![said("bnf", true, whole("Gallimard", "1971"))]).decide();
        assert_eq!(
            changed(&decision),
            json!({ "title": "L'Étranger", "authors": ["Albert Camus"],
                "publisher": "Gallimard", "pubdate": "1971", "languages": ["fra"] })
        );
        assert_eq!(decision.doubts, []);
        assert_eq!(decision.changes[0].sources, ["bnf"]);
    }

    #[test]
    fn sources_that_disagree_make_a_doubt() {
        let own = json!({ "title": "L'Étranger", "isbn": "9782070360024" });
        let answers = vec![
            said("open_library", true, whole("Folio", "1972")),
            said("bnf", true, whole("Gallimard", "1972-03-04")),
        ];
        let decision = case(own.clone(), answers.clone()).decide();
        assert_eq!(doubted(&decision), [("publisher", Reason::Disagree)]);
        assert_eq!(changed(&decision)["publisher"], "Folio");
        assert_eq!(changed(&decision)["pubdate"], "1972-03-04");
        let choices = &decision.doubts[0].choices;
        assert_eq!(choices[1].value, "Gallimard");
        assert_eq!(choices[1].sources, ["bnf"]);
        // Two against one.
        let third = said("dnb", true, whole("Éditions Gallimard", "1972"));
        let decision = case(own, [answers, vec![third]].concat()).decide();
        assert_eq!(doubted(&decision), []);
        assert_eq!(changed(&decision)["publisher"], "Gallimard");
    }

    #[test]
    fn two_days_of_a_year_are_not_the_same_date() {
        for (a, b, expected) in [
            ("1972", "1972-03-04", true),
            ("1972-03", "1972-03-04", true),
            ("1972-03-04", "1972-03-04", true),
            ("1972-03-04", "1972-05-01", false),
            ("1972-03", "1972-05-01", false),
            ("1972", "1971", false),
        ] {
            assert_eq!(
                same(Field::Pubdate, &json!(a), &json!(b)),
                expected,
                "{a} {b}"
            );
            assert_eq!(
                same(Field::Pubdate, &json!(b), &json!(a)),
                expected,
                "{b} {a}"
            );
        }
    }

    #[test]
    fn the_date_that_says_more_is_kept() {
        let decided = |own: Value, answers: &[&str]| {
            let mut book = json!({ "title": "L'Étranger", "isbn": "9782070360024" });
            book["pubdate"] = own;
            let sources = ["bnf", "dnb", "open_library"];
            let given = sources.iter().zip(answers);
            let given = given.map(|(id, date)| said(id, true, whole("Gallimard", date)));
            let mut case = case(book, given.collect());
            case.origins.insert(Field::Pubdate, (Origin::File, false));
            changed(&case.decide())["pubdate"].clone()
        };
        // Each one completes a year alone, and nothing replaces a day of the same year.
        for more in ["1971-03", "1971-03-04", "1971-01-01"] {
            assert_eq!(decided(json!("1971"), &[more]), more);
            assert_eq!(decided(json!(more), &["1971"]), Value::Null);
            assert_eq!(decided(Value::Null, &["1971", more]), more);
        }
        assert_eq!(decided(json!("1971-03-04"), &["1971-03"]), Value::Null);
        assert_eq!(decided(Value::Null, &["1971"]), "1971");
    }

    #[test]
    fn a_match_by_title_is_never_sure_of_the_edition() {
        let own = json!({ "title": "L'Étranger", "authors": ["Albert Camus"] });
        let answers = vec![
            said("open_library", false, whole("Gallimard", "1971")),
            said("bnf", false, whole("Gallimard", "1971")),
        ];
        let decision = case(own, answers.clone()).decide();
        assert_eq!(
            doubted(&decision),
            [
                ("publisher", Reason::Edition),
                ("pubdate", Reason::Edition),
                ("isbn", Reason::Edition)
            ]
        );
        let changes = changed(&decision);
        assert_eq!(changes["publisher"], "Gallimard");
        assert_eq!(changes["isbn"], Value::Null);
        assert_eq!(changes["languages"], json!(["fra"]));

        // What the file says of its own edition stays.
        let own = json!({ "title": "L'Étranger", "authors": ["Albert Camus"],
            "publisher": "Folio", "pubdate": "2010-05-05", "languages": ["fra"] });
        let decision = case(own.clone(), answers[..1].to_vec()).decide();
        assert_eq!(doubted(&decision), [("isbn", Reason::Edition)]);
        assert_eq!(decision.changes, []);
        // Also when several sources agree about another one.
        let decision = case(own.clone(), answers.clone()).decide();
        assert_eq!(doubted(&decision), [("isbn", Reason::Edition)]);
        assert_eq!(decision.changes, []);
        // They can say more of the same date.
        let mut year = own.clone();
        year["pubdate"] = json!("2010");
        let day = vec![
            said("open_library", false, whole("Gallimard", "2010-05-05")),
            said("bnf", false, whole("Gallimard", "2010-05-05")),
        ];
        let changes = changed(&case(year, day).decide());
        assert_eq!(changes["pubdate"], "2010-05-05");
        assert_eq!(changes["publisher"], Value::Null);
        // The translation is another book.
        let mut translation = answers[0].clone();
        translation.values.insert(Field::Languages, json!(["eng"]));
        let decision = case(own, vec![translation]).decide();
        assert_eq!(doubted(&decision), [("record", Reason::NotFound)]);
    }

    #[test]
    fn a_source_found_by_title_needs_someone_to_agree() {
        let own = json!({ "title": "Dune", "authors": ["Frank Herbert"] });
        let answer = |name: &str, series: Value| {
            let series = json!({ "title": "Dune", "authors": ["F. Herbert"], "series": series,
                "comments": "Sand." });
            said(name, false, series)
        };
        let first = json!({ "name": "Dune", "index": 1.0 });
        let one = answer("bnf", first.clone());
        let decision = case(own.clone(), vec![one.clone()]).decide();
        assert!(doubted(&decision).contains(&("series", Reason::Alone)));
        assert_eq!(
            changed(&decision),
            json!({ "series": first, "comments": "Sand." })
        );

        let same = answer(
            "open_library",
            json!({ "name": "Le cycle Dune", "index": null }),
        );
        let decision = case(own.clone(), vec![one.clone(), same]).decide();
        assert!(!doubted(&decision)
            .iter()
            .any(|(field, _)| *field == "series"));
        assert_eq!(changed(&decision)["series"], first);
        let other = answer("open_library", json!({ "name": "Dune", "index": 2.0 }));
        for other in [
            other,
            answer("dnb", json!({ "name": "Sagas", "index": 1.0 })),
        ] {
            let decision = case(own.clone(), vec![one.clone(), other]).decide();
            assert!(doubted(&decision).contains(&("series", Reason::Disagree)));
        }
    }

    #[test]
    fn what_people_wrote_or_brought_is_kept() {
        let own = json!({ "title": "Mine", "authors": ["A. Camus"], "publisher": "Old" });
        let mut case = case(own, vec![said("bnf", true, whole("Gallimard", "1971"))]);
        case.origins.insert(Field::Title, (Origin::Person, false));
        // Confirmed.
        case.origins.insert(Field::Authors, (Origin::File, true));
        // From Calibre.
        case.origins.remove(&Field::Publisher);
        // Emptied on purpose.
        case.origins.insert(Field::Pubdate, (Origin::Person, false));
        let decision = case.decide();
        assert_eq!(changed(&decision), json!({ "languages": ["fra"] }));
        assert_eq!(doubted(&decision), [("isbn", Reason::Edition)]);
    }

    #[test]
    fn an_isbn_of_another_book_is_noticed() {
        let own = json!({ "title": "Dune", "authors": ["Frank Herbert"], "isbn": "9782070360024" });
        let answer = said("bnf", true, whole("Gallimard", "1971"));
        let decision = case(own.clone(), vec![answer.clone()]).decide();
        let changes = changed(&decision);
        assert_eq!(changes["title"], Value::Null);
        assert_eq!(changes["publisher"], "Gallimard");
        let doubts = doubted(&decision);
        assert!(doubts.contains(&("title", Reason::Disagree)));
        assert!(doubts.contains(&("publisher", Reason::Edition)));
        // Even if two sources say so: the ISBN of the file can be wrong.
        let again = said("dnb", true, whole("Gallimard", "1971"));
        let decision = case(own, vec![answer.clone(), again]).decide();
        assert_eq!(changed(&decision)["title"], Value::Null);
        assert!(doubted(&decision).contains(&("title", Reason::Disagree)));
        // Another book of the same author, when a source knows the one of the file.
        let own = json!({ "title": "La Peste", "authors": ["Albert Camus"],
            "isbn": "9782070360024" });
        let mut plague = whole("Gallimard", "1972");
        plague["title"] = json!("La Peste");
        let decision = case(own, vec![answer, said("dnb", false, plague)]).decide();
        assert_eq!(changed(&decision)["title"], Value::Null);
        assert!(doubted(&decision).contains(&("title", Reason::Disagree)));
    }

    #[test]
    fn books_that_nobody_knows_are_marked() {
        let own = json!({ "title": "Notes" });
        let mut case = case(own, Vec::new());
        case.candidates = vec!["9782070360024".into(), "9782072376429".into()];
        assert_eq!(
            doubted(&case.decide()),
            [("record", Reason::NotFound), ("isbn", Reason::Several)]
        );
        case.unanswered = true;
        assert_eq!(case.decide().doubts[0].reason, Reason::Unanswered);
        case.origins.insert(Field::Record, (Origin::Source, true));
        assert_eq!(doubted(&case.decide()), [("isbn", Reason::Several)]);
    }

    #[test]
    fn a_missing_date_is_worth_a_look_but_not_a_missing_series() {
        let mut answer = whole("Gallimard", "");
        answer.as_object_mut().unwrap().remove("pubdate");
        let own = json!({ "title": "L'Étranger", "isbn": "9782070360024" });
        let decision = case(own, vec![said("bnf", true, answer)]).decide();
        assert_eq!(doubted(&decision), [("pubdate", Reason::Missing)]);
    }

    #[test]
    fn people_are_the_same_with_initials() {
        for (a, b, expected) in [
            ("J. R. R. Tolkien", "John Ronald Reuel Tolkien", true),
            ("Tolkien, J.R.R.", "J. R. R. Tolkien", true),
            ("Ursula K. Le Guin", "Ursula Le Guin", true),
            ("Alexandre Dumas", "André Dumas", false),
            ("Dumas", "Alexandre Dumas", false),
        ] {
            assert_eq!(same_person(a, b), expected, "{a} / {b}");
        }
    }
}
