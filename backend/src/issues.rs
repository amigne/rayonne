//! Issues of newspapers and magazines: a publication, which is a series, then a
//! number, a date and an edition, all optional.

use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::error::AppError;
use crate::kind::Kind;
use crate::metadata::is_date;
use crate::periodicals::reading;
use crate::style::title_sort;

/// SQL that is true of a newspaper or a magazine `b`.
pub const PERIODICAL: &str = "b.kind IN ('newspaper', 'magazine')";

/// SQL that describes the issue `books b`, as JSON.
pub const ISSUE: &str = "jsonb_build_object( \
     'publication', (SELECT s.name FROM series s WHERE s.id = b.series_id), \
     'frequency', (SELECT s.frequency FROM series s WHERE s.id = b.series_id), \
     'issn', (SELECT s.issn FROM series s WHERE s.id = b.series_id), \
     'number', b.issue_number, 'date', issue_date(b.pubdate, b.date_precision), \
     'edition', b.issue_edition, 'title_built', b.title_built AND b.series_id IS NOT NULL)";

/// How often a publication comes out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Frequency {
    Daily,
    Weekly,
    Monthly,
    Other,
}

impl Frequency {
    pub const ALL: [Self; 4] = [Self::Daily, Self::Weekly, Self::Monthly, Self::Other];

    pub fn name(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Weekly => "weekly",
            Self::Monthly => "monthly",
            Self::Other => "other",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name() == name)
    }

    pub fn suits(self, precision: Precision) -> bool {
        match self {
            Self::Daily => precision == Precision::Day,
            Self::Weekly => matches!(precision, Precision::Day | Precision::Week),
            Self::Monthly => matches!(precision, Precision::Day | Precision::Month),
            Self::Other => true,
        }
    }
}

/// How much of a date is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Precision {
    Day,
    Week,
    Month,
    Year,
}

impl Precision {
    /// As the database has it.
    pub fn stored(self) -> Option<&'static str> {
        match self {
            Self::Day => None,
            Self::Week => Some("week"),
            Self::Month => Some("month"),
            Self::Year => Some("year"),
        }
    }
}

/// Days from 1970-01-01 to a date of the Gregorian calendar.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // The year starts in March, so that a leap day is its last one.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// The date that is `days` after 1970-01-01.
fn date(days: i64) -> String {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The day after one that is written `YYYY-MM-DD`.
pub fn next_day(day: &str) -> Option<String> {
    let mut parts = day.splitn(3, '-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    Some(date(days(year, month, day) + 1))
}

/// The Monday of the first week of a year in ISO 8601: that of January 4.
fn first_week(year: i64) -> i64 {
    let fourth = days(year, 1, 4);
    // 1970-01-01 was a Thursday.
    fourth - (fourth + 3).rem_euclid(7)
}

/// Reads "2026-03-12", "2026-W11", "2026-03" or "2026": the first day, as
/// `YYYY-MM-DD`, and what was given.
pub fn read_date(text: &str) -> Option<(String, Precision)> {
    let digits = |text: &str, len| {
        let ok = text.len() == len && text.bytes().all(|b| b.is_ascii_digit());
        ok.then(|| text.parse::<i64>().ok()).flatten()
    };
    if is_date(text) {
        return Some((text.to_string(), Precision::Day));
    }
    let (year, rest) = text.split_at_checked(4)?;
    let year = digits(year, 4).filter(|year| (1..9999).contains(year))?;
    if rest.is_empty() {
        return Some((date(days(year, 1, 1)), Precision::Year));
    }
    if let Some(week) = rest.strip_prefix("-W") {
        let monday = first_week(year) + (digits(week, 2)?.checked_sub(1)?) * 7;
        let exists = (first_week(year)..first_week(year + 1)).contains(&monday);
        // The first one may start before the first year that dates can have.
        return (exists && monday >= days(1, 1, 1)).then(|| (date(monday), Precision::Week));
    }
    let month = digits(rest.strip_prefix('-')?, 2).filter(|month| (1..=12).contains(month))?;
    Some((date(days(year, month, 1)), Precision::Month))
}

/// SQL that tells how much is known of the date of `books b`. Null without a date.
pub const PRECISION: &str =
    "CASE WHEN b.pubdate IS NOT NULL THEN COALESCE(b.date_precision, 'day') END";

/// A date as [`read_date`] writes it, from its first day and how much of it is known.
pub fn shorten(date: &str, precision: Precision) -> Option<String> {
    let (_, own) = read_date(date)?;
    match precision {
        _ if own == precision => Some(date.to_string()),
        Precision::Month if own == Precision::Day => Some(date[..7].to_string()),
        Precision::Year if own == Precision::Day => Some(date[..4].to_string()),
        _ => None,
    }
}

/// Dates books that were issues: the week is only for these. It counts in the month that has
/// most of its days.
pub async fn forget_weeks(db: &mut PgConnection, books: &[Uuid]) -> sqlx::Result<()> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE books b SET date_precision = 'month', pubdate = date_trunc('month', \
         (b.pubdate AT TIME ZONE 'UTC') + interval '3 days') AT TIME ZONE 'UTC' \
         WHERE b.id = ANY($1) AND b.date_precision = 'week' AND NOT ({PERIODICAL})"
    )))
    .bind(books)
    .execute(db)
    .await?;
    Ok(())
}

/// The first day that a date stands for, and the last one, from 1970-01-01.
pub fn span(text: &str) -> Option<(i64, i64)> {
    let (first, precision) = read_date(text)?;
    let part = |range: std::ops::Range<usize>| first.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (part(0..4)?, part(5..7)?, part(8..10)?);
    let start = days(year, month, day);
    let end = match precision {
        Precision::Day => start,
        Precision::Week => start + 6,
        Precision::Month if month == 12 => days(year + 1, 1, 1) - 1,
        Precision::Month => days(year, month + 1, 1) - 1,
        Precision::Year => days(year + 1, 1, 1) - 1,
    };
    Some((start, end))
}

/// What makes the title of an issue that has none of its own.
#[derive(sqlx::FromRow)]
pub struct Issue {
    pub kind: Kind,
    pub publication: String,
    pub frequency: Option<Frequency>,
    pub number: Option<String>,
    pub date: Option<String>,
    pub edition: Option<String>,
}

impl Issue {
    /// What tells it from the other issues, in no language in particular: the
    /// interface writes it as people do.
    fn details(&self) -> Vec<String> {
        let number = self.number.as_ref().map(|number| format!("#{number}"));
        let date = self.date.clone();
        let date_first = self.kind == Kind::Newspaper || self.frequency == Some(Frequency::Weekly);
        let both = if date_first {
            [date, number]
        } else {
            [number, date]
        };
        both.into_iter()
            .chain([self.edition.clone()])
            .flatten()
            .collect()
    }

    pub fn title(&self) -> String {
        let name = std::iter::once(self.publication.clone());
        name.chain(self.details()).collect::<Vec<_>>().join(", ")
    }

    fn sort(&self) -> String {
        let name = std::iter::once(title_sort(&self.publication, None));
        name.chain(self.details()).collect::<Vec<_>>().join(", ")
    }
}

/// Which titles to make again.
pub enum Among<'a> {
    Books(&'a [Uuid]),
    /// The issues of a publication.
    Series(Uuid),
}

/// Makes again the titles that were made from the name and the rest, once one of
/// these has changed.
pub async fn rebuild_titles(db: &mut PgConnection, among: Among<'_>) -> sqlx::Result<()> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        #[sqlx(flatten)]
        issue: Issue,
    }
    let (column, ids) = match among {
        Among::Books(books) => ("b.id", books.to_vec()),
        Among::Series(series) => ("b.series_id", vec![series]),
    };
    let ids: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT b.id FROM books b WHERE b.title_built AND {column} = ANY($1) ORDER BY b.id"
    )))
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    // A publication can have many issues.
    for ids in ids.chunks(500) {
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT b.id, b.kind, s.name AS publication, s.frequency, b.issue_number AS number, \
         issue_date(b.pubdate, b.date_precision) AS date, b.issue_edition AS edition \
         FROM books b JOIN series s ON s.id = b.series_id \
         WHERE b.title_built AND {PERIODICAL} AND b.id = ANY($1) ORDER BY b.id"
        )))
        .bind(ids)
        .fetch_all(&mut *db)
        .await?;
        let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
        let titles: Vec<String> = rows.iter().map(|row| row.issue.title()).collect();
        let sorts: Vec<String> = rows.iter().map(|row| row.issue.sort()).collect();
        sqlx::query(
            "UPDATE books b SET title = n.title, title_sort = n.sort, last_modified = now() \
         FROM unnest($1::uuid[], $2::text[], $3::text[]) AS n (id, title, sort) \
         WHERE b.id = n.id AND (b.title, b.title_sort) IS DISTINCT FROM (n.title, n.sort)",
        )
        .bind(ids)
        .bind(titles)
        .bind(sorts)
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

/// What to change in an issue; absent fields are left as they are, and empty
/// ones cleared.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueEdit {
    pub number: Option<String>,
    /// As [`read_date`] takes it.
    pub date: Option<String>,
    pub edition: Option<String>,
    /// Applies to all the issues of the publication.
    pub frequency: Option<String>,
    /// That of the publication.
    pub issn: Option<String>,
}

impl IssueEdit {
    pub async fn apply(&self, db: &mut PgConnection, book: Uuid) -> Result<(), AppError> {
        for (column, value) in [
            ("issue_number", &self.number),
            ("issue_edition", &self.edition),
        ] {
            let Some(value) = value else { continue };
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE books SET {column} = NULLIF($2, '') WHERE id = $1"
            )))
            .bind(book)
            .bind(value.trim())
            .execute(&mut *db)
            .await?;
        }
        let (series, mut frequency, current): (Option<Uuid>, Option<Frequency>, Option<String>) =
            sqlx::query_as(
                "SELECT s.id, s.frequency, issue_date(b.pubdate, b.date_precision) \
                 FROM books b LEFT JOIN series s ON s.id = b.series_id WHERE b.id = $1",
            )
            .bind(book)
            .fetch_one(&mut *db)
            .await?;
        if let Some(name) = &self.frequency {
            let unknown = || AppError::rejected("frequency_unknown", "unknown frequency");
            let wanted = match name.as_str() {
                "" => None,
                name => Some(Frequency::from_name(name).ok_or_else(unknown)?),
            };
            if series.is_none() && wanted.is_some() {
                let why = "a frequency needs the name of a publication";
                return Err(AppError::rejected("publication_needed", why));
            }
            if wanted != frequency {
                sqlx::query("UPDATE series SET frequency = $2 WHERE id = $1")
                    .bind(series)
                    .bind(wanted)
                    .execute(&mut *db)
                    .await?;
                frequency = wanted;
                if let Some(series) = series {
                    rebuild_titles(&mut *db, Among::Series(series)).await?;
                }
            }
        }
        if let Some(text) = &self.issn {
            let issn = match text.trim() {
                "" => None,
                text => Some(reading::issn(text).ok_or_else(|| {
                    AppError::rejected("issn_invalid", "not an ISSN (1234-567X)")
                })?),
            };
            if series.is_none() && issn.is_some() {
                let why = "an ISSN needs the name of a publication";
                return Err(AppError::rejected("publication_needed", why));
            }
            // Those of its other forms were about the former one.
            sqlx::query(
                "UPDATE series SET issn = $2, other_issns = '{}' \
                 WHERE id = $1 AND issn IS DISTINCT FROM $2",
            )
            .bind(series)
            .bind(issn)
            .execute(&mut *db)
            .await?;
        }
        let date = self.date.as_ref().map(|date| date.trim());
        // One that was there before the frequency changed can stay.
        if let Some(date) = date.filter(|date| *date != current.unwrap_or_default()) {
            let read = match date {
                "" => None,
                date => Some(read_date(date).ok_or_else(|| {
                    AppError::rejected("issue_date_invalid", "not a day, week, month or year")
                })?),
            };
            let suits = |precision| frequency.is_none_or(|f| f.suits(precision));
            if read
                .as_ref()
                .is_some_and(|(_, precision)| !suits(*precision))
            {
                let why = "this publication needs a more precise date";
                return Err(AppError::rejected("issue_date_unsuitable", why));
            }
            let (first, precision) = read.unzip();
            sqlx::query(
                "UPDATE books SET pubdate = $2::timestamp AT TIME ZONE 'UTC', \
                 date_precision = $3 WHERE id = $1",
            )
            .bind(book)
            .bind(first)
            .bind(precision.and_then(Precision::stored))
            .execute(&mut *db)
            .await?;
        }
        Ok(())
    }
}

/// Tells how much is known of the date of a book that comes from Calibre, which only has whole days
/// and completes a year alone with January 1. An export of Rayonne says it in `known`, which counts
/// unless the date was changed in Calibre since.
pub async fn import_precision(
    db: &mut PgConnection,
    book: Uuid,
    known: Option<&str>,
) -> sqlx::Result<()> {
    let known = known.map(str::trim).and_then(read_date);
    let (first, precision) = known
        .filter(|(_, precision)| *precision != Precision::Week)
        .unzip();
    sqlx::query(
        "UPDATE books SET date_precision = \
           CASE WHEN pubdate = $2::timestamp AT TIME ZONE 'UTC' THEN $3 ELSE 'year' END \
         WHERE id = $1 AND (pubdate = $2::timestamp AT TIME ZONE 'UTC' \
           OR pubdate = date_trunc('year', pubdate AT TIME ZONE 'UTC') AT TIME ZONE 'UTC')",
    )
    .bind(book)
    .bind(first)
    .bind(precision.and_then(Precision::stored))
    .execute(db)
    .await?;
    Ok(())
}

/// Gives an imported book what the export of an issue said. Values that people made
/// wrong in Calibre are left out. A title that the export made can change again.
pub async fn import(
    db: &mut PgConnection,
    book: Uuid,
    kind: Kind,
    publication: Option<&str>,
    title: &str,
    issue: &IssueEdit,
) -> sqlx::Result<()> {
    let filled = |text: &Option<String>| {
        let text = text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        text.map(str::to_string)
    };
    let date = filled(&issue.date).filter(|date| read_date(date).is_some());
    let frequency = issue.frequency.as_deref().and_then(Frequency::from_name);
    let (first, precision) = date.as_deref().and_then(read_date).unzip();
    sqlx::query(
        "UPDATE books SET issue_number = $2, issue_edition = $3, \
         pubdate = COALESCE($4::timestamp AT TIME ZONE 'UTC', pubdate), date_precision = $5 \
         WHERE id = $1",
    )
    .bind(book)
    .bind(filled(&issue.number))
    .bind(filled(&issue.edition))
    .bind(first)
    .bind(precision.and_then(Precision::stored))
    .execute(&mut *db)
    .await?;
    let Some(publication) = publication else {
        return Ok(());
    };
    // What is already known is kept.
    sqlx::query(
        "UPDATE series s SET frequency = $2 FROM books b \
         WHERE b.id = $1 AND s.id = b.series_id AND s.frequency IS NULL",
    )
    .bind(book)
    .bind(frequency)
    .execute(&mut *db)
    .await?;
    let made = Issue {
        kind,
        publication: publication.to_string(),
        frequency,
        number: filled(&issue.number),
        date,
        edition: filled(&issue.edition),
    };
    if made.title() == title {
        sqlx::query("UPDATE books SET title_built = true WHERE id = $1")
            .bind(book)
            .execute(&mut *db)
            .await?;
        rebuild_titles(db, Among::Books(&[book])).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_date_can_be_said_to_be_less() {
        for (date, precision, known) in [
            ("1971-01-01", Precision::Day, Some("1971-01-01")),
            ("1971-01-01", Precision::Month, Some("1971-01")),
            ("1971-01-01", Precision::Year, Some("1971")),
            ("1971", Precision::Year, Some("1971")),
            // It cannot be said to be more.
            ("1971", Precision::Day, None),
            ("1971-01", Precision::Year, None),
            ("1971-01-01", Precision::Week, None),
            ("1971-13-01", Precision::Year, None),
        ] {
            assert_eq!(
                shorten(date, precision).as_deref(),
                known,
                "{date} {precision:?}"
            );
        }
    }

    #[test]
    fn dates_are_read_as_they_are_given() {
        for (text, first, precision) in [
            ("2026-03-12", "2026-03-12", Precision::Day),
            ("2026-03", "2026-03-01", Precision::Month),
            ("1998", "1998-01-01", Precision::Year),
            ("2026-W11", "2026-03-09", Precision::Week),
            // The first week may start the year before, and the last one end the year after.
            ("2026-W01", "2025-12-29", Precision::Week),
            ("2020-W53", "2020-12-28", Precision::Week),
            ("2026-W53", "2026-12-28", Precision::Week),
            ("2027-W01", "2027-01-04", Precision::Week),
            ("2024-W09", "2024-02-26", Precision::Week),
        ] {
            assert_eq!(read_date(text), Some((first.into(), precision)), "{text}");
        }
        for wrong in [
            "",
            "26",
            "2026-",
            "2026-13",
            "2026-00",
            "2026-3",
            "2026-W00",
            "2026-W54",
            "2025-W53",
            "2027-W53",
            "2026-W1",
            "2026W11",
            "2026-02-30",
            "0000",
            "20é6",
            "2026-W+1",
            "soon",
        ] {
            assert_eq!(read_date(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn dates_stand_for_whole_periods() {
        let length = |text| span(text).map(|(first, last)| last - first + 1);
        for (text, expected) in [
            ("2026-03-12", 1),
            ("2026-W11", 7),
            ("2026-12", 31),
            ("2028-02", 29),
            ("2026", 365),
        ] {
            assert_eq!(length(text), Some(expected), "{text}");
        }
        assert_eq!(length("soon"), None);
    }

    #[test]
    fn days_and_dates_are_the_reverse_of_each_other() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2000, 3, 1), 11_017);
        for day in (-700_000..900_000).step_by(97) {
            let text = date(day);
            assert!(is_date(&text), "{text}");
            let parts: Vec<i64> = text.split('-').map(|p| p.parse().unwrap()).collect();
            assert_eq!(days(parts[0], parts[1], parts[2]), day);
        }
    }

    #[test]
    fn titles_start_with_what_matters_most() {
        let issue = |kind, frequency| Issue {
            kind,
            publication: "Le Temps".into(),
            frequency,
            number: Some("12-13".into()),
            date: Some("2026-W11".into()),
            edition: Some("Lausanne".into()),
        };
        let date_first = "Le Temps, 2026-W11, #12-13, Lausanne";
        let number_first = "Le Temps, #12-13, 2026-W11, Lausanne";
        for (kind, frequency, expected) in [
            (Kind::Newspaper, None, date_first),
            (Kind::Newspaper, Some(Frequency::Monthly), date_first),
            (Kind::Magazine, Some(Frequency::Weekly), date_first),
            (Kind::Magazine, Some(Frequency::Monthly), number_first),
            (Kind::Magazine, None, number_first),
        ] {
            assert_eq!(issue(kind, frequency).title(), expected);
        }
        let bare = Issue {
            number: None,
            date: None,
            edition: None,
            ..issue(Kind::Newspaper, None)
        };
        assert_eq!(bare.title(), "Le Temps");
        assert_eq!(bare.sort(), "Temps, Le");
    }
}
