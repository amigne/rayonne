//! Where proposals of metadata come from: public bibliographic sources, the modules that the
//! administrator connected, and a language model.
//!
//! To add one: a variant of [`Source`], and a module that finds a book.

mod google_books;
pub mod grand_comics;
mod model;
pub mod modules;
mod open_library;
pub mod periodicals;
pub mod quota;
mod sru;

#[cfg(test)]
pub use sru::tests::SAMPLES;

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;

use reqwest::header::{
    HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, ETAG, IF_NONE_MATCH, RETRY_AFTER,
};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::sync::{Mutex, MutexGuard};
use tokio::time::Instant;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
use uuid::Uuid;

use self::modules::Module;
use crate::ai::{Model, Usage};
use crate::error::AppError;
use crate::issues::read_date;
use crate::kind::Kind;
use crate::languages;
use crate::outside::{self, Unread};
use crate::proposals::Extent;
use crate::roles::{Role, Roles};
use crate::settings::{self, Settings};
use crate::style;
use crate::text::without_nul;

/// Tells sources which application asks, as Open Library wants.
const USER_AGENT: &str = concat!(
    "Rayonne/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/amigne/rayonne)"
);
const MAX_ANSWER_BYTES: usize = 4 << 20;
const MAX_COVER_BYTES: usize = 10 << 20;

// Connections are not kept, since tests share this client between runtimes.
static CLIENT: LazyLock<outside::Follower> = LazyLock::new(|| outside::Follower::new(builder));

fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(0)
}

/// A source that the administrator lets people use.
pub enum Source {
    OpenLibrary {
        url: String,
    },
    GoogleBooks {
        url: String,
        key: String,
    },
    Library {
        library: &'static sru::Library,
        url: String,
    },
    /// For comics. It accepts more requests with the token of an account.
    GrandComics {
        url: String,
        token: Option<String>,
    },
    /// A program that finds books in another catalogue.
    Module(Module),
    Ai(Model),
}

/// What is known of a book. Its text is not part of it: it is never sent.
#[derive(Clone, Serialize, sqlx::FromRow)]
pub struct Record {
    #[serde(rename = "type")]
    pub kind: Kind,
    pub title: String,
    pub authors: Vec<String>,
    pub series: Option<String>,
    /// In its series.
    #[serde(skip)]
    pub number: Option<f64>,
    pub publisher: Option<String>,
    pub published: Option<String>,
    pub languages: Vec<String>,
    pub tags: Vec<String>,
    pub isbn: Option<String>,
    pub description: Option<String>,
    /// Of the people of a comic.
    #[serde(skip)]
    pub roles: sqlx::types::Json<Roles>,
}

/// What a source says of a book, before any check.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Facts {
    /// Given by a model. Bibliographic sources have them in [`Matched`].
    pub authors: Vec<String>,
    /// Of the people of a comic.
    pub roles: Roles,
    pub summary: Option<String>,
    pub tags: Vec<String>,
    pub series: Option<String>,
    pub series_number: Option<f64>,
    pub publisher: Option<String>,
    pub published: Option<String>,
    pub language: Option<String>,
    pub isbn: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Found {
    pub matched: Option<Matched>,
    pub facts: Facts,
    /// Path of a cover below `/books/{id}/proposals/covers/`.
    pub cover: Option<String>,
    /// It is certainly that of the edition found, and not of another one.
    #[serde(default)]
    pub cover_is_exact: bool,
    /// What asking a model took.
    #[serde(skip)]
    pub usage: Usage,
}

/// The book that a bibliographic source took for the one asked for.
#[derive(Serialize, Deserialize)]
pub struct Matched {
    /// Otherwise by title and author, and it can be another edition.
    pub by_isbn: bool,
    pub title: String,
    pub authors: Vec<String>,
    /// Its page in the source.
    pub url: Option<String>,
}

impl Found {
    /// Removes the characters that PostgreSQL does not take.
    fn clean(&mut self) {
        let facts = &mut self.facts;
        let mut texts: Vec<&mut String> = Vec::new();
        texts.extend(&mut facts.authors);
        texts.extend(facts.roles.values_mut().flatten());
        texts.extend(&mut facts.tags);
        for text in [
            &mut facts.summary,
            &mut facts.series,
            &mut facts.publisher,
            &mut facts.published,
            &mut facts.language,
            &mut facts.isbn,
            &mut self.cover,
        ] {
            texts.extend(text);
        }
        if let Some(matched) = &mut self.matched {
            texts.push(&mut matched.title);
            texts.extend(&mut matched.authors);
            texts.extend(&mut matched.url);
        }
        texts.into_iter().for_each(without_nul);
    }
}

impl Record {
    /// With what other sources found, where it says nothing.
    pub fn with_hints<'a>(&self, found: impl Iterator<Item = &'a Found>) -> Self {
        let mut record = self.clone();
        // Those that have its ISBN know it best.
        let mut found: Vec<&Found> = found.filter(|found| found.matched.is_some()).collect();
        found.sort_by_key(|found| !found.matched.as_ref().is_some_and(|m| m.by_isbn));
        for Found { matched, facts, .. } in found {
            if record.series.is_none() && facts.series_number.is_some() {
                record.series.clone_from(&facts.series);
                record.number = facts.series_number;
            }
            if let Some(names) = facts.roles.get(&Role::Translator) {
                let known = record.roles.entry(Role::Translator);
                known.or_insert_with(|| names.clone());
            }
            if record.publisher.is_none() {
                record.publisher.clone_from(&facts.publisher);
            }
            if record.published.is_none() {
                record.published.clone_from(&facts.published);
            }
            if record.languages.is_empty() {
                record.languages.extend(facts.language.clone());
            }
            if author(&record).is_none() {
                record.authors = matched.iter().flat_map(|m| m.authors.clone()).collect();
            }
        }
        record
    }
}

pub struct Lookup<'a> {
    pub pool: &'a PgPool,
    /// Who asks, if the account still exists.
    pub user: Option<Uuid>,
    /// Someone waits for the answer, about this document only.
    pub by_hand: bool,
    pub pace: &'a Pace,
    pub record: &'a Record,
    /// Language of what a model writes.
    pub language: &'a str,
    pub extent: Extent,
}

/// What is asked to find books that the libraries lack. It names an author or a
/// subject that someone likes, but neither who asks nor what they rated.
pub struct Question {
    pub topic: Topic,
    /// ISO 639-3 code.
    pub language: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Topic {
    Author(String),
    Subject(String),
}

/// A book that a source proposes, in the language asked for if possible.
#[derive(Default)]
pub struct Work {
    /// What the source calls it.
    pub id: String,
    pub title: String,
    pub original_title: Option<String>,
    pub authors: Vec<String>,
    pub subjects: Vec<String>,
    pub series: Option<String>,
    pub position: Option<String>,
    /// Of all its editions.
    pub isbns: Vec<String>,
    pub isbn: Option<String>,
    pub cover: Option<String>,
    pub url: Option<String>,
    /// Average rating by the public, out of 5, and number of ratings.
    pub rating: (f64, f64),
}

impl Source {
    /// The one that knows books by author and by subject, if it can be used.
    pub async fn for_discovery(s: &Settings) -> Result<Option<Self>, AppError> {
        let all = Self::all(s).await?;
        Ok(all
            .into_iter()
            .find(|source| matches!(source, Self::OpenLibrary { .. })))
    }

    /// What it answered to a question, if that was kept.
    pub async fn answered(
        &self,
        pool: &PgPool,
        question: &Question,
    ) -> sqlx::Result<Option<Vec<Work>>> {
        match self {
            Self::OpenLibrary { url } => open_library::answered(url, pool, question).await,
            _ => Ok(None),
        }
    }

    /// Asks a question, and keeps the answer.
    pub async fn ask(
        &self,
        pool: &PgPool,
        pace: &Pace,
        question: &Question,
    ) -> Result<(), AppError> {
        match self {
            Self::OpenLibrary { url } => open_library::ask(url, pool, pace, question)
                .await
                .map_err(|failure| self.rejected(failure)),
            _ => Ok(()),
        }
    }

    fn rejected(&self, failure: Failure) -> AppError {
        let (code, reason) = match failure {
            Failure::Busy(reason) => ("source_busy", reason),
            Failure::Key(reason) => ("source_key", reason),
            Failure::Limit => {
                let message = format!("{} cannot be asked more for now", self.name());
                return AppError::Rejected("source_limit", message);
            }
            Failure::Database(e) => return AppError::Database(e),
            Failure::Other(reason) => ("source_failed", reason),
        };
        tracing::warn!(reason, source = self.name(), "no answer from a source");
        AppError::Rejected(code, format!("{} gave no answer", self.name()))
    }

    /// Those that can be used now, the most reliable first.
    pub async fn all(s: &Settings) -> Result<Vec<Self>, AppError> {
        let mut all = Vec::new();
        if s.get_bool(settings::OPEN_LIBRARY, true).await? {
            let url = s
                .text_or_env(settings::OPEN_LIBRARY_URL, "RAYONNE_OPEN_LIBRARY_URL")
                .await?
                .unwrap_or_else(|| open_library::URL.to_string());
            all.push(Self::OpenLibrary { url });
        }
        for library in &sru::LIBRARIES {
            if s.get_bool(library.id, true).await? {
                let url = s
                    .text_or_env(library.url_setting, library.url_variable)
                    .await?;
                let url = url.unwrap_or_else(|| library.url.to_string());
                all.push(Self::Library { library, url });
            }
        }
        if s.get_bool(settings::GRAND_COMICS, true).await? {
            let url = s
                .text_or_env(settings::GRAND_COMICS_URL, "RAYONNE_GRAND_COMICS_URL")
                .await?
                .unwrap_or_else(|| grand_comics::URL.to_string());
            let token = s
                .secret_or_env(settings::GRAND_COMICS_TOKEN, "RAYONNE_GRAND_COMICS_TOKEN")
                .await?;
            all.push(Self::GrandComics { url, token });
        }
        let key = s
            .secret_or_env(settings::GOOGLE_BOOKS_KEY, "RAYONNE_GOOGLE_BOOKS_KEY")
            .await?;
        if let Some(key) = key {
            let url = s
                .text_or_env(settings::GOOGLE_BOOKS_URL, "RAYONNE_GOOGLE_BOOKS_URL")
                .await?
                .unwrap_or_else(|| google_books::URL.to_string());
            all.push(Self::GoogleBooks { url, key });
        }
        all.extend(modules::all(s).await?.into_iter().map(Self::Module));
        all.extend(Model::resolve(s).await?.map(Self::Ai));
        Ok(all)
    }

    pub fn id(&self) -> &str {
        match self {
            Self::OpenLibrary { .. } => "open_library",
            Self::GoogleBooks { .. } => "google_books",
            Self::Library { library, .. } => library.id,
            Self::GrandComics { .. } => "grand_comics",
            Self::Module(module) => &module.source,
            Self::Ai(_) => "ai",
        }
    }

    /// Whether its terms allow keeping its answers until someone reviews them.
    pub fn can_be_kept(&self) -> bool {
        match self {
            Self::GoogleBooks { .. } => false,
            Self::Module(module) => module.description.may_be_kept,
            _ => true,
        }
    }

    /// Whether new books are completed with it.
    pub fn completes(&self) -> bool {
        let is_allowed = match self {
            Self::Ai(_) => false,
            Self::Module(module) => module.completes,
            _ => true,
        };
        is_allowed && self.can_be_kept()
    }

    pub fn name(&self) -> &str {
        match self {
            Self::OpenLibrary { .. } => "Open Library",
            Self::GoogleBooks { .. } => "Google Books",
            Self::Library { library, .. } => library.name,
            Self::GrandComics { .. } => "Grand Comics Database",
            Self::Module(module) => &module.description.name,
            Self::Ai(model) => &model.name,
        }
    }

    /// As the interface shows it.
    pub fn describe(&self) -> Value {
        let languages = self.languages();
        let language = match &*languages {
            [language] => Some(language),
            _ => None,
        };
        json!({ "id": self.id(), "name": self.name(), "server": self.server(),
            "language": language, "languages": languages, "covers": self.has_covers() })
    }

    /// Those of the books that it knows best. None if it has no preference.
    fn languages(&self) -> Vec<&str> {
        match self {
            Self::Library { library, .. } => vec![library.language],
            Self::Module(module) => {
                let codes = module.description.languages.iter();
                codes.map(String::as_str).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Whether to ask it before those that know other languages better.
    pub fn is_first_for(&self, record: &Record) -> bool {
        let known = record.languages.iter().filter_map(|l| languages::code(l));
        let known: Vec<_> = known.collect();
        let own = self.languages();
        known.is_empty() || own.is_empty() || own.iter().any(|own| known.contains(own))
    }

    /// Who receives the questions: the name of a server.
    pub fn server(&self) -> String {
        match self {
            Self::OpenLibrary { url }
            | Self::GoogleBooks { url, .. }
            | Self::GrandComics { url, .. }
            | Self::Library { url, .. } => {
                let parsed = reqwest::Url::parse(url).ok();
                let host = parsed.as_ref().and_then(|url| url.host_str());
                host.unwrap_or(url).to_string()
            }
            // Its address is only for the administrator.
            Self::Module(module) => module.description.id.clone(),
            Self::Ai(model) => model.recipient(),
        }
    }

    /// Whether it can be asked about such a document. Catalogues of books have no
    /// issues of newspapers and magazines, and would give a book with the same title.
    pub fn knows(&self, kind: Kind) -> bool {
        match self {
            Self::Ai(_) => true,
            Self::GrandComics { .. } => kind == Kind::Comic,
            Self::Module(module) => module.description.types.contains(&kind),
            _ => !kind.is_periodical(),
        }
    }

    /// Whether it is asked once the others have answered: what they say helps to find
    /// the document with few requests.
    pub fn is_last(&self) -> bool {
        matches!(self, Self::GrandComics { .. })
    }

    /// Documents about which automatic work can ask it in a day, if it has a limit.
    pub fn in_a_day(&self) -> Option<i64> {
        let requests = self.quota()?.automatic_in_a_day();
        Some(requests / grand_comics::REQUESTS)
    }

    /// How much it can be asked, if it has a limit.
    pub fn quota(&self) -> Option<quota::Quota> {
        match self {
            Self::GrandComics { token, .. } => Some(grand_comics::quota(token.as_deref())),
            _ => None,
        }
    }

    pub async fn find(&self, lookup: &Lookup<'_>) -> Result<Option<Found>, AppError> {
        if !self.knows(lookup.record.kind) {
            return Ok(None);
        }
        let failed = |failure| self.rejected(failure);
        let found = match self {
            Self::OpenLibrary { url } => open_library::find(url, lookup).await.map_err(failed),
            Self::GoogleBooks { url, key } => {
                google_books::find(url, key, lookup).await.map_err(failed)
            }
            Self::Library { library, url } => sru::find(library, url, lookup).await.map_err(failed),
            Self::GrandComics { url, token } => grand_comics::find(url, token.as_deref(), lookup)
                .await
                .map_err(failed),
            Self::Module(module) => module.find(lookup).await.map_err(failed),
            Self::Ai(model) => model::ask(model, lookup).await.map(Some),
        };
        found.map(|mut found| {
            if let Some(found) = &mut found {
                found.clean();
                style::of_source(found);
            }
            found
        })
    }

    /// Whether its terms let its covers be used.
    fn has_covers(&self) -> bool {
        matches!(self, Self::OpenLibrary { .. } | Self::Module(_))
    }

    /// The image of a cover that this source proposed.
    pub async fn cover(&self, pace: &Pace, id: &str) -> Option<Vec<u8>> {
        match self {
            Self::OpenLibrary { url } => open_library::cover(url, id).await,
            Self::Module(module) => module.cover(pace, id).await,
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum Failure {
    /// Too many requests, or the server is out of order.
    Busy(String),
    Key(String),
    /// It would be asked more than it accepts.
    Limit,
    /// Ours. The source may well have an answer.
    Database(sqlx::Error),
    Other(String),
}

impl From<reqwest::Error> for Failure {
    fn from(e: reqwest::Error) -> Self {
        Failure::Busy(format!("{:#}", anyhow::Error::from(e.without_url())))
    }
}

impl From<sqlx::Error> for Failure {
    fn from(e: sqlx::Error) -> Self {
        Failure::Database(e)
    }
}

/// Spaces the requests to each source out, for the whole server.
#[derive(Default)]
pub struct Pace {
    next: Mutex<HashMap<String, Instant>>,
    /// Held while a source with a limit is asked: one request at a time.
    alone: Mutex<()>,
}

impl Pace {
    const INTERVAL: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 1000 });
    const PATIENCE: Duration = Duration::from_secs(15);

    /// Waits for the requests of others to a source that is asked one at a time.
    async fn alone(&self, patience: Duration) -> Result<MutexGuard<'_, ()>, Failure> {
        let turn = tokio::time::timeout(patience, self.alone.lock()).await;
        turn.map_err(|_| Failure::Busy("too many requests are waiting".to_string()))
    }

    async fn turn(&self, source: &str) -> Result<(), Failure> {
        self.turn_after(source, Self::INTERVAL).await
    }

    /// Waits for a turn, with this time before the next one.
    async fn turn_after(&self, source: &str, interval: Duration) -> Result<(), Failure> {
        let turn = {
            let mut all = self.next.lock().await;
            let next = all.entry(source.to_string()).or_insert_with(Instant::now);
            let turn = (*next).max(Instant::now());
            // A cover comes one interval after what was said of the book.
            if turn - Instant::now() > Self::PATIENCE + interval {
                return Err(Failure::Busy("too many requests are waiting".to_string()));
            }
            *next = turn + interval;
            turn
        };
        tokio::time::sleep_until(turn).await;
        Ok(())
    }

    /// Leaves a source alone after it said that it gets too many requests.
    async fn pause(&self, source: &str, headers: &HeaderMap) {
        let asked = headers.get(RETRY_AFTER).and_then(|v| v.to_str().ok());
        let seconds = asked.and_then(|v| v.parse().ok()).unwrap_or(60);
        let until = Instant::now() + Duration::from_secs(seconds.clamp(20, 3600));
        self.next.lock().await.insert(source.to_string(), until);
    }
}

/// The answer that was kept to a question.
async fn kept(pool: &PgPool, question: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT answer FROM source_answers WHERE url = $1 AND expires_at > now()")
        .bind(question)
        .fetch_optional(pool)
        .await
}

/// Keeps an answer for a while.
async fn keep(
    pool: &PgPool,
    question: &str,
    answer: &str,
    is_empty: bool,
    etag: Option<&str>,
) -> sqlx::Result<()> {
    // A book that is not there may be added soon.
    let days = if is_empty { 2 } else { 30 };
    sqlx::query(
        "DELETE FROM source_answers WHERE expires_at <= now() \
         AND (etag IS NULL OR expires_at <= now() - interval '180 days')",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO source_answers (url, answer, expires_at, etag) \
         VALUES ($1, $2, now() + make_interval(days => $3), $4) \
         ON CONFLICT (url) DO UPDATE SET answer = EXCLUDED.answer, \
         expires_at = EXCLUDED.expires_at, etag = EXCLUDED.etag",
    )
    .bind(question)
    .bind(answer)
    .bind(days)
    .bind(etag)
    .execute(pool)
    .await?;
    Ok(())
}

/// A question to a source that lets its answers be kept.
struct Request<'a> {
    source: &'static str,
    address: &'a str,
    timeout: Duration,
    gate: Option<Gate<'a>>,
}

/// For a source that counts the requests.
struct Gate<'a> {
    quota: quota::Quota,
    token: Option<&'a str>,
    by_hand: bool,
}

impl Request<'_> {
    /// The answer that was kept, as it came.
    async fn kept(&self, pool: &PgPool) -> sqlx::Result<Option<String>> {
        kept(pool, self.address).await
    }

    /// Gets an answer, from those that were kept if possible. `parse` reads it, and
    /// tells whether nothing was found.
    async fn get<T>(
        &self,
        pool: &PgPool,
        pace: &Pace,
        parse: impl Fn(&str) -> Result<(T, bool), Failure>,
    ) -> Result<T, Failure> {
        if let Some(kept) = self.kept(pool).await? {
            return parse(&kept).map(|(value, _)| value);
        }

        // The same answer may have come while this one waited for its turn.
        let _alone = match &self.gate {
            Some(gate) => {
                // Someone does not wait as long as automatic work.
                let patience = Duration::from_secs(if gate.by_hand { 30 } else { 300 });
                let alone = pace.alone(patience).await?;
                if let Some(kept) = self.kept(pool).await? {
                    return parse(&kept).map(|(value, _)| value);
                }
                Some(alone)
            }
            None => None,
        };
        let old: Option<(String, String)> = sqlx::query_as(
            "SELECT answer, etag FROM source_answers WHERE url = $1 AND etag IS NOT NULL",
        )
        .bind(self.address)
        .fetch_optional(pool)
        .await?;

        pace.turn(self.source).await?;
        let mut request = CLIENT.get(self.address).timeout(self.timeout);
        if let Some((_, etag)) = &old {
            request = request.header(IF_NONE_MATCH, etag);
        }
        if let Some(gate) = &self.gate {
            gate.quota.take(pool, gate.by_hand).await?;
            request = request.header(ACCEPT, "application/json");
            if let Some(token) = gate.token {
                let mut token = HeaderValue::from_str(&format!("Token {token}"))
                    .map_err(|_| Failure::Key("not a token".to_string()))?;
                token.set_sensitive(true);
                request = request.header(AUTHORIZATION, token);
            }
        }
        let response = CLIENT.send(request).await?;
        let status = response.status();
        let etag = response.headers().get(ETAG).and_then(|v| v.to_str().ok());
        let etag = etag.filter(|etag| etag.len() <= 200).map(str::to_string);
        let (answer, etag) = match old {
            Some((answer, old)) if status == StatusCode::NOT_MODIFIED => (answer, Some(old)),
            _ if !status.is_success() => return Err(self.refused(pool, pace, &response).await?),
            _ => {
                let answer = read(response, MAX_ANSWER_BYTES).await?;
                let mut answer =
                    String::from_utf8(answer).map_err(|e| Failure::Other(e.to_string()))?;
                without_nul(&mut answer);
                (answer, etag)
            }
        };
        let (value, is_empty) = parse(&answer)?;
        keep(pool, self.address, &answer, is_empty, etag.as_deref()).await?;
        Ok(value)
    }

    /// Why there is no answer. The source is left alone if it wants to be.
    async fn refused(
        &self,
        pool: &PgPool,
        pace: &Pace,
        response: &reqwest::Response,
    ) -> sqlx::Result<Failure> {
        let status = response.status();
        let reason = status.to_string();
        if let Some(gate) = &self.gate {
            if status == StatusCode::TOO_MANY_REQUESTS {
                let asked = response.headers().get(RETRY_AFTER);
                let asked = asked.and_then(|v| v.to_str().ok()?.trim().parse().ok());
                gate.quota.pause(pool, asked).await?;
                return Ok(Failure::Limit);
            }
            let is_key = matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN);
            if is_key && gate.token.is_some() {
                return Ok(Failure::Key(reason));
            }
        }
        // They block those who ask too much.
        if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::FORBIDDEN {
            pace.pause(self.source, response.headers()).await;
            return Ok(Failure::Busy(reason));
        }
        Ok(match is_busy(status) {
            true => Failure::Busy(reason),
            false => Failure::Other(reason),
        })
    }
}

async fn read(response: reqwest::Response, max: usize) -> Result<Vec<u8>, Failure> {
    outside::read(response, max).await.map_err(|e| match e {
        Unread::Cut(e) => Failure::from(e),
        _ => Failure::Other("the answer is too long".to_string()),
    })
}

fn parse(answer: &[u8]) -> Result<Value, Failure> {
    serde_json::from_slice(answer).map_err(|e| Failure::Other(e.to_string()))
}

/// Whether it names a source, even one that is off.
pub fn is_known(id: &str) -> bool {
    let others = ["open_library", "google_books", "grand_comics", "ai"];
    others.contains(&id)
        || modules::number(id).is_some()
        || sru::LIBRARIES.iter().any(|library| library.id == id)
}

/// A web address that a page can safely link to.
pub fn link(url: &str) -> Option<String> {
    let safe = url.starts_with("https://") || url.starts_with("http://");
    safe.then(|| url.to_string())
}

/// The texts in a list.
fn texts(list: &Value) -> impl Iterator<Item = &str> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// A name for comparisons: without case, accents, spaces or punctuation, except
/// what tells C, C++ and C# apart.
pub fn plain(name: &str) -> String {
    // Marks other than accents change the letters of many scripts.
    let accent = |c: char| ('\u{300}'..='\u{36f}').contains(&c);
    name.nfd()
        .filter(|c| !accent(*c))
        .filter(|c| c.is_alphanumeric() || is_combining_mark(*c) || "+#".contains(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// A title without its subtitle.
pub fn main_title(title: &str) -> &str {
    let end = title.find([':', '(', '[', ';']).unwrap_or(title.len());
    let main = title[..end].split(" - ").next().unwrap_or_default().trim();
    if main.is_empty() {
        title.trim()
    } else {
        main
    }
}

fn same_title(a: &str, b: &str) -> bool {
    let (a, b) = (plain(main_title(a)), plain(main_title(b)));
    !a.is_empty() && a == b
}

/// The first author, unless the record says that nobody knows who it is.
pub fn author(record: &Record) -> Option<&str> {
    let author = record.authors.first()?.trim();
    is_someone(author).then_some(author)
}

pub fn is_someone(author: &str) -> bool {
    let unknown = ["", "unknown", "inconnu", "inconnue", "anonymous", "anonyme"];
    !unknown.contains(&plain(author).as_str())
}

/// A date as `YYYY`, `YYYY-MM` or `YYYY-MM-DD`: only what is known.
pub fn date(text: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let text = text.trim().to_lowercase();
    if [4, 7, 10].contains(&text.len()) && read_date(&text).is_some() {
        return Some(text);
    }
    let words = || text.split(|c: char| !c.is_alphanumeric());
    let mut numbers = text.split(|c: char| !c.is_ascii_digit());
    let year = numbers.find(|number| number.len() == 4)?;
    let month = words().find_map(|w| MONTHS.iter().position(|m| w.starts_with(m)));
    let day = words().find_map(|w| w.parse::<u32>().ok().filter(|d| (1..=31).contains(d)));
    let date = match (month, day) {
        (Some(month), Some(day)) => format!("{year}-{:02}-{day:02}", month + 1),
        (Some(month), None) => format!("{year}-{:02}", month + 1),
        (None, _) => year.to_string(),
    };
    read_date(&date).is_some().then_some(date)
}

/// An ISBN without its hyphens, if its check digit is right.
pub fn valid_isbn(isbn: &str) -> Option<String> {
    let isbn: String = isbn
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_uppercase();
    let digits: Vec<u32> = isbn
        .chars()
        .enumerate()
        .map(|(i, c)| match c {
            'X' if i == 9 => Some(10),
            _ => c.to_digit(10),
        })
        .collect::<Option<_>>()?;
    let sum = |weight: fn(usize) -> u32| -> u32 {
        let weighted = digits.iter().enumerate();
        weighted.map(|(i, digit)| digit * weight(i)).sum()
    };
    let valid = match digits.len() {
        10 => sum(|i| 10 - i as u32) % 11 == 0,
        13 => !isbn.contains('X') && sum(|i| if i % 2 == 0 { 1 } else { 3 }) % 10 == 0,
        _ => false,
    };
    valid.then_some(isbn)
}

/// A valid ISBN in its form of 13 digits, so that both forms of one can be compared.
pub fn isbn13(isbn: &str) -> Option<String> {
    let isbn = valid_isbn(isbn)?;
    if isbn.len() == 13 {
        return Some(isbn);
    }
    let start = format!("978{}", &isbn[..9]);
    (0..10)
        .map(|digit| format!("{start}{digit}"))
        .find(|isbn| valid_isbn(isbn).is_some())
}

/// Its form of 10 digits. Those that start with 979 have none.
pub fn isbn10(isbn13: &str) -> Option<String> {
    let start = isbn13.strip_prefix("978")?.get(..9)?;
    (0..=10)
        .map(|digit| match digit {
            10 => format!("{start}X"),
            _ => format!("{start}{digit}"),
        })
        .find(|isbn| valid_isbn(isbn).is_some())
}

/// Of the ISBNs of an edition, that of 13 digits if there is one.
fn best_isbn<'a>(isbns: impl Iterator<Item = &'a str>) -> Option<String> {
    isbns.filter_map(valid_isbn).max_by_key(String::len)
}

fn is_busy(status: StatusCode) -> bool {
    status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_read_however_they_are_written() {
        for (text, expected) in [
            ("2003", "2003"),
            ("1851-10", "1851-10"),
            ("January 1975", "1975-01"),
            ("2020-01-01", "2020-01-01"),
            ("1851-10-18", "1851-10-18"),
            ("Oct 01, 2020", "2020-10-01"),
            ("January 5, 1975", "1975-01-05"),
            ("12 March 1999", "1999-03-12"),
            ("c1998.", "1998"),
            ("cop. 1998", "1998"),
            ("10/01/2020", "2020"),
            ("Feb 31, 2020", ""),
            ("", ""),
        ] {
            assert_eq!(date(text).unwrap_or_default(), expected, "{text}");
        }
    }

    #[test]
    fn titles_are_the_same_without_their_subtitles() {
        assert!(same_title("Moby-Dick", "Moby Dick: or, the Whale"));
        assert!(same_title("L'Été", "L’ETE (roman)"));
        assert!(!same_title("Dune", "Dune Messiah"));
        assert!(!same_title("", ""));
    }

    #[test]
    fn both_forms_of_an_isbn_are_the_same() {
        for (short, long) in [
            ("2070360024", "9782070360024"),
            ("0-8044-2957-X", "9780804429573"),
        ] {
            assert_eq!(isbn13(short).as_deref(), Some(long));
            assert_eq!(isbn10(long), valid_isbn(short));
        }
        assert_eq!(isbn10("9791032305690"), None);
        assert_eq!(isbn13("2070360025"), None);
    }

    #[test]
    fn invented_isbns_are_found_out() {
        for isbn in ["978-0-14-243724-7", "0-8044-2957-X", "080442957x"] {
            assert!(valid_isbn(isbn).is_some(), "{isbn}");
        }
        for isbn in [
            "978-0-14-243724-8",
            "0804429570",
            "X804429570",
            "",
            "12",
            "é",
        ] {
            assert_eq!(valid_isbn(isbn), None, "{isbn}");
        }
    }

    #[test]
    fn answers_have_no_character_that_the_database_refuses() {
        let mut found = Found {
            cover: Some("a\0b".to_string()),
            ..Found::default()
        };
        found.facts.tags = vec!["\0c".to_string()];
        found.facts.summary = Some("d\0".to_string());
        found.clean();
        assert_eq!(found.cover.as_deref(), Some("ab"));
        assert_eq!(found.facts.tags, ["c"]);
        assert_eq!(found.facts.summary.as_deref(), Some("d"));
    }

    #[tokio::test]
    async fn nobody_waits_for_ever_behind_the_others() {
        let pace = Pace::default();
        let held = pace.alone.lock().await;
        let patience = Duration::from_millis(5);
        let turn = pace.alone(patience).await;
        assert!(matches!(turn, Err(Failure::Busy(_))));
        drop(turn);
        drop(held);
        assert!(pace.alone(patience).await.is_ok());
    }
}
