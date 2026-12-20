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
use crate::usage_alert::{AlertSettings, AlertSettingsStore, UsageHistory, UsageHistoryStore};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use std::cell::RefCell;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

pub const TABS: [&str; 7] = [
    "Domains",
    "VPS live",
    "Containers",
    "History",
    "Email",
    "Config",
    "Usage alerts",
];
/// Rows of the Usage alerts tab that can be changed: three limits (percent) and the wait (minutes).
pub const ALERT_ROWS: [&str; 4] = ["CPU limit", "RAM limit", "Disk limit", "Wait before alert"];
const MAX_WAIT_MINUTES: u64 = 1440;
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

/// Screen areas from the last draw, so mouse clicks can be mapped to tabs and table rows.
#[derive(Default)]
pub struct HitAreas {
    /// Each tab title's area, in tab order.
    pub tabs: Vec<Rect>,
    /// The selectable table on the current tab (inside its border, header row included)
    /// and its scroll offset.
    pub table: Option<(Rect, usize)>,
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

    pub alert_settings_store: AlertSettingsStore,
    /// Limits changed here (on top of the config).
    pub alert_settings: AlertSettings,
    pub usage_history_store: UsageHistoryStore,
    pub usage_history: UsageHistory,
    pub alert_sel: usize,
    /// The number being typed for the selected row. None = not editing.
    pub alert_edit: Option<String>,

    /// Filled in by the views on every draw.
    pub hit: RefCell<HitAreas>,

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
        let alert_settings_store =
            AlertSettingsStore::new(&settings.monitoring.alert_settings_path);
        let alert_settings = alert_settings_store.load();
        let usage_history_store = UsageHistoryStore::new(&settings.monitoring.alert_history_path);
        let usage_history = usage_history_store.load();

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
            alert_settings_store,
            alert_settings,
            usage_history_store,
            usage_history,
            alert_sel: 0,
            alert_edit: None,
            hit: RefCell::default(),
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
            self.alert_settings = self.alert_settings_store.load();
            self.usage_history = self.usage_history_store.load();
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

        if let Some(input) = &mut self.alert_edit {
            match key.code {
                KeyCode::Esc => self.alert_edit = None,
                KeyCode::Enter => self.save_alert_edit(),
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char(c) if c.is_ascii_digit() && input.len() < 4 => input.push(c),
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Esc if self.manual.is_some() => self.manual = None,
            KeyCode::Char(c @ '1'..='7') => self.tab = c as usize - '1' as usize,
            KeyCode::Tab | KeyCode::Right => self.tab = (self.tab + 1) % TABS.len(),
            KeyCode::BackTab | KeyCode::Left => self.tab = (self.tab + TABS.len() - 1) % TABS.len(),
            _ => self.on_tab_key(key.code),
        }
    }

    /// Click a tab to open it, click a row to select it, scroll the wheel to move the selection.
    pub fn on_mouse(&mut self, ev: MouseEvent) {
        if self.email_editing || self.alert_edit.is_some() {
            return;
        }
        let pos = Position::new(ev.column, ev.row);
        match ev.kind {
            MouseEventKind::ScrollDown => self.on_tab_key(KeyCode::Down),
            MouseEventKind::ScrollUp => self.on_tab_key(KeyCode::Up),
            MouseEventKind::Down(MouseButton::Left) => {
                let hit = self.hit.borrow();
                if let Some(tab) = hit.tabs.iter().position(|r| r.contains(pos)) {
                    drop(hit);
                    self.tab = tab;
                    return;
                }
                // The first line of the table area is the header; rows start below it.
                let row = hit
                    .table
                    .filter(|(area, _)| area.contains(pos) && pos.y > area.y)
                    .map(|(area, offset)| offset + usize::from(pos.y - area.y - 1));
                drop(hit);
                if let Some(row) = row {
                    match self.tab {
                        0 => self.domain_sel = row.min(self.domain_rows().len().saturating_sub(1)),
                        2 => {
                            self.container_sel =
                                row.min(self.sorted_containers().len().saturating_sub(1))
                        }
                        6 => self.alert_sel = row.min(ALERT_ROWS.len() - 1),
                        _ => {}
                    }
                }
            }
            _ => {}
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
            (6, KeyCode::Down | KeyCode::Char('j')) => {
                self.alert_sel = step(self.alert_sel, 1, ALERT_ROWS.len())
            }
            (6, KeyCode::Up | KeyCode::Char('k')) => {
                self.alert_sel = step(self.alert_sel, -1, ALERT_ROWS.len())
            }
            (6, KeyCode::Enter | KeyCode::Char('e')) => self.alert_edit = Some(String::new()),
            (6, KeyCode::Char('d')) => self.reset_alert_setting(),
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
                    discovered: true,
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

    /// The limits in use: the config with the values changed here on top.
    pub fn alert_limits(&self) -> crate::config::MonitoringOptions {
        self.alert_settings.apply(&self.settings.monitoring)
    }

    /// Value of a row of the Usage alerts tab: percent for the limits, minutes for the wait.
    pub fn alert_value(&self, row: usize) -> u64 {
        let o = self.alert_limits();
        match row {
            0 => o.cpu_alert_percent.into(),
            1 => o.memory_alert_percent.into(),
            2 => o.disk_alert_percent.into(),
            _ => o.alert_after_seconds / 60,
        }
    }

    /// True when the row was changed here (not the config value).
    pub fn alert_changed_here(&self, row: usize) -> bool {
        let s = &self.alert_settings;
        match row {
            0 => s.cpu_percent.is_some(),
            1 => s.memory_percent.is_some(),
            2 => s.disk_percent.is_some(),
            _ => s.after_seconds.is_some(),
        }
    }

    fn save_alert_edit(&mut self) {
        let row = self.alert_sel;
        let is_wait = row == 3;
        let text = self.alert_edit.clone().unwrap_or_default();
        if text.is_empty() {
            self.alert_edit = None; // nothing typed: keep the value
            return;
        }
        let max = if is_wait { MAX_WAIT_MINUTES } else { 100 };
        let value = match text.parse::<u64>() {
            Ok(v) if v <= max => v,
            _ if is_wait => {
                return self.say(format!("Enter minutes, 0 to {MAX_WAIT_MINUTES}"));
            }
            _ => return self.say("Enter a percentage, 0 to 100 (0 = off)".into()),
        };
        let name = ALERT_ROWS[row];
        let done = match (is_wait, value) {
            (true, 0) => "Usage alerts are sent as soon as usage is above the limit".to_string(),
            (true, v) => format!("Usage alerts are sent after {v} min above the limit"),
            (false, 0) => format!("{name}: alert turned off"),
            (false, v) => format!("{name} set to {v}%"),
        };
        self.write_alert_setting(row, Some(value), done);
        self.alert_edit = None;
    }

    fn reset_alert_setting(&mut self) {
        let row = self.alert_sel;
        if !self.alert_changed_here(row) {
            return self.say(format!("{} already uses the config value", ALERT_ROWS[row]));
        }
        let done = format!("{} is back to the config value", ALERT_ROWS[row]);
        self.write_alert_setting(row, None, done);
    }

    /// Saves one row to `alert-settings.json`; the sampler reads it before its next sample.
    fn write_alert_setting(&mut self, row: usize, value: Option<u64>, done: String) {
        let mut s = self.alert_settings_store.load();
        let percent = value.map(|v| v.min(100) as u8);
        match row {
            0 => s.cpu_percent = percent,
            1 => s.memory_percent = percent,
            2 => s.disk_percent = percent,
            _ => s.after_seconds = value.map(|v| v * 60),
        }
        match self.alert_settings_store.save(&s) {
            Ok(()) => self.say(format!("{done} - used from the next sample")),
            Err(e) => self.say(format!(
                "Cannot save {}: {e}",
                self.alert_settings_store.path.display()
            )),
        }
        self.alert_settings = self.alert_settings_store.load();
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

    #[test]
    fn mouse_clicks_tabs_and_rows_and_wheel_scrolls() {
        use ratatui::{Terminal, backend::TestBackend};
        let mouse = |kind, column, row| MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(Settings::default(), tx);
        let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
        terminal
            .draw(|f| super::super::views::draw(f, &app))
            .unwrap();

        // Click the "7 Usage alerts" tab title.
        let tab7 = app.hit.borrow().tabs[6];
        app.on_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            tab7.x + 1,
            tab7.y,
        ));
        assert_eq!(app.tab, 6);
        terminal
            .draw(|f| super::super::views::draw(f, &app))
            .unwrap();

        // Click the third row (below the header line).
        let (table, _) = app.hit.borrow().table.unwrap();
        app.on_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            table.x + 2,
            table.y + 3,
        ));
        assert_eq!(app.alert_sel, 2);
        // Clicking the header changes nothing.
        app.on_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            table.x + 2,
            table.y,
        ));
        assert_eq!(app.alert_sel, 2);

        app.on_mouse(mouse(MouseEventKind::ScrollDown, 0, 0));
        assert_eq!(app.alert_sel, 3);
        app.on_mouse(mouse(MouseEventKind::ScrollUp, 0, 0));
        assert_eq!(app.alert_sel, 2);
    }

    #[test]
    fn alerts_tab_changes_and_resets_limits() {
        let dir = std::env::temp_dir().join(format!("buoy-ui-alerts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = |name: &str| -> String { dir.join(name).to_string_lossy().into() };
        let mut settings = Settings::default();
        settings.health_check.report_path = path("report.json");
        settings.monitoring.alert_settings_path = path("alert-settings.json");
        settings.monitoring.alert_history_path = path("usage-alerts.json");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(settings, tx);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let backspace = KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE);

        // CPU limit: 90 -> 75. While typing, 'q' and tab keys do not leave the field.
        app.on_key(key('7'));
        assert_eq!(app.tab, 6);
        app.on_key(key('e'));
        assert_eq!(app.alert_edit.as_deref(), Some(""));
        for c in ['7', 'q', '5'] {
            app.on_key(key(c));
        }
        app.on_key(enter);
        assert!(!app.quit && app.alert_edit.is_none());
        assert_eq!(app.alert_limits().cpu_alert_percent, 75);

        // Over 100 is refused and the field stays open.
        app.on_key(key('e'));
        for c in ['1', '0', '1'] {
            app.on_key(key(c));
        }
        app.on_key(enter);
        assert_eq!(app.alert_edit.as_deref(), Some("101"));
        app.on_key(backspace);
        app.on_key(backspace);
        app.on_key(backspace);
        app.on_key(enter); // empty: closes without a change
        assert!(app.alert_edit.is_none());
        assert_eq!(app.alert_limits().cpu_alert_percent, 75);
        app.on_key(key('e'));
        app.on_key(key('5'));
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.alert_limits().cpu_alert_percent, 75);

        // Wait: 5 min -> 10 min, saved in seconds for the sampler.
        for _ in 0..3 {
            app.on_key(key('j'));
        }
        app.on_key(enter);
        app.on_key(key('1'));
        app.on_key(key('0'));
        app.on_key(enter);
        let saved = app.alert_settings_store.load();
        assert_eq!(
            (saved.cpu_percent, saved.after_seconds),
            (Some(75), Some(600))
        );
        assert_eq!(saved.memory_percent, None);

        // d: back to the config value.
        app.on_key(key('d'));
        assert_eq!(app.alert_limits().alert_after_seconds, 300);
        assert_eq!(app.alert_settings_store.load().cpu_percent, Some(75));
        let _ = std::fs::remove_dir_all(dir);
    }
}
