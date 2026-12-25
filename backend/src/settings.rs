//! Réglages applicatifs persistés en base, modifiables à chaud par
//! l'administrateur global (sans redémarrage).
//!
//! Les valeurs non secrètes sont stockées en clair (colonne `value`). Les
//! secrets (clés d'API) sont chiffrés au repos (colonne `value_enc`,
//! AES-256-GCM sous la clé maîtresse) et ne sont jamais renvoyés en clair.
//!
//! La lecture se fait directement en base à chaque appel : les réglages sont
//! peu nombreux et lus rarement, ce qui garantit qu'un changement s'applique
//! immédiatement à toutes les requêtes.
// Certains accesseurs (secrets, résolution env) servent aux réglages IA (#12).
#![allow(dead_code)]

use sqlx::PgPool;

use serde_json::json;

use crate::error::AppError;
use crate::storage;

// Clés de réglages connues.
pub const ALLOW_SELF_REGISTRATION: &str = "allow_self_registration";
/// Address of a local embeddings server. Has no screen: set in the environment.
pub const EMBEDDINGS_URL: &str = "embeddings_url";
pub const VOYAGE_API_KEY: &str = "voyage_api_key";
pub const VOYAGE_MODEL: &str = "voyage_model";
/// What the model costs, as JSON.
pub const AI_PRICE: &str = "ai_price";

/// Whether Open Library can be asked: "true" (default) or "false".
pub const OPEN_LIBRARY: &str = "open_library";
pub const OPEN_LIBRARY_URL: &str = "open_library_url";
pub const GOOGLE_BOOKS_KEY: &str = "google_books_key";
pub const GOOGLE_BOOKS_URL: &str = "google_books_url";
/// Most recommended books that no library has, as a percentage.
pub const ABSENT_SHARE: &str = "absent_share";
/// Where they can be found, as JSON.
pub const SHOPS: &str = "shops";

/// Who answers questions about books: "anthropic" (default) or "openai".
pub const AI_PROVIDER: &str = "ai_provider";
/// Has no screen either: only of use behind a gateway.
pub const ANTHROPIC_URL: &str = "anthropic_url";
pub const ANTHROPIC_API_KEY: &str = "anthropic_api_key";
pub const ANTHROPIC_MODEL: &str = "anthropic_model";
// Any server with the chat completions of OpenAI.
pub const OPENAI_URL: &str = "openai_url";
pub const OPENAI_API_KEY: &str = "openai_api_key";
pub const OPENAI_MODEL: &str = "openai_model";
// Envoi d'e-mails (invitations). Sans hôte configuré, le courriel est journalisé
// (repli de développement) au lieu d'être envoyé.
pub const SMTP_HOST: &str = "smtp_host";
pub const SMTP_PORT: &str = "smtp_port";
pub const SMTP_USERNAME: &str = "smtp_username";
pub const SMTP_PASSWORD: &str = "smtp_password";
pub const SMTP_FROM: &str = "smtp_from";
// Inscription libre (#33). Mode : "locked" (défaut) ou "open". Captcha optionnel
// et neutre vis-à-vis du fournisseur (URL de vérification + clés).
pub const REGISTRATION_MODE: &str = "registration_mode";
pub const CAPTCHA_ENABLED: &str = "captcha_enabled";
pub const CAPTCHA_SECRET: &str = "captcha_secret";
pub const CAPTCHA_SITE_KEY: &str = "captcha_site_key";
pub const CAPTCHA_VERIFY_URL: &str = "captcha_verify_url";

/// Accès aux réglages applicatifs.
#[derive(Clone)]
pub struct Settings {
    pool: PgPool,
    master: [u8; 32],
}

impl Settings {
    pub fn new(pool: PgPool, master: [u8; 32]) -> Self {
        Self { pool, master }
    }

    /// Lit une valeur non secrète en clair.
    pub async fn get_text(&self, key: &str) -> Result<Option<String>, AppError> {
        let v: Option<Option<String>> =
            sqlx::query_scalar("SELECT value FROM app_settings WHERE key = $1")
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        Ok(v.flatten())
    }

    /// Écrit (ou efface si `None`) une valeur non secrète en clair.
    pub async fn set_text(&self, key: &str, value: Option<&str>) -> Result<(), AppError> {
        sqlx::query(
            "INSERT INTO app_settings (key, value, value_enc, updated_at) \
             VALUES ($1, $2, NULL, now()) \
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, value_enc = NULL, updated_at = now()",
        )
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Lit un booléen (`"true"`), avec valeur par défaut si absent.
    pub async fn get_bool(&self, key: &str, default: bool) -> Result<bool, AppError> {
        Ok(self
            .get_text(key)
            .await?
            .map(|v| v == "true")
            .unwrap_or(default))
    }

    /// Écrit un booléen.
    pub async fn set_bool(&self, key: &str, value: bool) -> Result<(), AppError> {
        self.set_text(key, Some(if value { "true" } else { "false" }))
            .await
    }

    /// Indique si un secret est défini (sans le déchiffrer).
    pub async fn is_secret_set(&self, key: &str) -> Result<bool, AppError> {
        let present: Option<bool> =
            sqlx::query_scalar("SELECT value_enc IS NOT NULL FROM app_settings WHERE key = $1")
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        Ok(present.unwrap_or(false))
    }

    /// Déchiffre et renvoie un secret, s'il est défini.
    pub async fn get_secret(&self, key: &str) -> Result<Option<String>, AppError> {
        let blob: Option<Option<Vec<u8>>> =
            sqlx::query_scalar("SELECT value_enc FROM app_settings WHERE key = $1")
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        let Some(Some(blob)) = blob else {
            return Ok(None);
        };
        let bytes = storage::decrypt_value(&self.master, &blob)
            .map_err(|e| AppError::Internal(format!("déchiffrement du réglage {key} : {e}")))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| AppError::Internal(format!("réglage {key} : UTF-8 invalide")))?;
        Ok(Some(text))
    }

    /// Définit (ou efface si `None`/vide) un secret chiffré au repos.
    pub async fn set_secret(&self, key: &str, value: Option<&str>) -> Result<(), AppError> {
        let enc: Option<Vec<u8>> =
            match value.map(str::trim).filter(|v| !v.is_empty()) {
                Some(v) => Some(storage::encrypt_value(&self.master, v.as_bytes()).map_err(
                    |e| AppError::Internal(format!("chiffrement du réglage {key} : {e}")),
                )?),
                None => None,
            };
        sqlx::query(
            "INSERT INTO app_settings (key, value, value_enc, updated_at) \
             VALUES ($1, NULL, $2, now()) \
             ON CONFLICT (key) DO UPDATE SET value = NULL, value_enc = EXCLUDED.value_enc, updated_at = now()",
        )
        .bind(key)
        .bind(enc)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Résout un secret : réglage en base, sinon repli sur une variable
    /// d'environnement (compatibilité avec la configuration historique).
    pub async fn secret_or_env(&self, key: &str, env: &str) -> Result<Option<String>, AppError> {
        if let Some(v) = self.get_secret(key).await? {
            if !v.trim().is_empty() {
                return Ok(Some(v));
            }
        }
        Ok(std::env::var(env).ok().filter(|v| !v.trim().is_empty()))
    }

    /// Résout une valeur texte : réglage en base, sinon variable d'environnement.
    pub async fn text_or_env(&self, key: &str, env: &str) -> Result<Option<String>, AppError> {
        if let Some(v) = self.get_text(key).await? {
            if !v.trim().is_empty() {
                return Ok(Some(v));
            }
        }
        Ok(std::env::var(env).ok().filter(|v| !v.trim().is_empty()))
    }
}

const MIN_PASSWORD: usize = 8;

/// Valide une politique minimale de mot de passe.
pub fn validate_password(password: &str) -> Result<(), AppError> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(AppError::RejectedWith(
            "password_too_short",
            format!("a password has at least {MIN_PASSWORD} characters"),
            json!({ "min": MIN_PASSWORD }),
        ));
    }
    Ok(())
}

/// Validation sommaire d'une adresse e-mail (présence d'un `@` entouré de texte).
pub fn validate_email(email: &str) -> Result<(), AppError> {
    let e = email.trim();
    let parts: Vec<&str> = e.split('@').collect();
    if parts.len() == 2 && !parts[0].is_empty() && parts[1].contains('.') {
        Ok(())
    } else {
        Err(AppError::rejected("email_invalid", "invalid email address"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_policy() {
        assert!(validate_password("1234567").is_err());
        assert!(validate_password("12345678").is_ok());
        assert!(validate_password("corse-horse-battery").is_ok());
    }

    #[test]
    fn email_policy() {
        assert!(validate_email("a@b.com").is_ok());
        assert!(validate_email("lecteur@domaine.fr").is_ok());
        assert!(validate_email("pasdemail").is_err());
        assert!(validate_email("@b.com").is_err());
        assert!(validate_email("a@bcom").is_err());
    }
}
