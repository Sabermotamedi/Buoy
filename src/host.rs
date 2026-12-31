//! Host metrics from procfs + statvfs. CPU % and network rates are deltas against the previous read.

use crate::config::MonitoringOptions;
use chrono::{DateTime, Utc};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct HostSnapshot {
    pub time: DateTime<Utc>,
    pub hostname: String,
    /// The server's own IPv4 addresses (no loopback, no Docker networks).
    pub ips: Vec<String>,
    pub cores: usize,
    pub cpu_percent: f64,
    pub mem_total: u64,
    pub mem_used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub disk_total: u64,
    pub disk_used: u64,
    pub load1: f64,
    pub load5: f64,
    pub load15: f64,
    pub uptime: Duration,
    pub net_rx_per_sec: f64,
    pub net_tx_per_sec: f64,
}

fn pct(used: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        used as f64 * 100.0 / total as f64
    }
}

impl HostSnapshot {
    /// Hostname with the server's addresses, e.g. `web-1 (203.0.113.5)`: tells servers apart in emails.
    pub fn server_label(&self) -> String {
        label(&self.hostname, &self.ips)
    }
    pub fn mem_percent(&self) -> f64 {
        pct(self.mem_used, self.mem_total)
    }
    pub fn swap_percent(&self) -> f64 {
        pct(self.swap_used, self.swap_total)
    }
    pub fn disk_percent(&self) -> f64 {
        pct(self.disk_used, self.disk_total)
    }
}

fn label(hostname: &str, ips: &[String]) -> String {
    if ips.is_empty() {
        hostname.to_string()
    } else {
        format!("{hostname} ({})", ips.join(", "))
    }
}

static PATHS: OnceLock<MonitoringOptions> = OnceLock::new();
static SERVER_IP: OnceLock<String> = OnceLock::new();

/// Remember where the host's /proc and / are, for `server_label`, and the address set in
/// `App.ServerIp` (it replaces the detected ones).
pub fn init(opt: &MonitoringOptions, server_ip: &str) {
    let _ = PATHS.set(opt.clone());
    let _ = SERVER_IP.set(server_ip.trim().to_string());
}

/// This server's hostname and addresses, e.g. `web-1 (203.0.113.5)`; shown in every email.
pub fn server_label() -> String {
    let default = MonitoringOptions::default();
    let reader = HostMetricsReader::new(PATHS.get().unwrap_or(&default));
    label(&reader.hostname(), &reader.read_ips())
}

pub struct HostMetricsReader {
    proc_path: PathBuf,
    root_path: PathBuf,
    prev_cpu: Option<(u64, u64)>,
    prev_net: Option<(u64, u64, Instant)>,
}

impl HostMetricsReader {
    pub fn new(opt: &MonitoringOptions) -> Self {
        Self {
            proc_path: PathBuf::from(&opt.host_proc_path),
            root_path: PathBuf::from(&opt.host_root_path),
            prev_cpu: None,
            prev_net: None,
        }
    }

    pub fn read(&mut self) -> anyhow::Result<HostSnapshot> {
        if self.prev_cpu.is_none() {
            // First read: short baseline so CPU % is "now", not "since boot".
            self.prev_cpu = Some(self.read_cpu()?);
            self.prev_net = Some(self.read_net());
            std::thread::sleep(Duration::from_millis(400));
        }

        let (idle, total) = self.read_cpu()?;
        let (prev_idle, prev_total) = self.prev_cpu.unwrap();
        let total_delta = total.saturating_sub(prev_total);
        let idle_delta = idle.saturating_sub(prev_idle);
        let cpu = if total_delta == 0 {
            0.0
        } else {
            100.0 * (total_delta - idle_delta.min(total_delta)) as f64 / total_delta as f64
        };
        self.prev_cpu = Some((idle, total));

        let (rx, tx, now) = self.read_net();
        let (prx, ptx, pt) = self.prev_net.unwrap_or((rx, tx, now));
        let secs = now.duration_since(pt).as_secs_f64().max(0.001);
        let rx_rate = rx.saturating_sub(prx) as f64 / secs;
        let tx_rate = tx.saturating_sub(ptx) as f64 / secs;
        self.prev_net = Some((rx, tx, now));

        let mem = self.read_meminfo()?;
        let get = |k: &str| {
            mem.iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| *v)
                .unwrap_or(0)
        };
        let mem_total = get("MemTotal");
        let swap_total = get("SwapTotal");
        let (disk_total, disk_used) = self.read_disk();

        let load_text = self.read_text("loadavg")?;
        let load: Vec<f64> = load_text
            .split_whitespace()
            .take(3)
            .filter_map(|v| v.parse().ok())
            .collect();
        let uptime: f64 = self
            .read_text("uptime")?
            .split_whitespace()
            .next()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0);

        Ok(HostSnapshot {
            time: Utc::now(),
            hostname: self.hostname(),
            ips: self.read_ips(),
            cores: self.count_cores(),
            cpu_percent: (cpu * 10.0).round() / 10.0,
            mem_total,
            mem_used: mem_total.saturating_sub(get("MemAvailable")),
            swap_total,
            swap_used: swap_total.saturating_sub(get("SwapFree")),
            disk_total,
            disk_used,
            load1: *load.first().unwrap_or(&0.0),
            load5: *load.get(1).unwrap_or(&0.0),
            load15: *load.get(2).unwrap_or(&0.0),
            uptime: Duration::from_secs_f64(uptime),
            net_rx_per_sec: rx_rate,
            net_tx_per_sec: tx_rate,
        })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.proc_path.join(name)
    }

    fn read_text(&self, name: &str) -> anyhow::Result<String> {
        Ok(std::fs::read_to_string(self.path(name))?)
    }

    /// (idle + iowait, total) from the first line of /proc/stat.
    fn read_cpu(&self) -> anyhow::Result<(u64, u64)> {
        let text = self.read_text("stat")?;
        let v: Vec<u64> = text
            .lines()
            .next()
            .unwrap_or("")
            .split_whitespace()
            .skip(1)
            .take(8)
            .filter_map(|x| x.parse().ok())
            .collect();
        anyhow::ensure!(v.len() >= 5, "unexpected /proc/stat format");
        Ok((v[3] + v[4], v.iter().sum()))
    }

    fn count_cores(&self) -> usize {
        self.read_text("stat")
            .map(|t| {
                t.lines()
                    .filter(|l| {
                        l.starts_with("cpu")
                            && l.as_bytes().get(3).is_some_and(|c| c.is_ascii_digit())
                    })
                    .count()
            })
            .unwrap_or(0)
    }

    fn read_meminfo(&self) -> anyhow::Result<Vec<(String, u64)>> {
        Ok(self
            .read_text("meminfo")?
            .lines()
            .filter_map(|l| {
                let (k, v) = l.split_once(':')?;
                let kb: u64 = v.split_whitespace().next()?.parse().ok()?;
                Some((k.to_string(), kb * 1024))
            })
            .collect())
    }

    /// Host network totals; /proc/1/net/dev is the host namespace when the host's /proc is mounted.
    fn read_net(&self) -> (u64, u64, Instant) {
        let host_ns = self.path("1/net/dev");
        let path = if host_ns.exists() {
            host_ns
        } else {
            self.path("net/dev")
        };
        let (mut rx, mut tx) = (0u64, 0u64);
        if let Ok(text) = std::fs::read_to_string(path) {
            for line in text.lines().skip(2) {
                let Some((iface, data)) = line.split_once(':') else {
                    continue;
                };
                let iface = iface.trim();
                if iface == "lo"
                    || iface.starts_with("veth")
                    || iface.starts_with("docker")
                    || iface.starts_with("br-")
                {
                    continue;
                }
                let f: Vec<u64> = data
                    .split_whitespace()
                    .filter_map(|x| x.parse().ok())
                    .collect();
                if f.len() >= 9 {
                    rx += f[0];
                    tx += f[8];
                }
            }
        }
        (rx, tx, Instant::now())
    }

    /// Host addresses; like `read_net`, /proc/1/net is the host namespace when the host's /proc is mounted.
    fn read_ips(&self) -> Vec<String> {
        if let Some(ip) = SERVER_IP.get().filter(|ip| !ip.is_empty()) {
            return vec![ip.clone()];
        }
        let dir = if self.path("1/net/fib_trie").exists() {
            "1/net"
        } else {
            "net"
        };
        let trie = self
            .read_text(&format!("{dir}/fib_trie"))
            .unwrap_or_default();
        let route = self.read_text(&format!("{dir}/route")).unwrap_or_default();
        local_ips(&trie, &route)
    }

    fn read_disk(&self) -> (u64, u64) {
        match nix::sys::statvfs::statvfs(&self.root_path) {
            Ok(s) => {
                let frag = s.fragment_size();
                let total = s.blocks() * frag;
                let avail = s.blocks_available() * frag;
                (total, total.saturating_sub(avail))
            }
            Err(_) => (0, 0),
        }
    }

    fn hostname(&self) -> String {
        std::fs::read_to_string(self.root_path.join("etc/hostname"))
            .map(|s| s.trim().to_string())
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                std::fs::read_to_string(Path::new("/proc/sys/kernel/hostname"))
                    .ok()
                    .map(|s| s.trim().to_string())
            })
            .unwrap_or_else(|| "host".into())
    }
}

fn is_container_iface(iface: &str) -> bool {
    iface.starts_with("veth") || iface.starts_with("docker") || iface.starts_with("br-")
}

/// Local IPv4 addresses from `/proc/net/fib_trie`, without loopback and without the addresses of
/// Docker networks (subnets of `docker*` / `br-*` / `veth*` interfaces in `/proc/net/route`).
fn local_ips(fib_trie: &str, route: &str) -> Vec<String> {
    // /proc/net/route prints addresses as little-endian hex.
    let hex = |s: &str| u32::from_str_radix(s, 16).ok().map(u32::swap_bytes);
    let container_nets: Vec<(u32, u32)> = route
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 8 || !is_container_iface(f[0]) {
                return None;
            }
            Some((hex(f[1])?, hex(f[7])?))
        })
        .collect();

    let mut ips: Vec<Ipv4Addr> = vec![];
    let mut last: Option<Ipv4Addr> = None;
    for line in fib_trie.lines() {
        let line = line.trim();
        if let Some(addr) = line.strip_prefix("|-- ") {
            last = addr.parse().ok();
        } else if line.starts_with("/32 host LOCAL")
            && let Some(ip) = last
        {
            let n = u32::from(ip);
            let container = container_nets
                .iter()
                .any(|(net, mask)| *mask != 0 && n & mask == *net);
            if !ip.is_loopback() && !container && !ips.contains(&ip) {
                ips.push(ip);
            }
        }
    }
    ips.iter().map(Ipv4Addr::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_ips_skip_loopback_and_docker_networks() {
        let trie = "Main:
  +-- 0.0.0.0/0 3 0 4
     |-- 0.0.0.0
        /0 universe UNICAST
           |-- 127.0.0.1
              /32 host LOCAL
           |-- 172.17.0.0
              /16 link UNICAST
           |-- 172.17.0.1
              /32 host LOCAL
        |-- 203.0.113.0
           /24 link UNICAST
        |-- 203.0.113.5
           /32 host LOCAL
Local:
        |-- 203.0.113.5
           /32 host LOCAL
";
        let route =
            "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
eth0\t00000000\t017100CB\t0003\t0\t0\t0\t00000000\t0\t0\t0
eth0\t007100CB\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0
docker0\t000011AC\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0
";
        assert_eq!(local_ips(trie, route), vec!["203.0.113.5"]);
        assert!(local_ips("", "").is_empty());
    }
}
