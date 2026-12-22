//! Enrichissement de métadonnées par IA (Lot 4) via l'API Messages d'Anthropic.
//!
//! Activé seulement si `RAYONNE_ANTHROPIC_API_KEY` est défini ; sinon les
//! endpoints renvoient une erreur « IA non configurée ».
#![allow(dead_code)]

use anyhow::{anyhow, Result};
use serde_json::json;

use crate::settings::{self, Settings};

const MESSAGES_URL: &str = "https://api.anthropic.com/v1/messages";
const ANTHROPIC_VERSION: &str = "2023-06-01";

pub struct AiConfig {
    pub key: String,
    pub model: String,
}

impl AiConfig {
    pub fn from_env() -> Option<Self> {
        match std::env::var("RAYONNE_ANTHROPIC_API_KEY") {
            Ok(k) if !k.trim().is_empty() => Some(AiConfig {
                key: k,
                model: std::env::var("RAYONNE_ANTHROPIC_MODEL")
                    .unwrap_or_else(|_| "claude-haiku-5-5".to_string()),
            }),
            _ => None,
        }
    }

    /// Construit la configuration depuis les réglages applicatifs (clé/modèle
    /// Anthropic), avec repli sur les variables d'environnement. Renvoie `None`
    /// si aucune clé n'est configurée. Résolu à chaque appel (changement pris
    /// en compte sans redémarrage).
    pub async fn resolve(s: &Settings) -> Option<Self> {
        let key = s
            .secret_or_env(settings::ANTHROPIC_API_KEY, "RAYONNE_ANTHROPIC_API_KEY")
            .await
            .ok()
            .flatten()?;
        if key.trim().is_empty() {
            return None;
        }
        let model = s
            .text_or_env(settings::ANTHROPIC_MODEL, "RAYONNE_ANTHROPIC_MODEL")
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "claude-haiku-5-5".to_string());
        Some(AiConfig { key, model })
    }
}

pub struct Enrichment {
    pub summary: Option<String>,
    pub tags: Vec<String>,
}

/// Demande à Claude un court résumé et des étiquettes thématiques (en français).
pub async fn suggest(
    cfg: &AiConfig,
    title: &str,
    authors: &[String],
    comments: Option<&str>,
) -> Result<Enrichment> {
    let prompt = format!(
        "Tu es bibliothécaire. Pour le livre ci-dessous, propose un court résumé \
         (2 à 3 phrases, en français) et 3 à 6 étiquettes thématiques. Réponds \
         UNIQUEMENT en JSON, sans texte autour : \
         {{\"summary\": \"...\", \"tags\": [\"...\"]}}.\n\n\
         Titre : {title}\nAuteur(s) : {authors}\nDescription existante : {desc}",
        authors = authors.join(", "),
        desc = comments.unwrap_or("(aucune)")
    );

    let body = json!({
        "model": cfg.model,
        "max_tokens": 1024,
        "messages": [{ "role": "user", "content": prompt }],
    });

    let resp = reqwest::Client::new()
        .post(MESSAGES_URL)
        .header("x-api-key", &cfg.key)
        .header("anthropic-version", ANTHROPIC_VERSION)
        .json(&body)
        .send()
        .await?;
    if !resp.status().is_success() {
        let code = resp.status();
        let b = resp.text().await.unwrap_or_default();
        return Err(anyhow!("Anthropic {code}: {b}"));
    }

    let v: serde_json::Value = resp.json().await?;
    let text = v["content"][0]["text"].as_str().unwrap_or("").to_string();
    let json_str = extract_json(&text).ok_or_else(|| anyhow!("réponse IA non JSON"))?;
    let parsed: serde_json::Value = serde_json::from_str(&json_str)?;

    let summary = parsed["summary"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let tags = parsed["tags"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    Ok(Enrichment { summary, tags })
}

/// Extrait le premier objet JSON d'un texte (robustesse si le modèle ajoute du texte).
fn extract_json(text: &str) -> Option<String> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start).then(|| text[start..=end].to_string())
}
