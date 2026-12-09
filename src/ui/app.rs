//! UI state, background data tasks and key handling.

use crate::checker::{CheckResult, Checker};
use crate::config::Settings;
use crate::docker::{ContainerUsage, DockerStatsReader};
use crate::email::EmailSender;
use crate::host::{HostMetricsReader, HostSnapshot};
use crate::metrics::{MetricsHistory, MetricsStore};
use crate::report::{Report, ReportStore};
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

pub enum Msg {
    Host(HostSnapshot),
    Containers(Result<Vec<ContainerUsage>, String>),
    Manual(usize, CheckResult),
    EmailDone(Result<(), String>),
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
        let domains = self.all_targets();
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
    pub fn all_targets(&self) -> Vec<crate::config::DomainTarget> {
        let mut out = self.settings.health_check.domains.clone();
        for d in &self.report.domains {
            if !out.iter().any(|t| t.url == d.url) {
                out.push(crate::config::DomainTarget {
                    url: d.url.clone(),
                    container: d.container.clone(),
                    ..Default::default()
                });
            }
        }
        out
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
