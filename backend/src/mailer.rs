//! Sends emails, for invitations.
//!
//! The SMTP server comes from the settings of the application, which can change at any
//! time. **Without a host**, emails are logged instead of sent, which helps in
//! development and in CI.

use anyhow::{Context, Result};
use lettre::message::Mailbox;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::settings::{self, Settings};

/// The SMTP server, or the log.
pub enum Mailer {
    /// There is no host: emails are logged.
    Log { from: String },
    Smtp {
        host: String,
        port: u16,
        username: Option<String>,
        password: Option<String>,
        from: String,
    },
}

impl Mailer {
    /// From the settings, read again for each email.
    pub async fn resolve(s: &Settings) -> Result<Self, crate::error::AppError> {
        let from = s
            .get_text(settings::SMTP_FROM)
            .await?
            .unwrap_or_else(|| "rayonne@localhost".to_string());
        let host = s.get_text(settings::SMTP_HOST).await?;
        match host.filter(|h| !h.trim().is_empty()) {
            None => Ok(Mailer::Log { from }),
            Some(host) => {
                let port = s
                    .get_text(settings::SMTP_PORT)
                    .await?
                    .and_then(|p| p.trim().parse().ok())
                    .unwrap_or(587);
                Ok(Mailer::Smtp {
                    host,
                    port,
                    username: s.get_text(settings::SMTP_USERNAME).await?,
                    password: s.get_secret(settings::SMTP_PASSWORD).await?,
                    from,
                })
            }
        }
    }

    /// Sends an email in plain text, or logs it.
    pub async fn send(&self, to: &str, subject: &str, body: &str) -> Result<()> {
        match self {
            Mailer::Log { from } => {
                tracing::info!(
                    %from, %to, %subject,
                    "there is no SMTP server: this email is logged and not sent\n{body}"
                );
                Ok(())
            }
            Mailer::Smtp {
                host,
                port,
                username,
                password,
                from,
            } => {
                let from_mbox: Mailbox = from.parse().context("invalid sender address")?;
                let to_mbox: Mailbox = to.parse().context("invalid recipient address")?;
                let message = Message::builder()
                    .from(from_mbox)
                    .to(to_mbox)
                    .subject(subject)
                    .body(body.to_string())
                    .context("writing the message")?;

                let mut builder = AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host)
                    .context("SMTP client")?
                    .port(*port);
                if let (Some(u), Some(p)) = (username, password) {
                    builder = builder.credentials(Credentials::new(u.clone(), p.clone()));
                }
                let transport = builder.build();
                transport.send(message).await.context("sending over SMTP")?;
                Ok(())
            }
        }
    }
}
