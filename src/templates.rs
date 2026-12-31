//! HTML email bodies. Table layout + inline styles so they render in Gmail/Outlook.

use crate::checker::CheckResult;
use crate::usage_alert::{Changes, Reading};
use chrono::{DateTime, Utc};
use html_escape::encode_text as esc;

const DANGER: &str = "#b91c1c";
const DANGER_DARK: &str = "#7f1d1d";
const DANGER_SOFT: &str = "#fef2f2";
const SUCCESS: &str = "#15803d";
const SUCCESS_DARK: &str = "#14532d";
const SUCCESS_SOFT: &str = "#f0fdf4";
const FONT: &str = "font-family:-apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;";

/// Container name, or the URL's host when no container is configured.
pub fn label(r: &CheckResult) -> String {
    if !r.container.trim().is_empty() {
        return r.container.clone();
    }
    reqwest::Url::parse(&r.url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| r.url.clone())
}

fn distinct_containers(items: &[CheckResult]) -> String {
    let mut names: Vec<String> = vec![];
    for r in items {
        let l = label(r);
        if !names.contains(&l) {
            names.push(l);
        }
    }
    names.join(", ")
}

pub fn alert_subject(down: &[CheckResult], up: &[CheckResult]) -> String {
    if !down.is_empty() {
        format!(
            "🚨 DOWN: {} service(s) — {}",
            down.len(),
            distinct_containers(down)
        )
    } else {
        format!(
            "✅ RECOVERED: {} service(s) — {}",
            up.len(),
            distinct_containers(up)
        )
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { " is" } else { "s are" }
}

pub fn alert(down: &[CheckResult], up: &[CheckResult]) -> String {
    let mut body = String::new();

    if !down.is_empty() {
        body += &banner(
            DANGER,
            DANGER_DARK,
            "🚨",
            "SERVICE OUTAGE",
            &format!("{} service{} DOWN", down.len(), plural(down.len())),
            "Immediate attention required",
        );
        body += &section_title("Down containers", DANGER);
        for r in down {
            body += &card(r, DANGER, DANGER_SOFT, "DOWN");
        }
    }

    if !up.is_empty() {
        if down.is_empty() {
            body += &banner(
                SUCCESS,
                SUCCESS_DARK,
                "✅",
                "RECOVERED",
                &format!("{} service{} back UP", up.len(), plural(up.len())),
                "No action needed",
            );
        }
        body += &section_title("Recovered containers", SUCCESS);
        for r in up {
            body += &card(r, SUCCESS, SUCCESS_SOFT, "UP");
        }
    }

    if let Some(first) = down.first() {
        let c = label(first);
        let c = esc(&c);
        body += &format!(
            r#"
<tr><td style="padding:8px 32px 24px;{FONT}">
  <div style="background:#fff7ed;border:1px solid #fed7aa;border-radius:8px;padding:14px 16px;font-size:13px;color:#9a3412;line-height:1.6">
    <b>Quick check on the server:</b><br>
    <code style="font-family:Consolas,monospace">docker ps -a --filter name={c}</code><br>
    <code style="font-family:Consolas,monospace">docker logs --tail 100 {c}</code>
  </div>
</td></tr>
"#
        );
    }

    layout(&body)
}

fn readings_text(items: &[Reading]) -> String {
    items
        .iter()
        .map(Reading::text)
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn usage_alert_subject(changes: &Changes, hostname: &str) -> String {
    let (prefix, items) = if !changes.high.is_empty() {
        ("🚨 HIGH USAGE", &changes.high)
    } else {
        ("✅ RECOVERED", &changes.recovered)
    };
    let host = if hostname.trim().is_empty() {
        String::new()
    } else {
        format!(" — {}", hostname.trim())
    };
    format!("{prefix}: {}{host}", readings_text(items))
}

pub fn usage_alert(changes: &Changes, hostname: &str) -> String {
    let host = esc(hostname.trim());
    let on = if host.is_empty() {
        String::new()
    } else {
        format!(" on {host}")
    };
    let mut body = String::new();

    if !changes.high.is_empty() {
        body += &banner(
            DANGER,
            DANGER_DARK,
            "🚨",
            "HIGH USAGE",
            &format!("Server usage is high{on}"),
            "Above the configured limit",
        );
        body += &section_title("Above limit", DANGER);
        for r in &changes.high {
            body += &usage_card(r, DANGER, DANGER_SOFT, "HIGH");
        }
    }

    if !changes.recovered.is_empty() {
        if changes.high.is_empty() {
            body += &banner(
                SUCCESS,
                SUCCESS_DARK,
                "✅",
                "RECOVERED",
                &format!("Server usage is back to normal{on}"),
                "No action needed",
            );
        }
        body += &section_title("Back under limit", SUCCESS);
        for r in &changes.recovered {
            body += &usage_card(r, SUCCESS, SUCCESS_SOFT, "OK");
        }
    }

    layout(&body)
}

fn usage_card(r: &Reading, color: &str, soft: &str, badge: &str) -> String {
    let name = r.resource.label();
    let value = r.value;
    let limit = r.limit;
    let time = local_time(Utc::now());
    format!(
        r#"
<tr><td style="padding:6px 32px;{FONT}">
  <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="background:{soft};border:1px solid {color}33;border-left:5px solid {color};border-radius:8px">
    <tr><td style="padding:14px 16px">
      <table role="presentation" width="100%" cellspacing="0" cellpadding="0"><tr>
        <td style="font-size:12px;color:#6b7280">Resource</td>
        <td align="right"><span style="background:{color};color:#fff;font-size:11px;font-weight:700;padding:3px 10px;border-radius:999px">{badge}</span></td>
      </tr></table>
      <div style="font-family:Consolas,Menlo,monospace;font-size:17px;font-weight:700;color:#111827;margin:2px 0 8px">{name} {value:.1}%</div>
      <table role="presentation" cellspacing="0" cellpadding="0" style="font-size:13px;color:#374151;line-height:1.7">
        <tr><td style="color:#6b7280;padding-right:12px">Limit</td><td><b>{limit}%</b></td></tr>
        <tr><td style="color:#6b7280;padding-right:12px">Checked</td><td>{time}</td></tr>
      </table>
    </td></tr>
  </table>
</td></tr>
"#
    )
}

/// Sample data used by the "sample alert" test email and the preview command.
pub fn sample() -> (Vec<CheckResult>, Vec<CheckResult>) {
    let now = Utc::now();
    let r = |url: &str, container: &str, healthy, detail: &str, ms| CheckResult {
        url: url.into(),
        container: container.into(),
        healthy,
        detail: detail.into(),
        elapsed_ms: ms,
        checked_at: now,
    };
    (
        vec![
            r(
                "https://api.example.com",
                "api",
                false,
                "502 Bad Gateway",
                412,
            ),
            r(
                "https://app.example.com",
                "web-ui",
                false,
                "Timeout after 15s",
                15000,
            ),
        ],
        vec![r("https://example.com", "website", true, "200 OK", 640)],
    )
}

pub fn test(domain_count: usize) -> String {
    let name = esc(crate::config::app_name());
    let mut rows = banner(
        SUCCESS,
        SUCCESS_DARK,
        "✅",
        "TEST EMAIL",
        "Email delivery works",
        &format!("Monitoring {domain_count} domains"),
    );
    rows += &format!(
        r#"
<tr><td style="padding:24px 32px;{FONT}font-size:14px;color:#374151;line-height:1.6">
  This is a test email from {name}.<br>
  If you received it, outage alerts will reach this inbox.
</td></tr>
"#
    );
    layout(&rows)
}

fn banner(color: &str, dark: &str, icon: &str, label: &str, title: &str, subtitle: &str) -> String {
    format!(
        r#"
<tr><td style="background:{color};background-image:linear-gradient(135deg,{color},{dark});padding:32px;text-align:center;{FONT}">
  <div style="font-size:44px;line-height:1">{icon}</div>
  <div style="margin-top:12px;display:inline-block;background:rgba(0,0,0,.25);color:#fff;font-size:11px;font-weight:700;letter-spacing:2px;padding:4px 12px;border-radius:999px">{label}</div>
  <div style="margin-top:12px;color:#fff;font-size:26px;font-weight:800">{title}</div>
  <div style="margin-top:4px;color:rgba(255,255,255,.85);font-size:14px">{subtitle}</div>
</td></tr>
"#
    )
}

fn section_title(text: &str, color: &str) -> String {
    format!(
        r#"
<tr><td style="padding:24px 32px 8px;{FONT}font-size:12px;font-weight:700;letter-spacing:1.5px;text-transform:uppercase;color:{color}">{text}</td></tr>
"#
    )
}

fn card(r: &CheckResult, color: &str, soft: &str, badge: &str) -> String {
    let url = esc(&r.url);
    let container_label = label(r);
    let container = esc(&container_label);
    let detail = esc(&r.detail);
    let time = local_time(r.checked_at);
    let ms = r.elapsed_ms;
    format!(
        r#"
<tr><td style="padding:6px 32px;{FONT}">
  <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="background:{soft};border:1px solid {color}33;border-left:5px solid {color};border-radius:8px">
    <tr><td style="padding:14px 16px">
      <table role="presentation" width="100%" cellspacing="0" cellpadding="0"><tr>
        <td style="font-size:12px;color:#6b7280">Container</td>
        <td align="right"><span style="background:{color};color:#fff;font-size:11px;font-weight:700;padding:3px 10px;border-radius:999px">{badge}</span></td>
      </tr></table>
      <div style="font-family:Consolas,Menlo,monospace;font-size:17px;font-weight:700;color:#111827;margin:2px 0 8px">🐳 {container}</div>
      <table role="presentation" cellspacing="0" cellpadding="0" style="font-size:13px;color:#374151;line-height:1.7">
        <tr><td style="color:#6b7280;padding-right:12px">Domain</td><td><a href="{url}" style="color:{color};text-decoration:none;font-weight:600">{url}</a></td></tr>
        <tr><td style="color:#6b7280;padding-right:12px">Response</td><td><b>{detail}</b></td></tr>
        <tr><td style="color:#6b7280;padding-right:12px">Checked</td><td>{time} · {ms} ms</td></tr>
      </table>
    </td></tr>
  </table>
</td></tr>
"#
    )
}

fn layout(rows: &str) -> String {
    let now = local_time(Utc::now());
    let name = esc(crate::config::app_name());
    let server = crate::host::server_label();
    let server = esc(&server);
    format!(
        r#"<!DOCTYPE html>
<html><body style="margin:0;padding:0;background:#f3f4f6">
<table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="background:#f3f4f6;padding:24px 12px">
  <tr><td align="center">
    <table role="presentation" width="600" cellspacing="0" cellpadding="0" style="max-width:600px;width:100%;background:#ffffff;border-radius:12px;overflow:hidden;box-shadow:0 4px 14px rgba(0,0,0,.08)">
      {rows}
      <tr><td style="padding:16px 32px;border-top:1px solid #e5e7eb;background:#f9fafb;{FONT}font-size:12px;color:#9ca3af;text-align:center">
        {name} · {server} · {now}
      </td></tr>
    </table>
  </td></tr>
</table>
</body></html>
"#
    )
}

/// Time in the configured zone (compiled into the binary, no tzdata needed).
pub fn local_time(utc: DateTime<Utc>) -> String {
    let tz = crate::config::time_zone();
    format!(
        "{} ({})",
        utc.with_timezone(&tz).format("%Y-%m-%d %H:%M"),
        tz.name()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alert_lists_down_containers_and_escapes_html() {
        let (mut down, up) = sample();
        down[0].container = "<script>".into();
        let html = alert(&down, &up);
        assert!(html.contains("SERVICE OUTAGE"));
        assert!(html.contains("&lt;script&gt;") && !html.contains("<script>"));
        assert!(alert_subject(&down, &up).starts_with("🚨 DOWN: 2 service(s)"));
        assert!(alert_subject(&[], &up).starts_with("✅ RECOVERED: 1 service(s)"));
    }

    #[test]
    fn usage_alert_names_resource_limit_and_host() {
        use crate::usage_alert::Resource;
        let reading = |resource, value| Reading {
            resource,
            value,
            limit: 90,
        };
        let high = Changes {
            high: vec![reading(Resource::Cpu, 96.4), reading(Resource::Disk, 91.0)],
            recovered: vec![],
        };
        assert_eq!(
            usage_alert_subject(&high, "web-1"),
            "🚨 HIGH USAGE: CPU 96% (limit 90%), Disk 91% (limit 90%) — web-1"
        );
        let html = usage_alert(&high, "<web>");
        assert!(html.contains("HIGH USAGE") && html.contains("CPU 96.4%"));
        assert!(html.contains("&lt;web&gt;") && !html.contains("<web>"));

        let ok = Changes {
            high: vec![],
            recovered: vec![reading(Resource::Memory, 40.0)],
        };
        assert_eq!(
            usage_alert_subject(&ok, ""),
            "✅ RECOVERED: RAM 40% (limit 90%)"
        );
        assert!(usage_alert(&ok, "").contains("back to normal"));
    }

    #[test]
    fn sample_data_is_neutral() {
        let (down, up) = sample();
        assert!(
            down.iter()
                .chain(up.iter())
                .all(|r| r.url.contains("example.com"))
        );
    }

    #[test]
    fn host_is_used_when_no_container() {
        let (mut down, _) = sample();
        down.truncate(1);
        down[0].container.clear();
        assert_eq!(
            alert_subject(&down, &[]),
            "🚨 DOWN: 1 service(s) — api.example.com"
        );
        assert!(alert(&down, &[]).contains("🐳 api.example.com"));
    }
}
