//! Sends emails (invitations).
//!
//! The SMTP settings come from the settings of the application: they can change
//! while the server runs, and the password is encrypted. Emails hold private
//! links: they must never reach the log.

use anyhow::{Context, Result};
use lettre::message::Mailbox;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::settings::{self, Settings};

pub struct Mailer {
    host: String,
    port: u16,
    username: Option<String>,
    password: Option<String>,
    from: String,
}

impl Mailer {
    /// From the settings, read again for each email. Nothing without a host.
    pub async fn resolve(s: &Settings) -> Result<Option<Self>, crate::error::AppError> {
        let host = s.get_text(settings::SMTP_HOST).await?;
        let Some(host) = host.filter(|h| !h.trim().is_empty()) else {
            return Ok(None);
        };
        let from = s.get_text(settings::SMTP_FROM).await?;
        let port = s.get_text(settings::SMTP_PORT).await?;
        Ok(Some(Self {
            host,
            port: port.and_then(|p| p.trim().parse().ok()).unwrap_or(587),
            username: s.get_text(settings::SMTP_USERNAME).await?,
            password: s.get_secret(settings::SMTP_PASSWORD).await?,
            from: from.unwrap_or_else(|| "rayonne@localhost".to_string()),
        }))
    }

    /// Sends an email in plain text.
    pub async fn send(&self, to: &str, subject: &str, body: &str) -> Result<()> {
        let from: Mailbox = self.from.parse().context("invalid sender address")?;
        let to: Mailbox = to.parse().context("invalid recipient address")?;
        let message = Message::builder()
            .from(from)
            .to(to)
            .subject(subject)
            .body(body.to_string())
            .context("writing the message")?;

        let mut builder = AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&self.host)
            .context("SMTP client")?
            .port(self.port);
        if let (Some(u), Some(p)) = (&self.username, &self.password) {
            builder = builder.credentials(Credentials::new(u.clone(), p.clone()));
        }
        builder
            .build()
            .send(message)
            .await
            .context("sending over SMTP")?;
        Ok(())
    }
}
