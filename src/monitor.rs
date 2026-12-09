//! Domain monitor: check every interval, email on state change, keep data/report.json.

use crate::checker::{CheckResult, Checker};
use crate::config::Settings;
use crate::email::EmailSender;
use crate::report::{AlertEvent, DomainStatus, ReportStore};
use crate::templates;
use chrono::Utc;
use std::collections::HashMap;
use std::time::Duration;

pub async fn run(settings: Settings) -> anyhow::Result<()> {
    let opt = &settings.health_check;
    let discovery_on = crate::discovery::has_source(&settings);
    if opt.domains.is_empty() && !discovery_on {
        tracing::info!("No domains configured; domain checks are off");
        std::future::pending::<()>().await;
    }
    let email_enabled = settings.email_enabled();
    let checker = Checker::new(opt)?;
    let email = EmailSender::new(settings.email_sender.clone());
    let store = ReportStore::new(&opt.report_path);

    tracing::info!(
        "Checking {} domain(s){} every {}s, report: {}",
        opt.domains.len(),
        if discovery_on { " + discovered" } else { "" },
        opt.interval_seconds,
        store.path.display()
    );

    let mut report = store.load();
    let discovered_store =
        crate::discovery::DiscoveredStore::new(&settings.discovery.discovered_path);
    // Discovery runs at start, then daily at Discovery.Time; `buoy discover` / the UI can run it any time
    // (they write the same file, which is read before every check run).
    let mut next_discovery = Utc::now();
    let mut first_discovery = true;
    let ignore_store = crate::ignore::IgnoreStore::new(&opt.ignore_path);
    let mut ignored_before: Option<Vec<String>> = None;

    loop {
        let domains = if discovery_on {
            if Utc::now() >= next_discovery {
                match crate::discovery::run_and_save(&settings).await {
                    Ok(sum) => {
                        if first_discovery {
                            for n in &sum.notes {
                                tracing::info!("Discovery: {n}");
                            }
                        }
                        tracing::info!("Discovery: {}", sum.text());
                    }
                    Err(e) => tracing::error!("Discovery failed: {e:#}"),
                }
                first_discovery = false;
                next_discovery = crate::discovery::next_run(
                    &settings.discovery.time,
                    crate::config::time_zone(),
                    Utc::now(),
                );
                tracing::info!(
                    "Next discovery: {}",
                    next_discovery
                        .with_timezone(&crate::config::time_zone())
                        .format("%Y-%m-%d %H:%M %Z")
                );
            }
            crate::discovery::merge(&opt.domains, &discovered_store.load().sites)
        } else {
            opt.domains.clone()
        };
        // Ignored sites (config patterns + UI list, re-read every run) are not checked and never alert.
        let ignore_list = ignore_store.load();
        let mut active = vec![];
        let mut ignored = vec![];
        for d in domains {
            match crate::ignore::reason(&d, &opt.ignore, &ignore_list) {
                Some(r) => ignored.push(crate::report::IgnoredSite {
                    url: d.url,
                    container: d.container,
                    reason: r.label().into(),
                }),
                None => active.push(d),
            }
        }
        let ignored_urls: Vec<String> = ignored.iter().map(|i| i.url.clone()).collect();
        if ignored_before.as_ref() != Some(&ignored_urls)
            && !(ignored_before.is_none() && ignored_urls.is_empty())
        {
            tracing::info!(
                "Ignoring {} site(s): {}",
                ignored_urls.len(),
                ignored_urls.join(", ")
            );
        }
        ignored_before = Some(ignored_urls);
        report.ignored = ignored;

        let results = checker.check_all(&active).await;
        for r in &results {
            if r.healthy {
                tracing::info!("OK   {} -> {} ({} ms)", r.url, r.detail, r.elapsed_ms);
            } else {
                tracing::warn!("FAIL {} -> {}", r.url, r.detail);
            }
        }
        let Evaluation {
            newly_down,
            recovered,
            mut statuses,
        } = evaluate(&report.domains, &results);

        let mut email_sent = false;
        if !newly_down.is_empty() || !recovered.is_empty() {
            let subject = templates::alert_subject(&newly_down, &recovered);
            let html = templates::alert(&newly_down, &recovered);
            let sent = if email_enabled {
                email.send(&opt.recipients, &subject, &html).await
            } else {
                tracing::warn!("ALERT: {subject} (email not configured, logged only)");
                Ok(())
            };
            match sent {
                Ok(()) => email_sent = email_enabled,
                Err(e) => {
                    tracing::error!("Failed to send alert email: {e:#}");
                    // Keep the previous state for these domains so the alert is retried on the next run.
                    for s in statuses.iter_mut() {
                        if newly_down
                            .iter()
                            .chain(recovered.iter())
                            .any(|d| d.url == s.url)
                        {
                            s.healthy = !s.healthy;
                        }
                    }
                }
            }
        }

        let event = |r: &CheckResult, kind: &str| AlertEvent {
            time_utc: r.checked_at,
            url: r.url.clone(),
            container: r.container.clone(),
            kind: kind.into(),
            detail: r.detail.clone(),
            email_sent,
        };
        report
            .events
            .extend(newly_down.iter().map(|r| event(r, "DOWN")));
        report
            .events
            .extend(recovered.iter().map(|r| event(r, "RECOVERED")));
        if report.events.len() > opt.max_events {
            let excess = report.events.len() - opt.max_events;
            report.events.drain(0..excess);
        }
        report.domains = statuses;
        report.last_run_utc = Some(Utc::now());

        if let Err(e) = store.save(&report) {
            tracing::error!("Failed to write report to {}: {e:#}", store.path.display());
        }

        tokio::time::sleep(Duration::from_secs(opt.interval_seconds)).await;
    }
}

/// Result of comparing a check run with the previous report.
pub struct Evaluation {
    pub newly_down: Vec<CheckResult>,
    pub recovered: Vec<CheckResult>,
    pub statuses: Vec<DomainStatus>,
}

/// Alert only on state change (healthy -> down, down -> recovered) to avoid spamming.
/// Unknown domains count as previously healthy, so a domain that is down at first start alerts once.
pub fn evaluate(previous: &[DomainStatus], results: &[CheckResult]) -> Evaluation {
    let previous: HashMap<&str, &DomainStatus> =
        previous.iter().map(|d| (d.url.as_str(), d)).collect();
    let mut eval = Evaluation {
        newly_down: vec![],
        recovered: vec![],
        statuses: vec![],
    };

    for r in results {
        let prev = previous.get(r.url.as_str());
        let was_healthy = prev.map(|p| p.healthy).unwrap_or(true);
        if !r.healthy && was_healthy {
            eval.newly_down.push(r.clone());
        }
        if r.healthy && !was_healthy {
            eval.recovered.push(r.clone());
        }
        eval.statuses.push(DomainStatus {
            url: r.url.clone(),
            container: r.container.clone(),
            healthy: r.healthy,
            detail: r.detail.clone(),
            elapsed_ms: r.elapsed_ms,
            last_checked_utc: r.checked_at,
            status_since_utc: match prev {
                Some(p) if p.healthy == r.healthy => p.status_since_utc,
                _ => r.checked_at,
            },
        });
    }
    eval
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};

    fn result(url: &str, healthy: bool) -> CheckResult {
        CheckResult {
            url: url.into(),
            container: "c".into(),
            healthy,
            detail: if healthy {
                "200 OK".into()
            } else {
                "502 Bad Gateway".into()
            },
            elapsed_ms: 10,
            checked_at: Utc::now(),
        }
    }

    #[test]
    fn alerts_only_on_state_change() {
        // First run: one up, one down -> one DOWN alert.
        let first = evaluate(
            &[],
            &[result("https://a", true), result("https://b", false)],
        );
        assert_eq!(first.newly_down.len(), 1);
        assert_eq!(first.newly_down[0].url, "https://b");
        assert!(first.recovered.is_empty());

        // Same state again -> no alerts.
        let second = evaluate(
            &first.statuses,
            &[result("https://a", true), result("https://b", false)],
        );
        assert!(second.newly_down.is_empty() && second.recovered.is_empty());

        // b recovers, a goes down.
        let third = evaluate(
            &second.statuses,
            &[result("https://a", false), result("https://b", true)],
        );
        assert_eq!(third.newly_down[0].url, "https://a");
        assert_eq!(third.recovered[0].url, "https://b");
    }

    #[test]
    fn status_since_is_kept_while_state_is_unchanged() {
        let mut first = evaluate(&[], &[result("https://a", true)]);
        let since = Utc::now() - Duration::hours(3);
        first.statuses[0].status_since_utc = since;
        let second = evaluate(&first.statuses, &[result("https://a", true)]);
        assert_eq!(second.statuses[0].status_since_utc, since);
        let third = evaluate(&second.statuses, &[result("https://a", false)]);
        assert_ne!(third.statuses[0].status_since_utc, since);
    }
}
