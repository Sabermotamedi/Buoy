//! Domain HTTP checks. Redirects are followed manually (max 5 hops) like the C# version.

use crate::config::{DomainTarget, HealthCheckOptions};
use chrono::{DateTime, Utc};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct CheckResult {
    pub url: String,
    pub container: String,
    pub healthy: bool,
    pub detail: String,
    pub elapsed_ms: u64,
    pub checked_at: DateTime<Utc>,
}

#[derive(Clone)]
pub struct Checker {
    client: reqwest::Client,
    timeout: Duration,
    follow_redirects: bool,
}

/// rustls client config with the bundled Mozilla roots: no CA files needed in the image.
pub fn tls_config() -> rustls::ClientConfig {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    #[allow(deprecated)] // ring has no post-quantum KX; fine for health checks
    rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("TLS protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth()
}

impl Checker {
    pub fn new(opt: &HealthCheckOptions) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(tls_config())
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("Buoy/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            client,
            timeout: Duration::from_secs(opt.timeout_seconds),
            follow_redirects: opt.follow_redirects,
        })
    }

    pub async fn check_all(&self, domains: &[DomainTarget]) -> Vec<CheckResult> {
        futures::future::join_all(domains.iter().map(|d| self.check(d))).await
    }

    pub async fn check(&self, domain: &DomainTarget) -> CheckResult {
        let started = Instant::now();
        let outcome = tokio::time::timeout(self.timeout, self.fetch(&domain.url)).await;
        let elapsed_ms = started.elapsed().as_millis() as u64;

        let (healthy, detail) = match outcome {
            Ok(Ok((code, reason))) => (code == domain.expected_status, format!("{code} {reason}")),
            Ok(Err(e)) => (false, e),
            Err(_) => (false, format!("Timeout after {}s", self.timeout.as_secs())),
        };

        CheckResult {
            url: domain.url.clone(),
            container: domain.container.clone(),
            healthy,
            detail,
            elapsed_ms,
            checked_at: Utc::now(),
        }
    }

    async fn fetch(&self, url: &str) -> Result<(u16, String), String> {
        let mut target = reqwest::Url::parse(url).map_err(|e| format!("Invalid URL: {e}"))?;
        let mut hops = 0;
        loop {
            let response = self
                .client
                .get(target.clone())
                .send()
                .await
                .map_err(|e| error_text(&e))?;
            let status = response.status();
            if self.follow_redirects
                && status.is_redirection()
                && hops < 5
                && let Some(next) = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|l| l.to_str().ok())
                    .and_then(|l| target.join(l).ok())
            {
                hops += 1;
                target = next;
                continue;
            }
            return Ok((
                status.as_u16(),
                status.canonical_reason().unwrap_or("").to_string(),
            ));
        }
    }
}

/// Innermost error message (e.g. "dns error: failed to lookup address") rather than reqwest's wrapper.
fn error_text(e: &reqwest::Error) -> String {
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        msg = s.to_string();
        source = s.source();
    }
    msg
}
