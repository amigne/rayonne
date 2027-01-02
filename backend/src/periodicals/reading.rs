//! Reads what tells an issue of a newspaper or a magazine from the others: a number, a
//! date and an edition, as people write them in French, English, German and Spanish.

use std::ops::Range;

use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use crate::issues::{read_date, Precision};

/// A date, in the form of [`read_date`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct When {
    pub text: String,
    pub precision: Precision,
    /// It can be read in another way: `03/04/2026`, or `2026-12`, which can be the
    /// twelfth issue of the year.
    pub unsure: bool,
}

/// What a file name, a title or a line says.
#[derive(Debug, Default, PartialEq)]
pub struct Reading {
    /// What is left once the rest is taken out: often the name of the publication.
    pub name: String,
    pub date: Option<When>,
    /// After a word such as "n°", or part of a year: `2026/12`.
    pub number: Option<String>,
    /// A number alone, that can be anything.
    pub bare: Option<String>,
    /// "Hors-série", "Lausanne".
    pub edition: Option<String>,
    pub is_special: bool,
    /// Words that are none of these.
    pub words: usize,
    pub has_price: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Number(String),
    Word(String),
    Mark(char),
}

#[derive(Clone, Debug)]
struct Token {
    kind: Kind,
    at: Range<usize>,
}

/// Without case nor accents.
fn fold(text: &str) -> String {
    let bare = text.nfd().filter(|c| !is_combining_mark(*c));
    bare.flat_map(char::to_lowercase).collect()
}

fn tokens(text: &str) -> Vec<Token> {
    let mut all: Vec<Token> = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        let is_digit = c.is_ascii_digit();
        if !is_digit && !c.is_alphabetic() || matches!(c, 'º' | 'ª') {
            if !c.is_whitespace() && c != '_' {
                let kind = Kind::Mark(match c {
                    '\u{2010}'..='\u{2015}' => '-',
                    'º' => '°',
                    c => c,
                });
                let at = start..start + c.len_utf8();
                all.push(Token { kind, at });
            }
            continue;
        }
        let mut end = start + c.len_utf8();
        while let Some((i, next)) = chars.peek() {
            let same = match is_digit {
                true => next.is_ascii_digit(),
                false => {
                    next.is_alphabetic() && !matches!(next, 'º' | 'ª') || is_combining_mark(*next)
                }
            };
            if !same {
                break;
            }
            end = i + next.len_utf8();
            chars.next();
        }
        let word = &text[start..end];
        let kind = match is_digit {
            true => Kind::Number(word.to_string()),
            false => Kind::Word(fold(word)),
        };
        all.push(Token {
            kind,
            at: start..end,
        });
    }
    all
}

/// The number of a month, from 1 to 12. The word has neither capitals nor accents.
pub fn month(word: &str) -> Option<i64> {
    const MONTHS: [&[&str]; 12] = [
        &[
            "janvier", "janv", "january", "jan", "januar", "janner", "enero", "ene",
        ],
        &[
            "fevrier", "fevr", "fev", "february", "feb", "februar", "febrero",
        ],
        &["mars", "march", "mar", "marz", "maerz", "marzo"],
        &["avril", "avr", "april", "apr", "abril", "abr"],
        &["mai", "may", "mayo"],
        &["juin", "june", "jun", "juni", "junio"],
        &["juillet", "juil", "july", "jul", "juli", "julio"],
        &["aout", "august", "aug", "agosto", "ago"],
        &[
            "septembre",
            "sept",
            "september",
            "sep",
            "septiembre",
            "setiembre",
        ],
        &["octobre", "oct", "october", "oktober", "okt", "octubre"],
        &["novembre", "nov", "november", "noviembre"],
        &[
            "decembre",
            "dec",
            "december",
            "dezember",
            "dez",
            "diciembre",
            "dic",
        ],
    ];
    let place = MONTHS.iter().position(|names| names.contains(&word))?;
    Some(place as i64 + 1)
}

fn is_weekday(word: &str) -> bool {
    const DAYS: [&str; 45] = [
        "lundi",
        "mardi",
        "mercredi",
        "jeudi",
        "vendredi",
        "samedi",
        "dimanche",
        "lun",
        "mer",
        "jeu",
        "ven",
        "sam",
        "dim",
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
        "mon",
        "tue",
        "wed",
        "thu",
        "fri",
        "sat",
        "sun",
        "montag",
        "dienstag",
        "mittwoch",
        "donnerstag",
        "freitag",
        "samstag",
        "sonnabend",
        "sonntag",
        "mo",
        "lunes",
        "martes",
        "miercoles",
        "jueves",
        "viernes",
        "sabado",
        "domingo",
        "sab",
        "weekend",
    ];
    DAYS.contains(&word)
}

const LINKS: [&str; 13] = [
    "de", "del", "du", "des", "of", "the", "le", "den", "der", "dem", "vom", "el", "from",
];
const TO: [&str; 8] = ["au", "to", "bis", "al", "et", "and", "und", "y"];
const WEEKS: [&str; 6] = ["semaine", "week", "woche", "kw", "semana", "kalenderwoche"];
const NUMBERS: [&str; 15] = [
    "n",
    "no",
    "nr",
    "nos",
    "num",
    "nums",
    "numero",
    "numeros",
    "number",
    "issue",
    "heft",
    "ausgabe",
    "nro",
    "doppelheft",
    "nummer",
];
const DOUBLE: [&str; 4] = ["double", "doble", "doppelt", "triple"];
/// What is said of an edition that is about its form.
const FORMS: [&str; 16] = [
    "numerique",
    "digital",
    "digitale",
    "abonnes",
    "web",
    "pdf",
    "online",
    "papier",
    "print",
    "epaper",
    "originale",
    "limitee",
    "electronique",
    "nouvelle",
    "complete",
    "actuelle",
];

/// What issues out of the ordinary are called.
const SPECIAL: [(&[&str], &str); 12] = [
    (&["hors", "serie"], "Hors-série"),
    (&["hs"], "Hors-série"),
    (&["numero", "special"], "Numéro spécial"),
    (&["edition", "speciale"], "Édition spéciale"),
    (&["sonderheft"], "Sonderheft"),
    (&["sonderausgabe"], "Sonderausgabe"),
    (&["special", "issue"], "Special issue"),
    (&["special", "edition"], "Special edition"),
    (&["numero", "especial"], "Número especial"),
    (&["numero", "extraordinario"], "Número extraordinario"),
    (&["edicion", "especial"], "Edición especial"),
    (&["especial"], "Especial"),
];

struct Text<'a> {
    text: &'a str,
    tokens: Vec<Token>,
}

impl Text<'_> {
    fn word(&self, i: usize) -> Option<&str> {
        match &self.tokens.get(i)?.kind {
            Kind::Word(word) => Some(word),
            _ => None,
        }
    }

    fn digits(&self, i: usize) -> Option<&str> {
        match &self.tokens.get(i)?.kind {
            Kind::Number(digits) => Some(digits),
            _ => None,
        }
    }

    fn mark(&self, i: usize) -> Option<char> {
        match self.tokens.get(i)?.kind {
            Kind::Mark(mark) => Some(mark),
            _ => None,
        }
    }

    /// A number of at most two digits, up to `max`.
    fn small(&self, i: usize, max: i64) -> Option<i64> {
        let digits = self.digits(i).filter(|digits| digits.len() <= 2)?;
        digits.parse().ok().filter(|n| (1..=max).contains(n))
    }

    fn year(&self, i: usize) -> Option<i64> {
        let digits = self.digits(i).filter(|digits| digits.len() == 4)?;
        digits.parse().ok().filter(|y| (1600..2200).contains(y))
    }

    /// Whether nothing separates a token from the next one.
    fn touches(&self, i: usize) -> bool {
        let next = self.tokens.get(i + 1);
        next.is_some_and(|next| next.at.start == self.tokens[i].at.end)
    }

    /// After words such as "de", and commas.
    fn skip(&self, mut i: usize) -> usize {
        while self.word(i).is_some_and(|w| LINKS.contains(&w))
            || matches!(self.mark(i), Some(',' | '.'))
        {
            i += 1;
        }
        i
    }

    /// A day of a month, as in `1er`, `3rd` or `12.`.
    fn day(&self, i: usize) -> Option<(i64, usize)> {
        let day = self.small(i, 31)?;
        let suffix = ["er", "st", "nd", "rd", "th"];
        let has = self.touches(i) && self.word(i + 1).is_some_and(|w| suffix.contains(&w));
        Some((day, i + 1 + usize::from(has)))
    }

    fn weekday(&self, i: usize) -> usize {
        let i = self.skip(i);
        match self.word(i).is_some_and(is_weekday) {
            true => self.skip(i + 1),
            false => i,
        }
    }

    /// After a dash, a slash or a word such as "au".
    fn range(&self, i: usize) -> Option<usize> {
        let is_mark = matches!(self.mark(i), Some('-' | '/'));
        let is_word = self.word(i).is_some_and(|word| TO.contains(&word));
        (is_mark || is_word).then(|| self.weekday(i + 1))
    }

    /// The date that starts there, and where it ends.
    fn date(&self, i: usize) -> Option<(When, usize)> {
        self.in_figures(i)
            .or_else(|| self.day_first(i))
            .or_else(|| self.month_first(i))
            .or_else(|| self.week(i))
            .filter(|(when, _)| read_date(&when.text).is_some())
    }

    fn in_figures(&self, i: usize) -> Option<(When, usize)> {
        let digits = self.digits(i)?;
        if digits.len() == 8 {
            let text = format!("{}-{}-{}", &digits[..4], &digits[4..6], &digits[6..]);
            let is_recent = (1600..2200).contains(&digits[..4].parse::<i32>().ok()?);
            return is_recent.then(|| (whole(text), i + 1));
        }
        let separator = |i: usize| self.mark(i).filter(|c| matches!(c, '-' | '.' | '/'));
        // An underscore is no more than a space.
        let after = |i: usize| i + usize::from(separator(i).is_some());
        if let Some(year) = self.year(i) {
            let next = after(i + 1);
            if self.word(next) == Some("w") && self.touches(next) {
                let week = self.small(next + 1, 53)?;
                return Some((week_of(year, week), next + 2));
            }
            let two = |i: usize| self.digits(i).is_some_and(|d| d.len() == 2);
            let month = self.small(next, 12).filter(|_| two(next))?;
            let last = after(next + 1);
            if let Some(day) = self.small(last, 31).filter(|_| two(last)) {
                return Some((whole(day_of(year, month, day)), last + 1));
            }
            let mut when = month_of(year, month);
            when.unsure = true;
            return Some((when, next + 1));
        }
        let (first, mark) = (self.small(i, 31)?, separator(i + 1)?);
        if let Some(year) = self.year(i + 2) {
            // Also without a word for the number: "12/2026".
            let mut when = month_of(year, Some(first).filter(|month| *month <= 12)?);
            when.unsure = true;
            return Some((when, i + 3));
        }
        let second = self.small(i + 2, 31)?;
        let year = self
            .year(i + 4)
            .filter(|_| self.mark(i + 3) == Some(mark))?;
        let (day, month) = match second > 12 {
            true => (second, first),
            false => (first, second),
        };
        let mut when = whole(day_of(year, month, day));
        // The Americans write the month first, but never with dots.
        when.unsure = mark != '.' && first <= 12 && second <= 12 && first != second;
        Some((when, i + 5))
    }

    /// `12 mars 2026`, `du 3 au 9 mars 2026`, `30 mars - 5 avril 2026`.
    fn day_first(&self, i: usize) -> Option<(When, usize)> {
        let (day, mut next) = self.day(i)?;
        let mut first = None;
        let at = self.skip(next);
        if let Some(own) = self.word(at).and_then(month) {
            first = Some(own);
            next = at + 1;
        }
        let after = self.skip(next);
        if let Some((month, year)) = first.zip(self.year(after)) {
            return Some((whole(day_of(year, month, day)), after + 1));
        }
        let (_, last) = self.range(self.skip(next)).and_then(|i| self.day(i))?;
        let last = self.skip(last);
        let end = self.word(last).and_then(month)?;
        let last = self.skip(last + 1);
        let year = self.year(last)?;
        let month = first.unwrap_or(end);
        // From December to January.
        let year = year - i64::from(month > end);
        Some((whole(day_of(year, month, day)), last + 1))
    }

    /// `March 12, 2026`, `March 3-9, 2026`, `mars-avril 2026`.
    fn month_first(&self, i: usize) -> Option<(When, usize)> {
        let first = self.word(i).and_then(month)?;
        let next = self.skip(i + 1);
        if let Some(year) = self.year(next) {
            return Some((month_of(year, first), next + 1));
        }
        if let Some((day, after)) = self.day(next) {
            let mut end = self.skip(after);
            let mut last = first;
            if let Some(then) = self.range(end) {
                let own = self.word(then).and_then(month);
                last = own.unwrap_or(first);
                let then = then + usize::from(own.is_some());
                end = self.skip(self.day(then)?.1);
            }
            let year = self.year(end)? - i64::from(first > last);
            return Some((whole(day_of(year, first, day)), end + 1));
        }
        let then = self.range(next).unwrap_or(next);
        let last = self.word(then).and_then(month)?;
        let end = self.skip(then + 1);
        let year = self.year(end)? - i64::from(first > last);
        Some((month_of(year, first), end + 1))
    }

    /// `semaine 11 2026`, `KW 11/2026`.
    fn week(&self, i: usize) -> Option<(When, usize)> {
        self.word(i).filter(|word| WEEKS.contains(word))?;
        let mut next = i + 1;
        if self.word(next).is_some_and(|w| NUMBERS.contains(&w)) {
            next += 1;
        }
        while matches!(self.mark(next), Some('°' | '.')) {
            next += 1;
        }
        let week = self.small(next, 53)?;
        let mut end = self.skip(next + 1);
        end += usize::from(matches!(self.mark(end), Some('/' | '-')));
        Some((week_of(self.year(end)?, week), end + 1))
    }

    /// The number that follows a word such as "n°".
    fn numbered(&self, i: usize) -> Option<(String, usize)> {
        let mut next = i + 1;
        match self.word(i) {
            Some(word) if NUMBERS.contains(&word) => {
                if self.word(next).is_some_and(|w| DOUBLE.contains(&w)) {
                    next += 1;
                }
                let is_marked = matches!(self.mark(next), Some('°' | '.' | '#' | ':'));
                // "No 5" but not "no 5 without anything": a letter alone needs its mark.
                if word == "n" && !is_marked && !self.touches(i) {
                    return None;
                }
            }
            _ if matches!(self.mark(i), Some('#' | '№')) => {}
            _ => return None,
        }
        while matches!(self.mark(next), Some('°' | '.' | '#' | ':')) {
            next += 1;
        }
        let (number, end) = self.number(next)?;
        // "No 5th Avenue".
        let is_word = self.touches(end - 1) && self.word(end).is_some();
        (!is_word).then_some((number, end))
    }

    /// `4123`, `25 321`, `12-13`, `12/2026`.
    fn number(&self, i: usize) -> Option<(String, usize)> {
        let first = self.digits(i).filter(|digits| digits.len() <= 6)?;
        let thousands = |i: usize| self.digits(i).is_some_and(|digits| digits.len() == 3);
        let gap = |a: usize, b: usize| {
            let between = &self.text[self.tokens[a].at.end..self.tokens[b].at.start];
            let mut between = between.chars();
            matches!(
                (between.next(), between.next()),
                (Some(' ' | '\u{a0}' | '\u{202f}' | '\'' | '’' | '.'), None)
            )
        };
        for next in [i + 1, i + 2] {
            let pages = ["p", "pages", "page", "seiten", "paginas"];
            if (1..=3).contains(&first.len())
                && thousands(next)
                && gap(i, next)
                && !self.word(next + 1).is_some_and(|w| pages.contains(&w))
            {
                let digits = self.digits(next).unwrap_or_default();
                return Some((format!("{first}{digits}"), next + 1));
            }
        }
        let one = |digits: &str| {
            let digits = digits.trim_start_matches('0');
            (!digits.is_empty()).then(|| digits.to_string())
        };
        let joined = matches!(self.mark(i + 1), Some('-' | '/')) || self.is_and(i + 1);
        if let Some(second) = self.digits(i + 2).filter(|_| joined) {
            if self.year(i + 2).is_some() && first.len() <= 3 {
                return Some((format!("{second}/{}", one(first)?), i + 3));
            }
            if self.year(i).is_some() && second.len() <= 3 {
                return Some((format!("{first}/{}", one(second)?), i + 3));
            }
            let (a, b): (i64, i64) = (first.parse().ok()?, second.parse().ok()?);
            if (a + 1..=a + 3).contains(&b) {
                return Some((format!("{a}-{b}"), i + 3));
            }
        }
        Some((one(first)?, i + 1))
    }

    /// `13/2026`, which cannot be a month.
    fn of_year(&self, i: usize) -> Option<(String, usize)> {
        self.small(i, 53)?;
        let is_joined = matches!(self.mark(i + 1), Some('-' | '/'));
        self.year(i + 2).filter(|_| is_joined)?;
        self.number(i)
    }

    fn is_and(&self, i: usize) -> bool {
        matches!(self.word(i), Some("et" | "and" | "und" | "y"))
    }

    fn special(&self, i: usize) -> Option<(&'static str, usize)> {
        let special = SPECIAL.iter().find_map(|(words, name)| {
            let mut next = i;
            for (n, word) in words.iter().enumerate() {
                if n > 0 && self.mark(next) == Some('-') {
                    next += 1;
                }
                if self.word(next) != Some(word) {
                    return None;
                }
                next += 1;
            }
            Some((*name, next))
        });
        // "Especial" alone is an ordinary word.
        special.filter(|(name, next)| *name != "Especial" || self.digits(*next).is_some())
    }

    /// "Édition Lausanne", "Ausgabe Berlin".
    fn edition(&self, i: usize) -> Option<(String, usize)> {
        let word = self.word(i)?;
        let is_short = word == "ed" && self.mark(i + 1) == Some('.');
        if !is_short && !["edition", "ausgabe", "edicion"].contains(&word) {
            return None;
        }
        let start = self.skip(i + 1 + usize::from(is_short));
        let mut end = start;
        while end < start + 3 && self.word(end).is_some() && self.special(end).is_none() {
            if self.date(end).is_some() || self.numbered(end).is_some() {
                break;
            }
            end += 1;
        }
        if self.word(start).is_none_or(|word| FORMS.contains(&word)) || end == start {
            return None;
        }
        let text = &self.text[self.tokens[start].at.start..self.tokens[end - 1].at.end];
        let mut letters = text.chars();
        let first = letters.next()?.to_uppercase();
        Some((first.chain(letters).collect(), end))
    }
}

fn whole(text: String) -> When {
    When {
        text,
        precision: Precision::Day,
        unsure: false,
    }
}

fn day_of(year: i64, month: i64, day: i64) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

fn month_of(year: i64, month: i64) -> When {
    When {
        text: format!("{year:04}-{month:02}"),
        precision: Precision::Month,
        unsure: false,
    }
}

fn week_of(year: i64, week: i64) -> When {
    When {
        text: format!("{year:04}-W{week:02}"),
        precision: Precision::Week,
        unsure: false,
    }
}

/// Reads a file name without its extension, a title or a line.
pub fn read(text: &str) -> Reading {
    let text = Text {
        text,
        tokens: tokens(text),
    };
    let mut reading = Reading::default();
    let mut used = vec![false; text.tokens.len()];
    let mut i = 0;
    while i < text.tokens.len() {
        let next = text.piece(i, &mut reading, &mut used);
        i = next.max(i + 1);
    }
    if text.tokens.iter().any(|t| t.kind == Kind::Mark('€'))
        || {
            let coins = ["chf", "eur", "fr", "usd"];
            let near =
                |i: usize| text.digits(i + 1).is_some() || i > 0 && text.digits(i - 1).is_some();
            (0..text.tokens.len())
                .any(|i| text.word(i).is_some_and(|w| coins.contains(&w)) && near(i))
        }
        || ['$', '£'].iter().any(|c| text.text.contains(*c))
    {
        reading.has_price = true;
    }
    let is_word = |i: &usize| matches!(text.tokens[*i].kind, Kind::Word(_));
    reading.words = (0..used.len()).filter(|i| !used[*i] && is_word(i)).count();
    reading.name = text.name(&used);
    if reading.number.is_none() {
        let last = text.tokens.len().checked_sub(1);
        let last = last.filter(|i| !used[*i] && *i > 0);
        let bare = last.and_then(|i| text.digits(i)).filter(|d| d.len() <= 5);
        reading.bare = bare.map(|digits| digits.trim_start_matches('0').to_string());
        reading.bare = reading.bare.take().filter(|digits| !digits.is_empty());
    }
    reading
}

impl Text<'_> {
    /// Takes what starts there, and returns where the next piece does.
    fn piece(&self, i: usize, reading: &mut Reading, used: &mut [bool]) -> usize {
        let mut take = |from: usize, to: usize| {
            used[from..to].fill(true);
            to
        };
        if let Some((name, next)) = self.special(i) {
            reading.edition.get_or_insert_with(|| name.to_string());
            reading.is_special = true;
            let number = self.numbered(next).or_else(|| self.number(next));
            // The year of "Hors-série 2026".
            let number = number.filter(|_| self.date(next).is_none() && self.year(next).is_none());
            if let Some((number, end)) = number {
                reading.number.get_or_insert(number);
                return take(i, end);
            }
            return take(i, next);
        }
        if let Some((when, next)) = self.date(i) {
            // What is certain is better than what is not.
            if reading
                .date
                .as_ref()
                .is_none_or(|d| d.unsure && !when.unsure)
            {
                reading.date = Some(when);
            }
            // The day of the week, and the words before.
            let mut from = i;
            while from > 0
                && self.word(from - 1).is_some_and(|word| {
                    is_weekday(word) || LINKS.contains(&word) || WEEKS.contains(&word)
                })
                && !used_at(used, from - 1)
            {
                from -= 1;
            }
            // "Le" can be part of the name: only words before a weekday or a day go.
            used[from..next].fill(true);
            return next;
        }
        if let Some((number, next)) = self.numbered(i).or_else(|| self.of_year(i)) {
            reading.number.get_or_insert(number);
            return take(i, next);
        }
        if let Some((edition, next)) = self.edition(i) {
            reading.edition.get_or_insert(edition);
            return take(i, next);
        }
        i + 1
    }

    /// The first words that are left, up to what was taken.
    fn name(&self, used: &[bool]) -> String {
        let is_break = |i: usize| {
            used[i] || matches!(self.mark(i), Some('(' | ')' | '[' | ']' | '{' | '}' | '|'))
        };
        let mut start = 0;
        while start < used.len() {
            // "24 heures" is a name too.
            let is_number = self.digits(start).is_some()
                && start + 1 < used.len()
                && !used[start + 1]
                && self.word(start + 1).is_some();
            if is_break(start) || self.word(start).is_none() && !is_number {
                start += 1;
                continue;
            }
            let mut end = start;
            while end + 1 < used.len() && !is_break(end + 1) {
                end += 1;
            }
            // A number at the end is that of the issue, and signs are of no use.
            while end > start && self.word(end).is_none() {
                end -= 1;
            }
            let name = &self.text[self.tokens[start].at.start..self.tokens[end].at.end];
            let mut name = name.replace('_', " ");
            for separator in ['-', '.', '+'] {
                if !name.contains(' ') {
                    name = name.replace(separator, " ");
                }
            }
            return name.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        String::new()
    }
}

fn used_at(used: &[bool], i: usize) -> bool {
    used.get(i).copied().unwrap_or_default()
}

// ----- ISSN -------------------------------------------------------------

/// An ISSN as `1234-567X`, if its last character, computed from the others, is right.
pub fn issn(text: &str) -> Option<String> {
    let bare: Vec<char> = text.chars().filter(|c| !matches!(c, '-' | ' ')).collect();
    let digits = bare.get(..7)?;
    let [last] = bare.get(7..)? else {
        return None;
    };
    let digits: String = digits.iter().collect();
    (check(&digits)? == last.to_ascii_uppercase()).then(|| {
        format!(
            "{}-{}{}",
            &digits[..4],
            &digits[4..],
            last.to_ascii_uppercase()
        )
    })
}

fn check(digits: &str) -> Option<char> {
    let mut sum = 0;
    for (i, c) in digits.chars().enumerate() {
        sum += c.to_digit(10)? * (8 - i as u32);
    }
    Some(match (11 - sum % 11) % 11 {
        10 => 'X',
        digit => char::from_digit(digit, 10)?,
    })
}

/// Those that a text names as such.
///
/// Each one is looked for in catalogues, one after the other: no more than a few.
pub fn issns(text: &str) -> Vec<String> {
    /// How far from the word they can be.
    const NEAR: usize = 60;
    let mut found = Vec::new();
    let upper = text.to_ascii_uppercase();
    for (at, word) in upper.match_indices("ISSN") {
        let after = &upper[at + word.len()..];
        let near = after
            .char_indices()
            .nth(NEAR)
            .map_or(after.len(), |(i, _)| i);
        let is_part =
            |c: char| c.is_ascii_digit() || matches!(c, 'X' | '-' | '\u{2010}'..='\u{2015}');
        for part in after[..near].split(|c| !is_part(c)) {
            let part = part.replace(|c: char| matches!(c, '\u{2010}'..='\u{2015}'), "-");
            found.extend(issn(part.trim_matches('-')).filter(|issn| !found.contains(issn)));
            if found.len() == MAX_ISSNS {
                return found;
            }
        }
    }
    found
}

/// The ISSN in the barcodes of newspapers and magazines, whose numbers start with 977.
pub fn barcodes(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let is_in = |c: char| c.is_ascii_digit() || matches!(c, ' ' | '\u{a0}' | '-' | '>');
    for part in text.split(|c| !is_in(c)) {
        let digits: Vec<u32> = part.chars().filter_map(|c| c.to_digit(10)).collect();
        for code in digits
            .windows(13)
            .filter(|code| code.starts_with(&[9, 7, 7]))
        {
            let sum: u32 = (code.iter().enumerate())
                .map(|(i, digit)| digit * if i % 2 == 0 { 1 } else { 3 })
                .sum();
            if !sum.is_multiple_of(10) {
                continue;
            }
            let bare: String = code[3..10].iter().map(u32::to_string).collect();
            let issn = check(&bare).map(|last| format!("{}-{}{last}", &bare[..4], &bare[4..]));
            found.extend(issn.filter(|issn| !found.contains(issn)));
            if found.len() == MAX_ISSNS {
                return found;
            }
        }
    }
    found
}

/// Of one issue, which has one or two.
const MAX_ISSNS: usize = 4;

#[cfg(test)]
mod tests {
    use super::*;

    fn date(text: &str) -> Option<String> {
        read(text).date.map(|when| when.text)
    }

    #[test]
    fn dates_are_read_in_four_languages() {
        for (text, expected) in [
            ("Le Monde 2026-12-26", "2026-12-26"),
            ("lemonde_2026_12_26", "2026-12-26"),
            ("LeMonde20261226", "2026-12-26"),
            ("NZZ 26.12.2026", "2026-12-26"),
            ("26/12/2026", "2026-12-26"),
            ("12/26/2026", "2026-12-26"),
            ("Samedi 26 décembre 2026", "2026-12-26"),
            ("Jeudi 1er janvier 2026", "2026-01-01"),
            ("26. Dezember 2026", "2026-12-26"),
            ("Saturday, December 26, 2026", "2026-12-26"),
            ("December 3rd, 2026", "2026-12-03"),
            ("sábado, 26 de diciembre de 2026", "2026-12-26"),
            ("Le Monde [sam., 26 déc. 2026]", "2026-12-26"),
            ("Semaine du 3 au 9 mars 2026", "2026-03-03"),
            ("du 28 décembre 2025 au 3 janvier 2026", "2025-12-28"),
            ("30 décembre - 5 janvier 2026", "2025-12-30"),
            ("March 3-9, 2026", "2026-03-03"),
            ("March 30 - April 5, 2026", "2026-03-30"),
            ("vom 3. bis 9. März 2026", "2026-03-03"),
            ("Semana del 3 al 9 de marzo de 2026", "2026-03-03"),
            ("dimanche 27 - lundi 28 décembre 2026", "2026-12-27"),
            ("semaine 11 2026", "2026-W11"),
            ("KW 11/2026", "2026-W11"),
            ("Week 11, 2026", "2026-W11"),
            ("Die Zeit 2026-W11", "2026-W11"),
            ("mars 2026", "2026-03"),
            ("März 2026", "2026-03"),
            ("mars-avril 2026", "2026-03"),
            ("Dezember/Januar 2026", "2025-12"),
        ] {
            assert_eq!(date(text).as_deref(), Some(expected), "{text}");
        }
        for text in [
            "1914-1918",
            "2026-02-30",
            "26 décembre",
            "Fahrenheit 451",
            "1984",
            "Mars attaque",
            "10 marches vers 2026",
            "Tome 12",
            "12.5",
        ] {
            assert_eq!(date(text), None, "{text}");
        }
        let unsure = |text| read(text).date.unwrap().unsure;
        assert!(unsure("03/04/2026") && unsure("2026-12") && unsure("12/2026"));
        assert!(!unsure("03.04.2026") && !unsure("04/04/2026") && !unsure("13/04/2026"));
    }

    #[test]
    fn numbers_follow_a_word_that_announces_them() {
        for (text, expected) in [
            ("n° 4123", "4123"),
            ("N°4123", "4123"),
            ("No. 4123", "4123"),
            ("n4123", "4123"),
            ("N° 25 321", "25321"),
            ("N° 25'321", "25321"),
            ("N° 512 120 pages", "512"),
            ("Nr. 12/2026", "2026/12"),
            ("Nr. 2026/07", "2026/7"),
            ("Double issue 12-13", "12-13"),
            ("Numéro double 12-13", "12-13"),
            ("nos 12 et 13", "12-13"),
            ("Heft 7", "7"),
            ("Ausgabe 7", "7"),
            ("número 88", "88"),
            ("#88", "88"),
            ("Hors-série n° 5", "5"),
            ("Der Spiegel 13/2026", "2026/13"),
            ("HS5", "5"),
        ] {
            assert_eq!(read(text).number.as_deref(), Some(expected), "{text}");
        }
        for text in ["Tome 4", "Volume 4", "Dune 2", "No 5th", "plan n 5", "2026"] {
            assert_eq!(read(text).number, None, "{text}");
        }
        assert_eq!(read("Science et Vie 1234").bare.as_deref(), Some("1234"));
    }

    #[test]
    fn what_is_left_is_the_name() {
        for (text, name) in [
            ("Le Monde 2026-12-26", "Le Monde"),
            ("2026-12-26 Le Monde", "Le Monde"),
            ("2026-12-26_Le_Monde", "Le Monde"),
            ("le-monde-2026-12-26", "le monde"),
            ("Le.Monde.2026.12.26", "Le Monde"),
            ("Le Monde - samedi 26 décembre 2026", "Le Monde"),
            ("Le Monde [sam., 26 déc. 2026]", "Le Monde"),
            ("L'Hebdo - n° 4123 - 12 mars 2026", "L'Hebdo"),
            ("Der Spiegel Nr. 12/2026", "Der Spiegel"),
            ("Science & Vie 1234", "Science & Vie"),
            ("L'Express Hors-série n° 5", "L'Express"),
            ("24 heures - Édition Lausanne - 2026-03-12", "24 heures"),
            ("The Economist, March 7-13, 2026", "The Economist"),
            ("Semaine du 3 au 9 mars 2026 - L'Hebdo", "L'Hebdo"),
            ("2026-12-26", ""),
        ] {
            assert_eq!(read(text).name, name, "{text}");
        }
    }

    #[test]
    fn editions_are_told_apart() {
        let edition = |text| read(text).edition;
        for (text, expected) in [
            ("24 heures - Édition Lausanne - 2026-03-12", "Lausanne"),
            ("24 heures, édition de Lausanne", "Lausanne"),
            ("Bild 2026-03-12 Ausgabe Berlin", "Berlin"),
            ("L'Express hors série 5", "Hors-série"),
            ("Geo Sonderheft 3", "Sonderheft"),
            ("Special issue 5", "Special issue"),
            ("Número especial 5", "Número especial"),
        ] {
            assert_eq!(edition(text).as_deref(), Some(expected), "{text}");
        }
        assert_eq!(edition("Le Monde édition numérique"), None);
        assert_eq!(edition("Ausgabe 12"), None);
        assert!(read("HS 5").is_special && !read("Édition Lausanne").is_special);
    }

    #[test]
    fn only_right_issns_are_taken() {
        assert_eq!(issn("0395-2037").as_deref(), Some("0395-2037"));
        assert_eq!(issn("2610-377x").as_deref(), Some("2610-377X"));
        for wrong in ["0395-2038", "0395-203", "0395-20370", "", "039é-2037"] {
            assert_eq!(issn(wrong), None, "{wrong}");
        }
        let text = "Tirage : 1914-1918. ISSN 0395-2037, ISSN (online): 2195‐1349; ISSN 1111-1111";
        assert_eq!(issns(text), ["0395-2037", "2195-1349"]);
        assert_eq!(issns("0395-2037"), Vec::<String>::new());
    }

    #[test]
    fn barcodes_have_the_issn() {
        assert_eq!(barcodes("9 770395 203007 >"), Vec::<String>::new());
        let code = |bare: &str| {
            let digits: Vec<u32> = bare.chars().filter_map(|c| c.to_digit(10)).collect();
            let sum: u32 = (digits.iter().enumerate())
                .map(|(i, d)| d * if i % 2 == 0 { 1 } else { 3 })
                .sum();
            format!("{bare}{}", (10 - sum % 10) % 10)
        };
        let whole = code("977039520300");
        let printed = format!("{} {} {}", &whole[..1], &whole[1..7], &whole[7..]);
        assert_eq!(barcodes(&format!("x {printed} y")), ["0395-2037"]);
        assert_eq!(barcodes(&code("978039520300")), Vec::<String>::new());

        // Files can have any number of them.
        let all: Vec<String> = (0..100).map(|n| format!("97700010{n:02}00")).collect();
        let codes: Vec<String> = all.iter().map(|bare| code(bare)).collect();
        assert_eq!(barcodes(&codes.join("x")).len(), MAX_ISSNS);
        let named: String = barcodes(&codes[..4].join("x")).join(" ISSN ");
        let named = format!("ISSN {named} ISSN 0395-2037");
        assert_eq!(issns(&named).len(), MAX_ISSNS);
    }
}
