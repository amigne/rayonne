//! Questions to a language model, whichever company or server runs it.
//!
//! The administrator chooses the provider, its key and the model. They are read
//! for each question, so a change applies at once.

use std::sync::LazyLock;
use std::time::Duration;

use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::allowance::{Limits, Payer};
use crate::error::AppError;
use crate::outside::{self, Unread};
use crate::settings::{self, Settings};

const ANTHROPIC_URL: &str = "https://api.anthropic.com";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const ANTHROPIC_MODEL: &str = "claude-haiku-5-5";
/// What the model may write, including what it thinks before answering.
const MAX_TOKENS: u32 = 16_000;
/// Far more than what a model can write.
const MAX_ANSWER_BYTES: usize = 8 << 20;
pub const OPENAI_URL: &str = "https://api.openai.com/v1";

const TIMEOUT: Duration = Duration::from_secs(120);

// Connections are not kept, since tests share this client between runtimes.
// Redirections are not followed: they could take the key elsewhere.
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(0)
        .build()
        .expect("HTTP client")
});

pub struct Model {
    provider: Provider,
    /// Address of the API, without a slash at the end.
    url: String,
    key: Option<String>,
    pub name: String,
    pub limits: Limits,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Provider {
    /// The Messages API of Anthropic.
    Anthropic,
    /// Chat completions, as OpenAI made them and many others offer them: Mistral,
    /// OpenRouter, or a server of one's own such as llama.cpp.
    OpenAi,
}

impl Provider {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "anthropic" => Some(Self::Anthropic),
            "openai" => Some(Self::OpenAi),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
        }
    }

    /// The one that the administrator chose.
    pub async fn chosen(s: &Settings) -> Result<Self, AppError> {
        let name = s
            .text_or_env(settings::AI_PROVIDER, "RAYONNE_AI_PROVIDER")
            .await?;
        let provider = name.as_deref().and_then(|name| Self::parse(name.trim()));
        Ok(provider.unwrap_or(Self::Anthropic))
    }
}

#[derive(Debug)]
pub enum Failure {
    /// The key is wrong or has no right to use the model.
    Key(String),
    /// Too many requests, or no credit left.
    Busy(String),
    Refused(String),
    Other(String),
    /// Not from the provider: a limit is reached, or the database failed.
    Ours(AppError),
}

impl From<AppError> for Failure {
    fn from(e: AppError) -> Self {
        Failure::Ours(e)
    }
}

impl From<Failure> for AppError {
    fn from(failure: Failure) -> Self {
        // The answers of providers are for the administrator, not for everyone.
        let (code, message, reason) = match failure {
            Failure::Key(reason) => ("ai_key", "the AI provider refuses the key", reason),
            Failure::Busy(reason) => ("ai_busy", "the AI provider is not available", reason),
            Failure::Refused(reason) => ("ai_refused", "the AI declined to answer", reason),
            Failure::Other(reason) => ("ai_failed", "the AI gave no usable answer", reason),
            Failure::Ours(e) => return e,
        };
        tracing::warn!(reason, "{message}");
        AppError::Rejected(code, message.to_string())
    }
}

/// Why there is no answer, and whether it may be paid for anyway.
struct Unanswered {
    failure: Failure,
    paid: bool,
}

impl From<reqwest::Error> for Unanswered {
    fn from(e: reqwest::Error) -> Self {
        let paid = !e.is_connect();
        let reason = format!("{:#}", anyhow::Error::from(e));
        let failure = Failure::Busy(reason);
        Self { failure, paid }
    }
}

/// Tokens that questions and answers took.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Usage {
    pub input: i64,
    pub output: i64,
}

/// In US dollars, for a million tokens.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
}

impl Price {
    pub fn of(self, usage: Usage) -> f64 {
        (usage.input as f64 * self.input + usage.output as f64 * self.output) / 1e6
    }
}

/// Prices of Anthropic in December 2026. The administrator can give others.
const PRICES: [(&str, f64, f64); 4] = [
    ("claude-haiku-5-5", 0.1, 0.5),
    ("claude-haiku-4-5", 1.0, 5.0),
    ("claude-sonnet-5-6", 2.0, 10.0),
    ("claude-opus-5-6", 4.0, 20.0),
];

/// The price that the administrator gave, which is only that of one model.
#[derive(Serialize, Deserialize)]
struct GivenPrice {
    model: String,
    price: Price,
}

/// Remembers the price of a model, or forgets it.
pub async fn set_price(s: &Settings, model: &str, price: Option<Price>) -> Result<(), AppError> {
    let given = price.map(|price| {
        let model = model.to_string();
        json!(GivenPrice { model, price }).to_string()
    });
    s.set_text(settings::AI_PRICE, given.as_deref()).await
}

/// What a model costs, if it is known.
pub async fn price(s: &Settings, model: &str) -> Result<Option<Price>, AppError> {
    let given = s.get_text(settings::AI_PRICE).await?;
    let given: Option<GivenPrice> = given.and_then(|text| serde_json::from_str(&text).ok());
    if let Some(given) = given.filter(|given| given.model == model) {
        return Ok(Some(given.price));
    }
    let known = PRICES.iter().find(|(name, ..)| *name == model);
    Ok(known.map(|&(_, input, output)| Price { input, output }))
}

impl Model {
    /// Returns None if the chosen provider is not set up.
    pub async fn resolve(s: &Settings) -> Result<Option<Self>, AppError> {
        let provider = Provider::chosen(s).await?;
        let (url, key, name) = match provider {
            Provider::Anthropic => (
                s.text_or_env(settings::ANTHROPIC_URL, "RAYONNE_ANTHROPIC_URL")
                    .await?,
                s.secret_or_env(settings::ANTHROPIC_API_KEY, "RAYONNE_ANTHROPIC_API_KEY")
                    .await?,
                s.text_or_env(settings::ANTHROPIC_MODEL, "RAYONNE_ANTHROPIC_MODEL")
                    .await?
                    .or_else(|| Some(ANTHROPIC_MODEL.to_string())),
            ),
            Provider::OpenAi => (
                s.text_or_env(settings::OPENAI_URL, "RAYONNE_OPENAI_URL")
                    .await?,
                s.secret_or_env(settings::OPENAI_API_KEY, "RAYONNE_OPENAI_API_KEY")
                    .await?,
                s.text_or_env(settings::OPENAI_MODEL, "RAYONNE_OPENAI_MODEL")
                    .await?,
            ),
        };
        // Only a server of one's own may do without a key.
        if key.is_none() && (provider == Provider::Anthropic || url.is_none()) {
            return Ok(None);
        }
        let default = match provider {
            Provider::Anthropic => ANTHROPIC_URL,
            Provider::OpenAi => OPENAI_URL,
        };
        let url = url.unwrap_or_else(|| default.to_string());
        let limits = Limits::load(s).await?;
        Ok(name.map(|name| Self {
            provider,
            url: url.trim().trim_end_matches('/').to_string(),
            key: key.map(|key| key.trim().to_string()),
            name: name.trim().to_string(),
            limits,
        }))
    }

    /// Who receives the questions: the name of a server.
    pub fn recipient(&self) -> String {
        let url = reqwest::Url::parse(&self.url).ok();
        let host = url.as_ref().and_then(|url| url.host_str());
        host.unwrap_or(&self.url).to_string()
    }

    /// What services call the limit of an answer. Only OpenAI has its own name for it, that
    /// its recent models require and that others may refuse.
    fn limit(&self) -> &'static str {
        let host = self.recipient();
        let is_openai = ["openai.com", "openai.azure.com"]
            .iter()
            .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")));
        match is_openai {
            true => "max_completion_tokens",
            false => "max_tokens",
        }
    }

    /// Asks for an answer in the shape of a JSON schema. Every object in it must
    /// list all its properties as required and allow no others.
    pub async fn ask(
        &self,
        payer: Payer<'_>,
        instructions: &str,
        question: &str,
        schema: &Value,
    ) -> Result<(Value, Usage), Failure> {
        // Models may fail to follow a schema; asking again often works.
        match self.ask_once(payer, instructions, question, schema).await {
            Err(Failure::Other(reason)) => {
                tracing::debug!(reason, "asking the AI again");
                self.ask_once(payer, instructions, question, schema).await
            }
            answer => answer,
        }
    }

    fn usage(&self, answer: &Value) -> Usage {
        let (input, output) = match self.provider {
            Provider::Anthropic => ("input_tokens", "output_tokens"),
            Provider::OpenAi => ("prompt_tokens", "completion_tokens"),
        };
        let count = |name: &str| answer["usage"][name].as_i64().unwrap_or(0).max(0);
        // Some servers only count in the total what the model thinks before it answers.
        Usage {
            input: count(input),
            output: count(output).max(count("total_tokens") - count(input)),
        }
    }

    async fn ask_once(
        &self,
        payer: Payer<'_>,
        instructions: &str,
        question: &str,
        schema: &Value,
    ) -> Result<(Value, Usage), Failure> {
        // A token is rarely shorter than three bytes.
        let length = instructions.len() + question.len() + schema.to_string().len();
        let input = (length / 3) as i64;
        let most = input + i64::from(MAX_TOKENS);
        let reserved = payer.reserve(self.limits, most).await?;
        let answer = match self.send(instructions, question, schema).await {
            Ok(answer) => answer,
            Err(Unanswered { failure, paid }) => {
                // The model may have written all that it could.
                if !paid {
                    reserved.settle(Usage::default()).await?;
                }
                return Err(failure);
            }
        };
        let usage = self.usage(&answer);
        // Some servers do not tell what they use.
        let counted = match usage.input + usage.output {
            0 => Usage {
                input,
                output: answer.to_string().len() as i64 / 3,
            },
            _ => usage,
        };
        // Paid for, even if the answer is of no use.
        reserved.settle(counted).await?;

        let text = match self.provider {
            Provider::Anthropic => anthropic_text(&answer),
            Provider::OpenAi => openai_text(&answer),
        }?;
        let value = parse(text)
            .ok_or_else(|| Failure::Other("the answer is not a JSON object".to_string()))?;
        Ok((value, usage))
    }

    async fn send(
        &self,
        instructions: &str,
        question: &str,
        schema: &Value,
    ) -> Result<Value, Unanswered> {
        let request = match self.provider {
            Provider::Anthropic => CLIENT
                .post(format!("{}/v1/messages", self.url))
                .header("x-api-key", self.key.as_deref().unwrap_or_default())
                .header("anthropic-version", ANTHROPIC_VERSION)
                .json(&json!({
                    "model": self.name,
                    "max_tokens": MAX_TOKENS,
                    "system": instructions,
                    "messages": [{ "role": "user", "content": question }],
                    "output_config": { "format": { "type": "json_schema", "schema": schema } },
                })),
            Provider::OpenAi => {
                let request = CLIENT.post(format!("{}/chat/completions", self.url));
                let request = match &self.key {
                    Some(key) => request.bearer_auth(key),
                    None => request,
                };
                request.json(&json!({
                    "model": self.name,
                    self.limit(): MAX_TOKENS,
                    "messages": [
                        { "role": "system", "content": instructions },
                        { "role": "user", "content": question },
                    ],
                    "response_format": {
                        "type": "json_schema",
                        "json_schema": { "name": "answer", "strict": true, "schema": schema },
                    },
                }))
            }
        };
        let response = request.send().await?;
        let status = response.status();
        if !status.is_success() {
            let body = outside::reason(response).await;
            let body: String = body.chars().take(500).collect();
            let reason = format!("{} {status}: {body}", self.recipient());
            let failure = match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Failure::Key(reason),
                StatusCode::PAYMENT_REQUIRED | StatusCode::TOO_MANY_REQUESTS => {
                    Failure::Busy(reason)
                }
                _ if status.is_server_error() => Failure::Busy(reason),
                // Asking the same again would not help.
                _ => Failure::Refused(reason),
            };
            // Something in between gave up, not the service itself.
            let paid = matches!(status.as_u16(), 502 | 504 | 524);
            return Err(Unanswered { failure, paid });
        }
        match outside::json(response, MAX_ANSWER_BYTES).await {
            Ok(answer) => Ok(answer),
            Err(Unread::Cut(e)) => Err(e.into()),
            Err(e) => Err(Unanswered {
                failure: Failure::Other(format!("the answer cannot be read: {e:?}")),
                paid: true,
            }),
        }
    }
}

/// The answer in a message, if it is whole.
fn anthropic_text(message: &Value) -> Result<&str, Failure> {
    match message["stop_reason"].as_str() {
        Some("end_turn") => {}
        Some("refusal") => {
            let details = message["stop_details"].to_string();
            return Err(Failure::Refused(format!("refusal: {details}")));
        }
        reason => return Err(Failure::Other(format!("stopped: {reason:?}"))),
    }
    let blocks = message["content"].as_array().into_iter().flatten();
    blocks
        .rev()
        .find(|block| block["type"] == "text")
        .and_then(|block| block["text"].as_str())
        .ok_or_else(|| Failure::Other("no text in the answer".to_string()))
}

fn openai_text(completion: &Value) -> Result<&str, Failure> {
    let choice = &completion["choices"][0];
    if let Some(refusal) = choice["message"]["refusal"].as_str() {
        return Err(Failure::Refused(refusal.to_string()));
    }
    match choice["finish_reason"].as_str() {
        Some("content_filter") => return Err(Failure::Refused("content filter".to_string())),
        Some("length") => return Err(Failure::Other("the answer is too long".to_string())),
        _ => {}
    }
    choice["message"]["content"]
        .as_str()
        .ok_or_else(|| Failure::Other("no text in the answer".to_string()))
}

/// Reads an object. Servers that ignore the schema may write something around it.
fn parse(text: &str) -> Option<Value> {
    let object = text.get(text.find('{')?..=text.rfind('}')?)?;
    serde_json::from_str(object).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read_only_when_they_are_whole() {
        let message = |stop: &str| {
            json!({ "stop_reason": stop, "content": [
                { "type": "thinking", "thinking": "" }, { "type": "text", "text": "{}" }] })
        };
        assert_eq!(anthropic_text(&message("end_turn")).unwrap(), "{}");
        for stop in ["max_tokens", "schema_enforcement_failed"] {
            let answer = message(stop);
            assert!(matches!(anthropic_text(&answer), Err(Failure::Other(_))));
        }
        let refusal = message("refusal");
        assert!(matches!(anthropic_text(&refusal), Err(Failure::Refused(_))));

        let choice = |finish: &str| json!({ "choices": [{ "finish_reason": finish, "message": { "content": "{}" } }] });
        assert_eq!(openai_text(&choice("stop")).unwrap(), "{}");
        assert!(matches!(
            openai_text(&choice("length")),
            Err(Failure::Other(_))
        ));
        assert!(openai_text(&json!({})).is_err());
    }

    fn model(provider: Provider, url: &str) -> Model {
        Model {
            provider,
            url: url.to_string(),
            key: None,
            name: "small".to_string(),
            limits: Limits::default(),
        }
    }

    #[test]
    fn the_limit_of_an_answer_has_the_name_that_the_service_wants() {
        for (url, name) in [
            (OPENAI_URL, "max_completion_tokens"),
            (
                "https://mine.openai.azure.com/openai/v1",
                "max_completion_tokens",
            ),
            ("https://api.mistral.ai/v1", "max_tokens"),
            ("http://localhost:8080/v1", "max_tokens"),
            ("https://notopenai.com/v1", "max_tokens"),
        ] {
            assert_eq!(model(Provider::OpenAi, url).limit(), name, "{url}");
        }
    }

    #[test]
    fn what_a_model_thinks_is_counted() {
        let usage = |usage: Value| {
            let model = model(Provider::OpenAi, OPENAI_URL);
            let usage = model.usage(&json!({ "usage": usage }));
            (usage.input, usage.output)
        };
        let whole = json!({ "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 });
        assert_eq!(usage(whole), (10, 5));
        let hidden = json!({ "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 95 });
        assert_eq!(usage(hidden), (10, 85));
        assert_eq!(usage(json!({ "prompt_tokens": 10 })), (10, 0));
        assert_eq!(usage(Value::Null), (0, 0));
    }

    #[test]
    fn an_object_is_found_in_a_text() {
        assert_eq!(parse("```json\n{\"a\": 1}\n```"), Some(json!({ "a": 1 })));
        for text in ["", "}{", "{", "no", "{a}"] {
            assert_eq!(parse(text), None, "{text}");
        }
    }
}
