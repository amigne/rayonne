//! Settings kept in the database, which the global administrator changes without a
//! restart.
//!
//! Values that are not secret are stored as they are (column `value`). Secrets, such as
//! API keys, are encrypted with the master key (column `value_enc`, AES-256-GCM), and
//! never sent back.
//!
//! Each call reads the database: there are few settings, rarely read, and a change
//! applies to all requests at once.
// Some of these are only used by the AI settings (#12).
#![allow(dead_code)]

use sqlx::PgPool;

use serde_json::json;

use crate::error::AppError;
use crate::storage;

// Names of the settings.
/// Address of a local embeddings server. Has no screen: set in the environment.
pub const EMBEDDINGS_URL: &str = "embeddings_url";
pub const VOYAGE_API_KEY: &str = "voyage_api_key";
pub const VOYAGE_MODEL: &str = "voyage_model";
/// What the model costs, as JSON.
pub const AI_PRICE: &str = "ai_price";
/// What it may use each month, as JSON.
pub const AI_LIMITS: &str = "ai_limits";

/// Whether AI assistants can use the server: "true" (default) or "false".
pub const MCP: &str = "mcp";
/// Whether people can connect them by signing in: "true" (default) or "false".
pub const MCP_SIGN_IN: &str = "mcp_sign_in";

/// Whether Open Library can be asked: "true" (default) or "false".
pub const OPEN_LIBRARY: &str = "open_library";
/// The national libraries of France, Germany and Spain.
pub const BNF: &str = "bnf";
pub const DNB: &str = "dnb";
pub const BNE: &str = "bne";
/// The German union catalogue of periodicals, for newspapers and magazines.
pub const ZDB: &str = "zdb";
/// Whether Wikidata can be asked how often they come out.
pub const WIKIDATA: &str = "wikidata";
pub const WIKIDATA_URL: &str = "wikidata_url";
pub const OPEN_LIBRARY_URL: &str = "open_library_url";
pub const GOOGLE_BOOKS_KEY: &str = "google_books_key";
pub const GOOGLE_BOOKS_URL: &str = "google_books_url";
/// Whether the Grand Comics Database can be asked: "true" (default) or "false".
pub const GRAND_COMICS: &str = "grand_comics";
pub const GRAND_COMICS_TOKEN: &str = "grand_comics_token";
pub const GRAND_COMICS_URL: &str = "grand_comics_url";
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
// Emails (invitations). Without a host, none is sent.
pub const SMTP_HOST: &str = "smtp_host";
pub const SMTP_PORT: &str = "smtp_port";
pub const SMTP_USERNAME: &str = "smtp_username";
pub const SMTP_PASSWORD: &str = "smtp_password";
pub const SMTP_FROM: &str = "smtp_from";
// Open registration (#33). Mode: "locked" (default) or "open". The captcha is optional
// and is that of Cloudflare Turnstile.
pub const REGISTRATION_MODE: &str = "registration_mode";
pub const CAPTCHA_ENABLED: &str = "captcha_enabled";
pub const CAPTCHA_SECRET: &str = "captcha_secret";
pub const CAPTCHA_SITE_KEY: &str = "captcha_site_key";
pub const CAPTCHA_VERIFY_URL: &str = "captcha_verify_url";

/// Access to the settings.
#[derive(Clone)]
pub struct Settings {
    pool: PgPool,
    master: [u8; 32],
}

impl Settings {
    pub fn new(pool: PgPool, master: [u8; 32]) -> Self {
        Self { pool, master }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn master_key(&self) -> &[u8; 32] {
        &self.master
    }

    /// Reads a value that is not secret.
    pub async fn get_text(&self, key: &str) -> Result<Option<String>, AppError> {
        let v: Option<Option<String>> =
            sqlx::query_scalar("SELECT value FROM app_settings WHERE key = $1")
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        Ok(v.flatten())
    }

    /// Writes a value that is not secret, or removes it with `None`.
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

    /// Reads a boolean (`"true"`), or gives the default value.
    pub async fn get_bool(&self, key: &str, default: bool) -> Result<bool, AppError> {
        Ok(self
            .get_text(key)
            .await?
            .map(|v| v == "true")
            .unwrap_or(default))
    }

    /// Writes a boolean.
    pub async fn set_bool(&self, key: &str, value: bool) -> Result<(), AppError> {
        self.set_text(key, Some(if value { "true" } else { "false" }))
            .await
    }

    /// Whether a secret is set, without decrypting it.
    pub async fn is_secret_set(&self, key: &str) -> Result<bool, AppError> {
        let present: Option<bool> =
            sqlx::query_scalar("SELECT value_enc IS NOT NULL FROM app_settings WHERE key = $1")
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        Ok(present.unwrap_or(false))
    }

    /// Decrypts a secret, if it is set.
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
            .map_err(|e| AppError::Internal(format!("decrypting the setting {key}: {e}")))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| AppError::Internal(format!("setting {key}: not UTF-8")))?;
        Ok(Some(text))
    }

    /// Encrypts and writes a secret, or removes it with `None` or an empty value.
    pub async fn set_secret(&self, key: &str, value: Option<&str>) -> Result<(), AppError> {
        let enc: Option<Vec<u8>> =
            match value.map(str::trim).filter(|v| !v.is_empty()) {
                Some(v) => Some(storage::encrypt_value(&self.master, v.as_bytes()).map_err(
                    |e| AppError::Internal(format!("encrypting the setting {key}: {e}")),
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

    pub async fn remove(&self, key: &str) -> sqlx::Result<()> {
        sqlx::query("DELETE FROM app_settings WHERE key = $1")
            .bind(key)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Reads a secret from the database, or else from an environment variable.
    pub async fn secret_or_env(&self, key: &str, env: &str) -> Result<Option<String>, AppError> {
        if let Some(v) = self.get_secret(key).await? {
            if !v.trim().is_empty() {
                return Ok(Some(v));
            }
        }
        Ok(std::env::var(env).ok().filter(|v| !v.trim().is_empty()))
    }

    /// Reads a text from the database, or else from an environment variable.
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

/// Checks the least that a password needs.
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

/// The longest address that mail servers accept.
pub const MAX_EMAIL_BYTES: usize = 254;

/// Reads an address without the spaces that come with it when it is copied.
pub fn trimmed<'de, D: serde::Deserializer<'de>>(from: D) -> Result<String, D::Error> {
    let text: String = serde::Deserialize::deserialize(from)?;
    Ok(text.trim().to_string())
}

/// Checks roughly that an email address is one: text on both sides of an `@`.
pub fn validate_email(email: &str) -> Result<(), AppError> {
    let e = email.trim();
    let parts: Vec<&str> = e.split('@').collect();
    let is_short = email.len() <= MAX_EMAIL_BYTES && !email.contains('\0');
    if is_short && parts.len() == 2 && !parts[0].is_empty() && parts[1].contains('.') {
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
        assert!(validate_email(&format!("{}@b.com", "a".repeat(300))).is_err());
    }
}
