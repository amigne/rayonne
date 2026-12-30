//! Vectors that stand for the meaning of texts, for the semantic search.
//!
//! They come from a local server that speaks the OpenAI embeddings protocol,
//! such as llama.cpp (`RAYONNE_EMBEDDINGS_URL`), or else from the Voyage API if
//! it has a key. The text of the books is only ever given to the local server.

use std::sync::LazyLock;
use std::time::Duration;

use futures_util::{stream, StreamExt, TryStreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::error::AppError;
use crate::outside::{self, Unread};
use crate::settings::{self, Settings};

const VOYAGE_URL: &str = "https://api.voyageai.com/v1/embeddings";
const DEFAULT_MODEL: &str = "voyage-4-nano";
const DEFAULT_DIMENSIONS: usize = 1024;
/// Sizes to which the vectors of the voyage-4 models can be cut.
const DIMENSIONS: [usize; 4] = [256, 512, 1024, 2048];

const QUERY_TIMEOUT: Duration = Duration::from_secs(20);
const DOCUMENT_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 600 });
/// Many vectors, with each number in full.
const MAX_ANSWER_BYTES: usize = 64 << 20;
/// Tries of a text on which the server fails.
const TRIES: usize = 3;

// Connections are not kept, since tests share this client between runtimes.
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        // They could take the texts and the key elsewhere.
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(0)
        .build()
        .expect("HTTP client")
});

pub struct Embedder {
    provider: Provider,
    pub model: String,
    pub dimensions: usize,
}

#[derive(Clone, PartialEq)]
pub enum Provider {
    /// `parallel` is the number of texts sent at the same time.
    Local {
        url: String,
        parallel: usize,
    },
    Voyage {
        url: String,
        key: String,
    },
}

/// The model represents questions and the texts that answer them differently.
#[derive(Clone, Copy, PartialEq)]
pub enum Input {
    Query,
    Document,
}

/// A vector, or why the model refused the text.
pub type Vector = Result<Vec<f32>, String>;

/// Why no vector came.
#[derive(Debug, thiserror::Error)]
pub enum Stopped {
    /// No text can be processed at the moment.
    #[error("{0}")]
    Unavailable(String),
    /// No answer in time. It may be because of these texts.
    #[error("{0}")]
    TooSlow(String),
    /// The model refused these texts together: one of them may be the cause.
    #[error("{0}")]
    Group(String),
}

enum Failure {
    Unavailable(String),
    TooSlow(String),
    TooLong,
    /// The server failed; it may be because of this text.
    Failed(String),
    Refused(String),
}

impl Embedder {
    /// Reads the configuration, which administrators can change at any time.
    /// Returns None without a local server nor a Voyage key.
    pub async fn resolve(s: &Settings) -> Result<Option<Self>, AppError> {
        let local = s
            .text_or_env(settings::EMBEDDINGS_URL, "RAYONNE_EMBEDDINGS_URL")
            .await?;
        let (provider, model) = if let Some(url) = local {
            let provider = Provider::Local {
                url: format!("{}/v1/embeddings", url.trim().trim_end_matches('/')),
                parallel: number("RAYONNE_EMBEDDINGS_PARALLEL").unwrap_or(1).max(1),
            };
            (provider, text("RAYONNE_EMBEDDINGS_MODEL"))
        } else if let Some(key) = s
            .secret_or_env(settings::VOYAGE_API_KEY, "RAYONNE_VOYAGE_API_KEY")
            .await?
        {
            let model = s
                .text_or_env(settings::VOYAGE_MODEL, "RAYONNE_VOYAGE_MODEL")
                .await?;
            let url = VOYAGE_URL.to_string();
            (Provider::Voyage { url, key }, model)
        } else {
            return Ok(None);
        };
        let dimensions = number("RAYONNE_EMBEDDINGS_DIMENSIONS").unwrap_or(DEFAULT_DIMENSIONS);
        if !DIMENSIONS.contains(&dimensions) {
            return Err(AppError::Internal(format!(
                "RAYONNE_EMBEDDINGS_DIMENSIONS must be one of {DIMENSIONS:?}"
            )));
        }
        Ok(Some(Self {
            provider,
            model: model.unwrap_or_else(|| DEFAULT_MODEL.to_string()),
            dimensions,
        }))
    }

    /// Changes with the settings of the server that gives the vectors.
    pub fn provider(&self) -> &Provider {
        &self.provider
    }

    /// Whether texts stay on servers chosen by the administrator.
    pub fn is_local(&self) -> bool {
        matches!(self.provider, Provider::Local { .. })
    }

    #[cfg(test)]
    pub fn voyage(url: String) -> Self {
        Self {
            provider: Provider::Voyage {
                url,
                key: "key".to_string(),
            },
            model: DEFAULT_MODEL.to_string(),
            dimensions: DEFAULT_DIMENSIONS,
        }
    }

    /// Computes the vector of a search query.
    pub async fn query(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        let vectors = self.embed(&[text.to_string()], Input::Query).await?;
        let vector = vectors.into_iter().next();
        vector
            .unwrap_or_else(|| Err("no vector".to_string()))
            .map_err(|e| anyhow::anyhow!("query refused: {e}"))
    }

    /// Computes one vector per text, in the same order.
    pub async fn embed(&self, texts: &[String], input: Input) -> Result<Vec<Vector>, Stopped> {
        // Accents may be stored as separate characters, which the model does
        // not know.
        let texts: Vec<String> = texts.iter().map(|t| t.nfc().collect()).collect();
        match &self.provider {
            Provider::Local { url, parallel } => {
                // One text per request, so that searches do not have to wait for
                // a whole batch when books are being indexed.
                stream::iter(texts)
                    .map(|text| self.embed_local(url, text, input))
                    .buffered(*parallel)
                    .try_collect()
                    .await
            }
            Provider::Voyage { url, key } => {
                let kind = match input {
                    Input::Query => "query",
                    Input::Document => "document",
                };
                let body = json!({
                    "input": texts, "model": self.model, "input_type": kind,
                    "output_dimension": self.dimensions,
                });
                match self.send(url, Some(key), &body, input).await {
                    Ok(vectors) if vectors.len() == texts.len() => {
                        Ok(vectors.into_iter().map(|v| self.fit(v)).collect())
                    }
                    Ok(_) => Err(Stopped::Unavailable(
                        "incomplete answer from Voyage".to_string(),
                    )),
                    Err(Failure::Unavailable(e) | Failure::Failed(e)) => {
                        Err(Stopped::Unavailable(e))
                    }
                    Err(Failure::TooSlow(e)) => Err(Stopped::TooSlow(e)),
                    Err(failure) => {
                        let error = match failure {
                            Failure::Refused(e) => e,
                            _ => "too long".to_string(),
                        };
                        match texts.len() {
                            1 => Ok(vec![Err(error)]),
                            _ => Err(Stopped::Group(error)),
                        }
                    }
                }
            }
        }
    }

    async fn embed_local(
        &self,
        url: &str,
        mut text: String,
        input: Input,
    ) -> Result<Vector, Stopped> {
        // These models were trained with these words before each text.
        let prompt = match input {
            _ if !self.model.starts_with("voyage-4") => "",
            Input::Query => "Represent the query for retrieving supporting documents: ",
            Input::Document => "Represent the document for retrieval: ",
        };
        let mut tries = 1;
        loop {
            let body = json!({ "input": [format!("{prompt}{text}")], "model": self.model });
            match self.send(url, None, &body, input).await {
                Ok(vectors) => {
                    let vector = vectors.into_iter().next();
                    return Ok(vector
                        .ok_or_else(|| "no vector".to_string())
                        .and_then(|v| self.fit(v)));
                }
                Err(Failure::Unavailable(e)) => return Err(Stopped::Unavailable(e)),
                Err(Failure::TooSlow(e)) => return Err(Stopped::TooSlow(e)),
                // The number of tokens depends on the writing system. The start
                // of the text stands for the rest.
                Err(Failure::TooLong) if text.chars().count() > 50 => {
                    let half = text.chars().count() / 2;
                    text = text.chars().take(half).collect();
                }
                Err(Failure::TooLong) => return Ok(Err("too long".to_string())),
                Err(Failure::Failed(_)) if tries < TRIES => {
                    tokio::time::sleep(Duration::from_millis(200 * tries as u64)).await;
                    tries += 1;
                }
                Err(Failure::Failed(e) | Failure::Refused(e)) => return Ok(Err(e)),
            }
        }
    }

    async fn send(
        &self,
        url: &str,
        key: Option<&str>,
        body: &Value,
        input: Input,
    ) -> Result<Vec<Vec<f32>>, Failure> {
        #[derive(Deserialize)]
        struct Answer {
            data: Vec<Item>,
        }
        #[derive(Deserialize)]
        struct Item {
            embedding: Vec<f32>,
        }

        let unavailable = |e: reqwest::Error| match e.is_timeout() && !e.is_connect() {
            true => Failure::TooSlow(describe(&e)),
            false => Failure::Unavailable(describe(&e)),
        };
        let mut request = CLIENT.post(url).json(body).timeout(match input {
            Input::Query => QUERY_TIMEOUT,
            Input::Document => DOCUMENT_TIMEOUT,
        });
        if let Some(key) = key {
            request = request.bearer_auth(key);
        }
        let response = request.send().await.map_err(unavailable)?;
        let status = response.status();
        if status.is_success() {
            // One of the texts can give what is no number.
            let answer = outside::json(response, MAX_ANSWER_BYTES).await;
            let answer: Answer = answer.map_err(|e| match e {
                Unread::Cut(e) => unavailable(e),
                Unread::Unclear(e) => Failure::Failed(format!("unclear answer: {e}")),
                Unread::TooLong => Failure::Failed("the answer is too long".to_string()),
            })?;
            return Ok(answer.data.into_iter().map(|i| i.embedding).collect());
        }
        let body = outside::reason(response).await;
        let message: String = format!("{status}: {body}").chars().take(300).collect();
        Err(match status.as_u16() {
            // Another address, which would get the texts: the administrator gives it.
            300..=399 => Failure::Unavailable(format!("{status}: redirected elsewhere")),
            // Wrong address or key, too many requests, model being loaded, or a proxy that
            // finds no server behind it.
            401 | 403 | 404 | 408 | 429 | 502 | 503 => Failure::Unavailable(message),
            // From a proxy: this text takes the server too long.
            504 => Failure::TooSlow(message),
            _ if body.contains("exceed_context_size") || body.contains("too large") => {
                Failure::TooLong
            }
            500.. => Failure::Failed(message),
            _ => Failure::Refused(message),
        })
    }

    /// Cuts a vector to the configured size and gives it a length of 1.
    fn fit(&self, mut vector: Vec<f32>) -> Vector {
        if vector.len() < self.dimensions {
            let size = vector.len();
            return Err(format!("the model only gives {size} dimensions"));
        }
        vector.truncate(self.dimensions);
        let length = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
        if !length.is_normal() {
            return Err("the model gave an unusable vector".to_string());
        }
        vector.iter_mut().for_each(|x| *x /= length);
        Ok(vector)
    }
}

/// An error with its causes, without the address, which may hold a password.
fn describe(error: &reqwest::Error) -> String {
    let mut message = if error.is_timeout() {
        "no answer in time".to_string()
    } else {
        "embeddings server unreachable".to_string()
    };
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        message += &format!(": {cause}");
        source = cause.source();
    }
    message
}

fn text(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn number(name: &str) -> Option<usize> {
    let value = text(name)?;
    let number = value.trim().parse().ok();
    if number.is_none() {
        tracing::warn!("{name} is not a number: {value}");
    }
    number
}

/// Writes a vector the way pgvector reads it: `[a,b,c]`.
pub fn to_pg(vector: &[f32]) -> String {
    let numbers: Vec<String> = vector.iter().map(f32::to_string).collect();
    format!("[{}]", numbers.join(","))
}
