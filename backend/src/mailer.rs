//! Sends emails (invitations).
//!
//! The SMTP settings come from the settings of the application: they can change
//! while the server runs, and the password is encrypted. Emails hold private
//! links: they must never reach the log.

use anyhow::{Context, Result};
use lettre::message::header::ContentType;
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

    /// Sends an email with a private link, and tells whether it left. The link still works
    /// otherwise, and can be passed on.
    pub async fn try_send(&self, to: &str, subject: &str, body: &str) -> bool {
        match self.send(to, subject, body).await {
            Ok(()) => true,
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "an email could not be sent");
                false
            }
        }
    }

    /// Sends an email in plain text.
    async fn send(&self, to: &str, subject: &str, body: &str) -> Result<()> {
        let message = self.message(to, subject, body)?;
        // On this port, the connection is encrypted from the start.
        let client = match self.port {
            465 => AsyncSmtpTransport::<Tokio1Executor>::relay(&self.host),
            _ => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&self.host),
        };
        let mut builder = client.context("SMTP client")?.port(self.port);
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

    fn message(&self, to: &str, subject: &str, body: &str) -> Result<Message> {
        let from: Mailbox = self.from.parse().context("invalid sender address")?;
        let to: Mailbox = to.parse().context("invalid recipient address")?;
        Message::builder()
            .from(from)
            .to(to)
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(body.to_string())
            .context("writing the message")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_email_tells_its_characters_and_a_failure_is_not_an_error() {
        let mailer = Mailer {
            host: "localhost".to_string(),
            port: 465,
            username: None,
            password: None,
            from: "rayonne@example.org".to_string(),
        };
        let message = mailer.message("ada@example.org", "É", "Invité·e").unwrap();
        let sent = String::from_utf8(message.formatted()).unwrap();
        assert!(
            sent.contains("Content-Type: text/plain; charset=utf-8"),
            "{sent}"
        );
        assert!(!mailer.try_send("not an address", "É", "x").await);
    }
}
