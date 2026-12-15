//! Buoy — a tiny beacon for your servers.
//!
//!   buoy                  monitor domains + sample server metrics (default, used in Docker)
//!   buoy ui               interactive terminal UI
//!   buoy discover         list URLs found in Docker labels, nginx and Caddy configs
//!   buoy check-config     print the effective configuration (secrets masked) and exit
//!   buoy preview DIR      write the email templates as HTML files (no email sent)
//!   buoy version          print the version

mod checker;
mod config;
mod discovery;
mod docker;
mod email;
mod host;
mod ignore;
mod metrics;
mod monitor;
mod report;
mod templates;
mod ui;
mod usage_alert;

use anyhow::Result;

const USAGE: &str = "usage: buoy [command]

commands:
  (none)            monitor domains and sample server metrics
  ui                interactive terminal UI
  discover          list URLs found in Docker labels, nginx and Caddy configs
  check-config      print the effective configuration (secrets masked)
  preview <dir>     write the email templates as HTML files
  version           print the version

config: BUOY_CONFIG (default ./buoy.json, then /etc/buoy/buoy.json) + environment overrides (Section__Key)";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("version" | "--version" | "-V") => {
            println!("buoy {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("help" | "--help" | "-h") => {
            println!("{USAGE}");
            return Ok(());
        }
        _ => {}
    }
    let settings = config::load()?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;

    match args.first().map(String::as_str) {
        Some("ui") => runtime.block_on(ui::run(settings)),
        Some("preview") => {
            let dir = std::path::PathBuf::from(args.get(1).map(String::as_str).unwrap_or("."));
            std::fs::create_dir_all(&dir)?;
            let (down, up) = templates::sample();
            std::fs::write(dir.join("alert-down.html"), templates::alert(&down, &up))?;
            std::fs::write(dir.join("alert-recovered.html"), templates::alert(&[], &up))?;
            std::fs::write(dir.join("test.html"), templates::test(20))?;
            println!(
                "Previews written to {}",
                std::fs::canonicalize(&dir)?.display()
            );
            Ok(())
        }
        Some("snapshot") => {
            let w = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(150);
            let h = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(45);
            runtime.block_on(ui::snapshot(settings, w, h))
        }
        Some("discover") => runtime.block_on(discover(settings)),
        Some("check-config") => {
            println!("{}", settings.masked_json());
            println!(
                "\nemail alerts: {}",
                if settings.email_enabled() {
                    "enabled"
                } else {
                    "disabled (log only)"
                }
            );
            Ok(())
        }
        Some(other) => anyhow::bail!("unknown command '{other}'\n\n{USAGE}"),
        None => {
            tracing_subscriber::fmt()
                .with_env_filter(
                    tracing_subscriber::EnvFilter::try_from_default_env()
                        .unwrap_or_else(|_| "info".into()),
                )
                .with_target(false)
                .init();
            runtime.block_on(serve(settings))
        }
    }
}

/// Monitor + sampler until SIGTERM / Ctrl-C.
async fn serve(settings: config::Settings) -> Result<()> {
    let has_domains = !settings.health_check.domains.is_empty() || discovery::has_source(&settings);
    let has_host = settings.monitoring.enabled
        && std::path::Path::new(&settings.monitoring.host_proc_path)
            .join("stat")
            .exists();
    if !has_domains && !has_host {
        anyhow::bail!(
            "nothing to do: no domains configured (HealthCheck.Domains), nothing to auto-discover (no Docker socket \
             or nginx/Caddy config mounted) and server monitoring is unavailable ({}/stat not found)",
            settings.monitoring.host_proc_path
        );
    }
    tracing::info!(
        "{} {} starting: {} domain(s){}, email alerts {}, server monitoring {}",
        settings.app.name,
        env!("CARGO_PKG_VERSION"),
        settings.health_check.domains.len(),
        if discovery::has_source(&settings) {
            " + auto-discovery"
        } else {
            ""
        },
        if settings.email_enabled() {
            "on"
        } else {
            "off (log only)"
        },
        if has_host { "on" } else { "off" },
    );

    let sampler = tokio::spawn(metrics::run_sampler(settings.clone()));
    let monitor = tokio::spawn(monitor::run(settings));

    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => tracing::info!("Ctrl-C received, stopping"),
        _ = term.recv() => tracing::info!("SIGTERM received, stopping"),
        r = monitor => match r {
            Ok(Err(e)) => { tracing::error!("Monitor stopped: {e:#}"); return Err(e); }
            _ => tracing::error!("Monitor stopped unexpectedly"),
        },
    }
    sampler.abort();
    Ok(())
}

/// `buoy discover`: show what auto-discovery finds and how to use it.
async fn discover(settings: config::Settings) -> Result<()> {
    // With discovery on, the result is saved: the running monitor uses it from its next check run.
    let (d, saved) = if settings.discovery.enabled {
        let sum = discovery::run_and_save(&settings).await?;
        let text = sum.text();
        (
            discovery::Discovery {
                found: sum.found,
                notes: sum.notes,
            },
            Some(text),
        )
    } else {
        (discovery::discover(&settings).await, None)
    };
    let ignore_list = ignore::IgnoreStore::new(&settings.health_check.ignore_path).load();
    for n in &d.notes {
        println!("  · {n}");
    }
    let configured: std::collections::HashSet<String> = settings
        .health_check
        .domains
        .iter()
        .filter_map(|x| discovery::host_of(&x.url))
        .collect();
    if d.found.is_empty() {
        println!("\nNo URLs found.");
        println!(
            "Mount the host root read-only (-v /:/host/root:ro) and the Docker socket, or set"
        );
        println!("Discovery__NginxPaths__0 / Discovery__CaddyPaths__0 to where your configs are.");
        return Ok(());
    }
    let w = d
        .found
        .iter()
        .map(|f| f.url.len())
        .max()
        .unwrap_or(0)
        .max(3);
    let cw = d
        .found
        .iter()
        .map(|f| f.container.len())
        .max()
        .unwrap_or(0)
        .max(9);
    println!("\nFound {} URL(s):\n", d.found.len());
    println!("  {:<w$}  {:<cw$}  Source", "URL", "Container");
    for f in &d.found {
        let target = config::DomainTarget {
            url: f.url.clone(),
            container: f.container.clone(),
            ..Default::default()
        };
        let mark = if discovery::host_of(&f.url).is_some_and(|h| configured.contains(&h)) {
            "  (already configured)"
        } else if ignore::reason(&target, &settings.health_check.ignore, &ignore_list).is_some() {
            "  (ignored)"
        } else {
            ""
        };
        let c = if f.container.is_empty() {
            "-"
        } else {
            &f.container
        };
        println!("  {:<w$}  {c:<cw$}  {}{mark}", f.url, f.source);
    }
    let new: Vec<_> = d
        .found
        .iter()
        .filter(|f| discovery::host_of(&f.url).is_some_and(|h| !configured.contains(&h)))
        .collect();
    if let Some(text) = &saved {
        println!("\nSaved ({text}). Buoy checks them from its next run.");
        println!(
            "Discovery also runs every day at {} ({}) and with d in the UI.",
            settings.discovery.time, settings.app.time_zone
        );
        println!(
            "Skip some with HealthCheck__Ignore__0=*.staging.example.com, or press i in the UI."
        );
    } else {
        println!(
            "\nAuto-discovery is off. Turn it on to check these automatically: Discovery__Enabled=true"
        );
    }
    if !new.is_empty() && saved.is_none() {
        println!("\nOr add them to HealthCheck.Domains in buoy.json:");
        let items: Vec<String> = new
            .iter()
            .map(|f| {
                if f.container.is_empty() {
                    format!("    {{ \"Url\": \"{}\" }}", f.url)
                } else {
                    format!(
                        "    {{ \"Url\": \"{}\", \"Container\": \"{}\" }}",
                        f.url, f.container
                    )
                }
            })
            .collect();
        println!("  \"Domains\": [\n{}\n  ]", items.join(",\n"));
    }
    Ok(())
}
