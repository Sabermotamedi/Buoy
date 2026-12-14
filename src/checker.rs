//! Domain HTTP checks. Redirects are followed manually (max 5 hops) like the C# version.
//!
//! Sites served by this server (`DomainTarget::local`) often cannot be reached through their public
//! address from the server itself (hairpin NAT: the provider drops traffic from the server to its own
//! public IP). When the public address cannot be connected to, such a site is checked again against this
//! server directly (loopback, then the container's default gateway = the Docker host), with the same
//! host name, TLS certificate check and `Host` header. The result says "(via this server)". Hosts that
//! needed it are remembered, so later checks go there first.
//!
//! Sites found by discovery are checked at `/`. An API often has no page there and answers 404, so
//! for these sites a 404 at `/` is followed by a request to `HealthCheck.DiscoveredHealthPath`
//! (default `/health`); a 200 there counts as up. A 404 alone stays down: a proxy answers 404 too
//! when the container behind a site is gone.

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
    /// Second path for discovered sites whose `/` answers 404. Empty = off.
    health_path: String,
}

/// Status code + reason, or the error text, and how long it took.
type Outcome = (Result<(u16, String), String>, Duration);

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
            health_path: opt.discovered_health_path.trim().to_string(),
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
        let deadline = Instant::now() + self.timeout;
        let host = crate::discovery::host_of(&domain.url).filter(|_| domain.local);

        let (mut result, mut took) = self.route(&domain.url, host.as_ref(), deadline).await;
        if let (Ok((404, _)), Some(health_url)) = (&result, self.health_url(domain)) {
            let (second, more) = self.route(&health_url, host.as_ref(), deadline).await;
            took += more;
            if let Ok((200, reason)) = second {
                // "OK (via this server)" -> "OK at /health (/ is 404) (via this server)"
                let (reason, via) = match reason.strip_suffix(VIA_LOCAL) {
                    Some(r) => (r.to_string(), VIA_LOCAL),
                    None => (reason, ""),
                };
                let text = format!("{reason} at {} (/ is 404){via}", self.health_path);
                result = Ok((200, text));
            }
        }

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

    /// The second URL to try for a discovered site checked at `/`. None when it does not apply.
    fn health_url(&self, domain: &DomainTarget) -> Option<String> {
        if !domain.discovered || self.health_path.is_empty() {
            return None;
        }
        let url = reqwest::Url::parse(&domain.url).ok()?;
        if url.path() != "/" || url.query().is_some() {
            return None;
        }
        url.join(&self.health_path).ok().map(String::from)
    }

    /// One request: via this server for hosts that needed it before, else the public address, with
    /// this server as the retry when the public address cannot be connected to (local sites only).
    async fn route(&self, url: &str, host: Option<&String>, deadline: Instant) -> Outcome {
        let remembered = host.is_some_and(|h| self.via_local.lock().unwrap().contains(h));
        if let (true, Some(h)) = (remembered, host) {
            match self.fetch_local(url, h, deadline).await {
                Some(o) => return o,
                None => {
                    self.via_local.lock().unwrap().remove(h);
                }
            }
        }
        let start = Instant::now();
        let public = self.fetch_until(&self.client, url, deadline).await;
        match (public, host) {
            (Err(e), Some(h)) if e.connect => match self.fetch_local(url, h, deadline).await {
                Some(o) => {
                    self.via_local.lock().unwrap().insert(h.clone());
                    o
                }
                None => (Err(e.text), start.elapsed()),
            },
            (r, _) => (r.map_err(|e| e.text), start.elapsed()),
        }
    }

    /// Fetch through this server's own addresses. `None` if none of them could be connected to.
    async fn fetch_local(&self, url: &str, host: &str, deadline: Instant) -> Option<Outcome> {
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

    /// A local HTTP server that answers with `status(path)` and records the paths asked for.
    fn serve(status: fn(&str) -> u16) -> (String, Arc<Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(vec![]));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut request = vec![];
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(n) if n > 0 => request.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                let text = String::from_utf8_lossy(&request).to_string();
                let path = text.split_whitespace().nth(1).unwrap_or("").to_string();
                let code = status(&path);
                log.lock().unwrap().push(path);
                let reason = match code {
                    200 => "OK",
                    404 => "Not Found",
                    _ => "Internal Server Error",
                };
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .as_bytes(),
                );
            }
        });
        (base, seen)
    }

    fn target(url: &str, discovered: bool) -> DomainTarget {
        DomainTarget {
            url: url.into(),
            discovered,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn discovered_site_with_404_root_is_up_when_health_answers() {
        let checker = Checker::new(&HealthCheckOptions::default()).unwrap();

        // An API: nothing at /, 200 at /health.
        let (base, seen) = serve(|p| if p == "/health" { 200 } else { 404 });
        let r = checker.check(&target(&base, true)).await;
        assert!(r.healthy);
        assert_eq!(r.detail, "200 OK at /health (/ is 404)");
        assert_eq!(r.url, base, "the site keeps its URL in the report");
        assert_eq!(*seen.lock().unwrap(), ["/", "/health"]);

        // The same site written in the config is checked exactly as configured.
        seen.lock().unwrap().clear();
        let r = checker.check(&target(&base, false)).await;
        assert!(!r.healthy);
        assert_eq!(r.detail, "404 Not Found");
        assert_eq!(*seen.lock().unwrap(), ["/"]);

        // Turned off with an empty path.
        seen.lock().unwrap().clear();
        let off = Checker::new(&HealthCheckOptions {
            discovered_health_path: String::new(),
            ..Default::default()
        })
        .unwrap();
        assert!(!off.check(&target(&base, true)).await.healthy);
        assert_eq!(*seen.lock().unwrap(), ["/"]);
    }

    #[tokio::test]
    async fn health_path_is_tried_only_after_a_404() {
        let checker = Checker::new(&HealthCheckOptions::default()).unwrap();

        // / works: no second request.
        let (base, seen) = serve(|_| 200);
        let r = checker.check(&target(&base, true)).await;
        assert!(r.healthy);
        assert_eq!(r.detail, "200 OK");
        assert_eq!(*seen.lock().unwrap(), ["/"]);

        // 404 everywhere (e.g. the proxy answers for a site whose container is gone): down.
        let (base, seen) = serve(|_| 404);
        let r = checker.check(&target(&base, true)).await;
        assert!(!r.healthy);
        assert_eq!(r.detail, "404 Not Found");
        assert_eq!(*seen.lock().unwrap(), ["/", "/health"]);

        // A server error is a real answer: down, and /health is not asked.
        let (base, seen) = serve(|p| if p == "/health" { 200 } else { 500 });
        let r = checker.check(&target(&base, true)).await;
        assert!(!r.healthy);
        assert_eq!(r.detail, "500 Internal Server Error");
        assert_eq!(*seen.lock().unwrap(), ["/"]);
    }
}
