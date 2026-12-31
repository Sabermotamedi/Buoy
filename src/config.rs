//! Configuration: a JSON file (`BUOY_CONFIG`, default `./buoy.json`, optional), `.env`, and
//! environment overrides (`Section__Key`, `Section__List__0`), matched case-insensitively.
//! Everything can be configured with environment variables only.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
#[derive(Default)]
pub struct Settings {
    pub app: AppOptions,
    pub health_check: HealthCheckOptions,
    pub email_sender: EmailOptions,
    pub monitoring: MonitoringOptions,
    pub discovery: DiscoveryOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppOptions {
    /// Shown in the UI, emails and the HTTP User-Agent.
    pub name: String,
    /// IANA time zone for times in emails and the UI, e.g. "Europe/Berlin" (compiled in, no tzdata needed).
    pub time_zone: String,
    /// Directory for report.json and metrics.json.
    pub data_dir: String,
    /// This server's IP address as shown in emails. Empty = detected automatically.
    #[serde(deserialize_with = "lenient_string")]
    pub server_ip: String,
}

impl Default for AppOptions {
    fn default() -> Self {
        Self {
            name: "Buoy".into(),
            time_zone: "UTC".into(),
            data_dir: "data".into(),
            server_ip: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct HealthCheckOptions {
    pub domains: Vec<DomainTarget>,
    pub recipients: Vec<String>,
    pub interval_seconds: u64,
    pub timeout_seconds: u64,
    pub follow_redirects: bool,
    pub report_path: String,
    /// Sites not to check: `*` patterns matched against the URL, its host or the container name.
    pub ignore: Vec<String>,
    /// Sites ignored in the UI (default `<DataDir>/ignored.json`).
    pub ignore_path: String,
    pub max_events: usize,
    /// For sites found by discovery: when `/` answers 404, this path is checked too and a 200 there
    /// counts as up (an API without a page at `/`). Empty = off.
    pub discovered_health_path: String,
}

impl Default for HealthCheckOptions {
    fn default() -> Self {
        Self {
            domains: vec![],
            recipients: vec![],
            interval_seconds: 300,
            timeout_seconds: 15,
            follow_redirects: true,
            report_path: String::new(),
            ignore: vec![],
            ignore_path: String::new(),
            max_events: 200,
            discovered_health_path: "/health".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DomainTarget {
    pub url: String,
    pub container: String,
    /// Status code that counts as healthy.
    pub expected_status: u16,
    /// Found by discovery and not in the config: the checker may also try
    /// `HealthCheck.DiscoveredHealthPath`. Not part of the config file.
    #[serde(skip)]
    pub discovered: bool,
    /// Served by this server (found by discovery): if the public address cannot be reached from here
    /// (hairpin NAT), the check is retried against this server directly. Not part of the config file.
    #[serde(skip)]
    pub local: bool,
}

impl Default for DomainTarget {
    fn default() -> Self {
        Self {
            url: String::new(),
            container: String::new(),
            expected_status: 200,
            discovered: false,
            local: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct EmailOptions {
    #[serde(deserialize_with = "lenient_string")]
    pub host: String,
    pub port: u16,
    #[serde(rename = "EnableSSL")]
    pub enable_ssl: bool,
    #[serde(deserialize_with = "lenient_string")]
    pub user_name: String,
    #[serde(deserialize_with = "lenient_string")]
    pub password: String,
    #[serde(deserialize_with = "lenient_string")]
    pub from_email: String,
    #[serde(deserialize_with = "lenient_string")]
    pub from_name: String,
}

impl Default for EmailOptions {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 587,
            enable_ssl: true,
            user_name: String::new(),
            password: String::new(),
            from_email: String::new(),
            from_name: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MonitoringOptions {
    pub enabled: bool,
    /// Host /proc (in Docker the host's /proc is mounted at /host/proc).
    pub host_proc_path: String,
    /// Host root filesystem, used for disk usage and hostname.
    pub host_root_path: String,
    pub docker_endpoint: String,
    pub sample_seconds: u64,
    pub history_hours: i64,
    pub history_path: String,
    /// Email when host CPU usage stays at or above this percentage (0 = off).
    pub cpu_alert_percent: u8,
    /// Email when host RAM usage stays at or above this percentage (0 = off).
    pub memory_alert_percent: u8,
    /// Email when host disk usage stays at or above this percentage (0 = off).
    pub disk_alert_percent: u8,
    /// Usage must stay above (or, to recover, below) the limit this long before an email is sent.
    pub alert_after_seconds: u64,
    /// Usage alerts sent so far (default `<DataDir>/usage-alerts.json`).
    pub alert_history_path: String,
    /// Limits changed in the UI (default `<DataDir>/alert-settings.json`); they win over the config.
    pub alert_settings_path: String,
}

impl Default for MonitoringOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            host_proc_path: "/proc".into(),
            host_root_path: "/".into(),
            docker_endpoint: "unix:///var/run/docker.sock".into(),
            sample_seconds: 60,
            history_hours: 24,
            history_path: String::new(),
            cpu_alert_percent: 90,
            memory_alert_percent: 90,
            disk_alert_percent: 90,
            alert_after_seconds: 300,
            alert_history_path: String::new(),
            alert_settings_path: String::new(),
        }
    }
}

/// Find URLs to check automatically (see `discovery.rs`). Paths are host paths; in Docker they are
/// read under `Monitoring.HostRootPath` (the host's `/` mounted at `/host/root`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DiscoveryOptions {
    /// Check discovered URLs automatically, in addition to `HealthCheck.Domains`.
    pub enabled: bool,
    pub docker: bool,
    pub nginx: bool,
    pub caddy: bool,
    pub nginx_paths: Vec<String>,
    pub caddy_paths: Vec<String>,
    /// Daily discovery time, `HH:MM` in `App.TimeZone`. Also runs at start, and on demand
    /// (`buoy discover`, `d` in the UI).
    pub time: String,
    /// Last result (default `<DataDir>/discovered.json`).
    pub discovered_path: String,
}

impl Default for DiscoveryOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            docker: true,
            nginx: true,
            caddy: true,
            nginx_paths: vec!["/etc/nginx".into()],
            caddy_paths: vec!["/etc/caddy/Caddyfile".into()],
            time: "06:00".into(),
            discovered_path: String::new(),
        }
    }
}

/// App name + time zone, set once at startup and used by templates and the UI.
static APP: OnceLock<(String, chrono_tz::Tz)> = OnceLock::new();

pub fn app_name() -> &'static str {
    APP.get().map(|a| a.0.as_str()).unwrap_or("Buoy")
}

pub fn time_zone() -> chrono_tz::Tz {
    APP.get().map(|a| a.1).unwrap_or(chrono_tz::UTC)
}

/// Config file installed by the .deb package.
const SYSTEM_CONFIG: &str = "/etc/buoy/buoy.json";

/// Loads `.env` (existing variables win), the config file and environment overrides, then validates.
pub fn load() -> Result<Settings> {
    let _ = dotenvy::from_path(".env"); // optional; does not override existing variables

    let explicit = std::env::var("BUOY_CONFIG")
        .ok()
        .filter(|p| !p.trim().is_empty());
    // Without BUOY_CONFIG: ./buoy.json, else the file the .deb package installs (so `buoy ui`
    // works from any directory on a packaged install).
    let path = explicit.clone().unwrap_or_else(|| {
        if !Path::new("buoy.json").exists() && Path::new(SYSTEM_CONFIG).exists() {
            SYSTEM_CONFIG.into()
        } else {
            "buoy.json".into()
        }
    });
    let mut root: Value = match std::fs::read_to_string(&path) {
        Ok(text) => {
            serde_json::from_str(&text).with_context(|| format!("{path} is not valid JSON"))?
        }
        // The packaged config holds the SMTP password, so only root can read it.
        Err(e) if path == SYSTEM_CONFIG => {
            bail!("cannot read config file {path}: {e} (run buoy with sudo)")
        }
        // A missing file is fine (env-only config), unless BUOY_CONFIG points at a file that is not a default.
        Err(_) if explicit.is_none() || path == "/config/buoy.json" => {
            Value::Object(Default::default())
        }
        Err(e) => bail!("cannot read config file {path}: {e}"),
    };

    let mut overrides: Vec<(String, String)> =
        std::env::vars().filter(|(k, _)| k.contains("__")).collect();
    overrides.sort(); // deterministic, and list indexes are applied in order
    for (key, value) in overrides {
        let path: Vec<&str> = key.split("__").collect();
        apply_override(&mut root, &path, &value);
    }

    // Only the sections we know; others are ignored.
    let mut settings = Settings::default();
    if let Some(v) = get_ci(&root, "App") {
        settings.app = serde_json::from_value(v.clone()).context("App section")?;
    }
    if let Some(v) = get_ci(&root, "HealthCheck") {
        settings.health_check = serde_json::from_value(v.clone()).context("HealthCheck section")?;
    }
    if let Some(v) = get_ci(&root, "EmailSender") {
        settings.email_sender = serde_json::from_value(v.clone()).context("EmailSender section")?;
    }
    if let Some(v) = get_ci(&root, "Monitoring") {
        settings.monitoring = serde_json::from_value(v.clone()).context("Monitoring section")?;
    }
    if let Some(v) = get_ci(&root, "Discovery") {
        settings.discovery = serde_json::from_value(v.clone()).context("Discovery section")?;
    }

    // Data files default to the data directory.
    let data_dir = Path::new(&settings.app.data_dir);
    if settings.discovery.discovered_path.trim().is_empty() {
        settings.discovery.discovered_path = data_dir
            .join("discovered.json")
            .to_string_lossy()
            .into_owned();
    }
    if settings.health_check.ignore_path.trim().is_empty() {
        settings.health_check.ignore_path =
            data_dir.join("ignored.json").to_string_lossy().into_owned();
    }
    if settings.health_check.report_path.trim().is_empty() {
        settings.health_check.report_path =
            data_dir.join("report.json").to_string_lossy().into_owned();
    }
    if settings.monitoring.history_path.trim().is_empty() {
        settings.monitoring.history_path =
            data_dir.join("metrics.json").to_string_lossy().into_owned();
    }

    if settings.monitoring.alert_history_path.trim().is_empty() {
        settings.monitoring.alert_history_path = data_dir
            .join("usage-alerts.json")
            .to_string_lossy()
            .into_owned();
    }
    if settings.monitoring.alert_settings_path.trim().is_empty() {
        settings.monitoring.alert_settings_path = data_dir
            .join("alert-settings.json")
            .to_string_lossy()
            .into_owned();
    }

    validate(&settings)?;
    let tz: chrono_tz::Tz = settings.app.time_zone.parse().map_err(|_| {
        anyhow::anyhow!(
            "App.TimeZone '{}' is not a valid IANA time zone (e.g. UTC, Europe/Berlin)",
            settings.app.time_zone
        )
    })?;
    let _ = APP.set((settings.app.name.clone(), tz));
    crate::host::init(&settings.monitoring, &settings.app.server_ip);
    Ok(settings)
}

/// Fails on settings that cannot work; everything optional stays optional.
pub fn validate(s: &Settings) -> Result<()> {
    let mut errors = vec![];
    for (i, d) in s.health_check.domains.iter().enumerate() {
        match reqwest::Url::parse(&d.url) {
            Ok(u) if u.scheme() == "http" || u.scheme() == "https" => {}
            _ => errors.push(format!(
                "HealthCheck.Domains[{i}].Url '{}' is not an http(s) URL",
                d.url
            )),
        }
        if !(100..=599).contains(&d.expected_status) {
            errors.push(format!(
                "HealthCheck.Domains[{i}].ExpectedStatus {} is not an HTTP status",
                d.expected_status
            ));
        }
    }
    if s.health_check.interval_seconds == 0 {
        errors.push("HealthCheck.IntervalSeconds must be > 0".into());
    }
    let health_path = s.health_check.discovered_health_path.trim();
    if !health_path.is_empty() && !health_path.starts_with('/') {
        errors.push(format!(
            "HealthCheck.DiscoveredHealthPath '{health_path}' must start with / (or be empty to turn it off)"
        ));
    }
    let server_ip = s.app.server_ip.trim();
    if !server_ip.is_empty() && server_ip.parse::<std::net::IpAddr>().is_err() {
        errors.push(format!(
            "App.ServerIp '{server_ip}' is not an IP address (or leave it empty to detect it)"
        ));
    }
    if s.health_check.timeout_seconds == 0 {
        errors.push("HealthCheck.TimeoutSeconds must be > 0".into());
    }
    if crate::discovery::parse_time(&s.discovery.time).is_none() {
        errors.push(format!(
            "Discovery.Time '{}' must be HH:MM (24 h), e.g. 06:00",
            s.discovery.time
        ));
    }
    if s.monitoring.sample_seconds == 0 {
        errors.push("Monitoring.SampleSeconds must be > 0".into());
    }
    for (key, value) in [
        ("CpuAlertPercent", s.monitoring.cpu_alert_percent),
        ("MemoryAlertPercent", s.monitoring.memory_alert_percent),
        ("DiskAlertPercent", s.monitoring.disk_alert_percent),
    ] {
        if value > 100 {
            errors.push(format!("Monitoring.{key} {value} must be 0-100 (0 = off)"));
        }
    }
    if !s.health_check.recipients.is_empty() && s.email_sender.host.trim().is_empty() {
        errors.push("HealthCheck.Recipients is set but EmailSender.Host is empty".into());
    }
    if !s.health_check.recipients.is_empty() && s.email_sender.from_email.trim().is_empty() {
        errors.push("HealthCheck.Recipients is set but EmailSender.FromEmail is empty".into());
    }
    if errors.is_empty() {
        Ok(())
    } else {
        bail!("invalid configuration:\n  - {}", errors.join("\n  - "))
    }
}

impl Settings {
    /// Email alerts are sent only when an SMTP host and at least one recipient are configured.
    pub fn email_enabled(&self) -> bool {
        !self.email_sender.host.trim().is_empty() && !self.health_check.recipients.is_empty()
    }

    /// Effective configuration as JSON with secrets masked (for `buoy check-config`).
    pub fn masked_json(&self) -> String {
        let mut copy = self.clone();
        if !copy.email_sender.password.is_empty() {
            copy.email_sender.password = "********".into();
        }
        if copy.email_sender.user_name.len() > 4 {
            copy.email_sender.user_name = format!("{}****", &copy.email_sender.user_name[..4]);
        }
        serde_json::to_string_pretty(&copy).unwrap_or_default()
    }
}

fn get_ci<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
}

/// Sets `value` at `path` in the JSON tree, creating objects/arrays as needed.
/// The string is coerced to the type of the existing value (number/bool), or guessed when new.
fn apply_override(node: &mut Value, path: &[&str], value: &str) {
    let Some((head, rest)) = path.split_first() else {
        return;
    };

    if let Ok(index) = head.parse::<usize>() {
        if !node.is_array() {
            *node = Value::Array(vec![]);
        }
        let arr = node.as_array_mut().unwrap();
        while arr.len() <= index {
            arr.push(Value::Null);
        }
        let slot = &mut arr[index];
        if rest.is_empty() {
            *slot = coerce(value, slot);
        } else {
            apply_override(slot, rest, value);
        }
        return;
    }

    if !node.is_object() {
        *node = Value::Object(Default::default());
    }
    let obj = node.as_object_mut().unwrap();
    let key = obj
        .keys()
        .find(|k| k.eq_ignore_ascii_case(head))
        .cloned()
        .unwrap_or_else(|| head.to_string());
    let slot = obj.entry(key).or_insert(Value::Null);
    if rest.is_empty() {
        *slot = coerce(value, slot);
    } else {
        apply_override(slot, rest, value);
    }
}

fn coerce(value: &str, existing: &Value) -> Value {
    let guess = || {
        if let Ok(b) = value.parse::<bool>() {
            Value::Bool(b)
        } else if let Ok(n) = value.parse::<i64>() {
            Value::from(n)
        } else {
            Value::String(value.to_string())
        }
    };
    match existing {
        Value::String(_) => Value::String(value.to_string()),
        Value::Bool(_) => value
            .to_ascii_lowercase()
            .parse::<bool>()
            .map(Value::Bool)
            .unwrap_or_else(|_| guess()),
        Value::Number(_) => value
            .parse::<i64>()
            .map(Value::from)
            .unwrap_or_else(|_| guess()),
        _ => guess(),
    }
}

/// Accepts a string, number or bool (env overrides that look numeric) for a String field.
fn lenient_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Null => String::new(),
        other => other.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validation_reports_clear_errors() {
        let mut s = Settings::default();
        assert!(
            validate(&s).is_ok(),
            "empty config is valid (env-only / monitoring-only)"
        );

        s.health_check.domains.push(DomainTarget {
            url: "not a url".into(),
            ..Default::default()
        });
        s.health_check.recipients.push("ops@example.com".into());
        let err = validate(&s).unwrap_err().to_string();
        assert!(err.contains("is not an http(s) URL"));
        assert!(err.contains("EmailSender.Host is empty"));

        let mut s = Settings::default();
        assert_eq!(s.health_check.discovered_health_path, "/health");
        s.health_check.discovered_health_path = "healthz".into();
        let err = validate(&s).unwrap_err().to_string();
        assert!(err.contains("DiscoveredHealthPath 'healthz' must start with /"));
        s.health_check.discovered_health_path = String::new();
        assert!(validate(&s).is_ok());

        s.app.server_ip = "203.0.113.5".into();
        assert!(validate(&s).is_ok());
        s.app.server_ip = "my-server".into();
        let err = validate(&s).unwrap_err().to_string();
        assert!(err.contains("App.ServerIp 'my-server' is not an IP address"));
    }

    #[test]
    fn email_is_optional() {
        let mut s = Settings::default();
        assert!(!s.email_enabled());
        s.email_sender.host = "smtp.example.com".into();
        assert!(!s.email_enabled(), "no recipients -> log only");
        s.health_check.recipients.push("ops@example.com".into());
        assert!(s.email_enabled());
    }

    #[test]
    fn usage_alert_limits_have_defaults_and_can_be_set() {
        let m: MonitoringOptions = serde_json::from_value(json!({})).unwrap();
        assert_eq!(
            (
                m.cpu_alert_percent,
                m.memory_alert_percent,
                m.disk_alert_percent
            ),
            (90, 90, 90)
        );
        assert_eq!(m.alert_after_seconds, 300);

        // Env override on a key that is not in the config file.
        let mut v = json!({"Monitoring": {"DiskAlertPercent": 85}});
        apply_override(&mut v, &["Monitoring", "CpuAlertPercent"], "75");
        apply_override(&mut v, &["monitoring", "diskalertpercent"], "0");
        let m: MonitoringOptions = serde_json::from_value(v["Monitoring"].clone()).unwrap();
        assert_eq!(
            (
                m.cpu_alert_percent,
                m.memory_alert_percent,
                m.disk_alert_percent
            ),
            (75, 90, 0)
        );

        let mut s = Settings::default();
        s.monitoring.memory_alert_percent = 101;
        let err = validate(&s).unwrap_err().to_string();
        assert!(err.contains("Monitoring.MemoryAlertPercent 101 must be 0-100"));
    }

    #[test]
    fn secrets_are_masked() {
        let mut s = Settings::default();
        s.email_sender.user_name = "AKIAEXAMPLE".into();
        s.email_sender.password = "super-secret".into();
        let json = s.masked_json();
        assert!(!json.contains("super-secret") && !json.contains("AKIAEXAMPLE"));
    }

    #[test]
    fn overrides_are_typed_and_case_insensitive() {
        let mut v = json!({"HealthCheck": {"IntervalSeconds": 300, "FollowRedirects": true, "Recipients": ["a@x"]}});
        apply_override(&mut v, &["healthcheck", "intervalseconds"], "60");
        apply_override(&mut v, &["HealthCheck", "FollowRedirects"], "False");
        apply_override(&mut v, &["HealthCheck", "Recipients", "0"], "b@x");
        apply_override(&mut v, &["EmailSender", "Password"], "123");
        assert_eq!(v["HealthCheck"]["IntervalSeconds"], json!(60));
        assert_eq!(v["HealthCheck"]["FollowRedirects"], json!(false));
        assert_eq!(v["HealthCheck"]["Recipients"], json!(["b@x"]));
        // A new numeric-looking secret (no existing value) is still read into a String field.
        let e: EmailOptions = serde_json::from_value(v["EmailSender"].clone()).unwrap();
        assert_eq!(e.password, "123");
    }
}
