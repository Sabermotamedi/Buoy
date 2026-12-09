//! SMTP sender (STARTTLS on 587 like Amazon SES), TLS via rustls + bundled roots.

use crate::config::EmailOptions;
use anyhow::{Context, Result};
use lettre::message::{Mailbox, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{CertificateStore, Tls, TlsParametersBuilder};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

pub struct EmailSender {
    opt: EmailOptions,
}

impl EmailSender {
    pub fn new(opt: EmailOptions) -> Self {
        Self { opt }
    }

    pub async fn send(&self, recipients: &[String], subject: &str, html: &str) -> Result<()> {
        let from: Mailbox = format!("{} <{}>", self.opt.from_name, self.opt.from_email)
            .parse()
            .with_context(|| format!("invalid sender '{}'", self.opt.from_email))?;

        let mut builder = Message::builder().from(from).subject(subject);
        for r in recipients {
            builder = builder.to(r
                .parse()
                .with_context(|| format!("invalid recipient '{r}'"))?);
        }
        let message = builder
            .header(ContentType::TEXT_HTML)
            .body(html.to_string())?;

        let tls = TlsParametersBuilder::new(self.opt.host.clone())
            .certificate_store(CertificateStore::WebpkiRoots)
            .build_rustls()?;
        let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&self.opt.host)
            .port(self.opt.port)
            .tls(if self.opt.enable_ssl {
                Tls::Required(tls)
            } else {
                Tls::None
            })
            .credentials(Credentials::new(
                self.opt.user_name.clone(),
                self.opt.password.clone(),
            ))
            .timeout(Some(std::time::Duration::from_secs(30)))
            .build();

        transport.send(message).await.context("SMTP send failed")?;
        tracing::info!("Alert email sent to {}", recipients.join(", "));
        Ok(())
    }
}
