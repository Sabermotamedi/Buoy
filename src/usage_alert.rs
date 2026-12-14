//! Usage alerts: email when host CPU, RAM or disk stays above its limit, and again when it recovers.
//!
//! Two files in the data directory are shared with the UI (Usage alerts tab):
//! - `usage-alerts.json`: the alerts sent so far, written by the sampler;
//! - `alert-settings.json`: limits changed in the UI, read by the sampler before every sample.

use crate::config::MonitoringOptions;
use crate::report::{absolute, write_atomic};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resource {
    Cpu,
    Memory,
    Disk,
}

impl Resource {
    pub const ALL: [Resource; 3] = [Resource::Cpu, Resource::Memory, Resource::Disk];

    pub fn label(self) -> &'static str {
        match self {
            Resource::Cpu => "CPU",
            Resource::Memory => "RAM",
            Resource::Disk => "Disk",
        }
    }

    fn limit(self, opt: &MonitoringOptions) -> u8 {
        match self {
            Resource::Cpu => opt.cpu_alert_percent,
            Resource::Memory => opt.memory_alert_percent,
            Resource::Disk => opt.disk_alert_percent,
        }
    }
}

/// Current usage in percent, in `Resource::ALL` order.
#[derive(Debug, Clone, Copy)]
pub struct Usage {
    pub cpu: f64,
    pub memory: f64,
    pub disk: f64,
}

impl Usage {
    fn get(&self, r: Resource) -> f64 {
        match r {
            Resource::Cpu => self.cpu,
            Resource::Memory => self.memory,
            Resource::Disk => self.disk,
        }
    }
}

/// One resource that crossed its limit (either way) and stayed there long enough.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub resource: Resource,
    pub value: f64,
    pub limit: u8,
}

impl Reading {
    /// `CPU 96% (limit 90%)`
    pub fn text(&self) -> String {
        format!(
            "{} {:.0}% (limit {}%)",
            self.resource.label(),
            self.value,
            self.limit
        )
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Track {
    /// A HIGH alert was sent and no RECOVERED yet.
    alerting: bool,
    /// Which side of the limit is being timed (`true` = above) and since when. Set while usage is on
    /// the other side from `alerting`.
    since: Option<(bool, DateTime<Utc>)>,
}

/// Alert state per resource. Kept in memory only.
#[derive(Debug, Default)]
pub struct UsageAlerter {
    tracks: [Track; 3],
}

#[derive(Debug, Default, PartialEq)]
pub struct Changes {
    pub high: Vec<Reading>,
    pub recovered: Vec<Reading>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.high.is_empty() && self.recovered.is_empty()
    }
}

impl UsageAlerter {
    /// Alert only on state change, and only after usage has stayed on the other side of the limit
    /// for `AlertAfterSeconds`, so short spikes do not send email. A limit of 0 turns a resource off.
    pub fn evaluate(
        &mut self,
        usage: Usage,
        opt: &MonitoringOptions,
        now: DateTime<Utc>,
    ) -> Changes {
        let hold = Duration::seconds(opt.alert_after_seconds.min(i64::MAX as u64 / 1000) as i64);
        let mut changes = Changes::default();
        for (track, resource) in self.tracks.iter_mut().zip(Resource::ALL) {
            let limit = resource.limit(opt);
            if limit == 0 {
                *track = Track::default();
                continue;
            }
            let value = usage.get(resource);
            let over = value >= f64::from(limit);
            if over == track.alerting {
                track.since = None;
                continue;
            }
            // The clock restarts when usage changes side, so an alert never follows the previous one
            // without its own wait.
            let since = match track.since {
                Some((side, t)) if side == over => t,
                _ => now,
            };
            track.since = Some((over, since));
            if now - since >= hold {
                // `since` is kept, so after `undo` the next sample on the same side fires again.
                track.alerting = over;
                let reading = Reading {
                    resource,
                    value,
                    limit,
                };
                if over {
                    changes.high.push(reading);
                } else {
                    changes.recovered.push(reading);
                }
            }
        }
        changes
    }

    /// The email for `changes` was not sent: go back to the previous state so the next sample retries.
    pub fn undo(&mut self, changes: &Changes) {
        for r in changes.high.iter().chain(changes.recovered.iter()) {
            for (track, resource) in self.tracks.iter_mut().zip(Resource::ALL) {
                if resource == r.resource {
                    track.alerting = !track.alerting;
                }
            }
        }
    }
}

/// Limits changed in the UI. A missing value means "use the config".
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AlertSettings {
    pub cpu_percent: Option<u8>,
    pub memory_percent: Option<u8>,
    pub disk_percent: Option<u8>,
    pub after_seconds: Option<u64>,
}

impl AlertSettings {
    /// The config with the UI values on top.
    pub fn apply(&self, opt: &MonitoringOptions) -> MonitoringOptions {
        let mut out = opt.clone();
        if let Some(v) = self.cpu_percent {
            out.cpu_alert_percent = v.min(100);
        }
        if let Some(v) = self.memory_percent {
            out.memory_alert_percent = v.min(100);
        }
        if let Some(v) = self.disk_percent {
            out.disk_alert_percent = v.min(100);
        }
        if let Some(v) = self.after_seconds {
            out.alert_after_seconds = v;
        }
        out
    }
}

pub struct AlertSettingsStore {
    pub path: PathBuf,
}

impl AlertSettingsStore {
    pub fn new(path: &str) -> Self {
        Self {
            path: absolute(path),
        }
    }

    pub fn load(&self) -> AlertSettings {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, settings: &AlertSettings) -> anyhow::Result<()> {
        write_atomic(&self.path, &serde_json::to_string_pretty(settings)?)
    }
}

pub const MAX_EVENTS: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UsageEvent {
    pub time_utc: DateTime<Utc>,
    /// CPU | RAM | Disk
    pub resource: String,
    /// HIGH | RECOVERED
    pub kind: String,
    pub value: f64,
    pub limit: u8,
    pub email_sent: bool,
}

impl Default for UsageEvent {
    fn default() -> Self {
        Self {
            time_utc: DateTime::<Utc>::MIN_UTC,
            resource: String::new(),
            kind: String::new(),
            value: 0.0,
            limit: 0,
            email_sent: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UsageHistory {
    pub events: Vec<UsageEvent>,
}

impl UsageHistory {
    /// Adds one event per reading. An alert whose email failed is retried on every sample; such a
    /// `retry` updates the event of the first try instead of adding a new one each time.
    pub fn record(&mut self, changes: &Changes, email_sent: bool, retry: bool, now: DateTime<Utc>) {
        let items = changes
            .high
            .iter()
            .map(|r| (r, "HIGH"))
            .chain(changes.recovered.iter().map(|r| (r, "RECOVERED")));
        for (r, kind) in items {
            let label = r.resource.label();
            let last = self.events.iter_mut().rev().find(|e| e.resource == label);
            match last {
                Some(e) if retry && e.kind == kind && !e.email_sent => e.email_sent = email_sent,
                _ => self.events.push(UsageEvent {
                    time_utc: now,
                    resource: label.into(),
                    kind: kind.into(),
                    value: (r.value * 10.0).round() / 10.0,
                    limit: r.limit,
                    email_sent,
                }),
            }
        }
        if self.events.len() > MAX_EVENTS {
            let excess = self.events.len() - MAX_EVENTS;
            self.events.drain(0..excess);
        }
    }
}

pub struct UsageHistoryStore {
    pub path: PathBuf,
}

impl UsageHistoryStore {
    pub fn new(path: &str) -> Self {
        Self {
            path: absolute(path),
        }
    }

    pub fn load(&self) -> UsageHistory {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, history: &UsageHistory) -> anyhow::Result<()> {
        write_atomic(&self.path, &serde_json::to_string_pretty(history)?)
    }
}

/// `CPU 90% · RAM 90% · Disk 90% · after 5m` (for logs and the UI).
pub fn limits_text(opt: &MonitoringOptions) -> String {
    let mut parts: Vec<String> = Resource::ALL
        .iter()
        .map(|r| match r.limit(opt) {
            0 => format!("{} off", r.label()),
            l => format!("{} {l}%", r.label()),
        })
        .collect();
    parts.push(format!("after {}s", opt.alert_after_seconds));
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opt() -> MonitoringOptions {
        MonitoringOptions {
            cpu_alert_percent: 90,
            memory_alert_percent: 80,
            disk_alert_percent: 0,
            alert_after_seconds: 120,
            ..Default::default()
        }
    }

    fn usage(cpu: f64, memory: f64, disk: f64) -> Usage {
        Usage { cpu, memory, disk }
    }

    #[test]
    fn alerts_after_sustained_breach_and_on_recovery() {
        let opt = opt();
        let t0 = Utc::now();
        let at = |s: i64| t0 + Duration::seconds(s);
        let mut a = UsageAlerter::default();

        // Below the limit: nothing.
        assert!(a.evaluate(usage(50.0, 50.0, 50.0), &opt, at(0)).is_empty());
        // Over, but not long enough yet.
        assert!(a.evaluate(usage(95.0, 50.0, 50.0), &opt, at(60)).is_empty());
        assert!(
            a.evaluate(usage(95.0, 50.0, 50.0), &opt, at(120))
                .is_empty()
        );
        // Sustained -> one HIGH alert.
        let c = a.evaluate(usage(96.0, 50.0, 50.0), &opt, at(180));
        assert_eq!(c.high.len(), 1);
        assert_eq!(c.high[0].text(), "CPU 96% (limit 90%)");
        assert!(c.recovered.is_empty());
        // Still over -> no repeat.
        assert!(
            a.evaluate(usage(99.0, 50.0, 50.0), &opt, at(240))
                .is_empty()
        );
        // Back under, but not long enough yet.
        assert!(
            a.evaluate(usage(40.0, 50.0, 50.0), &opt, at(300))
                .is_empty()
        );
        // Sustained under -> one RECOVERED alert.
        let c = a.evaluate(usage(40.0, 50.0, 50.0), &opt, at(420));
        assert!(c.high.is_empty());
        assert_eq!(c.recovered[0].resource, Resource::Cpu);
        assert!(
            a.evaluate(usage(40.0, 50.0, 50.0), &opt, at(480))
                .is_empty()
        );
    }

    #[test]
    fn short_spike_does_not_alert() {
        let opt = opt();
        let t0 = Utc::now();
        let at = |s: i64| t0 + Duration::seconds(s);
        let mut a = UsageAlerter::default();
        assert!(a.evaluate(usage(99.0, 50.0, 50.0), &opt, at(0)).is_empty());
        assert!(a.evaluate(usage(10.0, 50.0, 50.0), &opt, at(60)).is_empty());
        // The clock restarts after the dip.
        assert!(
            a.evaluate(usage(99.0, 50.0, 50.0), &opt, at(120))
                .is_empty()
        );
        assert!(
            a.evaluate(usage(99.0, 50.0, 50.0), &opt, at(180))
                .is_empty()
        );
        assert_eq!(
            a.evaluate(usage(99.0, 50.0, 50.0), &opt, at(240))
                .high
                .len(),
            1
        );
    }

    #[test]
    fn zero_limit_is_off_and_zero_delay_is_immediate() {
        let mut opt = opt();
        opt.alert_after_seconds = 0;
        let now = Utc::now();
        let mut a = UsageAlerter::default();
        // Disk limit is 0 (off); CPU and RAM alert on the first sample.
        let c = a.evaluate(usage(95.0, 85.0, 100.0), &opt, now);
        let names: Vec<_> = c.high.iter().map(|r| r.resource).collect();
        assert_eq!(names, vec![Resource::Cpu, Resource::Memory]);
    }

    #[test]
    fn failed_email_is_retried() {
        let mut opt = opt();
        opt.alert_after_seconds = 0;
        let now = Utc::now();
        let mut a = UsageAlerter::default();
        let c = a.evaluate(usage(95.0, 50.0, 50.0), &opt, now);
        assert_eq!(c.high.len(), 1);
        a.undo(&c);
        let again = a.evaluate(usage(95.0, 50.0, 50.0), &opt, now + Duration::seconds(60));
        assert_eq!(again.high.len(), 1);
        assert!(
            a.evaluate(usage(95.0, 50.0, 50.0), &opt, now + Duration::seconds(120))
                .is_empty()
        );
    }

    #[test]
    fn hovering_around_the_limit_does_not_flap() {
        let opt = opt();
        let t0 = Utc::now();
        let at = |s: i64| t0 + Duration::seconds(s);
        let over = usage(95.0, 50.0, 50.0);
        let under = usage(40.0, 50.0, 50.0);
        let mut a = UsageAlerter::default();
        a.evaluate(over, &opt, at(0));
        a.evaluate(over, &opt, at(60));
        assert_eq!(a.evaluate(over, &opt, at(120)).high.len(), 1);
        // Right after HIGH: under and over alternate -> nothing, each side needs its own wait.
        assert!(a.evaluate(under, &opt, at(180)).is_empty());
        assert!(a.evaluate(over, &opt, at(240)).is_empty());
        assert!(a.evaluate(under, &opt, at(300)).is_empty());
        assert!(a.evaluate(under, &opt, at(360)).is_empty());
        assert_eq!(a.evaluate(under, &opt, at(420)).recovered.len(), 1);
        // Right after RECOVERED: an over sample -> nothing.
        assert!(a.evaluate(over, &opt, at(480)).is_empty());
        assert!(a.evaluate(under, &opt, at(540)).is_empty());
    }

    #[test]
    fn failed_email_is_retried_with_a_wait_configured() {
        let opt = opt();
        let t0 = Utc::now();
        let at = |s: i64| t0 + Duration::seconds(s);
        let over = usage(95.0, 50.0, 50.0);
        let mut a = UsageAlerter::default();
        a.evaluate(over, &opt, at(0));
        let c = a.evaluate(over, &opt, at(120));
        assert_eq!(c.high.len(), 1);
        a.undo(&c);
        assert_eq!(a.evaluate(over, &opt, at(180)).high.len(), 1);
        assert!(a.evaluate(over, &opt, at(240)).is_empty());
    }

    #[test]
    fn ui_settings_go_on_top_of_the_config() {
        let opt = opt();
        assert_eq!(
            limits_text(&AlertSettings::default().apply(&opt)),
            limits_text(&opt)
        );
        let s: AlertSettings =
            serde_json::from_str(r#"{"CpuPercent":70,"DiskPercent":250,"AfterSeconds":600}"#)
                .unwrap();
        assert_eq!(
            limits_text(&s.apply(&opt)),
            "CPU 70% · RAM 80% · Disk 100% · after 600s"
        );
    }

    #[test]
    fn history_keeps_one_event_per_alert() {
        let now = Utc::now();
        let reading = |value| Reading {
            resource: Resource::Cpu,
            value,
            limit: 90,
        };
        let high = Changes {
            high: vec![reading(95.26)],
            recovered: vec![],
        };
        let ok = Changes {
            high: vec![],
            recovered: vec![reading(40.0)],
        };
        let mut h = UsageHistory::default();
        // Email fails twice, then works: still one event, now marked sent.
        h.record(&high, false, false, now);
        h.record(&high, false, true, now);
        h.record(&high, true, true, now);
        assert_eq!(h.events.len(), 1);
        assert!(h.events[0].email_sent);
        assert_eq!(
            (h.events[0].value, h.events[0].kind.as_str()),
            (95.3, "HIGH")
        );
        h.record(&ok, true, false, now);
        h.record(&high, false, false, now);
        // Not a retry (e.g. log only, after a restart): a new alert gets its own event.
        h.record(&high, false, false, now);
        let kinds: Vec<_> = h.events.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["HIGH", "RECOVERED", "HIGH", "HIGH"]);

        for _ in 0..MAX_EVENTS {
            h.record(&ok, true, false, now);
            h.record(&high, true, false, now);
        }
        assert_eq!(h.events.len(), MAX_EVENTS);
    }

    #[test]
    fn limits_text_shows_off() {
        assert_eq!(
            limits_text(&opt()),
            "CPU 90% · RAM 80% · Disk off · after 120s"
        );
    }
}
