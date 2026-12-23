//! Envoi d'e-mails (invitations).
//!
//! La configuration SMTP vient des réglages applicatifs (modifiables à chaud,
//! mot de passe chiffré au repos). **Sans hôte configuré**, le courriel est
//! journalisé au lieu d'être envoyé — repli pratique en développement et en CI,
//! où aucun serveur SMTP n'est disponible.

use anyhow::{Context, Result};
use lettre::message::Mailbox;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::settings::{self, Settings};

/// Configuration SMTP résolue, ou repli journalisé.
pub enum Mailer {
    /// Aucun hôte configuré : les courriels sont journalisés (dev/CI).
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
    /// Construit le mailer à partir des réglages (relu à chaque envoi).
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

    /// Envoie (ou journalise) un courriel en texte brut.
    pub async fn send(&self, to: &str, subject: &str, body: &str) -> Result<()> {
        match self {
            Mailer::Log { from } => {
                tracing::info!(
                    %from, %to, %subject,
                    "SMTP non configuré : courriel journalisé (non envoyé)\n{body}"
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
                let from_mbox: Mailbox = from.parse().context("adresse SMTP_FROM invalide")?;
                let to_mbox: Mailbox = to.parse().context("adresse destinataire invalide")?;
                let message = Message::builder()
                    .from(from_mbox)
                    .to(to_mbox)
                    .subject(subject)
                    .body(body.to_string())
                    .context("construction du message")?;

                let mut builder = AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host)
                    .context("initialisation SMTP")?
                    .port(*port);
                if let (Some(u), Some(p)) = (username, password) {
                    builder = builder.credentials(Credentials::new(u.clone(), p.clone()));
                }
                let transport = builder.build();
                transport.send(message).await.context("envoi SMTP")?;
                Ok(())
            }
        }
    }
}
