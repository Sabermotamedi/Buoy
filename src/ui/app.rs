//! UI state, background data tasks and key handling.

use crate::checker::{CheckResult, Checker};
use crate::config::DomainTarget;
use crate::config::Settings;
use crate::docker::{ContainerUsage, DockerStatsReader};
use crate::email::EmailSender;
use crate::host::{HostMetricsReader, HostSnapshot};
use crate::ignore::{IgnoreList, IgnoreStore, Reason};
use crate::metrics::{MetricsHistory, MetricsStore};
use crate::report::{DomainStatus, Report, ReportStore};
use crate::templates;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

pub const TABS: [&str; 6] = [
    "Domains",
    "VPS live",
    "Containers",
    "History",
    "Email",
    "Config",
];
pub const TREND_LEN: usize = 120;

/// One line of the Domains tab: an active site (with its last result), or an ignored one.
#[derive(Debug, Clone)]
pub struct DomainRow {
    pub url: String,
    pub container: String,
    pub status: Option<DomainStatus>,
    pub ignored: Option<Reason>,
}

pub enum Msg {
    Host(HostSnapshot),
    Containers(Result<Vec<ContainerUsage>, String>),
    Manual(usize, CheckResult),
    EmailDone(Result<(), String>),
    Discovered(Result<String, String>),
}

pub struct App {
    pub settings: Settings,
    pub tab: usize,
    pub quit: bool,

    pub report_store: ReportStore,
    pub report: Report,
    pub metrics_store: MetricsStore,
    pub history: MetricsHistory,
    last_disk_reload: Instant,

    pub host: Option<HostSnapshot>,
    pub cpu_trend: Vec<f64>,
    pub mem_trend: Vec<f64>,
    pub rx_trend: Vec<f64>,
    pub tx_trend: Vec<f64>,
    pub containers: Option<Result<Vec<ContainerUsage>, String>>,

    /// Manual "run checks now" results (not saved, no email). None = showing the report.
    pub manual: Option<Vec<Option<CheckResult>>>,
    /// URLs of the current manual check (configured + discovered ones from the report).
    pub manual_targets: Vec<crate::config::DomainTarget>,

    pub history_hours: i64,

    pub ignore_store: IgnoreStore,
    pub ignore_list: IgnoreList,
    pub domain_sel: usize,
    pub container_sel: usize,
    /// Short message in the footer (e.g. "Ignored …"), shown for a few seconds.
    pub notice: Option<(String, Instant)>,
    pub discovered_store: crate::discovery::DiscoveredStore,
    pub discovered: crate::discovery::Discovered,
    pub discovering: bool,

    pub email_input: String,
    pub email_editing: bool,
    pub email_sample: bool,
    pub email_sending: bool,
    pub email_status: Option<Result<String, String>>,

    tx: UnboundedSender<Msg>,
}

impl App {
    pub fn new(settings: Settings, tx: UnboundedSender<Msg>) -> Self {
        let report_store = ReportStore::new(&settings.health_check.report_path);
        let metrics_store = MetricsStore::new(&settings.monitoring.history_path);
        let report = report_store.load();
        let ignore_store = IgnoreStore::new(&settings.health_check.ignore_path);
        let ignore_list = ignore_store.load();
        let discovered_store =
            crate::discovery::DiscoveredStore::new(&settings.discovery.discovered_path);
        let discovered = discovered_store.load();
        let history = metrics_store.load();

        // Seed the live trends with recent history so sparklines are not empty at start.
        let recent: Vec<_> = history
            .points
            .iter()
            .rev()
            .take(60)
            .rev()
            .cloned()
            .collect();
        let email_input = settings.health_check.recipients.join(", ");

        Self {
            tab: 0,
            quit: false,
            report_store,
            report,
            metrics_store,
            history,
            last_disk_reload: Instant::now(),
            host: None,
            cpu_trend: recent.iter().map(|p| p.cpu).collect(),
            mem_trend: recent.iter().map(|p| p.mem).collect(),
            rx_trend: recent.iter().map(|p| p.net_rx).collect(),
            tx_trend: recent.iter().map(|p| p.net_tx).collect(),
            containers: None,
            manual: None,
            manual_targets: vec![],
            history_hours: 1,
            ignore_store,
            ignore_list,
            domain_sel: 0,
            container_sel: 0,
            notice: None,
            discovered_store,
            discovered,
            discovering: false,
            email_input,
            email_editing: false,
            email_sample: false,
            email_sending: false,
            email_status: None,
            settings,
            tx,
        }
    }

    /// Host every 2 s, containers every 4 s, in the background.
    pub fn start_background(&self) {
        let tx = self.tx.clone();
        let opt = self.settings.monitoring.clone();
        tokio::spawn(async move {
            let mut host = HostMetricsReader::new(&opt);
            let mut docker: Option<DockerStatsReader> = None;
            let mut tick: u64 = 0;
            loop {
                if let Ok(h) = tokio::task::block_in_place(|| host.read())
                    && tx.send(Msg::Host(h)).is_err()
                {
                    return;
                }
                if tick.is_multiple_of(2) {
                    if docker.is_none() {
                        docker = DockerStatsReader::connect(&opt.docker_endpoint).await.ok();
                    }
                    let result = match &docker {
                        Some(d) => d.read(true).await.map_err(|e| format!("{e:#}")),
                        None => Err(format!("cannot connect to {}", opt.docker_endpoint)),
                    };
                    if result.is_err() {
                        docker = None;
                    }
                    if tx.send(Msg::Containers(result)).is_err() {
                        return;
                    }
                }
                tick += 1;
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }

    pub fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Host(h) => {
                push(&mut self.cpu_trend, h.cpu_percent);
                push(&mut self.mem_trend, h.mem_percent());
                push(&mut self.rx_trend, h.net_rx_per_sec);
                push(&mut self.tx_trend, h.net_tx_per_sec);
                self.host = Some(h);
            }
            Msg::Containers(c) => self.containers = Some(c),
            Msg::Manual(i, r) => {
                if let Some(slot) = self.manual.as_mut().and_then(|m| m.get_mut(i)) {
                    *slot = Some(r);
                }
            }
            Msg::Discovered(r) => {
                self.discovering = false;
                self.discovered = self.discovered_store.load();
                self.say(match r {
                    Ok(t) => format!("Discovery: {t} - checked from the next run"),
                    Err(e) => format!("Discovery failed: {e}"),
                });
            }
            Msg::EmailDone(r) => {
                self.email_sending = false;
                self.email_status = Some(r.map(|_| "Test email sent successfully.".to_string()));
            }
        }
    }

    /// Re-read report.json / metrics.json written by the monitor (every 5 s).
    pub fn reload_files(&mut self) {
        if self.last_disk_reload.elapsed() >= Duration::from_secs(5) {
            self.report = self.report_store.load();
            self.history = self.metrics_store.load();
            self.ignore_list = self.ignore_store.load();
            self.discovered = self.discovered_store.load();
            self.last_disk_reload = Instant::now();
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }

        if self.email_editing {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => self.email_editing = false,
                KeyCode::Backspace => {
                    self.email_input.pop();
                }
                KeyCode::Char(c) => self.email_input.push(c),
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Esc if self.manual.is_some() => self.manual = None,
            KeyCode::Char(c @ '1'..='6') => self.tab = c as usize - '1' as usize,
            KeyCode::Tab | KeyCode::Right => self.tab = (self.tab + 1) % TABS.len(),
            KeyCode::BackTab | KeyCode::Left => self.tab = (self.tab + TABS.len() - 1) % TABS.len(),
            _ => self.on_tab_key(key.code),
        }
    }

    fn on_tab_key(&mut self, code: KeyCode) {
        match (self.tab, code) {
            (0, KeyCode::Char('r')) => self.run_checks(),
            (0, KeyCode::Down | KeyCode::Char('j')) => {
                self.domain_sel = step(self.domain_sel, 1, self.domain_rows().len())
            }
            (0, KeyCode::Up | KeyCode::Char('k')) => {
                self.domain_sel = step(self.domain_sel, -1, self.domain_rows().len())
            }
            (0, KeyCode::Char('i' | ' ')) if self.manual.is_none() => self.toggle_domain(),
            (0, KeyCode::Char('d')) => self.run_discovery(),
            (2, KeyCode::Down | KeyCode::Char('j')) => {
                self.container_sel = step(self.container_sel, 1, self.sorted_containers().len())
            }
            (2, KeyCode::Up | KeyCode::Char('k')) => {
                self.container_sel = step(self.container_sel, -1, self.sorted_containers().len())
            }
            (2, KeyCode::Char('i' | ' ')) => self.toggle_container(),
            (3, KeyCode::Char('h')) => {
                self.history_hours = match self.history_hours {
                    1 => 6,
                    6 => 24,
                    _ => 1,
                };
            }
            (4, KeyCode::Char('e')) => self.email_editing = true,
            (4, KeyCode::Char('s')) => self.email_sample = !self.email_sample,
            (4, KeyCode::Enter) => self.send_test_email(),
            _ => {}
        }
    }

    fn run_checks(&mut self) {
        let ignore = &self.settings.health_check.ignore;
        let domains: Vec<DomainTarget> = self
            .all_targets()
            .into_iter()
            .filter(|d| crate::ignore::reason(d, ignore, &self.ignore_list).is_none())
            .collect();
        self.manual_targets = domains.clone();
        self.manual = Some(vec![None; domains.len()]);
        let checker = match Checker::new(&self.settings.health_check) {
            Ok(c) => c,
            Err(_) => return,
        };
        for (i, d) in domains.into_iter().enumerate() {
            let tx = self.tx.clone();
            let checker = checker.clone();
            tokio::spawn(async move {
                let r = checker.check(&d).await;
                let _ = tx.send(Msg::Manual(i, r));
            });
        }
    }

    /// Configured domains plus discovered ones the monitor has checked (they are in the report).
    /// Configured sites plus discovered and ignored ones the monitor reported.
    pub fn all_targets(&self) -> Vec<DomainTarget> {
        let mut out = if self.settings.discovery.enabled {
            crate::discovery::merge(&self.settings.health_check.domains, &self.discovered.sites)
        } else {
            self.settings.health_check.domains.clone()
        };
        let more = self
            .report
            .domains
            .iter()
            .map(|d| (&d.url, &d.container))
            .chain(self.report.ignored.iter().map(|d| (&d.url, &d.container)));
        for (url, container) in more {
            if !out.iter().any(|t| &t.url == url) {
                // Not configured, so the monitor got it from discovery: served by this server.
                out.push(DomainTarget {
                    url: url.clone(),
                    container: container.clone(),
                    local: true,
                    ..Default::default()
                });
            }
        }
        out
    }

    /// Rows of the Domains tab: down first, then up, then waiting, then ignored.
    pub fn domain_rows(&self) -> Vec<DomainRow> {
        let ignore = &self.settings.health_check.ignore;
        let mut rows: Vec<DomainRow> = self
            .all_targets()
            .into_iter()
            .map(|d| DomainRow {
                ignored: crate::ignore::reason(&d, ignore, &self.ignore_list),
                status: self.report.domains.iter().find(|s| s.url == d.url).cloned(),
                url: d.url,
                container: d.container,
            })
            .collect();
        let rank = |r: &DomainRow| match (&r.ignored, &r.status) {
            (Some(_), _) => 3,
            (None, None) => 2,
            (None, Some(s)) if s.healthy => 1,
            _ => 0,
        };
        rows.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a.url.cmp(&b.url)));
        rows
    }

    /// Containers in the order shown in the Containers tab.
    pub fn sorted_containers(&self) -> Vec<&ContainerUsage> {
        let mut list: Vec<&ContainerUsage> = match &self.containers {
            Some(Ok(l)) => l.iter().collect(),
            _ => vec![],
        };
        list.sort_by(|a, b| {
            b.running()
                .cmp(&a.running())
                .then(b.mem_used.cmp(&a.mem_used))
                .then(a.name.cmp(&b.name))
        });
        list
    }

    pub fn container_ignored(&self, name: &str) -> Option<Reason> {
        if crate::ignore::container_ignored_by_config(name, &self.settings.health_check.ignore) {
            Some(Reason::Config)
        } else if self.ignore_list.containers.iter().any(|c| c == name) {
            Some(Reason::Container)
        } else {
            None
        }
    }

    fn run_discovery(&mut self) {
        if self.discovering {
            return;
        }
        if !self.settings.discovery.enabled {
            self.say("Auto-discovery is off (Discovery.Enabled=false)".into());
            return;
        }
        self.discovering = true;
        self.say("Discovering sites…".into());
        let settings = self.settings.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = crate::discovery::run_and_save(&settings)
                .await
                .map(|s| s.text())
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Discovered(r));
        });
    }

    fn say(&mut self, text: String) {
        self.notice = Some((text, Instant::now()));
    }

    fn toggle_domain(&mut self) {
        let rows = self.domain_rows();
        let Some(row) = rows.get(self.domain_sel.min(rows.len().saturating_sub(1))) else {
            return;
        };
        match row.ignored {
            Some(Reason::Config) => self.say(format!(
                "{} is ignored in the config (HealthCheck.Ignore) - change it there",
                row.url
            )),
            Some(Reason::Container) => self.say(format!(
                "{} is ignored with its container '{}' - press i on it in tab 3",
                row.url, row.container
            )),
            _ => match self.ignore_store.toggle_url(&row.url) {
                Ok(true) => self.say(format!(
                    "Ignored {} - not checked from the next run",
                    row.url
                )),
                Ok(false) => self.say(format!("{} is checked again from the next run", row.url)),
                Err(e) => self.say(format!(
                    "Cannot save {}: {e}",
                    self.ignore_store.path.display()
                )),
            },
        }
        self.ignore_list = self.ignore_store.load();
    }

    fn toggle_container(&mut self) {
        let Some(name) = self
            .sorted_containers()
            .get(self.container_sel)
            .map(|c| c.name.clone())
        else {
            return;
        };
        if self.container_ignored(&name) == Some(Reason::Config) {
            self.say(format!(
                "'{name}' is ignored in the config (HealthCheck.Ignore) - change it there"
            ));
            return;
        }
        match self.ignore_store.toggle_container(&name) {
            Ok(true) => self.say(format!(
                "Ignored the sites of '{name}' - not checked from the next run"
            )),
            Ok(false) => self.say(format!(
                "Sites of '{name}' are checked again from the next run"
            )),
            Err(e) => self.say(format!(
                "Cannot save {}: {e}",
                self.ignore_store.path.display()
            )),
        }
        self.ignore_list = self.ignore_store.load();
    }

    pub fn recipients(&self) -> Vec<String> {
        self.email_input
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }

    fn send_test_email(&mut self) {
        if self.email_sending {
            return;
        }
        let recipients = self.recipients();
        if recipients.is_empty() {
            self.email_status = Some(Err("Enter at least one recipient (press e).".into()));
            return;
        }
        self.email_sending = true;
        self.email_status = None;

        let sender = EmailSender::new(self.settings.email_sender.clone());
        let (subject, html) = if self.email_sample {
            let (down, up) = templates::sample();
            (
                format!("[TEST] {}", templates::alert_subject(&down, &up)),
                templates::alert(&down, &up),
            )
        } else {
            (
                format!("✅ [TEST] {}", crate::config::app_name()),
                templates::test(self.settings.health_check.domains.len()),
            )
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = sender
                .send(&recipients, &subject, &html)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::EmailDone(r));
        });
    }
}

fn push(v: &mut Vec<f64>, value: f64) {
    v.push(value);
    if v.len() > TREND_LEN {
        v.remove(0);
    }
}

pub fn drain(app: &mut App, rx: &mut UnboundedReceiver<Msg>) {
    while let Ok(msg) = rx.try_recv() {
        app.handle(msg);
    }
}

fn step(sel: usize, delta: i64, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        (sel as i64 + delta).clamp(0, len as i64 - 1) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn i_key_ignores_selected_site_and_container() {
        let dir = std::env::temp_dir().join(format!("buoy-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut settings = Settings::default();
        settings.health_check.report_path = dir.join("report.json").to_string_lossy().into();
        settings.health_check.ignore_path = dir.join("ignored.json").to_string_lossy().into();
        settings.health_check.ignore = vec!["*.staging.example.com".into()];
        settings.health_check.domains = ["https://a.example.com", "https://b.staging.example.com"]
            .iter()
            .map(|u| DomainTarget {
                url: u.to_string(),
                container: "web".into(),
                ..Default::default()
            })
            .collect();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(settings, tx);

        // Row 0 = a.example.com (waiting), row 1 = staging (ignored by config).
        app.on_key(key('i'));
        assert_eq!(app.ignore_list.urls, ["https://a.example.com"]);
        app.on_key(key('j'));
        app.on_key(key('i'));
        assert!(
            app.notice
                .as_ref()
                .unwrap()
                .0
                .contains("ignored in the config")
        );
        assert_eq!(app.ignore_list.urls.len(), 1);
        app.on_key(key('k'));
        app.on_key(key('i'));
        assert!(app.ignore_list.urls.is_empty());

        // Containers tab: ignore the sites of "web".
        app.containers = Some(Ok(vec![ContainerUsage {
            name: "web".into(),
            state: "running".into(),
            ..Default::default()
        }]));
        app.on_key(key('3'));
        app.on_key(key('i'));
        assert_eq!(app.ignore_list.containers, ["web"]);
        assert_eq!(app.domain_rows()[0].ignored, Some(Reason::Container));
        let _ = std::fs::remove_dir_all(dir);
    }
}
