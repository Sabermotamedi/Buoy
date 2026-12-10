//! Domain HTTP checks. Redirects are followed manually (max 5 hops) like the C# version.
//!
//! Sites served by this server (`DomainTarget::local`) often cannot be reached through their public
//! address from the server itself (hairpin NAT: the provider drops traffic from the server to its own
//! public IP). When the public address cannot be connected to, such a site is checked again against this
//! server directly (loopback, then the container's default gateway = the Docker host), with the same
//! host name, TLS certificate check and `Host` header. The result says "(via this server)". Hosts that
//! needed it are remembered, so later checks go there first.

use crate::config::{DomainTarget, HealthCheckOptions};
use chrono::{DateTime, Utc};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const VIA_LOCAL: &str = " (via this server)";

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
    /// Addresses of this server, tried for local sites whose public address is unreachable.
    local_addrs: Vec<IpAddr>,
    /// Hosts that answered only via this server.
    via_local: Arc<Mutex<HashSet<String>>>,
}

/// Why a fetch failed: `connect` errors may be hairpin NAT, everything else is a real answer.
struct FetchError {
    connect: bool,
    text: String,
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
        let timeout = Duration::from_secs(opt.timeout_seconds);
        let client = Self::builder(timeout).build()?;
        let mut local_addrs = vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
        if let Some(gw) = std::fs::read_to_string("/proc/net/route")
            .ok()
            .and_then(|t| default_gateway(&t))
        {
            local_addrs.push(IpAddr::V4(gw));
        }
        Ok(Self {
            client,
            timeout,
            follow_redirects: opt.follow_redirects,
            local_addrs,
            via_local: Arc::default(),
        })
    }

    /// The connect timeout leaves time in the check's budget for the local retry.
    fn builder(timeout: Duration) -> reqwest::ClientBuilder {
        reqwest::Client::builder()
            .tls_backend_preconfigured(tls_config())
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("Buoy/", env!("CARGO_PKG_VERSION")))
            .connect_timeout((timeout / 3).clamp(Duration::from_secs(1), Duration::from_secs(5)))
    }

    pub async fn check_all(&self, domains: &[DomainTarget]) -> Vec<CheckResult> {
        futures::future::join_all(domains.iter().map(|d| self.check(d))).await
    }

    pub async fn check(&self, domain: &DomainTarget) -> CheckResult {
        let started = Instant::now();
        let deadline = started + self.timeout;
        let host = crate::discovery::host_of(&domain.url).filter(|_| domain.local);
        let remembered = host
            .as_ref()
            .is_some_and(|h| self.via_local.lock().unwrap().contains(h));

        let mut outcome = None;
        if let (true, Some(h)) = (remembered, &host) {
            outcome = self.fetch_local(&domain.url, h, deadline).await;
            if outcome.is_none() {
                self.via_local.lock().unwrap().remove(h);
            }
        }
        let outcome = match outcome {
            Some(o) => o,
            None => {
                let start = Instant::now();
                let public = self.fetch_until(&self.client, &domain.url, deadline).await;
                match (public, &host) {
                    (Err(e), Some(h)) if e.connect => {
                        match self.fetch_local(&domain.url, h, deadline).await {
                            Some(o) => {
                                self.via_local.lock().unwrap().insert(h.clone());
                                o
                            }
                            None => (Err(e.text), start.elapsed()),
                        }
                    }
                    (r, _) => (r.map_err(|e| e.text), start.elapsed()),
                }
            }
        };
        let (result, took) = outcome;

        let (healthy, detail) = match result {
            Ok((code, reason)) => (code == domain.expected_status, format!("{code} {reason}")),
            Err(e) => (false, e),
        };

        CheckResult {
            url: domain.url.clone(),
            container: domain.container.clone(),
            healthy,
            detail,
            elapsed_ms: took.as_millis() as u64,
            checked_at: Utc::now(),
        }
    }

    /// Fetch through this server's own addresses. `None` if none of them could be connected to.
    async fn fetch_local(
        &self,
        url: &str,
        host: &str,
        deadline: Instant,
    ) -> Option<(Result<(u16, String), String>, Duration)> {
        for ip in &self.local_addrs {
            // The port is taken from the URL; only the address is overridden.
            let Ok(client) = Self::builder(self.timeout)
                .resolve(host, SocketAddr::new(*ip, 0))
                .build()
            else {
                continue;
            };
            let start = Instant::now();
            match self.fetch_until(&client, url, deadline).await {
                Err(e) if e.connect => continue,
                r => {
                    return Some((
                        r.map(|(c, reason)| (c, reason + VIA_LOCAL))
                            .map_err(|e| e.text + VIA_LOCAL),
                        start.elapsed(),
                    ));
                }
            }
        }
        None
    }

    async fn fetch_until(
        &self,
        client: &reqwest::Client,
        url: &str,
        deadline: Instant,
    ) -> Result<(u16, String), FetchError> {
        let left = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left, self.fetch(client, url)).await {
            Ok(r) => r,
            Err(_) => Err(FetchError {
                connect: false,
                text: format!("Timeout after {}s", self.timeout.as_secs()),
            }),
        }
    }

    async fn fetch(
        &self,
        client: &reqwest::Client,
        url: &str,
    ) -> Result<(u16, String), FetchError> {
        let mut target = reqwest::Url::parse(url).map_err(|e| FetchError {
            connect: false,
            text: format!("Invalid URL: {e}"),
        })?;
        let mut hops = 0;
        loop {
            let response = client.get(target.clone()).send().await.map_err(|e| {
                let text = error_text(&e);
                FetchError {
                    // Not DNS failures: a name that does not resolve is a real problem.
                    connect: e.is_connect()
                        && !text.contains("dns error")
                        && !text.contains("lookup"),
                    text,
                }
            })?;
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

/// Default gateway from `/proc/net/route` (inside a bridge-network container: the Docker host).
/// The kernel prints the network-order address as a native u32, e.g. `010011AC` = 172.17.0.1.
fn default_gateway(route: &str) -> Option<Ipv4Addr> {
    route.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() > 2 && f[1] == "00000000" {
            let gw = u32::from_str_radix(f[2], 16).ok()?;
            (gw != 0).then(|| Ipv4Addr::from(gw.to_ne_bytes()))
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_from_proc_route() {
        let route = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\n\
                     eth0\t000011AC\t00000000\t0001\t0\t0\t0\t0000FFFF\n\
                     eth0\t00000000\t010011AC\t0003\t0\t0\t0\t00000000\n";
        assert_eq!(default_gateway(route), Some(Ipv4Addr::new(172, 17, 0, 1)));
        assert_eq!(default_gateway("Iface\tDestination\tGateway\n"), None);
    }
}
