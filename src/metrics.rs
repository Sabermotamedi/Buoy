//! Rolling metrics history (`data/metrics.json`, same short keys as the C# version) and the sampler task.

use crate::config::Settings;
use crate::docker::DockerStatsReader;
use crate::email::EmailSender;
use crate::host::HostMetricsReader;
use crate::report::{absolute, write_atomic};
use crate::templates;
use crate::usage_alert::{AlertSettingsStore, Usage, UsageAlerter, UsageHistoryStore, limits_text};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MetricsHistory {
    pub points: Vec<MetricPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MetricPoint {
    #[serde(rename = "t")]
    pub time: DateTime<Utc>,
    pub cpu: f64,
    pub mem: f64,
    pub swap: f64,
    pub disk: f64,
    #[serde(rename = "load")]
    pub load1: f64,
    #[serde(rename = "rx")]
    pub net_rx: f64,
    #[serde(rename = "tx")]
    pub net_tx: f64,
    #[serde(rename = "c")]
    pub containers: Vec<ContainerPoint>,
}

impl Default for MetricPoint {
    fn default() -> Self {
        Self {
            time: DateTime::<Utc>::MIN_UTC,
            cpu: 0.0,
            mem: 0.0,
            swap: 0.0,
            disk: 0.0,
            load1: 0.0,
            net_rx: 0.0,
            net_tx: 0.0,
            containers: vec![],
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ContainerPoint {
    #[serde(rename = "n")]
    pub name: String,
    pub cpu: f64,
    pub mem: u64,
}

pub struct MetricsStore {
    pub path: PathBuf,
}

impl MetricsStore {
    pub fn new(path: &str) -> Self {
        Self {
            path: absolute(path),
        }
    }

    pub fn load(&self) -> MetricsHistory {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, history: &MetricsHistory) -> anyhow::Result<()> {
        write_atomic(&self.path, &serde_json::to_string(history)?)
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// Samples host + container usage every `SampleSeconds`, keeps `HistoryHours` of history and emails
/// when CPU, RAM or disk stays above its limit (see `usage_alert.rs`).
pub async fn run_sampler(settings: Settings) {
    let opt = &settings.monitoring;
    if !opt.enabled {
        return;
    }
    let stat = std::path::Path::new(&opt.host_proc_path).join("stat");
    if !stat.exists() {
        tracing::info!("Server monitoring off: {} not found", stat.display());
        return;
    }
    let store = MetricsStore::new(&opt.history_path);
    tracing::info!(
        "Sampling server metrics every {}s, keeping {}h in {}",
        opt.sample_seconds,
        opt.history_hours,
        store.path.display()
    );

    let email_enabled = settings.email_enabled();
    let email = EmailSender::new(settings.email_sender.clone());
    let recipients = &settings.health_check.recipients;
    let mut alerter = UsageAlerter::default();
    let alert_settings = AlertSettingsStore::new(&opt.alert_settings_path);
    let alert_store = UsageHistoryStore::new(&opt.alert_history_path);
    let mut alert_history = alert_store.load();
    let mut limits_logged = String::new();
    // The last usage alert email failed and is being sent again.
    let mut retrying = false;

    let mut history = store.load();
    let mut host = HostMetricsReader::new(opt);
    let mut docker: Option<DockerStatsReader> = None;
    let mut docker_warned = false;

    loop {
        // Host read sleeps briefly on first use; keep it off the async worker threads.
        let snapshot = tokio::task::block_in_place(|| host.read());
        match snapshot {
            Ok(h) => {
                let mut point = MetricPoint {
                    time: h.time,
                    cpu: h.cpu_percent,
                    mem: round1(h.mem_percent()),
                    swap: round1(h.swap_percent()),
                    disk: round1(h.disk_percent()),
                    load1: h.load1,
                    net_rx: h.net_rx_per_sec.round(),
                    net_tx: h.net_tx_per_sec.round(),
                    containers: vec![],
                };

                if docker.is_none() {
                    docker = DockerStatsReader::connect(&opt.docker_endpoint).await.ok();
                }
                let result = match &docker {
                    Some(d) => d.read(false).await,
                    None => Err(anyhow::anyhow!("cannot connect to {}", opt.docker_endpoint)),
                };
                match result {
                    Ok(list) => {
                        point.containers = list
                            .into_iter()
                            .map(|c| ContainerPoint {
                                name: c.name,
                                cpu: c.cpu_percent,
                                mem: c.mem_used,
                            })
                            .collect();
                        docker_warned = false;
                    }
                    Err(e) => {
                        if !docker_warned {
                            tracing::warn!("Docker stats unavailable: {e:#}");
                        }
                        docker_warned = true;
                        docker = None; // reconnect next time
                    }
                }

                history.points.push(point);
                let cutoff = Utc::now() - ChronoDuration::hours(opt.history_hours);
                history.points.retain(|p| p.time >= cutoff);
                if let Err(e) = store.save(&history) {
                    tracing::error!("Failed to write metrics to {}: {e:#}", store.path.display());
                }

                // Limits changed in the UI win over the config; re-read for every sample.
                let limits = alert_settings.load().apply(opt);
                let text = limits_text(&limits);
                if text != limits_logged {
                    tracing::info!("Usage alerts: {text}");
                    limits_logged = text;
                }
                let usage = Usage {
                    cpu: h.cpu_percent,
                    memory: h.mem_percent(),
                    disk: h.disk_percent(),
                };
                let changes = alerter.evaluate(usage, &limits, h.time);
                if changes.is_empty() {
                    retrying = false;
                } else {
                    let server = h.server_label();
                    let subject = templates::usage_alert_subject(&changes, &server);
                    let sent = if email_enabled {
                        let html = templates::usage_alert(&changes, &server);
                        match email.send(recipients, &subject, &html).await {
                            Ok(()) => true,
                            Err(e) => {
                                tracing::error!("Failed to send usage alert email: {e:#}");
                                alerter.undo(&changes); // retried on the next sample
                                false
                            }
                        }
                    } else {
                        tracing::warn!("ALERT: {subject} (email not configured, logged only)");
                        false
                    };
                    alert_history.record(&changes, sent, retrying, h.time);
                    retrying = email_enabled && !sent;
                    if let Err(e) = alert_store.save(&alert_history) {
                        tracing::error!(
                            "Failed to write usage alerts to {}: {e:#}",
                            alert_store.path.display()
                        );
                    }
                }
            }
            Err(e) => tracing::error!("Failed to sample host metrics: {e:#}"),
        }

        tokio::time::sleep(Duration::from_secs(opt.sample_seconds)).await;
    }
}
