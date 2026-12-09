//! Container list + resource usage from the Docker Engine API (like `docker stats`).

use bollard::Docker;
use bollard::models::ContainerStatsResponse;
use bollard::query_parameters::{ListContainersOptionsBuilder, StatsOptions};
use futures::StreamExt;
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct ContainerUsage {
    pub name: String,
    pub state: String,
    pub status: String,
    pub cpu_percent: f64,
    pub mem_used: u64,
    pub mem_limit: u64,
    pub net_rx: u64,
    pub net_tx: u64,
    pub block_read: u64,
    pub block_write: u64,
    pub pids: u64,
}

impl ContainerUsage {
    pub fn running(&self) -> bool {
        self.state == "running"
    }
    pub fn mem_percent(&self) -> f64 {
        if self.mem_limit == 0 {
            0.0
        } else {
            self.mem_used as f64 * 100.0 / self.mem_limit as f64
        }
    }
    pub fn health(&self) -> &'static str {
        if self.status.contains("(unhealthy)") {
            "unhealthy"
        } else if self.status.contains("(healthy)") {
            "healthy"
        } else if self.status.contains("(health: starting)") {
            "starting"
        } else {
            ""
        }
    }
}

pub struct DockerStatsReader {
    docker: Docker,
}

impl DockerStatsReader {
    pub async fn connect(endpoint: &str) -> anyhow::Result<Self> {
        let docker = Docker::connect_with_unix(endpoint, 30, bollard::API_DEFAULT_VERSION)?
            .negotiate_version()
            .await?;
        Ok(Self { docker })
    }

    pub async fn read(&self, include_stopped: bool) -> anyhow::Result<Vec<ContainerUsage>> {
        let list = self
            .docker
            .list_containers(Some(
                ListContainersOptionsBuilder::new()
                    .all(include_stopped)
                    .build(),
            ))
            .await?;

        let tasks = list.into_iter().map(|c| async move {
            let id = c.id.clone().unwrap_or_default();
            let name = c
                .names
                .as_ref()
                .and_then(|n| n.first())
                .map(|n| n.trim_start_matches('/').to_string())
                .unwrap_or_else(|| id.chars().take(12).collect());
            let mut usage = ContainerUsage {
                name,
                state: c.state.map(|s| s.to_string()).unwrap_or_default(),
                status: c.status.clone().unwrap_or_default(),
                ..Default::default()
            };
            if usage.running() {
                let opts = StatsOptions {
                    stream: false,
                    one_shot: false,
                };
                let mut stream = self.docker.stats(&id, Some(opts));
                if let Ok(Some(Ok(stats))) =
                    tokio::time::timeout(Duration::from_secs(10), stream.next()).await
                {
                    fill(&mut usage, &stats);
                }
            }
            usage
        });
        Ok(futures::future::join_all(tasks).await)
    }
}

fn fill(u: &mut ContainerUsage, s: &ContainerStatsResponse) {
    // CPU % exactly like `docker stats`.
    if let (Some(cpu), Some(pre)) = (&s.cpu_stats, &s.precpu_stats) {
        let total = |c: &bollard::models::ContainerCpuStats| {
            c.cpu_usage
                .as_ref()
                .and_then(|u| u.total_usage)
                .unwrap_or(0) as f64
        };
        let cpu_delta = total(cpu) - total(pre);
        let sys_delta =
            cpu.system_cpu_usage.unwrap_or(0) as f64 - pre.system_cpu_usage.unwrap_or(0) as f64;
        let online = cpu
            .online_cpus
            .filter(|n| *n > 0)
            .map(|n| n as f64)
            .unwrap_or_else(|| {
                cpu.cpu_usage
                    .as_ref()
                    .and_then(|u| u.percpu_usage.as_ref())
                    .map(|v| v.len() as f64)
                    .unwrap_or(1.0)
            });
        if cpu_delta > 0.0 && sys_delta > 0.0 {
            u.cpu_percent = (cpu_delta / sys_delta * online * 100.0 * 100.0).round() / 100.0;
        }
    }

    // Memory minus page cache, like `docker stats`.
    if let Some(m) = &s.memory_stats {
        let usage = m.usage.unwrap_or(0);
        let cache = m
            .stats
            .as_ref()
            .and_then(|st| {
                st.get("inactive_file")
                    .or_else(|| st.get("total_inactive_file"))
                    .copied()
            })
            .unwrap_or(0);
        u.mem_used = if usage > cache { usage - cache } else { usage };
        u.mem_limit = m.limit.unwrap_or(0);
    }

    if let Some(nets) = &s.networks {
        for n in nets.values() {
            u.net_rx += n.rx_bytes.unwrap_or(0);
            u.net_tx += n.tx_bytes.unwrap_or(0);
        }
    }

    if let Some(io) = s
        .blkio_stats
        .as_ref()
        .and_then(|b| b.io_service_bytes_recursive.as_ref())
    {
        for e in io {
            match e.op.as_deref().map(|o| o.to_ascii_lowercase()) {
                Some(ref o) if o == "read" => u.block_read += e.value.unwrap_or(0),
                Some(ref o) if o == "write" => u.block_write += e.value.unwrap_or(0),
                _ => {}
            }
        }
    }

    u.pids = s.pids_stats.as_ref().and_then(|p| p.current).unwrap_or(0);
}
