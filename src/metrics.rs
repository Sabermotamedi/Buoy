//! Rolling metrics history (`data/metrics.json`, same short keys as the C# version) and the sampler task.

use crate::config::MonitoringOptions;
use crate::docker::DockerStatsReader;
use crate::host::HostMetricsReader;
use crate::report::{absolute, write_atomic};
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

/// Samples host + container usage every `SampleSeconds` and keeps `HistoryHours` of history.
pub async fn run_sampler(opt: MonitoringOptions) {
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

    let mut history = store.load();
    let mut host = HostMetricsReader::new(&opt);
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
            }
            Err(e) => tracing::error!("Failed to sample host metrics: {e:#}"),
        }

        tokio::time::sleep(Duration::from_secs(opt.sample_seconds)).await;
    }
}
