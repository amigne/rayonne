//! Source modules: programs of others that find books in other catalogues, and answer over
//! HTTP as `docs/source-modules.md` tells. The administrator gives their addresses, which can
//! be on a private network.

pub mod check;
pub mod contract;

use std::sync::LazyLock;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use reqwest::header::{HeaderValue, AUTHORIZATION};
use reqwest::redirect::Policy;
use reqwest::{Client, Response, StatusCode, Url};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json;
use sqlx::PgPool;
use uuid::Uuid;

use self::contract::{Description, Question, Wrong};
use super::{read, Failure, Found, Lookup, Pace, USER_AGENT};
use crate::error::AppError;
use crate::settings::Settings;
use crate::text::without_nul;

/// What the sources that are modules have before their number.
const PREFIX: &str = "module-";
/// It may change what it says of itself: this is read again each day.
const FRESH: &str = "1 day";
const TIMEOUT: Duration = Duration::from_secs(15);

/// An answer that leads elsewhere is not followed: only the address given is asked.
static CLIENT: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(5))
        .timeout(TIMEOUT)
        .redirect(Policy::none())
        .pool_max_idle_per_host(0)
        .build()
        .expect("HTTP client")
});

#[derive(Clone)]
pub struct Module {
    pub id: Uuid,
    /// Its identifier among the sources.
    pub source: String,
    pub address: Address,
    pub description: Description,
    pub completes: bool,
    is_fresh: bool,
}

/// Where a module is, and what it wants to hear from us.
#[derive(Clone)]
pub struct Address {
    pub url: String,
    pub key: Option<String>,
}

/// Why a module gave no answer.
#[derive(Debug)]
pub enum Problem {
    Unreachable(String),
    Redirects,
    Key,
    Limit(Response),
    Status(StatusCode),
    Wrong(Wrong),
}

pub fn source_id(id: Uuid) -> String {
    format!("{PREFIX}{id}")
}

pub fn number(source: &str) -> Option<Uuid> {
    source.strip_prefix(PREFIX)?.parse().ok()
}

fn key_setting(id: Uuid) -> String {
    format!("module_key_{id}")
}

impl From<reqwest::Error> for Problem {
    fn from(e: reqwest::Error) -> Self {
        // The address can be private.
        Self::Unreachable(format!("{:#}", anyhow::Error::from(e.without_url())))
    }
}

impl From<Wrong> for Problem {
    fn from(wrong: Wrong) -> Self {
        Self::Wrong(wrong)
    }
}

impl From<Problem> for AppError {
    fn from(problem: Problem) -> Self {
        let refused = |code, message: String, params| Self::RejectedWith(code, message, params);
        match problem {
            Problem::Unreachable(reason) => {
                Self::Rejected("module_unreachable", format!("no answer: {reason}"))
            }
            Problem::Redirects => Self::rejected(
                "module_redirects",
                "it sends elsewhere, which is not followed",
            ),
            Problem::Key => Self::rejected("module_key", "it refuses the key, or wants one"),
            Problem::Limit(_) => refused(
                "module_status",
                "it gets too many requests".to_string(),
                json!({ "status": 429 }),
            ),
            Problem::Status(status) => refused(
                "module_status",
                format!("it answers {status}"),
                json!({ "status": status.as_u16() }),
            ),
            Problem::Wrong(Wrong::Version(version)) => refused(
                "module_version",
                format!("it follows version {version} of the contract, which is not known"),
                json!({ "version": version, "known": contract::VERSION }),
            ),
            Problem::Wrong(Wrong::Field(field)) => refused(
                "module_wrong",
                format!("its answer does not follow the contract: {field}"),
                json!({ "field": field.chars().take(200).collect::<String>() }),
            ),
        }
    }
}

impl From<Failure> for Problem {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Busy(reason) => Self::Unreachable(reason),
            Failure::Other(reason) => Self::Wrong(Wrong::Field(reason)),
            _ => Self::Unreachable(String::new()),
        }
    }
}

impl Address {
    /// The start of all its addresses.
    pub fn new(url: &str, key: Option<String>) -> Result<Self, AppError> {
        let wrong =
            || AppError::rejected("module_url_invalid", "not an address with http or https");
        let url = url.trim().trim_end_matches('/');
        let parsed = Url::parse(url).map_err(|_| wrong())?;
        let is_right = matches!(parsed.scheme(), "http" | "https")
            && parsed.has_host()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none()
            && url.len() <= 500;
        let key = key.map(|key| key.trim().to_string());
        let key = key.filter(|key| !key.is_empty());
        if key.as_deref().is_some_and(|key| bearer(key).is_none()) {
            return Err(AppError::rejected("module_key", "this key cannot be sent"));
        }
        match is_right {
            true => Ok(Self {
                url: url.to_string(),
                key,
            }),
            false => Err(wrong()),
        }
    }

    async fn send(&self, path: &str, question: Option<&Question<'_>>) -> Result<Response, Problem> {
        let address = format!("{}/v1/{path}", self.url);
        let mut request = match question {
            Some(question) => CLIENT.post(address).json(question),
            None => CLIENT.get(address),
        };
        if let Some(key) = &self.key {
            request = request.header(AUTHORIZATION, bearer(key).ok_or(Problem::Key)?);
        }
        let response = request.send().await?;
        match response.status() {
            status if status.is_success() => Ok(response),
            status if status.is_redirection() => Err(Problem::Redirects),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Problem::Key),
            StatusCode::TOO_MANY_REQUESTS => Err(Problem::Limit(response)),
            status => Err(Problem::Status(status)),
        }
    }

    async fn json(&self, path: &str, question: Option<&Question<'_>>) -> Result<Value, Problem> {
        let response = self.send(path, question).await?;
        let answer = read(response, contract::MAX_ANSWER_BYTES).await?;
        let mut answer = String::from_utf8(answer)
            .map_err(|_| Problem::Wrong(Wrong::Field("not UTF-8".to_string())))?;
        without_nul(&mut answer);
        serde_json::from_str(&answer)
            .map_err(|e| Problem::Wrong(Wrong::Field(format!("not JSON: {e}"))))
    }

    /// What the module says of itself.
    pub async fn describe(&self) -> Result<Description, Problem> {
        Ok(Description::read(&self.json("source", None).await?)?)
    }

    async fn image(&self, id: &str) -> Result<Vec<u8>, Problem> {
        if !contract::is_cover_id(id) {
            return Err(Problem::Wrong(Wrong::Field("cover.id".to_string())));
        }
        let response = self.send(&format!("covers/{id}"), None).await?;
        Ok(read(response, contract::MAX_COVER_BYTES).await?)
    }
}

fn bearer(key: &str) -> Option<HeaderValue> {
    let mut value = HeaderValue::from_str(&format!("Bearer {key}")).ok()?;
    value.set_sensitive(true);
    Some(value)
}

#[derive(sqlx::FromRow)]
pub struct Row {
    pub id: Uuid,
    pub url: String,
    pub description: Json<Description>,
    pub enabled: bool,
    pub completes: bool,
    is_fresh: bool,
}

/// Those that are not removed, the oldest first.
pub async fn rows(pool: &PgPool) -> sqlx::Result<Vec<Row>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, url, description, enabled, completes, \
         checked_at > now() - interval '{FRESH}' AS is_fresh \
         FROM source_modules WHERE removed_at IS NULL ORDER BY created_at, id"
    )))
    .fetch_all(pool)
    .await
}

/// Those that can be asked.
pub async fn all(s: &Settings) -> Result<Vec<Module>, AppError> {
    let mut all = Vec::new();
    for row in rows(s.pool()).await?.into_iter().filter(|row| row.enabled) {
        let key = s.get_secret(&key_setting(row.id)).await?;
        all.push(Module {
            id: row.id,
            source: source_id(row.id),
            address: Address { url: row.url, key },
            description: row.description.0,
            completes: row.completes,
            is_fresh: row.is_fresh,
        });
    }
    Ok(all)
}

pub async fn has_key(s: &Settings, id: Uuid) -> Result<bool, AppError> {
    s.is_secret_set(&key_setting(id)).await
}

pub async fn key(s: &Settings, id: Uuid) -> Result<Option<String>, AppError> {
    s.get_secret(&key_setting(id)).await
}

pub async fn set_key(s: &Settings, id: Uuid, key: Option<&str>) -> Result<(), AppError> {
    match key {
        Some(key) => s.set_secret(&key_setting(id), Some(key)).await,
        None => Ok(s.remove(&key_setting(id)).await?),
    }
}

/// Forgets what a module answered.
pub async fn forget(pool: &PgPool, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM source_answers WHERE url LIKE $1")
        .bind(format!("{}:%", source_id(id)))
        .execute(pool)
        .await?;
    Ok(())
}

impl Module {
    fn failure(&self, problem: Problem) -> Failure {
        match problem {
            Problem::Unreachable(reason) => Failure::Busy(reason),
            Problem::Redirects => Failure::Other("it sends elsewhere".to_string()),
            Problem::Key => Failure::Key("the key is refused".to_string()),
            Problem::Limit(_) => Failure::Busy(StatusCode::TOO_MANY_REQUESTS.to_string()),
            Problem::Status(status) if status.is_server_error() => {
                Failure::Busy(status.to_string())
            }
            Problem::Status(status) => Failure::Other(status.to_string()),
            Problem::Wrong(wrong) => Failure::Other(format!("not as in the contract: {wrong:?}")),
        }
    }

    async fn failed(&self, pace: &Pace, problem: Problem) -> Failure {
        if let Problem::Limit(response) = &problem {
            pace.pause(&self.source, response.headers()).await;
        }
        self.failure(problem)
    }

    async fn turn(&self, pace: &Pace) -> Result<(), Failure> {
        let seconds = self.description.seconds_between_requests;
        pace.turn_after(&self.source, Duration::from_secs_f64(seconds))
            .await
    }

    /// Reads again what the module says of itself. Nothing if it cannot be asked any more
    /// about this document as it was going to be.
    async fn refreshed(&self, lookup: &Lookup<'_>) -> Result<Option<Description>, Failure> {
        let read = self.address.describe().await;
        let new = match read {
            Ok(new) => new,
            Err(problem) => return Err(self.failed(lookup.pace, problem).await),
        };
        if new.id != self.description.id {
            return Err(Failure::Other("it is now another catalogue".to_string()));
        }
        sqlx::query(
            "UPDATE source_modules SET description = $2, checked_at = now() \
             WHERE id = $1 AND url = $3 AND removed_at IS NULL",
        )
        .bind(self.id)
        .bind(Json(&new))
        .bind(&self.address.url)
        .execute(lookup.pool)
        .await?;
        if !new.may_be_kept {
            forget(lookup.pool, self.id).await?;
        }
        let is_right = new.types.contains(&lookup.record.kind.in_sources());
        Ok((is_right && (new.may_be_kept || lookup.by_hand)).then_some(new))
    }

    pub async fn find(&self, lookup: &Lookup<'_>) -> Result<Option<Found>, Failure> {
        let may_be_kept = match self.is_fresh {
            true => self.description.may_be_kept,
            false => match self.refreshed(lookup).await? {
                Some(new) => new.may_be_kept,
                None => return Ok(None),
            },
        };
        let question = Question::about(lookup.record);
        let asked = serde_json::to_vec(&question).map_err(|e| Failure::Other(e.to_string()))?;
        let digest = BASE64.encode(Sha256::digest(asked));
        let name = format!("{}:{digest}", self.source);
        if may_be_kept {
            if let Some(kept) = super::kept(lookup.pool, &name).await? {
                let kept = super::parse(kept.as_bytes())?;
                return self.read(&kept, lookup);
            }
        }
        self.turn(lookup.pace).await?;
        let answer = match self.address.json("find", Some(&question)).await {
            Ok(answer) => answer,
            Err(problem) => return Err(self.failed(lookup.pace, problem).await),
        };
        let found = self.read(&answer, lookup)?;
        if may_be_kept {
            super::keep(
                lookup.pool,
                &name,
                &answer.to_string(),
                found.is_none(),
                None,
            )
            .await?;
        }
        Ok(found)
    }

    /// What an answer says of the book. The path of its cover names this module.
    fn read(&self, answer: &Value, lookup: &Lookup<'_>) -> Result<Option<Found>, Failure> {
        let mut found = contract::found(answer, lookup.record)
            .map_err(|wrong| self.failure(Problem::Wrong(wrong)))?;
        if let Some(cover) = found.as_mut().and_then(|found| found.cover.as_mut()) {
            *cover = format!("{}/{cover}", self.source);
        }
        Ok(found)
    }

    pub async fn cover(&self, pace: &Pace, id: &str) -> Option<Vec<u8>> {
        self.turn(pace).await.ok()?;
        match self.address.image(id).await {
            Ok(image) => Some(image),
            Err(problem) => {
                let reason = self.failed(pace, problem).await;
                tracing::warn!(?reason, source = self.description.name, "no cover");
                None
            }
        }
    }
}
