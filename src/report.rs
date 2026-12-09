//! `data/report.json`, shared between the monitor (writer) and the UI (reader).
//! Same schema as the C# version (PascalCase).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Report {
    pub last_run_utc: Option<DateTime<Utc>>,
    pub domains: Vec<DomainStatus>,
    pub events: Vec<AlertEvent>,
    /// Sites skipped in the last run (`HealthCheck.Ignore` or ignored in the UI).
    pub ignored: Vec<IgnoredSite>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct IgnoredSite {
    pub url: String,
    pub container: String,
    /// config | ui | container
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DomainStatus {
    pub url: String,
    pub container: String,
    pub healthy: bool,
    pub detail: String,
    pub elapsed_ms: u64,
    pub last_checked_utc: DateTime<Utc>,
    pub status_since_utc: DateTime<Utc>,
}

impl Default for DomainStatus {
    fn default() -> Self {
        Self {
            url: String::new(),
            container: String::new(),
            healthy: true,
            detail: String::new(),
            elapsed_ms: 0,
            last_checked_utc: DateTime::<Utc>::MIN_UTC,
            status_since_utc: DateTime::<Utc>::MIN_UTC,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AlertEvent {
    pub time_utc: DateTime<Utc>,
    pub url: String,
    pub container: String,
    /// DOWN | RECOVERED
    pub kind: String,
    pub detail: String,
    pub email_sent: bool,
}

impl Default for AlertEvent {
    fn default() -> Self {
        Self {
            time_utc: DateTime::<Utc>::MIN_UTC,
            url: String::new(),
            container: String::new(),
            kind: String::new(),
            detail: String::new(),
            email_sent: false,
        }
    }
}

pub struct ReportStore {
    pub path: PathBuf,
}

impl ReportStore {
    pub fn new(path: &str) -> Self {
        Self {
            path: absolute(path),
        }
    }

    pub fn load(&self) -> Report {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, report: &Report) -> anyhow::Result<()> {
        write_atomic(&self.path, &serde_json::to_string_pretty(report)?)
    }
}

pub fn absolute(path: &str) -> PathBuf {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    }
}

/// Write to a temp file and rename, so readers never see a half-written file.
pub fn write_atomic(path: &Path, content: &str) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}
