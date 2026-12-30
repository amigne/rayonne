//! One way of writing titles, people, publishers and series, for what files and
//! sources say. What people write is theirs, and does not come here.
//!
//! These are fixed rules. Each one only applies when the form leaves no doubt: a
//! strange title can be intended. Applying them twice changes nothing more.

use std::collections::HashSet;

use crate::languages;
use crate::metadata::ExtractedMeta;
use crate::sources::{is_someone, plain, Found};

/// A title, apart from what it can hold besides.
#[derive(Debug, Default, PartialEq)]
pub struct Title {
    /// With its subtitle.
    pub text: String,
    pub series: Option<String>,
    pub number: Option<f64>,
}

const SEPARATORS: [&str; 5] = [" - ", " – ", " — ", " | ", " / "];
const DASHES: [char; 3] = ['-', '–', '—'];
const NAMES_OF_VOLUMES: &str = "tome t volume vol book livre band bd tomo libro volumen episode";

/// Writes what a file says of itself.
pub fn of_file(meta: &mut ExtractedMeta) {
    meta.authors = people(&meta.authors);
    for names in meta.roles.values_mut() {
        *names = people(names);
    }
    let found = title(&meta.title, meta.language.as_deref(), &meta.authors);
    if !found.text.is_empty() {
        meta.title = found.text;
    }
    set_series(
        &mut meta.series,
        &mut meta.series_index,
        &found.series,
        found.number,
    );
    meta.publisher = meta.publisher.take().map(|name| publisher(&name));
}

/// Writes what a source says of a book.
pub fn of_source(found: &mut Found) {
    let facts = &mut found.facts;
    facts.authors = people(&facts.authors);
    for names in facts.roles.values_mut() {
        *names = people(names);
    }
    let (mut name, mut number) = (None, None);
    if let Some(matched) = &mut found.matched {
        matched.authors = people(&matched.authors);
        let read = title(&matched.title, facts.language.as_deref(), &matched.authors);
        if !read.text.is_empty() {
            matched.title = read.text;
        }
        (name, number) = (read.series, read.number);
    }
    set_series(&mut facts.series, &mut facts.series_number, &name, number);
    facts.publisher = facts.publisher.take().map(|name| publisher(&name));
    if let Some(matched) = &mut found.matched {
        // Some sources also count the publisher as an author.
        let publisher = facts.publisher.as_deref().map(plain);
        let is_someone = |name: &String| Some(plain(name)) != publisher;
        if matched.authors.iter().any(is_someone) {
            matched.authors.retain(is_someone);
        }
        // A series of one book, which has its name, tells nothing.
        let own = plain(parts(&matched.title.replace(" :", ":")).0);
        let same = |name: &String| plain(name) == own;
        if facts.series_number.is_none() && facts.series.as_ref().is_some_and(same) {
            facts.series = None;
        }
    }
}

/// Writes the name of a series, or takes the one that the title had.
fn set_series(
    series: &mut Option<String>,
    index: &mut Option<f64>,
    from_title: &Option<String>,
    number: Option<f64>,
) {
    match series.take() {
        Some(name) => {
            let (name, own) = self::series(&name, *index);
            *series = Some(name);
            *index = index.or(own);
        }
        None => {
            if from_title.is_some() {
                series.clone_from(from_title);
                *index = index.or(number);
            }
        }
    }
}

/// Also without the space that catalogues leave after an article: "L' étranger".
fn one_line(text: &str) -> String {
    let mut line = String::new();
    for word in text.split_whitespace() {
        let last = line.rsplit(' ').next().unwrap_or_default();
        let is_elided = matches!(&*last.to_lowercase(), "l'" | "l’" | "d'" | "d’");
        if !line.is_empty() && !(is_elided && word.starts_with(char::is_alphabetic)) {
            line.push(' ');
        }
        line.push_str(word);
    }
    line
}

/// Without the point that catalogues put at the end, unless it is that of an
/// abbreviation.
fn without_point(text: &str) -> &str {
    match text.strip_suffix('.') {
        Some(rest) if !rest.contains('.') => {
            let last = rest.rsplit(' ').next().unwrap_or_default();
            let is_word = last.chars().count() > 3 && last.chars().all(char::is_alphabetic);
            if is_word {
                rest
            } else {
                text
            }
        }
        _ => text,
    }
}

/// Words for comparisons, without capitals or accents.
fn words(text: &str) -> Vec<String> {
    let words = text.split(|c: char| !c.is_alphanumeric()).map(plain);
    words.filter(|word| !word.is_empty()).collect()
}

/// Whether a word is in a list, where spaces separate them.
fn is_in(list: &str, word: &str) -> bool {
    list.split(' ').any(|other| other == word)
}

fn has_letters(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

/// Without the separators that a removal leaves at its ends.
fn trimmed(text: &str) -> &str {
    let is_left = |c: char| c.is_whitespace() || DASHES.contains(&c) || ",;:|/".contains(c);
    text.trim_matches(is_left)
}

// ----- Titles -----------------------------------------------------------

pub fn title(raw: &str, language: Option<&str>, authors: &[String]) -> Title {
    let language = language.and_then(languages::code);
    let mut title = Title {
        text: one_line(raw),
        ..Title::default()
    };
    // What is behind something that was removed can go too.
    for _ in 0..8 {
        let before = title.text.clone();
        title.text = without_point(&title.text).to_string();
        strip(&mut title, authors);
        split_volume(&mut title);
        title.text = with_subtitle(&title.text, language);
        title.text = capitals(&title.text, language);
        if title.text == before {
            break;
        }
    }
    title
}

/// Removes one thing that is not the title at one of its ends, if there is one.
fn strip(title: &mut Title, authors: &[String]) {
    const EXTENSIONS: [&str; 9] = [
        ".epub", ".pdf", ".mobi", ".prc", ".azw3", ".azw", ".cbz", ".cbr", ".kepub",
    ];
    let is_author = |text: &str| {
        let sorted = |name: &str| {
            let mut words = words(name);
            words.sort();
            words
        };
        let named = people(&[text.to_string()]);
        let known: HashSet<_> = authors.iter().map(|name| sorted(name)).collect();
        !named.is_empty() && named.iter().all(|name| known.contains(&sorted(name)))
    };
    let text = title.text.clone();
    let lower = text.to_lowercase();
    for extension in EXTENSIONS {
        if let Some(rest) = lower.strip_suffix(extension) {
            if has_letters(rest) && text.is_char_boundary(rest.len()) {
                title.text = text[..rest.len()].trim_end().to_string();
                return;
            }
        }
    }
    if let Some((rest, inside)) = brackets(&text) {
        if is_mention(inside, true) || is_author(inside) {
            title.text = trimmed(rest).to_string();
            return;
        }
        if let Some(volume) = volume(inside, false).filter(|v| v.after.is_empty()) {
            if volume.before.is_empty() {
                title.text = format!("{}, {}", trimmed(rest), volume.label());
            } else {
                title.series = title.series.take().or(Some(volume.before.to_string()));
                title.number = title.number.or(Some(volume.number));
                title.text = trimmed(rest).to_string();
            }
            return;
        }
    }
    for separator in SEPARATORS {
        if let Some((rest, last)) = text.rsplit_once(separator) {
            if has_letters(rest) && (is_mention(last, false) || is_author(last)) {
                title.text = trimmed(rest).to_string();
                return;
            }
        }
        if let Some((first, rest)) = text.split_once(separator) {
            if has_letters(rest) && is_author(first) {
                title.text = trimmed(rest).to_string();
                return;
            }
        }
    }
}

/// What precedes the brackets at the end of a text, and what they hold.
fn brackets(text: &str) -> Option<(&str, &str)> {
    let open = match text.chars().last()? {
        ')' => '(',
        ']' => '[',
        _ => return None,
    };
    let start = text.rfind(open)?;
    let inside = &text[start + 1..text.len() - 1];
    has_letters(&text[..start]).then_some((&text[..start], inside.trim()))
}

/// Whether a text names a format, a shop or an edition, and nothing else.
fn is_mention(text: &str, in_brackets: bool) -> bool {
    const FORMATS: &str = "epub pdf ebook ebooks kindle mobi azw3 cbz cbr kobo numerique digital";
    const SHOPS: &str =
        "zlibrary zlib zliborg 1lib libgen librarygenesis annasarchive pdfdrive amazon \
        kobo fnac googleplay";
    const EDITIONS: &str = "edition editions ausgabe auflage edicion edizione editie";
    const AROUND: &str =
        "format version the book store livre de l en la e com fr org francaise french \
        anglaise english allemande german deutsche espagnole spanish espanola italian \
        italienne international unabridged integrale originale original revised revue \
        1st 2nd 3rd kindle";
    const WHOLE: &str = "texteintegral unabridged versionintegrale textointegral ungekurzt ebook";
    let whole = plain(text);
    if is_in(SHOPS, &whole) || is_in(WHOLE, &whole) || is_site(text) {
        return true;
    }
    let words = words(text);
    let names_format = words.iter().any(|w| is_in(FORMATS, w));
    let names_edition = words.iter().any(|w| is_in(EDITIONS, w));
    // "(Second Edition)": what else the brackets hold is about the edition.
    if in_brackets && names_edition && words.len() <= 5 {
        return true;
    }
    (names_format || names_edition)
        && words.iter().all(|word| {
            let lists = [FORMATS, EDITIONS, AROUND];
            lists.iter().any(|list| is_in(list, word))
        })
}

fn is_site(text: &str) -> bool {
    const ENDS: &str = ".com .org .net .fr .li .sk .is .to .io";
    let text = text.to_lowercase();
    !text.contains(' ')
        && ENDS
            .split(' ')
            .any(|end| text.len() > end.len() && text.ends_with(end))
}

/// A number of volume in a text.
struct Volume<'a> {
    before: &'a str,
    /// As it is written, without a point.
    name: &'a str,
    number: f64,
    after: &'a str,
}

impl Volume<'_> {
    fn label(&self) -> String {
        let name = match plain(self.name).as_str() {
            "" => return format!("#{}", self.number),
            "t" => "tome".to_string(),
            "vol" => "volume".to_string(),
            "band" | "bd" => "Band".to_string(),
            _ => self.name.to_lowercase(),
        };
        format!("{name} {}", self.number)
    }
}

/// Finds "tome 2", "#2"… When `apart`, something has to separate it from what is
/// before.
fn volume(text: &str, apart: bool) -> Option<Volume<'_>> {
    let mut previous = ' ';
    for (start, c) in text.char_indices() {
        let begins = !previous.is_alphanumeric();
        previous = c;
        if !begins || !(c == '#' || c.is_alphabetic()) {
            continue;
        }
        let rest = &text[start..];
        let end = match c {
            '#' => 1,
            _ => rest
                .find(|c: char| !c.is_alphabetic())
                .unwrap_or(rest.len()),
        };
        let name = &rest[..end];
        if c != '#' && !is_in(NAMES_OF_VOLUMES, &plain(name)) {
            continue;
        }
        let digits = rest[end..].trim_start_matches(['.', ' ']);
        let length = digits
            .find(|c: char| !c.is_alphanumeric())
            .unwrap_or(digits.len());
        let Some(number) = volume_number(&digits[..length]) else {
            continue;
        };
        let (mut number, mut after) = (number, &digits[length..]);
        // "2.5"
        let tenth = after.strip_prefix('.').and_then(|text| text.chars().next());
        if let Some(tenth) = tenth.and_then(|c| c.to_digit(10)) {
            let next = after[2..].chars().next();
            if next.is_none_or(|c| !c.is_alphanumeric()) {
                number += f64::from(tenth) / 10.0;
                after = &after[2..];
            }
        }
        let before = text[..start].trim_end();
        let is_apart = c == '#' || before.ends_with([',', ';', ':', '.', '|', '(', '[']);
        let is_apart = is_apart || before.ends_with(DASHES);
        let before = trimmed(before.trim_end_matches(['(', '[', '.']));
        if apart && (!is_apart || !has_letters(before)) {
            continue;
        }
        let after = after.trim_start_matches([')', ']']);
        let is_end = after.trim_start().starts_with([':', ',', '.', ';', '|'])
            || after.trim_start().starts_with(DASHES);
        if !after.trim().is_empty() && !is_end {
            continue;
        }
        let name = if c == '#' { "" } else { name };
        let after = trimmed(after.trim_start_matches(['.', ' ']));
        return Some(Volume {
            before,
            name,
            number,
            after,
        });
    }
    None
}

/// In digits, or in Roman numerals.
fn volume_number(text: &str) -> Option<f64> {
    if (1..=4).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().ok();
    }
    roman(text).map(f64::from)
}

/// Up to 39, which is enough, and does not take words for numbers.
fn roman(text: &str) -> Option<u32> {
    const UNITS: [&str; 10] = ["", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX"];
    let tens = text.len() - text.trim_start_matches('X').len();
    let units = UNITS.iter().position(|unit| *unit == &text[tens..])?;
    (tens <= 3 && !text.is_empty()).then_some(10 * tens as u32 + units as u32)
}

/// "Series, tome 1 : Title" is the title of a book in a series.
fn split_volume(title: &mut Title) {
    let text = title.text.clone();
    let Some(volume) = volume(&text, true) else {
        return;
    };
    let series = title.series.take();
    title.series = series.or(Some(volume.before.to_string()));
    title.number = title.number.or(Some(volume.number));
    title.text = match (has_letters(volume.after), volume.name) {
        (true, _) => volume.after.to_string(),
        (false, "") => format!("{} {}", volume.before, volume.label()),
        (false, _) => format!("{}, {}", volume.before, volume.label()),
    };
}

/// The title and its subtitle, if two points separate them. "2:22" has none.
fn parts(text: &str) -> (&str, Option<&str>) {
    let parts = text
        .split_once(": ")
        .filter(|(main, subtitle)| has_letters(main) && has_letters(subtitle));
    match parts {
        Some((main, subtitle)) => (main.trim_end(), Some(subtitle.trim_start())),
        None => (text, None),
    }
}

fn with_subtitle(text: &str, language: Option<&str>) -> String {
    // They say what kind of book it is, and only some sources write them.
    const KINDS: &str = "roman anovel einroman novela unanovela";
    // Also behind a subtitle.
    let text = match text.rsplit_once(':') {
        Some((rest, last)) if has_letters(rest) && is_in(KINDS, &plain(last)) => rest.trim_end(),
        _ => text,
    };
    let (main, Some(subtitle)) = parts(text) else {
        return text.to_string();
    };
    let first = subtitle.split(' ').next().unwrap_or_default();
    let subtitle = match first.chars().any(char::is_uppercase) {
        true => subtitle.to_string(),
        false => capital(subtitle),
    };
    let points = if language == Some("fra") { " :" } else { ":" };
    format!("{main}{points} {subtitle}")
}

// ----- Capitals ---------------------------------------------------------

/// Corrects titles in capitals or in small letters, by the usage of the language. In
/// English and in French, usage also adds some to the others.
fn capitals(text: &str, language: Option<&str>) -> String {
    let Some(language @ ("fra" | "eng" | "deu" | "spa")) = language else {
        return text.to_string();
    };
    let written = text
        .split(' ')
        .filter(|w| w.chars().any(char::is_alphabetic));
    let long = |size: usize| {
        let letters = |w: &&str| w.chars().filter(|c| c.is_alphabetic()).count() >= size;
        written.clone().filter(letters).count()
    };
    // One short word can be an acronym, or be written so on purpose.
    if long(2) < 2 && long(7) == 0 {
        return text.to_string();
    }
    let has = |is: fn(char) -> bool| text.chars().any(is);
    let shouted = !has(char::is_lowercase);
    let whispered = !has(char::is_uppercase);
    let (main, subtitle) = parts(text);
    let part = |part: &str| match shouted || whispered {
        true => spell(part, language, shouted),
        false => complete(part, language),
    };
    match subtitle {
        Some(subtitle) => {
            let points = if text[main.len()..].starts_with(' ') {
                " :"
            } else {
                ":"
            };
            let subtitle = match shouted || whispered || language == "eng" {
                true => part(subtitle),
                false => subtitle.to_string(),
            };
            format!("{}{points} {subtitle}", part(main))
        }
        None => part(main),
    }
}

/// With a capital at its first letter, unless a digit comes before.
fn capital(text: &str) -> String {
    let first = text.char_indices().find(|(_, c)| c.is_alphanumeric());
    match first {
        Some((i, c)) if c.is_lowercase() => {
            let end = i + c.len_utf8();
            let upper: String = c.to_uppercase().collect();
            format!("{}{upper}{}", &text[..i], &text[end..])
        }
        _ => text.to_string(),
    }
}

/// Each part of a word that a hyphen or an apostrophe separates.
fn pieces(word: &str) -> Vec<&str> {
    word.split_inclusive(['-', '\'', '’']).collect()
}

/// A word in small letters, unless it is an acronym or a number.
fn small(word: &str, shouted: bool) -> String {
    const ACRONYMS: &str = "usa fbi cia uk urss ussr nasa ue adn dna onu ufo ovni aids sida ai";
    const SHORTENED: &str = "mr mrs ms dr st mme mlle jr sr";
    let key = plain(word);
    let letters = || key.chars().filter(|c| c.is_alphabetic());
    let count = letters().count();
    let is_number = |text: &str| {
        text.len() > 1 && roman(text).is_some() && (shouted || !["VI", "XI", "XX"].contains(&text))
    };
    let upper = word.to_uppercase();
    let bare = upper.trim_matches(|c: char| !c.is_alphanumeric());
    // "U.S.A."
    let dotted = shouted && word.matches('.').count() > 1 && count <= 5;
    let no_vowel = shouted
        && count > 1
        && !letters().any(|c| "aeiouyœæ".contains(c))
        && key.chars().all(|c| c.is_ascii_alphanumeric())
        && !is_in(SHORTENED, &key);
    let known = is_in(ACRONYMS, &key) && !(key == "ai" && word.contains(['\'', '’']));
    if dotted || no_vowel || known || is_number(bare) {
        return upper;
    }
    // "XIXe siècle"
    if let Some(century) = bare.strip_suffix('E').filter(|n| is_number(n)) {
        return upper.replacen(bare, &format!("{century}e"), 1);
    }
    word.to_lowercase()
}

fn spell(text: &str, language: &str, shouted: bool) -> String {
    let words: Vec<String> = text
        .split(' ')
        .map(|word| {
            let pieces = pieces(word).into_iter();
            pieces.map(|piece| small(piece, shouted)).collect()
        })
        .collect();
    let text = words.join(" ");
    match language {
        "deu" => {
            let words: Vec<String> = words.iter().map(|word| german(word)).collect();
            capital(&words.join(" "))
        }
        "spa" => capital(&text),
        "eng" => english(&text),
        _ => french(&capital(&text)),
    }
}

/// Adds the capitals that usage wants.
fn complete(text: &str, language: &str) -> String {
    match language {
        "eng" => english(text),
        "fra" => french(text),
        _ => text.to_string(),
    }
}

fn is_small(word: &str) -> bool {
    !word.chars().any(char::is_uppercase)
}

/// "The Name of the Rose"
fn english(text: &str) -> String {
    const SMALL: &str = "a an the and but or nor for of in on at to by from with as vs de la du";
    /// Words that a letter can follow.
    const LETTERED: &str = "vitamin vitamins hepatitis influenza plan type class group grade \
        level section series part appendix volume book team block unit model company studio";
    let words: Vec<&str> = text.split(' ').collect();
    let last = words.len() - 1;
    let written = words.iter().enumerate().map(|(i, word)| {
        let key = plain(word);
        if !is_small(word) {
            // "The Name Of The Rose"
            let known = ["Of", "The", "And", "A", "An"].contains(word);
            let after_stop = i > 0 && words[i - 1].ends_with(['.', '!', '?', ':', '-', '–', '—']);
            // "Vitamin A and Health"
            let is_letter = *word == "A"
                && i > 0
                && (is_in(LETTERED, &plain(words[i - 1]))
                    || words
                        .get(i + 1)
                        .is_some_and(|next| is_in(SMALL, &plain(next))));
            return match known && i > 0 && i < last && !after_stop && !is_letter {
                true => word.to_lowercase(),
                false => word.to_string(),
            };
        }
        if i > 0 && i < last && is_in(SMALL, &key) {
            return word.to_string();
        }
        // "Twenty-One", but "Don't"
        let parts = word.split('-').enumerate().map(|(i, part)| {
            match i > 0 && is_in(SMALL, &plain(part)) {
                true => part.to_string(),
                false => capital(part),
            }
        });
        parts.collect::<Vec<_>>().join("-")
    });
    written.collect::<Vec<_>>().join(" ")
}

/// "Le Petit Prince": after an article at the start, the noun has a capital, and so do
/// the adjectives before it. Nothing tells names from other words: they are left as
/// they are.
fn french(text: &str) -> String {
    const BEFORE: &str =
        "petit petite petits petites grand grande grands grandes bon bonne bons bonnes \
        beau bel belle beaux belles vieux vieil vieille vieilles jeune jeunes nouveau \
        nouvel nouvelle nouveaux nouvelles premier premiere dernier derniere derniers \
        mauvais mauvaise deux trois quatre cinq six sept dix cent mille";
    let mut words: Vec<String> = text.split(' ').map(str::to_string).collect();
    let mut i = 0;
    match plain(&words[0]).as_str() {
        "le" | "la" | "les" => i = 1,
        _ => {
            let elided = ["L'", "L’"].iter().find_map(|l| words[0].strip_prefix(l));
            let Some(noun) = elided else {
                return text.to_string();
            };
            let more = is_in(BEFORE, &plain(noun));
            if is_small(noun) {
                let article = words[0][..words[0].len() - noun.len()].to_string();
                words[0] = article + &capital(noun);
            }
            if !more {
                return words.join(" ");
            }
            i += 1;
        }
    }
    while let Some(word) = words.get_mut(i) {
        let more = is_in(BEFORE, &plain(word));
        if is_small(word) {
            *word = capital(word);
        }
        if !more {
            break;
        }
        i += 1;
    }
    words.join(" ")
}

/// Nouns have a capital. Only words that are certainly not nouns stay small.
fn german(word: &str) -> String {
    const SMALL: &str =
        "der die das den dem des ein eine einen einem einer eines und oder aber als wie \
        wenn weil dass ob in im an am auf aus bei beim bis durch fur gegen mit nach \
        ohne um unter uber von vom vor zu zum zur zwischen hinter neben seit ich du er \
        sie es wir ihr mein meine dein deine sein seine ihre unser unsere nicht nichts \
        kein keine ist sind war hat wird was wer wo warum auch nur noch so sich";
    const ADJECTIVES: &str =
        "klein gross alt neu jung letzt erst zweit schon lang kurz rot schwarz weiss \
        blau grun golden ganz unendlich geheim toten fremd deutsch best";
    let key = plain(word).replace('ß', "ss");
    let ends = ["e", "en", "er", "es", "em"];
    let is_adjective = ends.iter().any(|end| {
        key.strip_suffix(end)
            .is_some_and(|stem| is_in(ADJECTIVES, stem))
    });
    if is_in(SMALL, &key) || is_adjective {
        word.to_string()
    } else {
        capital(word)
    }
}

/// What a title is sorted by: "Trois Mousquetaires, Les". Without a language, the
/// articles are those of Calibre.
pub fn title_sort(title: &str, language: Option<&str>) -> String {
    let articles: &[&str] = match language.and_then(languages::code) {
        None => &["the", "a", "an", "le", "la", "les", "un", "une", "des"],
        Some("fra") => &["le", "la", "les", "un", "une", "des"],
        Some("eng") => &["the", "a", "an"],
        Some("deu") => &["der", "die", "das", "ein", "eine"],
        Some("spa") => &["el", "la", "los", "las", "un", "una", "unos", "unas"],
        Some(_) => &[],
    };
    if let Some((article, rest)) = title.split_once(' ') {
        if articles.contains(&article.to_lowercase().as_str()) && !rest.trim().is_empty() {
            return format!("{}, {article}", rest.trim());
        }
    }
    if language.and_then(languages::code) == Some("fra") {
        for article in ["L'", "L’", "l'", "l’"] {
            if let Some(rest) = title.strip_prefix(article).filter(|rest| has_letters(rest)) {
                return format!("{rest}, {article}");
            }
        }
    }
    title.to_string()
}

// ----- People -----------------------------------------------------------

/// One text can join many.
const MAX_PEOPLE: usize = 500;

/// Everyone in a list, each one once.
pub fn people(names: &[String]) -> Vec<String> {
    let mut known = HashSet::new();
    let names = names.iter().flat_map(|text| apart(&one_line(text)));
    let names = names.map(|name| person(&name));
    let new = names.filter(|name| !name.is_empty() && known.insert(plain(name)));
    new.take(MAX_PEOPLE).collect()
}

/// Whether a text looks like a whole name.
fn is_full_name(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    let starts_well = |word: &&str| word.starts_with(char::is_uppercase);
    (2..=5).contains(&words.len())
        && [words.first(), words.last()]
            .into_iter()
            .flatten()
            .all(starts_well)
}

/// The people that a text joins. "Simon & Schuster" is one name.
fn apart(text: &str) -> Vec<String> {
    let all = |parts: &[&str]| parts.len() > 1 && parts.iter().all(|part| is_full_name(part));
    if text.contains(';') {
        return text
            .split(';')
            .flat_map(|part| apart(part.trim()))
            .collect();
    }
    for joint in [" & ", " and ", " et ", " und ", " y ", " / ", " | "] {
        let parts: Vec<&str> = text.split(joint).collect();
        // The first ones can have commas between them.
        let whole = parts.len() > 1
            && parts.iter().all(|part| {
                is_full_name(part) || all(&part.split(',').map(str::trim).collect::<Vec<_>>())
            });
        if whole {
            return parts.into_iter().flat_map(apart_by_commas).collect();
        }
    }
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    // Two can be a last name and first names.
    if parts.len() > 2 && all(&parts) {
        return parts.into_iter().map(str::to_string).collect();
    }
    vec![text.to_string()]
}

fn apart_by_commas(text: &str) -> Vec<String> {
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    match parts.iter().all(|part| is_full_name(part)) {
        true => parts.into_iter().map(str::to_string).collect(),
        false => vec![text.trim().to_string()],
    }
}

/// "First Last", without dates or roles.
fn person(raw: &str) -> String {
    let mut name = raw.to_string();
    while let Some((rest, inside)) = brackets(&name) {
        if !is_date(inside) && !is_role(inside) {
            break;
        }
        name = rest.trim_end().to_string();
    }
    for start in ["By ", "by ", "Par ", "Von ", "Written by ", "Escrito por "] {
        let rest = name.strip_prefix(start).filter(|rest| is_full_name(rest));
        // "Von" can be a part of the name.
        if let Some(rest) = rest.filter(|_| start != "Von ") {
            name = rest.to_string();
        }
    }
    // "Hugo, Victor, 1802-1885"
    while let Some((rest, last)) = name.rsplit_once(',') {
        if !is_date(last.trim()) && !is_role(last.trim()) {
            break;
        }
        name = rest.trim_end().to_string();
    }
    if let Some((rest, last)) = name.rsplit_once(' ') {
        if last.contains(DASHES) && is_date(last) && has_letters(rest) {
            name = rest.trim_end().to_string();
        }
    }
    let name = name.trim_matches([' ', ',', ';']).to_string();
    if !is_someone(&name) {
        return raw.to_string();
    }
    initials(&name_capitals(&first_name_first(&name)))
}

/// Years, such as "1802-1885", "1947-" or "b. 1947".
fn is_date(text: &str) -> bool {
    let mut words = text.split(|c: char| !c.is_alphanumeric());
    let years = |w: &str| w.len() == 4 && w.bytes().all(|b| b.is_ascii_digit());
    let mut found = false;
    let all = words.all(|word| {
        found |= years(word);
        years(word) || ["", "b", "d", "ca", "c", "ne", "born", "geb", "né"].contains(&word)
    });
    all && found
}

fn is_role(text: &str) -> bool {
    const ROLES: &str = "auteur autrice auteure author autor autora autorin verfasser traducteur \
        traductrice traduction trad translator ubersetzer ubersetzerin traductor \
        traductora illustrateur illustratrice illustrations illustrator ill ilustrador \
        ilustradora editor ed editeur herausgeber hrsg scenariste scenario dessinateur \
        dessinatrice dessin coloriste couleurs preface prefacier writer artist";
    let words = words(text);
    let around = ["du", "texte", "scientifique", "et", "and", "de", "la"];
    let named = |w: &String| is_in(ROLES, w);
    words.iter().any(named)
        && words
            .iter()
            .all(|w| named(w) || around.contains(&w.as_str()))
}

/// "Alexandre Dumas" from "Dumas, Alexandre".
fn first_name_first(name: &str) -> String {
    const AFTER: &str = "jr sr ii iii iv junior";
    const COMPANY: &str = "inc ltd llc gmbh sa corp co limited plc";
    let mut parts: Vec<&str> = name.split(',').map(str::trim).collect();
    let mut after = "";
    if let Some(last) = parts.last().filter(|_| parts.len() > 1) {
        let last = plain(last);
        if is_in(COMPANY, &last) {
            return name.to_string();
        }
        if is_in(AFTER, &last) {
            after = parts.pop().unwrap_or_default();
        }
    }
    let one_word = |text: &str| !text.contains(' ');
    let name = match parts[..] {
        [name] => name.to_string(),
        [last, first] if !first.is_empty() && !last.is_empty() => {
            // Otherwise they can be two people.
            let particle = first
                .rsplit(' ')
                .next()
                .is_some_and(|word| is_small(word) && !one_word(first));
            if !one_word(last) && !one_word(first) && !particle && !has_initial(first) {
                return name.to_string();
            }
            match particle && first.ends_with(['\'', '’']) {
                true => format!("{first}{last}"),
                false => format!("{first} {last}"),
            }
        }
        _ => return name.to_string(),
    };
    format!("{name} {after}").trim_end().to_string()
}

fn has_initial(text: &str) -> bool {
    let mut words = text.split(' ');
    words.any(|word| word.ends_with('.') && word.chars().count() <= 3)
}

/// "J. R. R. Tolkien" from "J.R.R. Tolkien" or "J R R Tolkien".
fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split(' ').collect();
    if words.len() < 2 {
        return name.to_string();
    }
    let last = words.len() - 1;
    let written = words.iter().enumerate().map(|(i, word)| {
        let letters: Vec<char> = word.chars().filter(|c| *c != '.').collect();
        let all_upper = letters.iter().all(|c| c.is_uppercase());
        let dotted = word.ends_with('.') && word.matches('.').count() == letters.len();
        let alone = letters.len() == 1 && *word == letters[0].to_string() && i < last;
        if all_upper && (dotted || alone) && !letters.is_empty() {
            let letters: Vec<String> = letters.iter().map(|c| format!("{c}.")).collect();
            return letters.join(" ");
        }
        word.to_string()
    });
    written.collect::<Vec<_>>().join(" ")
}

fn name_capitals(name: &str) -> String {
    // They write their name so.
    const CHOSEN: [&str; 4] = ["bellhooks", "eecummings", "danahboyd", "adriennemareebrown"];
    const PARTICLES: &str = "de du des von van der den zu zur del dos da y ten";
    let words: Vec<&str> = name.split(' ').collect();
    if words.len() < 2 || CHOSEN.contains(&plain(name).as_str()) {
        return name.to_string();
    }
    let letters = |word: &str| word.chars().filter(|c| c.is_alphabetic()).count();
    let is_upper = |word: &str| !word.chars().any(char::is_lowercase) && letters(word) > 0;
    let recased = |word: &str| -> String {
        let mut written = String::new();
        for piece in pieces(word) {
            let piece = piece.to_lowercase();
            let elided = matches!(&*piece, "d'" | "d’");
            match (elided, piece.strip_prefix("mc")) {
                (true, _) => written += &piece,
                (_, Some(rest)) if rest.chars().count() > 2 => {
                    written = written + "Mc" + &capital(rest);
                }
                _ => written += &capital(&piece),
            }
        }
        written
    };
    let whole = words.iter().all(|word| is_upper(word)) || words.iter().all(|w| is_small(w));
    if whole {
        let mut after_particle = false;
        let written = words.iter().enumerate().map(|(i, word)| {
            let key = plain(word);
            let is_particle = i > 0 && i + 1 < words.len() && is_in(PARTICLES, &key)
                || after_particle && key == "la";
            after_particle = is_particle;
            let vowels = key.chars().any(|c| "aeiouy".contains(c));
            let initials = word.contains('.') || letters(word) == 1 || !vowels;
            match is_particle {
                true => word.to_lowercase(),
                false if initials || roman(word).is_some() => word.to_uppercase(),
                false => recased(word),
            }
        });
        return written.collect::<Vec<_>>().join(" ");
    }
    // "Victor HUGO", or "HUGO Victor"
    let is_last_name = |word: &&str| {
        let vowels = plain(word).chars().any(|c| "aeiouy".contains(c));
        is_upper(word)
            && letters(word) > 2
            && !word.contains('.')
            && vowels
            && roman(word).is_none()
    };
    let written: Vec<String> = words
        .iter()
        .map(|word| match is_last_name(word) {
            true => recased(word),
            false => word.to_string(),
        })
        .collect();
    let last_names = words.iter().take_while(|word| is_last_name(word)).count();
    let long = words.first().is_some_and(|word| letters(word) > 3);
    if last_names > 0 && long && !words[last_names..].iter().any(is_last_name) {
        let (last, first) = written.split_at(last_names);
        return format!("{} {}", first.join(" "), last.join(" "));
    }
    written.join(" ")
}

// ----- Publishers and series --------------------------------------------

/// Without its city or its legal form.
pub fn publisher(raw: &str) -> String {
    const CITIES: &str =
        "paris lyon marseille toulouse bordeaux lille nantes strasbourg grenoble rennes \
        arles bruxelles brussels geneve geneva lausanne neuchatel fribourg zurich bern \
        berne basel bale montreal quebec toronto london londres oxford cambridge \
        edinburgh dublin newyork newyorkny boston bostonma chicago sanfrancisco \
        losangeles philadelphia sydney melbourne berlin munchen munich hamburg \
        frankfurt frankfurtammain frankfurtam koln stuttgart leipzig wien vienna \
        madrid barcelona sevilla valencia mexico buenosaires bogota milano";
    const FORMS: &str =
        "inc ltd limited llc gmbh gmbhcokg cokg plc corp corporation sarl sas srl spa \
        slu sau bv nv pty ptyltd sa sl ag kg";
    // "Sa" and "Ag" are also words: they need their points or their capitals.
    let is_form = |text: &str| {
        let key = plain(text);
        let sure = key.len() > 3 || matches!(&*key, "inc" | "ltd" | "llc" | "plc");
        is_in(FORMS, &key) && (sure || is_shouted(text))
    };
    let is_city = |text: &str| is_in(CITIES, &plain(text));
    let mut name = one_line(raw);
    // In a catalogue, what the book does not say itself.
    let guessed = name.strip_prefix('[').and_then(|n| n.strip_suffix(']'));
    if let Some(inside) = guessed.filter(|inside| !inside.contains(['[', ']'])) {
        name = inside.trim().to_string();
    }
    for _ in 0..8 {
        let mut next = None;
        if let Some((rest, inside)) = brackets(&name) {
            if is_city(inside) || is_form(inside) {
                next = Some(rest);
            }
        }
        if let Some((first, rest)) = name.split_once(':') {
            if first.split([';', '/']).all(is_city) {
                next = next.or(Some(rest));
            }
        }
        if let Some((rest, last)) = name.rsplit_once(',') {
            if is_city(last) || is_form(last) {
                next = next.or(Some(rest));
            }
        }
        // "GmbH & Co. KG" has several words.
        let ends = name.match_indices(' ').map(|(i, _)| i);
        let form = ends.into_iter().find(|i| is_form(&name[*i..]));
        let next = next.or(form.map(|i| &name[..i]));
        match next.map(trimmed).filter(|next| has_letters(next)) {
            Some(next) => name = next.to_string(),
            None => break,
        }
    }
    name
}

fn is_shouted(text: &str) -> bool {
    !text.chars().any(char::is_lowercase)
}

/// The name of a series, and the number that was with it. `known` is the one given
/// apart.
pub fn series(raw: &str, known: Option<f64>) -> (String, Option<f64>) {
    let mut name = without_point(&one_line(raw)).to_string();
    let mut number = None;
    for _ in 0..8 {
        let mut next = None;
        if let Some(volume) = volume(&name, true).filter(|v| !has_letters(v.after)) {
            next = Some((volume.before.to_string(), Some(volume.number)));
        } else if let Some((rest, inside)) = brackets(&name) {
            let volume = volume(inside, false).filter(|v| v.before.is_empty());
            let value = volume.filter(|v| v.after.is_empty()).map(|v| v.number);
            if value.is_some() || is_mention(inside, true) {
                next = Some((trimmed(rest).to_string(), value));
            }
        }
        // "Les Rougon-Macquart ; 13", as in library catalogues.
        if next.is_none() {
            if let Some((rest, last)) = name.rsplit_once([';', ' ']) {
                let value = volume_number(last.trim());
                let is_known = value.is_some() && value == known;
                let catalogued = rest.trim_end().ends_with(';') || name.contains(';');
                if value.is_some() && has_letters(rest) && (catalogued || is_known) {
                    next = Some((trimmed(rest).to_string(), value));
                }
            }
        }
        let Some((rest, value)) = next.filter(|(rest, _)| has_letters(rest)) else {
            break;
        };
        name = rest;
        number = number.or(value);
    }
    (name, number)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::test_support::{zip, TestApp};

    fn written(raw: &str, language: &str, authors: &[&str]) -> Title {
        let authors: Vec<String> = authors.iter().map(|a| a.to_string()).collect();
        let language = Some(language).filter(|l| !l.is_empty());
        let title = title(raw, language, &authors);
        let again = super::title(&title.text, language, &authors);
        assert_eq!(again.text, title.text, "{raw}: twice");
        title
    }

    #[test]
    fn titles_only_keep_the_title() {
        for (raw, language, expected) in [
            ("Dune (French Edition)", "fr", "Dune"),
            ("Dune (Kindle Edition) (French Edition)", "fr", "Dune"),
            ("Dune [ePub]", "", "Dune"),
            ("L' oreille cassée.", "fr", "L'Oreille cassée"),
            (
                "L'Oreille cassée. (French Edition)",
                "fr",
                "L'Oreille cassée",
            ),
            ("Voyage d' hiver", "fr", "Voyage d'hiver"),
            ("Histoires, contes, etc.", "fr", "Histoires, contes, etc."),
            (
                "The Adventures of T.S. Spivet.",
                "en",
                "The Adventures of T.S. Spivet.",
            ),
            ("Dune.epub", "", "Dune"),
            ("Dune (z-lib.org)", "", "Dune"),
            ("Dune - Édition numérique", "", "Dune"),
            ("Dune - Frank Herbert", "", "Dune"),
            ("Frank Herbert - Dune", "", "Dune"),
            ("Herbert, Frank - Dune (texte intégral)", "", "Dune"),
            ("Dune (Frank Herbert)", "", "Dune"),
            ("Dune : roman", "fr", "Dune"),
            (
                "Buddenbrooks : Verfall einer Familie : Roman",
                "de",
                "Buddenbrooks: Verfall einer Familie",
            ),
            ("Dune: A Novel", "en", "Dune"),
            ("Dune - Frank Herbert (PDF)", "", "Dune"),
            // Nothing tells what they are.
            ("Dune (Folio)", "", "Dune (Folio)"),
            ("Frank Herbert", "", "Frank Herbert"),
            ("Frank Herbert - PDF", "", "Frank Herbert"),
            ("Dune - Le Mook", "", "Dune - Le Mook"),
            ("The Kindle", "en", "The Kindle"),
        ] {
            let title = written(raw, language, &["Frank Herbert"]);
            assert_eq!(title.text, expected, "{raw}");
            assert_eq!(title.series, None, "{raw}");
        }
        let french = written("Si c'est un homme", "fr", &[]);
        assert_eq!(french.text, "Si c'est un homme");
        let by = written("Poems by Emily Dickinson", "en", &["Emily Dickinson"]);
        assert_eq!(by.text, "Poems by Emily Dickinson");
    }

    #[test]
    fn strange_titles_are_not_damaged() {
        for title in [
            "1984",
            "SPQR",
            "e",
            "Z",
            "2:22",
            "S.",
            "11/22/63",
            "V.",
            "Room",
            "It",
            "Ubik",
            "Fahrenheit 451",
            "Catch-22",
            "J'accuse…!",
            "#",
            "???",
            "(...)",
            "Book 3",
            "[REC]",
            "iPhone",
            "IQ84",
            "C#",
            "Area 51",
            "Tome 1",
            "Édition",
        ] {
            for language in ["", "fr", "en", "de", "es"] {
                assert_eq!(written(title, language, &["X Y"]).text, title, "{language}");
            }
        }
    }

    #[test]
    fn capitals_follow_the_language() {
        for (raw, language, expected) in [
            ("LE PETIT PRINCE", "fr", "Le Petit Prince"),
            ("le petit prince", "fr", "Le Petit Prince"),
            ("Le petit prince", "fr", "Le Petit Prince"),
            ("L'ÉTRANGER", "fr", "L'Étranger"),
            (
                "À LA RECHERCHE DU TEMPS PERDU",
                "fr",
                "À la recherche du temps perdu",
            ),
            ("LES TROIS MOUSQUETAIRES", "fr", "Les Trois Mousquetaires"),
            ("LA FRANCE DU XIXE SIÈCLE", "fr", "La France du XIXe siècle"),
            (
                "20 000 LIEUES SOUS LES MERS",
                "fr",
                "20 000 lieues sous les mers",
            ),
            ("THE LITTLE PRINCE", "en", "The Little Prince"),
            ("The little prince", "en", "The Little Prince"),
            ("The Name Of The Rose", "en", "The Name of the Rose"),
            ("Once Upon A Time", "en", "Once Upon a Time"),
            ("The Vitamin A Handbook", "en", "The Vitamin A Handbook"),
            ("From A to B", "en", "From A to B"),
            (
                "WORLD WAR II: THE FBI FILES",
                "en",
                "World War II: The FBI Files",
            ),
            ("DER KLEINE PRINZ", "de", "Der kleine Prinz"),
            ("der name der rose", "de", "Der Name der Rose"),
            ("Der kleine Prinz", "de", "Der kleine Prinz"),
            ("CIEN AÑOS DE SOLEDAD", "es", "Cien años de soledad"),
            ("GERMINAL", "fr", "Germinal"),
            // Nobody knows the usage.
            ("LE PETIT PRINCE", "", "LE PETIT PRINCE"),
            ("IL NOME DELLA ROSA", "it", "IL NOME DELLA ROSA"),
        ] {
            assert_eq!(written(raw, language, &[]).text, expected, "{raw}");
        }
    }

    #[test]
    fn series_and_subtitles_are_separated() {
        let title = |text: &str, series: Option<&str>, number: Option<f64>| Title {
            text: text.to_string(),
            series: series.map(str::to_string),
            number,
        };
        let throne = title("La Glace et le feu", Some("Le Trône de fer"), Some(1.0));
        for raw in [
            "Le Trône de fer, tome 1 : La glace et le feu",
            "Le Trône de fer - Tome 01 - La glace et le feu",
            "Le Trône de fer (Tome I) : La Glace et le feu",
            "Le Trône de fer. T1, La Glace et le feu",
            "La Glace et le feu (Le Trône de fer, tome 1)",
            "La Glace et le feu (Le Trône de fer #1)",
        ] {
            assert_eq!(written(raw, "fr", &[]), throne, "{raw}");
        }
        for raw in [
            "Naruto - Tome 12",
            "Naruto, T. 12",
            "Naruto (Tome 12)",
            "Naruto T.12",
        ] {
            let title = written(raw, "fr", &[]);
            let clear = raw != "Naruto T.12";
            let expected = if clear { "Naruto, tome 12" } else { raw };
            assert_eq!(title.text, expected);
            assert_eq!(title.number, clear.then_some(12.0));
        }
        let half = written("Edgedancer (Stormlight #2.5)", "en", &[]);
        assert_eq!(half, title("Edgedancer", Some("Stormlight"), Some(2.5)));

        for (raw, language, expected) in [
            (
                "Sapiens: une brève histoire",
                "fr",
                "Sapiens : Une brève histoire",
            ),
            (
                "Sapiens : a brief history",
                "en",
                "Sapiens: A Brief History",
            ),
            (
                "Sapiens : Eine kurze Geschichte",
                "de",
                "Sapiens: Eine kurze Geschichte",
            ),
        ] {
            assert_eq!(written(raw, language, &[]), title(expected, None, None));
        }
    }

    #[test]
    fn titles_are_sorted_without_the_articles_of_their_language() {
        for (title, language, expected) in [
            ("Les Misérables", None, "Misérables, Les"),
            ("Les Misérables", Some("fra"), "Misérables, Les"),
            ("L'Étranger", Some("fra"), "Étranger, L'"),
            ("Die Verwandlung", Some("deu"), "Verwandlung, Die"),
            ("Die Hard", Some("eng"), "Die Hard"),
            ("El amor", Some("spa"), "amor, El"),
            ("A comme association", Some("fra"), "A comme association"),
            ("The Trial", Some("eng"), "Trial, The"),
            ("Germinal", Some("fra"), "Germinal"),
            ("The", Some("eng"), "The"),
        ] {
            assert_eq!(title_sort(title, language), expected);
        }
    }

    fn all(names: &[&str]) -> Vec<String> {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let once = people(&names);
        assert_eq!(people(&once), once, "{names:?}: twice");
        once
    }

    #[test]
    fn people_are_written_first_name_first() {
        for (raw, expected) in [
            ("Hugo, Victor", "Victor Hugo"),
            ("Hugo, Victor (1802-1885)", "Victor Hugo"),
            ("Hugo, Victor, 1802-1885", "Victor Hugo"),
            ("Victor Hugo (Auteur)", "Victor Hugo"),
            ("Victor Hugo [Auteur du texte]", "Victor Hugo"),
            ("by Victor Hugo", "Victor Hugo"),
            ("Victor HUGO", "Victor Hugo"),
            ("HUGO Victor", "Victor Hugo"),
            ("VICTOR HUGO", "Victor Hugo"),
            ("victor hugo", "Victor Hugo"),
            ("Gogh, Vincent van", "Vincent van Gogh"),
            ("Ormesson, Jean d'", "Jean d'Ormesson"),
            ("CHARLES DE GAULLE", "Charles de Gaulle"),
            ("JEAN-PAUL SARTRE", "Jean-Paul Sartre"),
            ("CORMAC MCCARTHY", "Cormac McCarthy"),
            ("Le Guin, Ursula K.", "Ursula K. Le Guin"),
            ("J.R.R. Tolkien", "J. R. R. Tolkien"),
            ("J R R Tolkien", "J. R. R. Tolkien"),
            ("Tolkien, J. R. R.", "J. R. R. Tolkien"),
            ("King, Martin Luther, Jr.", "Martin Luther King Jr."),
            // As they are.
            ("Robert De Niro", "Robert De Niro"),
            ("Malcolm X", "Malcolm X"),
            ("bell hooks", "bell hooks"),
            ("Jean-Paul II", "Jean-Paul II"),
            ("Simon & Schuster", "Simon & Schuster"),
            ("Colette", "Colette"),
            ("CNRS", "CNRS"),
            ("Google, Inc.", "Google, Inc."),
            ("Anonyme", "Anonyme"),
            ("村上春樹", "村上春樹"),
        ] {
            assert_eq!(all(&[raw]), [expected], "{raw}");
        }
    }

    #[test]
    fn a_text_can_join_very_many_people() {
        let names = (0..60_000).map(|i| format!("a{i}")).collect::<Vec<_>>();
        let start = std::time::Instant::now();
        let found = people(&[names.join(";")]);
        assert_eq!(found.len(), MAX_PEOPLE);
        assert_eq!(people(&[";a".repeat(60_000)]).len(), 1);
        assert!(start.elapsed().as_secs() < 10);
    }

    #[test]
    fn people_joined_in_one_text_are_separated() {
        for raw in [
            "René Goscinny; Albert Uderzo",
            "Goscinny, René ; Uderzo, Albert",
            "René Goscinny & Albert Uderzo",
            "René Goscinny et Albert Uderzo",
            "René Goscinny / Albert Uderzo",
        ] {
            assert_eq!(all(&[raw]), ["René Goscinny", "Albert Uderzo"], "{raw}");
        }
        let three = ["Ann Lee", "Bob Ray", "Cy Fox"];
        assert_eq!(all(&["Ann Lee, Bob Ray, Cy Fox"]), three);
        assert_eq!(all(&["Ann Lee, Bob Ray and Cy Fox"]), three);
        // Two people, or a last name and first names.
        let both = "García Márquez, Gabriel José";
        assert_eq!(all(&[both]), [both]);
        assert_eq!(all(&["Victor Hugo", "Hugo, Victor", " "]), ["Victor Hugo"]);
    }

    #[test]
    fn publishers_have_no_city_and_no_legal_form() {
        for (raw, expected) in [
            ("Paris : Gallimard", "Gallimard"),
            ("Gallimard (Paris)", "Gallimard"),
            (
                "[Librairie générale française]",
                "Librairie générale française",
            ),
            ("Gallimard, Paris", "Gallimard"),
            ("New York, NY: Penguin", "Penguin"),
            ("Paris ; London : Gallimard", "Gallimard"),
            ("HarperCollins Publishers Ltd.", "HarperCollins Publishers"),
            ("Bastei Lübbe AG", "Bastei Lübbe"),
            ("Rowohlt Verlag GmbH", "Rowohlt Verlag"),
            ("Wiley-VCH GmbH & Co. KG", "Wiley-VCH"),
            ("Planeta, S.A.", "Planeta"),
            ("Penguin Books, Limited", "Penguin Books"),
            // They are part of the name.
            (
                "Presses universitaires de Lyon",
                "Presses universitaires de Lyon",
            ),
            ("Oxford", "Oxford"),
            ("Little, Brown", "Little, Brown"),
            ("Gallimard : Folio", "Gallimard : Folio"),
            ("Casa Sa", "Casa Sa"),
        ] {
            let once = publisher(raw);
            assert_eq!(once, expected, "{raw}");
            assert_eq!(publisher(&once), once);
        }
    }

    #[test]
    fn series_have_no_number() {
        for (raw, known, name, number) in [
            ("Discworld #3", None, "Discworld", Some(3.0)),
            ("Discworld, Book 3", None, "Discworld", Some(3.0)),
            (
                "Le Trône de fer (Tome 2)",
                None,
                "Le Trône de fer",
                Some(2.0),
            ),
            (
                "Les Rougon-Macquart ; 13",
                None,
                "Les Rougon-Macquart",
                Some(13.0),
            ),
            ("Discworld 3", Some(3.0), "Discworld", Some(3.0)),
            ("Discworld 3", None, "Discworld 3", None),
            ("Catch 22", Some(1.0), "Catch 22", None),
            ("1984", Some(1984.0), "1984", None),
            ("Naruto", None, "Naruto", None),
        ] {
            assert_eq!(series(raw, known), (name.to_string(), number), "{raw}");
            assert_eq!(series(name, known).0, name);
        }
    }

    #[sqlx::test]
    async fn new_files_are_written_so_but_not_what_people_write(pool: sqlx::PgPool) {
        let app = TestApp::new(pool);
        let library = app.library().await;
        let writer = app.member(library, "read_write", false).await;
        let package = "<package xmlns='http://www.idpf.org/2007/opf' \
            xmlns:dc='http://purl.org/dc/elements/1.1/'><metadata>\
            <dc:title>LE PETIT PRINCE (French Edition)</dc:title>\
            <dc:creator>SAINT-EXUPÉRY, Antoine de (1900-1944)</dc:creator>\
            <dc:publisher>Paris : Gallimard</dc:publisher><dc:language>fr</dc:language>\
            </metadata><manifest/><spine/></package>";
        let container = b"<container><rootfile full-path='p.opf'/></container>";
        let file = zip(&[
            ("META-INF/container.xml", container),
            ("p.opf", package.as_bytes()),
        ]);
        app.upload(&writer, library, "a.epub", &file).await;
        let list = app.get_json(&writer, "/books").await;
        let path = format!("/books/{}", list["books"][0]["id"].as_str().unwrap());
        let book = app.get_json(&writer, &path).await;
        assert_eq!(book["title"], "Le Petit Prince");
        assert_eq!(book["title_sort"], "Petit Prince, Le");
        assert_eq!(book["authors"], json!(["Antoine de Saint-Exupéry"]));
        assert_eq!(book["publisher"], "Gallimard");

        let mine = json!({ "title": "DIE HARD (PDF)", "authors": ["HUGO, Victor"] });
        app.patch(&writer, &path, mine).await;
        let book = app.get_json(&writer, &path).await;
        assert_eq!(book["title"], "DIE HARD (PDF)");
        assert_eq!(book["title_sort"], "DIE HARD (PDF)");
        assert_eq!(book["authors"], json!(["HUGO, Victor"]));
        // The article depends on the language.
        app.patch(&writer, &path, json!({ "languages": ["deu"] }))
            .await;
        let book = app.get_json(&writer, &path).await;
        assert_eq!(book["title_sort"], "HARD (PDF), DIE");
    }
}
