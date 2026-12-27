use crate::config::Config;
use anyhow::{anyhow, Result};
use lettre::{
	message::{header::ContentType, Mailbox, MultiPart, SinglePart},
	transport::smtp::authentication::Credentials,
	AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use secrecy::ExposeSecret;
use std::time::Duration;

#[derive(Clone)]
pub struct Mailer {
	transport: AsyncSmtpTransport<Tokio1Executor>,
	from: String,
}

impl Mailer {
	pub fn from_config(config: &Config) -> Option<Self> {
		if config.smtp_host.is_empty() || config.smtp_user.is_empty() || config.smtp_pass.expose_secret().is_empty() {
			return None;
		}
		let creds = Credentials::new(config.smtp_user.clone(), config.smtp_pass.expose_secret().to_string());
		let builder = if config.smtp_secure {
			AsyncSmtpTransport::<Tokio1Executor>::relay(&config.smtp_host)
		} else {
			AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&config.smtp_host)
		};

		match builder {
			Ok(b) => {
				let transport = b
					.port(config.smtp_port)
					.credentials(creds)
					.timeout(Some(Duration::from_secs(15)))
					.build();
				Some(Self {
					transport,
					from: config.smtp_from.clone(),
				})
			}
			Err(err) => {
				tracing::warn!(error = %err, "Failed to configure SMTP transport");
				None
			}
		}
	}

	pub async fn send_mail(&self, to: &str, subject: &str, html: &str, text: &str) -> Result<()> {
		let from_mailbox: Mailbox = format!("Modifold <{}>", self.from).parse()?;
		let to_mailbox: Mailbox = to.parse()?;
		let email = Message::builder()
			.from(from_mailbox)
			.to(to_mailbox)
			.subject(subject)
			.multipart(
				MultiPart::alternative()
					.singlepart(
						SinglePart::builder()
							.header(ContentType::TEXT_PLAIN)
							.body(text.to_string()),
					)
					.singlepart(
						SinglePart::builder()
							.header(ContentType::TEXT_HTML)
							.body(html.to_string()),
					),
			)?;

		self.transport
			.send(email)
			.await
			.map_err(|e| anyhow!("SMTP send failed: {e}"))?;
		Ok(())
	}
}