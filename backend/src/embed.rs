//! Embeddings pour la recherche sémantique (Lot 4).
//!
//! Fournisseur Voyage AI (si `RAYONNE_VOYAGE_API_KEY` est défini), sinon un
//! embedder de développement déterministe — non sémantique mais stable — qui
//! permet d'exercer tout le chemin de stockage/recherche sans réseau ni clé.
#![allow(dead_code)]

use anyhow::{anyhow, Result};

use crate::settings::{self, Settings};

/// Dimension des vecteurs (doit correspondre à la colonne halfvec(512)).
pub const EMBED_DIM: usize = 512;
const DEV_MODEL: &str = "dev-hash-512";
const VOYAGE_URL: &str = "https://api.voyageai.com/v1/embeddings";

pub enum Embedder {
    Voyage {
        key: String,
        model: String,
        client: reqwest::Client,
    },
    Dev,
}

impl Embedder {
    pub fn from_env() -> Self {
        match std::env::var("RAYONNE_VOYAGE_API_KEY") {
            Ok(k) if !k.trim().is_empty() => {
                let model = std::env::var("RAYONNE_VOYAGE_MODEL")
                    .unwrap_or_else(|_| "voyage-4-nano".to_string());
                tracing::info!("embeddings : Voyage ({model})");
                Embedder::Voyage {
                    key: k,
                    model,
                    client: reqwest::Client::new(),
                }
            }
            _ => {
                tracing::warn!(
                    "RAYONNE_VOYAGE_API_KEY absent : embeddings de développement (non sémantiques)"
                );
                Embedder::Dev
            }
        }
    }

    /// Construit l'embedder depuis les réglages applicatifs (clé/modèle
    /// Voyage), avec repli sur les variables d'environnement, puis sur
    /// l'embedder de développement. Résolu à chaque appel → prise en compte
    /// immédiate d'un changement de clé par l'admin, sans redémarrage.
    pub async fn resolve(s: &Settings) -> Self {
        let key = s
            .secret_or_env(settings::VOYAGE_API_KEY, "RAYONNE_VOYAGE_API_KEY")
            .await
            .ok()
            .flatten();
        match key {
            Some(k) if !k.trim().is_empty() => {
                let model = s
                    .text_or_env(settings::VOYAGE_MODEL, "RAYONNE_VOYAGE_MODEL")
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| "voyage-4-nano".to_string());
                Embedder::Voyage {
                    key: k,
                    model,
                    client: reqwest::Client::new(),
                }
            }
            _ => Embedder::Dev,
        }
    }

    pub fn model_name(&self) -> String {
        match self {
            Embedder::Voyage { model, .. } => model.clone(),
            Embedder::Dev => DEV_MODEL.to_string(),
        }
    }

    pub async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        match self {
            Embedder::Dev => Ok(texts.iter().map(|t| dev_embed(t)).collect()),
            Embedder::Voyage { key, model, client } => {
                voyage_embed(client, key, model, texts).await
            }
        }
    }
}

/// Formatte un vecteur au format littéral pgvector/halfvec : `[a,b,c]`.
pub fn to_pg(v: &[f32]) -> String {
    let mut s = String::with_capacity(v.len() * 8);
    s.push('[');
    for (i, x) in v.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{x}"));
    }
    s.push(']');
    s
}

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Embedding de développement : projette les tokens dans des seaux par hachage,
/// puis normalise en L2. Les textes qui partagent des mots sont plus proches.
fn dev_embed(text: &str) -> Vec<f32> {
    let mut v = vec![0f32; EMBED_DIM];
    for tok in text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() > 1)
    {
        let h = fnv1a(tok);
        let idx = (h % EMBED_DIM as u64) as usize;
        let sign = if (h >> 40) & 1 == 0 { 1.0 } else { -1.0 };
        v[idx] += sign;
        let idx2 = ((h / EMBED_DIM as u64) % EMBED_DIM as u64) as usize;
        v[idx2] += sign * 0.5;
    }
    let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in &mut v {
            *x /= norm;
        }
    }
    v
}

#[derive(serde::Serialize)]
struct VoyageReq<'a> {
    input: &'a [String],
    model: &'a str,
    output_dimension: usize,
}

#[derive(serde::Deserialize)]
struct VoyageResp {
    data: Vec<VoyageItem>,
}

#[derive(serde::Deserialize)]
struct VoyageItem {
    embedding: Vec<f32>,
}

async fn voyage_embed(
    client: &reqwest::Client,
    key: &str,
    model: &str,
    texts: &[String],
) -> Result<Vec<Vec<f32>>> {
    let req = VoyageReq {
        input: texts,
        model,
        output_dimension: EMBED_DIM,
    };
    let resp = client
        .post(VOYAGE_URL)
        .bearer_auth(key)
        .json(&req)
        .send()
        .await?;
    if !resp.status().is_success() {
        let code = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow!("Voyage {code}: {body}"));
    }
    let parsed: VoyageResp = resp.json().await?;
    Ok(parsed.data.into_iter().map(|i| i.embedding).collect())
}
