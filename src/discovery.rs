//! Auto-discovery of URLs to check, so users do not have to list every site by hand.
//!
//! Sources (all read-only):
//! - Docker: Traefik router rules (``Host(`a.com`)``), nginx-proxy `VIRTUAL_HOST` / `LETSENCRYPT_HOST`,
//!   caddy-docker-proxy `caddy` labels. The container name comes for free.
//! - nginx: `server_name` in `/etc/nginx` (nginx.conf, conf.d, sites-enabled; not sites-available).
//! - Caddy: site addresses in `/etc/caddy/Caddyfile`.
//!
//! For nginx/Caddy the container is found from `proxy_pass` / `reverse_proxy`: a container name, or a
//! localhost port that a container publishes.
//!
//! Used by `buoy discover` (print suggestions) and `Discovery.Enabled` (check them automatically).

use crate::config::{DomainTarget, Settings};
use bollard::Docker;
use bollard::query_parameters::ListContainersOptionsBuilder;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Found {
    pub url: String,
    pub container: String,
    pub source: String,
}

#[derive(Debug, Default)]
pub struct Discovery {
    pub found: Vec<Found>,
    /// What was read (or could not be read), for `buoy discover` and the logs.
    pub notes: Vec<String>,
}

#[derive(Debug, Default, Clone)]
struct ContainerInfo {
    name: String,
    labels: HashMap<String, String>,
    env: Vec<String>,
    ports: Vec<u16>,
}

/// A site found in a web server config.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Site {
    pub hosts: Vec<String>,
    pub https: bool,
    /// `proxy_pass` / `reverse_proxy` target, e.g. `http://app:8080` or `localhost:3000`.
    pub upstream: Option<String>,
}

pub async fn discover(s: &Settings) -> Discovery {
    let opt = &s.discovery;
    let root = PathBuf::from(&s.monitoring.host_root_path);
    let mut d = Discovery::default();
    let mut raw: Vec<Found> = vec![];

    // Stopped containers are included on purpose: a site whose container crashed must stay checked
    // (and alert), not silently disappear. If Docker cannot be read, the last good list is reused.
    static LAST: std::sync::Mutex<Option<Vec<ContainerInfo>>> = std::sync::Mutex::new(None);
    let containers = match containers(&s.monitoring.docker_endpoint).await {
        Ok(c) => {
            if opt.docker {
                d.notes
                    .push(format!("Docker: {} container(s) read", c.len()));
            }
            *LAST.lock().unwrap() = Some(c.clone());
            c
        }
        Err(e) => match LAST.lock().unwrap().clone() {
            Some(c) => {
                d.notes.push(format!(
                    "Docker: not available ({e}), using the last known list"
                ));
                c
            }
            None => {
                d.notes.push(format!("Docker: not available ({e})"));
                vec![]
            }
        },
    };
    if opt.docker {
        for c in &containers {
            raw.extend(from_container(c));
        }
    }

    let mut read_sites = |kind: &str, paths: &[String], parse: fn(&str) -> Vec<Site>| {
        for p in paths {
            let path = host_path(&root, Path::new(p));
            let files = config_files(&root, &path);
            if files.is_empty() {
                d.notes.push(format!("{kind}: nothing found at {p}"));
                continue;
            }
            let mut count = 0;
            for f in files {
                let Ok(text) = std::fs::read_to_string(&f) else {
                    continue;
                };
                let shown = display_path(&root, &f);
                for site in parse(&text) {
                    let container = site
                        .upstream
                        .as_deref()
                        .map(|u| container_for(u, &containers))
                        .unwrap_or_default();
                    for h in &site.hosts {
                        count += 1;
                        raw.push(Found {
                            url: format!("{}://{h}", if site.https { "https" } else { "http" }),
                            container: container.clone(),
                            source: format!("{kind} {shown}"),
                        });
                    }
                }
            }
            d.notes.push(format!("{kind}: {count} name(s) in {p}"));
        }
    };
    if opt.nginx {
        read_sites("nginx", &opt.nginx_paths, parse_nginx);
    }
    if opt.caddy {
        read_sites("caddy", &opt.caddy_paths, parse_caddyfile);
    }

    d.found = finalize(raw);
    d
}

/// Last discovery result, `data/discovered.json`. Written by the daily run, `buoy discover` and the
/// UI (`d`); read by the monitor before every check run.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Discovered {
    pub last_run_utc: Option<DateTime<Utc>>,
    pub sites: Vec<Found>,
}

pub struct DiscoveredStore {
    pub path: PathBuf,
}

impl DiscoveredStore {
    pub fn new(path: &str) -> Self {
        Self {
            path: crate::report::absolute(path),
        }
    }

    pub fn load(&self) -> Discovered {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, d: &Discovered) -> anyhow::Result<()> {
        crate::report::write_atomic(&self.path, &serde_json::to_string_pretty(d)?)
    }
}

/// What a discovery run changed.
#[derive(Debug, Default)]
pub struct RunSummary {
    pub found: Vec<Found>,
    pub added: Vec<String>,
    pub gone: Vec<String>,
    pub notes: Vec<String>,
}

impl RunSummary {
    pub fn text(&self) -> String {
        let mut t = format!("{} site(s) found", self.found.len());
        if !self.added.is_empty() {
            t += &format!(", new: {}", self.added.join(", "));
        }
        if !self.gone.is_empty() {
            t += &format!(", gone: {}", self.gone.join(", "));
        }
        if self.added.is_empty() && self.gone.is_empty() {
            t += ", no changes";
        }
        t
    }
}

/// Runs discovery and saves the result for the monitor; returns what changed.
pub async fn run_and_save(s: &Settings) -> anyhow::Result<RunSummary> {
    let store = DiscoveredStore::new(&s.discovery.discovered_path);
    let before = store.load();
    let d = discover(s).await;
    let had = |u: &str| before.sites.iter().any(|f| f.url == u);
    let has = |u: &str| d.found.iter().any(|f| f.url == u);
    let summary = RunSummary {
        added: d
            .found
            .iter()
            .filter(|f| !had(&f.url))
            .map(|f| f.url.clone())
            .collect(),
        gone: before
            .sites
            .iter()
            .filter(|f| !has(&f.url))
            .map(|f| f.url.clone())
            .collect(),
        notes: d.notes,
        found: d.found,
    };
    store.save(&Discovered {
        last_run_utc: Some(Utc::now()),
        sites: summary.found.clone(),
    })?;
    Ok(summary)
}

/// `HH:MM` (24 h).
pub fn parse_time(t: &str) -> Option<(u32, u32)> {
    let (h, m) = t.trim().split_once(':')?;
    let (h, m) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// Next daily run at `time` (in the app time zone) after `now`.
pub fn next_run(time: &str, tz: chrono_tz::Tz, now: DateTime<Utc>) -> DateTime<Utc> {
    use chrono::{Duration, TimeZone};
    let (h, m) = parse_time(time).unwrap_or((6, 0));
    let local = now.with_timezone(&tz).date_naive();
    for day in 0..3 {
        let date = local + Duration::days(day);
        if let Some(t) = date
            .and_hms_opt(h, m, 0)
            .and_then(|n| tz.from_local_datetime(&n).earliest())
        {
            let t = t.with_timezone(&Utc);
            if t > now {
                return t;
            }
        }
    }
    now + Duration::days(1)
}

/// True when discovery is on and at least one source can be read (Docker socket or a config path).
pub fn has_source(s: &Settings) -> bool {
    let opt = &s.discovery;
    if !opt.enabled {
        return false;
    }
    let root = PathBuf::from(&s.monitoring.host_root_path);
    let socket = s
        .monitoring
        .docker_endpoint
        .strip_prefix("unix://")
        .unwrap_or(&s.monitoring.docker_endpoint);
    let any = |on: bool, paths: &[String]| {
        on && paths
            .iter()
            .any(|p| host_path(&root, Path::new(p)).exists())
    };
    (opt.docker && Path::new(socket).exists())
        || any(opt.nginx, &opt.nginx_paths)
        || any(opt.caddy, &opt.caddy_paths)
}

/// Configured domains first; discovered ones are added when their host is not configured yet
/// (so a configured `https://api.x.com/health` replaces a discovered `https://api.x.com`).
pub fn merge(configured: &[DomainTarget], found: &[Found]) -> Vec<DomainTarget> {
    let hosts: HashSet<String> = configured.iter().filter_map(|d| host_of(&d.url)).collect();
    let found_hosts: HashSet<String> = found.iter().filter_map(|f| host_of(&f.url)).collect();
    // A configured URL whose host was also discovered is served by this server too.
    let mut out: Vec<DomainTarget> = configured
        .iter()
        .map(|d| DomainTarget {
            local: d.local || host_of(&d.url).is_some_and(|h| found_hosts.contains(&h)),
            ..d.clone()
        })
        .collect();
    for f in found {
        if host_of(&f.url).is_some_and(|h| !hosts.contains(&h)) {
            out.push(DomainTarget {
                url: f.url.clone(),
                container: f.container.clone(),
                discovered: true,
                local: true,
                ..Default::default()
            });
        }
    }
    out
}

pub fn host_of(url: &str) -> Option<String> {
    reqwest::Url::parse(url)
        .ok()?
        .host_str()
        .map(|h| h.to_ascii_lowercase())
}

// ───────────────────────────── Docker ─────────────────────────────

async fn containers(endpoint: &str) -> anyhow::Result<Vec<ContainerInfo>> {
    let docker = Docker::connect_with_unix(endpoint, 10, bollard::API_DEFAULT_VERSION)?
        .negotiate_version()
        .await?;
    let list = docker
        .list_containers(Some(ListContainersOptionsBuilder::new().all(true).build()))
        .await?;
    let tasks = list.into_iter().map(|c| {
        let docker = docker.clone();
        async move {
            let id = c.id.clone().unwrap_or_default();
            let env = docker
                .inspect_container(&id, None)
                .await
                .ok()
                .and_then(|i| i.config)
                .and_then(|c| c.env)
                .unwrap_or_default();
            ContainerInfo {
                name: c
                    .names
                    .as_ref()
                    .and_then(|n| n.first())
                    .map(|n| n.trim_start_matches('/').to_string())
                    .unwrap_or_else(|| id.chars().take(12).collect()),
                labels: c.labels.unwrap_or_default(),
                env,
                ports: c
                    .ports
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|p| p.public_port)
                    .collect(),
            }
        }
    });
    Ok(futures::future::join_all(tasks).await)
}

fn from_container(c: &ContainerInfo) -> Vec<Found> {
    let mut out = vec![];
    let mut push = |host: &str, https: bool, source: &str| {
        out.push(Found {
            url: format!("{}://{host}", if https { "https" } else { "http" }),
            container: c.name.clone(),
            source: format!("docker {source}"),
        });
    };

    // Traefik v2/v3: traefik.http.routers.<name>.rule = Host(`a.com`) || Host(`b.com`)
    for (key, rule) in &c.labels {
        let Some(router) = key
            .strip_prefix("traefik.http.routers.")
            .and_then(|r| r.strip_suffix(".rule"))
        else {
            continue;
        };
        let prefix = format!("traefik.http.routers.{router}.");
        let tls = c.labels.iter().any(|(k, v)| {
            k.starts_with(&format!("{prefix}tls"))
                || (k == &format!("{prefix}entrypoints") && {
                    let v = v.to_ascii_lowercase();
                    v.contains("secure") || v.contains("https") || v.contains("443")
                })
        });
        for h in traefik_hosts(rule) {
            push(&h, tls, "traefik label");
        }
    }

    // nginx-proxy / acme-companion
    let env = |name: &str| {
        c.env
            .iter()
            .find_map(|e| e.strip_prefix(&format!("{name}=")))
            .unwrap_or("")
            .to_string()
    };
    let le: Vec<String> = split_list(&env("LETSENCRYPT_HOST"))
        .iter()
        .map(|h| strip_address(h).0)
        .collect();
    for h in &le {
        push(h, true, "LETSENCRYPT_HOST");
    }
    for v in split_list(&env("VIRTUAL_HOST")) {
        let (host, https) = strip_address(&v);
        if !le.contains(&host) {
            push(&host, https.unwrap_or(false), "VIRTUAL_HOST");
        }
    }

    // caddy-docker-proxy: caddy=a.com b.com, caddy_0=...
    for (key, value) in &c.labels {
        let is_site = key == "caddy"
            || key
                .strip_prefix("caddy_")
                .is_some_and(|n| n.chars().all(|ch| ch.is_ascii_digit()));
        if is_site {
            for v in split_list(value) {
                let (host, https) = strip_address(&v);
                push(&host, https.unwrap_or(true), "caddy label");
            }
        }
    }
    out
}

/// Hosts in a Traefik rule: ``Host(`a.com`) || Host(`b.com`, `c.com`)``.
pub fn traefik_hosts(rule: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = rule;
    while let Some(i) = rest.find("Host(") {
        let before = rest[..i].chars().last();
        let after = &rest[i + 5..];
        let Some(end) = after.find(')') else { break };
        if !before.is_some_and(|c| c.is_ascii_alphanumeric()) {
            for h in after[..end].split(',') {
                let h = h.trim().trim_matches(|c| c == '`' || c == '"' || c == '\'');
                if !h.is_empty() {
                    out.push(h.to_string());
                }
            }
        }
        rest = &after[end..];
    }
    out
}

/// Container behind a proxy target: by container name, or by a published localhost port.
fn container_for(upstream: &str, containers: &[ContainerInfo]) -> String {
    let u = upstream.trim();
    let u = u.split_once("://").map(|(_, r)| r).unwrap_or(u);
    let authority = u.split('/').next().unwrap_or("");
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(':') => (h, p.parse::<u16>().ok()),
        _ => (authority, None),
    };
    let host = host
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    if let Some(c) = containers
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(&host))
    {
        return c.name.clone();
    }
    let local = matches!(
        host.as_str(),
        "localhost" | "127.0.0.1" | "0.0.0.0" | "::1" | "host.docker.internal" | "172.17.0.1"
    );
    if let (true, Some(port)) = (local, port)
        && let Some(c) = containers.iter().find(|c| c.ports.contains(&port))
    {
        return c.name.clone();
    }
    String::new()
}

// ───────────────────────────── nginx ─────────────────────────────

/// `server` blocks with their `server_name`s, HTTPS (`listen 443` / `ssl`) and first `proxy_pass`.
pub fn parse_nginx(text: &str) -> Vec<Site> {
    let clean: String = text
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");

    let mut sites = vec![];
    let mut stack: Vec<String> = vec![];
    let mut server: Option<(usize, Site)> = None;
    let mut words: Vec<String> = vec![];
    let mut word = String::new();

    for ch in clean.chars() {
        match ch {
            ';' | '{' | '}' => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                match ch {
                    ';' => {
                        if let Some((_, site)) = server.as_mut() {
                            nginx_statement(site, &words);
                        }
                    }
                    '{' => {
                        let name = words.first().cloned().unwrap_or_default();
                        if name == "server"
                            && server.is_none()
                            && !stack.iter().any(|s| s == "stream" || s == "upstream")
                        {
                            server = Some((stack.len(), Site::default()));
                        }
                        stack.push(name);
                    }
                    _ => {
                        stack.pop();
                        if let Some((depth, _)) = &server
                            && stack.len() == *depth
                        {
                            let (_, site) = server.take().unwrap();
                            if !site.hosts.is_empty() {
                                sites.push(site);
                            }
                        }
                    }
                }
                words.clear();
            }
            c if c.is_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    sites
}

fn nginx_statement(site: &mut Site, words: &[String]) {
    let unquote = |s: &String| s.trim_matches(|c| c == '"' || c == '\'').to_string();
    match words.first().map(String::as_str) {
        Some("server_name") => site.hosts.extend(words[1..].iter().map(unquote)),
        Some("listen") => {
            if words[1..]
                .iter()
                .any(|w| w == "ssl" || w == "443" || w.ends_with(":443") || w == "quic")
            {
                site.https = true;
            }
        }
        Some("proxy_pass") if site.upstream.is_none() => {
            site.upstream = words.get(1).map(unquote);
        }
        _ => {}
    }
}

// ───────────────────────────── Caddyfile ─────────────────────────────

/// Site blocks (`a.com, b.com { ... }`) with their first `reverse_proxy` target.
pub fn parse_caddyfile(text: &str) -> Vec<Site> {
    let mut sites = vec![];
    let mut depth = 0usize;
    let mut current: Option<Site> = None;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if depth == 0 {
            if let Some(head) = line.strip_suffix('{') {
                let head = head.trim();
                // `{` alone = global options; `(name)` = snippet.
                if !head.is_empty() && !head.starts_with('(') {
                    let mut site = Site::default();
                    let mut any_https = false;
                    for a in split_list(head) {
                        let (host, https) = strip_address(&a);
                        any_https |= https.unwrap_or(true);
                        site.hosts.push(host);
                    }
                    site.https = any_https;
                    current = Some(site);
                }
            }
        } else if depth >= 1
            && let (Some(site), Some(rest)) = (current.as_mut(), line.strip_prefix("reverse_proxy"))
            && site.upstream.is_none()
        {
            site.upstream = rest
                .split_whitespace()
                .find(|w| !w.starts_with('/') && *w != "{" && !w.starts_with('@'))
                .map(str::to_string);
        }
        depth += line.matches('{').count();
        depth = depth.saturating_sub(line.matches('}').count());
        if depth == 0
            && let Some(site) = current.take()
        {
            sites.push(site);
        }
    }
    sites
}

// ───────────────────────────── helpers ─────────────────────────────

fn split_list(s: &str) -> Vec<String> {
    s.split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// `https://a.com:443/x` -> (`a.com`, Some(true)); `a.com` -> (`a.com`, None); `:80` -> (`` , Some(false)).
fn strip_address(a: &str) -> (String, Option<bool>) {
    let (scheme, rest) = match a.split_once("://") {
        Some((s, r)) => (Some(s.eq_ignore_ascii_case("https")), r),
        None => (None, a),
    };
    let authority = rest.split('/').next().unwrap_or("");
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h, Some(p)),
        _ => (authority, None),
    };
    let https = scheme.or(match port {
        Some("80") => Some(false),
        Some("443") => Some(true),
        _ => None,
    });
    (host.to_ascii_lowercase(), https)
}

/// A public host name we can check: not a wildcard, regex, variable, IP, `_` or local-only name.
pub fn valid_host(h: &str) -> bool {
    let h = h.trim_end_matches('.');
    if h.is_empty()
        || !h.contains('.')
        || h.parse::<IpAddr>().is_ok()
        || h.chars()
            .any(|c| !(c.is_ascii_alphanumeric() || c == '-' || c == '.'))
    {
        return false;
    }
    const LOCAL: [&str; 7] = [
        ".local",
        ".localhost",
        ".internal",
        ".lan",
        ".home",
        ".test",
        ".invalid",
    ];
    !LOCAL.iter().any(|s| h.ends_with(s))
}

/// `*` matches any text; a pattern matches the host or the whole URL.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p = pattern.to_ascii_lowercase();
    let t = text.to_ascii_lowercase();
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == t;
    }
    let mut pos = 0;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !t.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else if i == parts.len() - 1 {
            return t.len() >= pos + part.len() && t.ends_with(part);
        } else if let Some(found) = t[pos..].find(part) {
            pos += found + part.len();
        } else {
            return false;
        }
    }
    true
}

/// Keep valid hosts; one URL per host (HTTPS and a known container win).
fn finalize(raw: Vec<Found>) -> Vec<Found> {
    let mut by_host: BTreeMap<String, Found> = BTreeMap::new();
    for f in raw {
        let Some(host) = host_of(&f.url) else {
            continue;
        };
        if !valid_host(&host) {
            continue;
        }
        match by_host.get_mut(&host) {
            None => {
                by_host.insert(host, f);
            }
            Some(e) => {
                if f.url.starts_with("https://") && !e.url.starts_with("https://") {
                    e.url = f.url.clone();
                }
                if e.container.is_empty() && !f.container.is_empty() {
                    e.container = f.container.clone();
                }
                if !e.source.contains(&f.source) {
                    e.source = format!("{}, {}", e.source, f.source);
                }
            }
        }
    }
    by_host.into_values().collect()
}

/// A host path (e.g. `/etc/nginx`) inside the mounted host root (`/host/root/etc/nginx` in Docker).
fn host_path(root: &Path, p: &Path) -> PathBuf {
    if root == Path::new("/") || !p.is_absolute() || p.starts_with(root) {
        p.to_path_buf()
    } else {
        root.join(p.strip_prefix("/").unwrap_or(p))
    }
}

fn display_path(root: &Path, p: &Path) -> String {
    match p.strip_prefix(root) {
        Ok(rel) if root != Path::new("/") => format!("/{}", rel.display()),
        _ => p.display().to_string(),
    }
}

/// Follows symlinks, keeping absolute targets inside the host root (sites-enabled links point to
/// `/etc/nginx/sites-available/...`, which only exists under `/host/root` in Docker).
fn resolve(root: &Path, p: &Path) -> Option<PathBuf> {
    let mut p = p.to_path_buf();
    for _ in 0..8 {
        let meta = std::fs::symlink_metadata(&p).ok()?;
        if !meta.file_type().is_symlink() {
            return Some(p);
        }
        let target = std::fs::read_link(&p).ok()?;
        p = if target.is_absolute() {
            host_path(root, &target)
        } else {
            p.parent()?.join(target)
        };
    }
    None
}

/// A file, or the config files in a directory (`*.conf`, `nginx.conf`, `Caddyfile`, everything in
/// `sites-enabled`), at most 3 levels deep. Disabled sites (`sites-available`) are skipped.
fn config_files(root: &Path, path: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, dir: &Path, depth: usize, in_enabled: bool, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for e in entries {
            let name = e
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let Some(real) = resolve(root, &e) else {
                continue;
            };
            if real.is_dir() {
                if depth < 3
                    && !matches!(
                        name.as_str(),
                        "sites-available" | "snippets" | "modules-available" | "modules-enabled"
                    )
                {
                    walk(root, &real, depth + 1, name == "sites-enabled", out);
                }
            } else if in_enabled || name.ends_with(".conf") || name.starts_with("Caddyfile") {
                out.push(real);
            }
        }
    }
    let Some(real) = resolve(root, path) else {
        return vec![];
    };
    if real.is_file() {
        return vec![real];
    }
    let mut out = vec![];
    walk(root, &real, 0, false, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traefik_rules() {
        assert_eq!(
            traefik_hosts("Host(`a.com`) || Host(`b.com`, `c.com`) && PathPrefix(`/api`)"),
            ["a.com", "b.com", "c.com"]
        );
        assert!(traefik_hosts("HostRegexp(`{sub:[a-z]+}.a.com`)").is_empty());
    }

    #[test]
    fn nginx_server_blocks() {
        let conf = r#"
            upstream backend { server 127.0.0.1:5000; }
            server {
                listen 80;
                server_name example.com www.example.com; # main site
                return 301 https://$host$request_uri;
            }
            server {
                listen 443 ssl http2;
                server_name example.com www.example.com;
                location / { proxy_pass http://web:3000; }
            }
            server { listen 80 default_server; server_name _; }
            server { listen 80; server_name ~^(?<sub>.+)\.example\.org$ *.example.net; }
        "#;
        let sites = parse_nginx(conf);
        assert_eq!(sites.len(), 4);
        assert_eq!(sites[1].hosts, ["example.com", "www.example.com"]);
        assert!(sites[1].https && !sites[0].https);
        assert_eq!(sites[1].upstream.as_deref(), Some("http://web:3000"));
    }

    #[test]
    fn caddyfile_sites() {
        let conf = "{\n  email a@b.c\n}\n(common) {\n  encode gzip\n}\n\
                    example.com, www.example.com {\n  reverse_proxy app:8080\n}\n\
                    http://plain.example.com {\n  root * /srv\n}\n:8080 {\n  respond ok\n}\n";
        let sites = parse_caddyfile(conf);
        assert_eq!(sites.len(), 3);
        assert_eq!(sites[0].hosts, ["example.com", "www.example.com"]);
        assert!(sites[0].https);
        assert_eq!(sites[0].upstream.as_deref(), Some("app:8080"));
        assert!(!sites[1].https);
    }

    #[test]
    fn docker_labels_and_env() {
        let c = ContainerInfo {
            name: "shop".into(),
            labels: HashMap::from([
                (
                    "traefik.http.routers.shop.rule".into(),
                    "Host(`shop.example.com`)".into(),
                ),
                (
                    "traefik.http.routers.shop.tls.certresolver".into(),
                    "le".into(),
                ),
                ("caddy".into(), "http://old.example.com".into()),
            ]),
            env: vec![
                "VIRTUAL_HOST=a.example.com,b.example.com".into(),
                "LETSENCRYPT_HOST=a.example.com".into(),
            ],
            ports: vec![],
        };
        let mut urls: Vec<String> = from_container(&c).into_iter().map(|f| f.url).collect();
        urls.sort();
        assert_eq!(
            urls,
            [
                "http://b.example.com",
                "http://old.example.com",
                "https://a.example.com",
                "https://shop.example.com"
            ]
        );
    }

    #[test]
    fn upstream_to_container() {
        let cs = vec![ContainerInfo {
            name: "api".into(),
            ports: vec![5000],
            ..Default::default()
        }];
        assert_eq!(container_for("http://api:8080/", &cs), "api");
        assert_eq!(container_for("http://127.0.0.1:5000", &cs), "api");
        assert_eq!(container_for("localhost:5000", &cs), "api");
        assert_eq!(container_for("http://10.0.0.5:5000", &cs), "");
    }

    #[test]
    fn filters_and_dedupes() {
        let f = |url: &str, c: &str| Found {
            url: url.into(),
            container: c.into(),
            source: "x".into(),
        };
        let raw = vec![
            f("http://example.com", ""),
            f("https://example.com", "web"),
            f("http://localhost", ""),
            f("http://_", ""),
            f("http://10.0.0.1", ""),
            f("http://intranet.local", ""),
        ];
        let out = finalize(raw);
        assert_eq!(out, vec![f("https://example.com", "web")]);
    }

    #[test]
    fn merge_prefers_configured_hosts() {
        let configured = vec![DomainTarget {
            url: "https://api.example.com/health".into(),
            ..Default::default()
        }];
        let found = vec![
            Found {
                url: "https://api.example.com".into(),
                container: "api".into(),
                source: "x".into(),
            },
            Found {
                url: "https://example.com".into(),
                container: "web".into(),
                source: "x".into(),
            },
        ];
        let merged = merge(&configured, &found);
        let urls: Vec<&str> = merged.iter().map(|d| d.url.as_str()).collect();
        assert_eq!(
            urls,
            ["https://api.example.com/health", "https://example.com"]
        );
        // Both hosts were discovered, so both are served by this server.
        assert!(merged.iter().all(|d| d.local));
        let other = vec![DomainTarget {
            url: "https://elsewhere.example.org".into(),
            ..Default::default()
        }];
        assert!(!merge(&other, &found)[0].local);
        // Only sites that are not in the config get the discovered rules (e.g. the /health fallback).
        let marked: Vec<bool> = merged.iter().map(|d| d.discovered).collect();
        assert_eq!(marked, [false, true]);
    }

    #[test]
    fn daily_schedule() {
        use chrono::TimeZone;
        let tz: chrono_tz::Tz = "Asia/Dubai".parse().unwrap(); // UTC+4
        let now = Utc.with_ymd_and_hms(2026, 12, 9, 1, 0, 0).unwrap(); // 05:00 local
        assert_eq!(
            next_run("06:00", tz, now),
            Utc.with_ymd_and_hms(2026, 12, 9, 2, 0, 0).unwrap()
        );
        let later = Utc.with_ymd_and_hms(2026, 12, 9, 3, 0, 0).unwrap(); // 07:00 local
        assert_eq!(
            next_run("06:00", tz, later),
            Utc.with_ymd_and_hms(2026, 12, 10, 2, 0, 0).unwrap()
        );
        assert_eq!(parse_time("6:30"), Some((6, 30)));
        assert_eq!(parse_time("25:00"), None);
    }

    #[test]
    fn glob_patterns() {
        assert!(glob("*.example.com", "a.example.com"));
        assert!(!glob("*.example.com", "example.com"));
        assert!(glob("staging.*", "staging.example.com"));
        assert!(glob("https://*/admin*", "https://a.com/admin/x"));
        assert!(glob("a.com", "A.com"));
    }
}
