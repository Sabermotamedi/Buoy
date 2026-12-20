//! Rendering of the tabs.

use super::app::{ALERT_ROWS, App, TABS};
use crate::docker::ContainerUsage;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Axis, Bar, BarChart, BarGroup, Block, Cell, Chart, Dataset, Gauge, GraphType, Paragraph, Row,
    Sparkline, Table, TableState, Tabs, Wrap,
};
use std::collections::HashMap;

const ACCENT: Color = Color::Cyan;

pub fn draw(f: &mut Frame, app: &App) {
    let [top, body, bottom] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(f.area());

    let titles: Vec<Line> = TABS
        .iter()
        .enumerate()
        .map(|(i, t)| Line::from(format!(" {} {} ", i + 1, t)))
        .collect();
    let brand_text = format!(" ⚓ {} ", crate::config::app_name());
    let [brand, tabs_area] = Layout::horizontal([
        Constraint::Length(brand_text.chars().count() as u16 + 1),
        Constraint::Min(0),
    ])
    .areas(top);
    f.render_widget(
        Paragraph::new(brand_text.bold().fg(Color::Black).bg(ACCENT)),
        brand,
    );
    {
        let mut hit = app.hit.borrow_mut();
        hit.table = None;
        hit.tabs.clear();
        let mut x = tabs_area.x;
        for t in &titles {
            let w = (t.width() as u16).min(tabs_area.right().saturating_sub(x));
            hit.tabs.push(Rect::new(x, tabs_area.y, w, 1));
            x = x.saturating_add(w + 1); // + the "│" divider
        }
    }
    f.render_widget(
        Tabs::new(titles)
            .select(app.tab)
            .highlight_style(Style::new().fg(Color::Black).bg(Color::White).bold())
            .divider("│")
            .padding("", ""),
        tabs_area,
    );

    match app.tab {
        0 => domains(f, body, app),
        1 => vps(f, body, app),
        2 => containers(f, body, app),
        3 => history(f, body, app),
        4 => email(f, body, app),
        5 => config(f, body, app),
        _ => alerts(f, body, app),
    }

    let help = match app.tab {
        0 if app.manual.is_some() => "r run again · Esc back to report",
        0 => "↑↓ select · i ignore/unignore site · d discover sites now · r run checks now",
        2 => "↑↓ select · i ignore/unignore the sites of this container",
        3 => "h change range (1h / 6h / 24h)",
        4 if app.email_editing => "type recipients · Enter/Esc done",
        4 => "e edit recipients · s switch email type · Enter send",
        6 if app.alert_edit.is_some() => "type a number · Enter save · Esc cancel",
        6 => "↑↓ select · e/Enter change · d back to the config value",
        _ => "",
    };
    let footer = Line::from(vec![
        Span::styled(
            " 1-7/Tab switch · q quit ",
            Style::new().fg(Color::Black).bg(Color::DarkGray),
        ),
        Span::raw("  "),
        match &app.notice {
            Some((text, at)) if at.elapsed().as_secs() < 6 => {
                Span::styled(text.clone(), Style::new().fg(Color::Yellow).bold())
            }
            _ => Span::styled(help, Style::new().fg(Color::Gray)),
        },
        Span::raw("  "),
        Span::styled(
            local(Utc::now(), "%H:%M:%S"),
            Style::new().fg(Color::DarkGray),
        ),
    ]);
    f.render_widget(Paragraph::new(footer), bottom);
}

// ───────────────────────────── 1. Domains ─────────────────────────────

fn domains(f: &mut Frame, area: Rect, app: &App) {
    let [summary, table_area, events_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(6),
        Constraint::Length(10),
    ])
    .areas(area);

    if let Some(manual) = &app.manual {
        let done = manual.iter().filter(|r| r.is_some()).count();
        let up = manual.iter().flatten().filter(|r| r.healthy).count();
        let text = Line::from(vec![
            " Manual check ".bold().fg(Color::Black).bg(Color::Yellow),
            format!("  {done}/{} done  ", manual.len()).into(),
            format!("{up} up  ").green(),
            format!("{} down", done - up).red(),
            "   (not saved, no email)".dark_gray(),
        ]);
        f.render_widget(Paragraph::new(text).block(Block::bordered()), summary);

        let rows = app.manual_targets.iter().zip(manual).map(|(d, r)| match r {
            None => Row::new(vec![
                Cell::from("…").fg(Color::DarkGray),
                Cell::from(d.url.clone()),
                Cell::from(d.container.clone()).fg(Color::Gray),
                Cell::from("checking").fg(Color::DarkGray),
                Cell::from(""),
            ]),
            Some(r) => Row::new(vec![
                badge(r.healthy),
                Cell::from(r.url.clone()),
                Cell::from(r.container.clone()).fg(Color::Gray),
                Cell::from(r.detail.clone()),
                Cell::from(format!("{} ms", r.elapsed_ms)),
            ]),
        });
        let table = Table::new(
            rows,
            [
                Constraint::Length(6),
                Constraint::Percentage(40),
                Constraint::Percentage(25),
                Constraint::Percentage(25),
                Constraint::Length(9),
            ],
        )
        .header(header(&["", "Domain", "Container", "Response", "Time"]))
        .block(Block::bordered().title(" Live check "));
        f.render_widget(table, table_area.union(events_area));
        return;
    }

    let report = &app.report;
    let up = report.domains.iter().filter(|d| d.healthy).count();
    let down = report.domains.len() - up;
    let summary_line = match report.last_run_utc {
        None => Line::from(" No report yet — the monitor writes it after its first run.".yellow()),
        Some(t) => {
            let age = Utc::now() - t;
            let stale =
                age.num_seconds() > (app.settings.health_check.interval_seconds as i64) * 2 + 60;
            let mut spans = vec![
                format!(" {up} up ")
                    .bold()
                    .fg(Color::Black)
                    .bg(Color::Green),
                " ".into(),
                if down > 0 {
                    format!(" {down} down ")
                        .bold()
                        .fg(Color::White)
                        .bg(Color::Red)
                } else {
                    "0 down".dark_gray()
                },
                if report.ignored.is_empty() {
                    "".into()
                } else {
                    format!("  {} ignored", report.ignored.len()).dark_gray()
                },
                format!(
                    "   last run {} ({} ago)",
                    local(t, "%Y-%m-%d %H:%M:%S"),
                    ago(age)
                )
                .into(),
                format!(
                    "   every {}",
                    duration_text(app.settings.health_check.interval_seconds)
                )
                .dark_gray(),
            ];
            if stale {
                spans.push(
                    "   ⚠ report is stale — is the monitor running?"
                        .red()
                        .bold(),
                );
            }
            Line::from(spans)
        }
    };
    f.render_widget(
        Paragraph::new(summary_line).block(Block::bordered()),
        summary,
    );

    let all_rows = app.domain_rows();
    let rows = all_rows.iter().map(|r| match (&r.ignored, &r.status) {
        (Some(reason), _) => Row::new(vec![
            Cell::from(Line::from(" IGN ".fg(Color::Black).bg(Color::DarkGray))),
            Cell::from(r.url.clone()).dark_gray(),
            Cell::from(r.container.clone()).dark_gray(),
            Cell::from(format!("ignored ({})", reason.label())).dark_gray(),
            Cell::from(""),
            Cell::from(""),
            Cell::from(""),
        ]),
        (None, None) => Row::new(vec![
            Cell::from("  …").dark_gray(),
            Cell::from(r.url.clone()),
            Cell::from(r.container.clone()).fg(Color::Gray),
            Cell::from("waiting for next run").dark_gray(),
            Cell::from(""),
            Cell::from(""),
            Cell::from(""),
        ]),
        (None, Some(d)) => Row::new(vec![
            badge(d.healthy),
            Cell::from(d.url.clone()),
            Cell::from(d.container.clone()).fg(Color::Gray),
            Cell::from(d.detail.clone()),
            Cell::from(format!("{} ms", d.elapsed_ms)),
            Cell::from(format!(
                "{} ({})",
                local(d.status_since_utc, "%m-%d %H:%M"),
                ago(Utc::now() - d.status_since_utc)
            )),
            Cell::from(local(d.last_checked_utc, "%m-%d %H:%M")).fg(Color::Gray),
        ]),
    });
    let table = Table::new(
        rows,
        [
            Constraint::Length(6),
            Constraint::Percentage(30),
            Constraint::Percentage(20),
            Constraint::Percentage(15),
            Constraint::Length(9),
            Constraint::Length(22),
            Constraint::Length(12),
        ],
    )
    .header(header(&[
        "",
        "Domain",
        "Container",
        "Response",
        "Time",
        "Since",
        "Checked",
    ]))
    .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED))
    .block(Block::bordered().title(format!(" Domains ({}) ", all_rows.len())));
    let mut state = TableState::default()
        .with_selected(Some(app.domain_sel.min(all_rows.len().saturating_sub(1))));
    f.render_stateful_widget(table, table_area, &mut state);
    set_table_hit(app, table_area, &state);

    let email_on = app.settings.email_enabled();
    let events: Vec<Row> = report
        .events
        .iter()
        .rev()
        .take(20)
        .map(|e| {
            Row::new(vec![
                Cell::from(local(e.time_utc, "%m-%d %H:%M")),
                if e.kind == "DOWN" {
                    Cell::from("DOWN").red().bold()
                } else {
                    Cell::from("RECOVERED").green().bold()
                },
                Cell::from(e.url.clone()),
                Cell::from(e.container.clone()).fg(Color::Gray),
                Cell::from(e.detail.clone()),
                if e.email_sent {
                    Cell::from("sent").green()
                } else if !email_on {
                    Cell::from("-").dark_gray()
                } else {
                    Cell::from("failed").red()
                },
            ])
        })
        .collect();
    let empty = events.is_empty();
    let table = Table::new(
        events,
        [
            Constraint::Length(12),
            Constraint::Length(10),
            Constraint::Percentage(35),
            Constraint::Percentage(20),
            Constraint::Percentage(25),
            Constraint::Length(7),
        ],
    )
    .header(header(&[
        "Time",
        "Event",
        "Domain",
        "Container",
        "Detail",
        "Email",
    ]))
    .block(Block::bordered().title(if empty {
        " Recent alerts — none yet "
    } else {
        " Recent alerts "
    }));
    f.render_widget(table, events_area);
}

// ───────────────────────────── 2. VPS live ─────────────────────────────

fn vps(f: &mut Frame, area: Rect, app: &App) {
    let Some(h) = &app.host else {
        f.render_widget(
            Paragraph::new(" Reading host metrics…").block(Block::bordered()),
            area,
        );
        return;
    };

    let [info, middle, table_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(8),
        Constraint::Min(5),
    ])
    .areas(area);

    let info_line = Line::from(vec![
        format!(" {} ", h.hostname).bold().fg(ACCENT),
        "│ ".dark_gray(),
        format!("{} cores  ", h.cores).into(),
        "│ ".dark_gray(),
        format!("up {}  ", uptime_text(h.uptime.as_secs())).into(),
        "│ ".dark_gray(),
        "load ".into(),
        format!("{:.2}", h.load1).bold(),
        format!(" {:.2} {:.2}  ", h.load5, h.load15).into(),
        "│ ".dark_gray(),
        format!("↓ {}", rate(h.net_rx_per_sec)).green(),
        "  ".into(),
        format!("↑ {}", rate(h.net_tx_per_sec)).blue(),
    ]);
    f.render_widget(Paragraph::new(info_line).block(Block::bordered()), info);

    let [left, right] =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(middle);
    let gauges_block = Block::bordered().title(" Usage ");
    let inner = gauges_block.inner(left);
    f.render_widget(gauges_block, left);
    let rows = Layout::vertical([Constraint::Length(1); 6]).split(inner);
    gauge_row(f, rows[0], "CPU ", h.cpu_percent, String::new());
    gauge_row(
        f,
        rows[1],
        "RAM ",
        h.mem_percent(),
        format!(
            "{} / {}",
            bytes(h.mem_used as f64),
            bytes(h.mem_total as f64)
        ),
    );
    gauge_row(
        f,
        rows[2],
        "Swap",
        h.swap_percent(),
        format!(
            "{} / {}",
            bytes(h.swap_used as f64),
            bytes(h.swap_total as f64)
        ),
    );
    gauge_row(
        f,
        rows[3],
        "Disk",
        h.disk_percent(),
        format!(
            "{} / {}",
            bytes(h.disk_used as f64),
            bytes(h.disk_total as f64)
        ),
    );

    let spark_block = Block::bordered().title(" Trend (recent) ");
    let inner = spark_block.inner(right);
    f.render_widget(spark_block, right);
    let rows = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(inner);
    spark_row(
        f,
        rows[0],
        "CPU  ",
        &app.cpu_trend,
        Some(100.0),
        level_color(h.cpu_percent),
    );
    spark_row(
        f,
        rows[1],
        "RAM  ",
        &app.mem_trend,
        Some(100.0),
        level_color(h.mem_percent()),
    );
    spark_row(f, rows[2], "Net↓ ", &app.rx_trend, None, Color::Green);
    spark_row(f, rows[3], "Net↑ ", &app.tx_trend, None, Color::Blue);

    match &app.containers {
        None => f.render_widget(
            Paragraph::new(" Loading containers…").block(Block::bordered()),
            table_area,
        ),
        Some(Err(e)) => f.render_widget(
            Paragraph::new(format!(" Docker not reachable: {e}"))
                .red()
                .block(Block::bordered()),
            table_area,
        ),
        Some(Ok(list)) => {
            let mut running: Vec<&ContainerUsage> = list.iter().filter(|c| c.running()).collect();
            running.sort_by(|a, b| {
                b.cpu_percent
                    .total_cmp(&a.cpu_percent)
                    .then(b.mem_used.cmp(&a.mem_used))
            });
            let rows = running.iter().map(|c| {
                Row::new(vec![
                    Cell::from(c.name.clone()),
                    Cell::from(format!("{:>6.1}%", c.cpu_percent)).fg(level_color(c.cpu_percent)),
                    Cell::from(bar_text(c.cpu_percent.min(100.0), 12))
                        .fg(level_color(c.cpu_percent)),
                    Cell::from(format!("{:>9}", bytes(c.mem_used as f64))),
                    Cell::from(format!(
                        "↓{} ↑{}",
                        bytes(c.net_rx as f64),
                        bytes(c.net_tx as f64)
                    ))
                    .fg(Color::Gray),
                    health_cell(c),
                ])
            });
            let table = Table::new(
                rows,
                [
                    Constraint::Percentage(30),
                    Constraint::Length(8),
                    Constraint::Length(13),
                    Constraint::Length(10),
                    Constraint::Percentage(30),
                    Constraint::Length(10),
                ],
            )
            .header(header(&[
                "Container",
                "CPU",
                "",
                "Memory",
                "Net I/O",
                "Health",
            ]))
            .block(
                Block::bordered().title(format!(" Containers by CPU ({} running) ", running.len())),
            );
            f.render_widget(table, table_area);
        }
    }
}

fn gauge_row(f: &mut Frame, area: Rect, label: &str, percent: f64, extra: String) {
    let [l, g] = Layout::horizontal([Constraint::Length(6), Constraint::Min(0)]).areas(area);
    f.render_widget(Paragraph::new(label.bold()), l);
    let text = if extra.is_empty() {
        format!("{percent:.1}%")
    } else {
        format!("{percent:.1}%  {extra}")
    };
    f.render_widget(
        Gauge::default()
            .ratio((percent / 100.0).clamp(0.0, 1.0))
            .label(Span::styled(text, Style::new().fg(Color::White).bold()))
            .gauge_style(
                Style::new()
                    .fg(level_color(percent))
                    .bg(Color::Rgb(40, 40, 40)),
            ),
        g,
    );
}

fn spark_row(f: &mut Frame, area: Rect, label: &str, data: &[f64], max: Option<f64>, color: Color) {
    let [l, s] = Layout::horizontal([Constraint::Length(6), Constraint::Min(0)]).areas(area);
    f.render_widget(Paragraph::new(label.bold()), l);
    let width = s.width as usize;
    let tail: Vec<f64> = data.iter().rev().take(width).rev().copied().collect();
    let top = max.unwrap_or_else(|| tail.iter().copied().fold(1.0, f64::max));
    let scaled: Vec<u64> = tail
        .iter()
        .map(|v| ((v / top).clamp(0.0, 1.0) * 100.0).round() as u64)
        .collect();
    f.render_widget(
        Sparkline::default()
            .data(&scaled)
            .max(100)
            .style(Style::new().fg(color)),
        s,
    );
}

// ───────────────────────────── 3. Containers ─────────────────────────────

fn containers(f: &mut Frame, area: Rect, app: &App) {
    let list = match &app.containers {
        None => {
            f.render_widget(
                Paragraph::new(" Collecting container stats…").block(Block::bordered()),
                area,
            );
            return;
        }
        Some(Err(e)) => {
            f.render_widget(
                Paragraph::new(format!(" Docker not reachable: {e}"))
                    .red()
                    .block(Block::bordered()),
                area,
            );
            return;
        }
        Some(Ok(list)) => list,
    };

    let [summary, table_area, chart_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(6),
        Constraint::Length(13),
    ])
    .areas(area);

    let running: Vec<&ContainerUsage> = list.iter().filter(|c| c.running()).collect();
    let stopped = list.len() - running.len();
    let unhealthy = list.iter().filter(|c| c.health() == "unhealthy").count();
    let cpu_sum: f64 = running.iter().map(|c| c.cpu_percent).sum();
    let mem_sum: u64 = running.iter().map(|c| c.mem_used).sum();
    let (cores, mem_total) = app
        .host
        .as_ref()
        .map(|h| (h.cores, h.mem_total))
        .unwrap_or((0, 0));

    let missing: Vec<String> = {
        let mut names: Vec<String> = app
            .settings
            .health_check
            .domains
            .iter()
            .map(|d| d.container.clone())
            .filter(|n| !n.is_empty())
            .collect();
        names.dedup();
        names
            .into_iter()
            .filter(|n| list.iter().all(|c| &c.name != n))
            .collect()
    };

    let mut spans = vec![
        format!(" {} running ", running.len())
            .bold()
            .fg(Color::Black)
            .bg(Color::Green),
        " ".into(),
        if stopped > 0 {
            format!(" {stopped} stopped ")
                .bold()
                .fg(Color::White)
                .bg(Color::Red)
        } else {
            "0 stopped".dark_gray()
        },
        "  ".into(),
        if unhealthy > 0 {
            format!(" {unhealthy} unhealthy ")
                .bold()
                .fg(Color::White)
                .bg(Color::Red)
        } else {
            "0 unhealthy".dark_gray()
        },
        format!(
            "   CPU {cpu_sum:.1}% of {}%   RAM {} of {}",
            cores * 100,
            bytes(mem_sum as f64),
            bytes(mem_total as f64)
        )
        .into(),
    ];
    if !missing.is_empty() {
        spans.push(format!("   not found: {}", missing.join(", ")).red().bold());
    }
    f.render_widget(
        Paragraph::new(Line::from(spans)).block(Block::bordered()),
        summary,
    );

    // Domain status per container from the last health report.
    let mut domain_ok: HashMap<&str, bool> = HashMap::new();
    for d in &app.report.domains {
        if !d.container.is_empty() {
            let e = domain_ok.entry(d.container.as_str()).or_insert(true);
            *e = *e && d.healthy;
        }
    }

    let sorted = app.sorted_containers();
    let rows = sorted.iter().map(|c| {
        let domain = match (
            app.container_ignored(&c.name),
            domain_ok.get(c.name.as_str()),
        ) {
            (Some(_), _) => Cell::from("ignored").dark_gray(),
            (None, Some(true)) => Cell::from("● up").green(),
            (None, Some(false)) => Cell::from("● down").red(),
            (None, None) => Cell::from("-").dark_gray(),
        };
        let dash = || Cell::from("-").dark_gray();
        Row::new(vec![
            Cell::from(c.name.clone()).bold(),
            if c.running() {
                Cell::from("running").green()
            } else {
                Cell::from(c.state.clone()).red()
            },
            health_cell(c),
            domain,
            if c.running() {
                Cell::from(format!("{:.2}%", c.cpu_percent)).fg(level_color(c.cpu_percent))
            } else {
                dash()
            },
            if c.running() {
                Cell::from(bytes(c.mem_used as f64))
            } else {
                dash()
            },
            if c.running() {
                Cell::from(format!("{:.1}%", c.mem_percent()))
            } else {
                dash()
            },
            if c.running() {
                Cell::from(format!(
                    "{} / {}",
                    bytes(c.net_rx as f64),
                    bytes(c.net_tx as f64)
                ))
            } else {
                dash()
            },
            if c.running() {
                Cell::from(format!(
                    "{} / {}",
                    bytes(c.block_read as f64),
                    bytes(c.block_write as f64)
                ))
            } else {
                dash()
            },
            if c.running() {
                Cell::from(c.pids.to_string())
            } else {
                dash()
            },
            Cell::from(c.status.clone()).fg(Color::DarkGray),
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Percentage(18),
            Constraint::Length(8),
            Constraint::Length(10),
            Constraint::Length(7),
            Constraint::Length(8),
            Constraint::Length(10),
            Constraint::Length(6),
            Constraint::Length(20),
            Constraint::Length(20),
            Constraint::Length(5),
            Constraint::Min(10),
        ],
    )
    .header(header(&[
        "Container",
        "State",
        "Health",
        "Domain",
        "CPU",
        "Memory",
        "Mem%",
        "Net ↓/↑",
        "Disk R/W",
        "PIDs",
        "Status",
    ]))
    .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED))
    .block(Block::bordered().title(format!(" All containers ({}) ", list.len())));
    let mut state = TableState::default()
        .with_selected(Some(app.container_sel.min(sorted.len().saturating_sub(1))));
    f.render_stateful_widget(table, table_area, &mut state);
    set_table_hit(app, table_area, &state);

    let [mem_area, cpu_area] =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .areas(chart_area);
    let mut by_mem = running.clone();
    by_mem.sort_by_key(|c| std::cmp::Reverse(c.mem_used));
    let bars: Vec<Bar> = by_mem
        .iter()
        .take(10)
        .map(|c| {
            let mb = c.mem_used / 1_048_576;
            Bar::default()
                .value(mb)
                .label(Line::from(short(&c.name, 22)))
                .text_value(format!("{mb} MB"))
                .style(Style::new().fg(Color::Magenta))
        })
        .collect();
    f.render_widget(
        BarChart::default()
            .direction(Direction::Horizontal)
            .bar_width(1)
            .bar_gap(0)
            .data(BarGroup::default().bars(&bars))
            .block(Block::bordered().title(" Memory by container (top 10) ")),
        mem_area,
    );

    let mut by_cpu = running.clone();
    by_cpu.sort_by(|a, b| b.cpu_percent.total_cmp(&a.cpu_percent));
    let bars: Vec<Bar> = by_cpu
        .iter()
        .take(10)
        .map(|c| {
            Bar::default()
                .value((c.cpu_percent * 100.0).round() as u64)
                .label(Line::from(short(&c.name, 22)))
                .text_value(format!("{:.2}%", c.cpu_percent))
                .style(Style::new().fg(ACCENT))
        })
        .collect();
    f.render_widget(
        BarChart::default()
            .direction(Direction::Horizontal)
            .bar_width(1)
            .bar_gap(0)
            .data(BarGroup::default().bars(&bars))
            .block(Block::bordered().title(" CPU by container (top 10) ")),
        cpu_area,
    );
}

// ───────────────────────────── 4. History ─────────────────────────────

fn history(f: &mut Frame, area: Rect, app: &App) {
    let cutoff = Utc::now() - ChronoDuration::hours(app.history_hours);
    let points: Vec<_> = app
        .history
        .points
        .iter()
        .filter(|p| p.time >= cutoff)
        .collect();

    let [title, charts, table_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Percentage(68),
        Constraint::Min(5),
    ])
    .areas(area);

    let range_tabs = Line::from(vec![
        " Range: ".bold(),
        range_span("1h", app.history_hours == 1),
        " ".into(),
        range_span("6h", app.history_hours == 6),
        " ".into(),
        range_span("24h", app.history_hours == 24),
        match (points.first(), points.last()) {
            (Some(a), Some(b)) => format!(
                "   {} samples, {} → {}",
                points.len(),
                local(a.time, "%m-%d %H:%M"),
                local(b.time, "%H:%M")
            )
            .dark_gray(),
            _ => "".into(),
        },
    ]);
    f.render_widget(Paragraph::new(range_tabs), title);

    if points.len() < 2 {
        f.render_widget(
            Paragraph::new(" Not enough history yet — the monitor records a sample every minute.")
                .yellow()
                .block(Block::bordered()),
            charts.union(table_area),
        );
        return;
    }

    let t0 = points[0].time;
    let x = |t: DateTime<Utc>| (t - t0).num_seconds() as f64;
    let x_max = x(points[points.len() - 1].time).max(1.0);
    let x_labels = vec![
        Span::raw(local(t0, "%H:%M")),
        Span::raw(local(
            t0 + ChronoDuration::seconds((x_max / 2.0) as i64),
            "%H:%M",
        )),
        Span::raw(local(points[points.len() - 1].time, "%H:%M")),
    ];
    let series = |get: &dyn Fn(&crate::metrics::MetricPoint) -> f64| -> Vec<(f64, f64)> {
        points.iter().map(|p| (x(p.time), get(p))).collect()
    };

    let cpu = series(&|p| p.cpu);
    let mem = series(&|p| p.mem);
    let disk = series(&|p| p.disk);
    let load = series(&|p| p.load1);
    let rx = series(&|p| p.net_rx);
    let tx = series(&|p| p.net_tx);

    let rows =
        Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)]).split(charts);
    let top =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).split(rows[0]);
    let bottom =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).split(rows[1]);

    let stats = |v: &[(f64, f64)], fmt: &dyn Fn(f64) -> String| {
        let vals: Vec<f64> = v.iter().map(|p| p.1).collect();
        let avg = vals.iter().sum::<f64>() / vals.len() as f64;
        let max = vals.iter().copied().fold(f64::MIN, f64::max);
        format!(
            " now {} · avg {} · max {} ",
            fmt(*vals.last().unwrap()),
            fmt(avg),
            fmt(max)
        )
    };
    let pct = |v: f64| format!("{v:.0}%");

    line_chart(
        f,
        top[0],
        " CPU & RAM % ",
        &stats(&cpu, &pct),
        vec![("CPU", Color::Cyan, &cpu), ("RAM", Color::Magenta, &mem)],
        x_max,
        &x_labels,
        Some(100.0),
        &pct,
    );
    line_chart(
        f,
        top[1],
        " Disk % ",
        &stats(&disk, &pct),
        vec![("Disk", Color::Yellow, &disk)],
        x_max,
        &x_labels,
        Some(100.0),
        &pct,
    );
    line_chart(
        f,
        bottom[0],
        " Load (1 min) ",
        &stats(&load, &|v| format!("{v:.2}")),
        vec![("Load", Color::LightRed, &load)],
        x_max,
        &x_labels,
        None,
        &|v| format!("{v:.1}"),
    );
    line_chart(
        f,
        bottom[1],
        " Network ",
        &stats(&rx, &rate),
        vec![("in", Color::Green, &rx), ("out", Color::Blue, &tx)],
        x_max,
        &x_labels,
        None,
        &rate,
    );

    // Per-container averages over the range.
    let mut agg: HashMap<&str, (f64, f64, f64, u64, usize)> = HashMap::new();
    for p in &points {
        for c in &p.containers {
            let e = agg.entry(c.name.as_str()).or_insert((0.0, 0.0, 0.0, 0, 0));
            e.0 += c.cpu;
            e.1 = e.1.max(c.cpu);
            e.2 += c.mem as f64;
            e.3 = e.3.max(c.mem);
            e.4 += 1;
        }
    }
    let mut rows: Vec<_> = agg.into_iter().collect();
    rows.sort_by(|a, b| (b.1.2 / b.1.4 as f64).total_cmp(&(a.1.2 / a.1.4 as f64)));
    let table_rows = rows.iter().map(|(name, (cpu, max_cpu, mem, max_mem, n))| {
        let avg_cpu = cpu / *n as f64;
        Row::new(vec![
            Cell::from(name.to_string()),
            Cell::from(format!("{avg_cpu:.2}%")).fg(level_color(avg_cpu)),
            Cell::from(format!("{max_cpu:.2}%")),
            Cell::from(bytes(mem / *n as f64)),
            Cell::from(bytes(*max_mem as f64)),
            Cell::from(bar_text((mem / *n as f64) / 1_073_741_824.0 * 100.0, 20))
                .fg(Color::Magenta),
        ])
    });
    let table = Table::new(
        table_rows,
        [
            Constraint::Percentage(30),
            Constraint::Length(10),
            Constraint::Length(10),
            Constraint::Length(11),
            Constraint::Length(11),
            Constraint::Min(10),
        ],
    )
    .header(header(&[
        "Container",
        "Avg CPU",
        "Peak CPU",
        "Avg memory",
        "Peak memory",
        "Avg memory (of 1 GB)",
    ]))
    .block(Block::bordered().title(" Per-container usage over range "));
    f.render_widget(table, table_area);
}

/// (legend name, colour, points)
type Series<'a> = (&'a str, Color, &'a Vec<(f64, f64)>);

#[allow(clippy::too_many_arguments)]
fn line_chart(
    f: &mut Frame,
    area: Rect,
    title: &str,
    stats: &str,
    series: Vec<Series>,
    x_max: f64,
    x_labels: &[Span],
    y_max: Option<f64>,
    fmt: &dyn Fn(f64) -> String,
) {
    let top = y_max.unwrap_or_else(|| {
        series
            .iter()
            .flat_map(|s| s.2.iter().map(|p| p.1))
            .fold(0.0001, f64::max)
            * 1.15
    });
    let single = series.len() == 1;
    let datasets = series
        .iter()
        .map(|(name, color, data)| {
            Dataset::default()
                .name(name.to_string())
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::new().fg(*color))
                .data(data)
        })
        .collect();
    let mut chart = Chart::new(datasets);
    if single {
        chart = chart.legend_position(None);
    }
    let chart = chart
        .block(
            Block::bordered()
                .title(title.bold())
                .title_bottom(Line::from(stats.to_string()).dark_gray().right_aligned()),
        )
        .x_axis(
            Axis::default()
                .bounds([0.0, x_max])
                .labels(x_labels.to_vec())
                .style(Style::new().fg(Color::DarkGray)),
        )
        .y_axis(
            Axis::default()
                .bounds([0.0, top])
                .labels(vec![
                    Span::raw(fmt(0.0)),
                    Span::raw(fmt(top / 2.0)),
                    Span::raw(fmt(top)),
                ])
                .style(Style::new().fg(Color::DarkGray)),
        );
    f.render_widget(chart, area);
}

fn range_span(label: &str, active: bool) -> Span<'static> {
    if active {
        Span::styled(
            format!(" {label} "),
            Style::new().fg(Color::Black).bg(ACCENT).bold(),
        )
    } else {
        Span::styled(format!(" {label} "), Style::new().fg(Color::Gray))
    }
}

// ───────────────────────────── 5. Email ─────────────────────────────

fn email(f: &mut Frame, area: Rect, app: &App) {
    let e = &app.settings.email_sender;
    let creds_ok = !e.user_name.trim().is_empty() && !e.password.trim().is_empty();
    let user_masked = if creds_ok {
        format!("{}****", e.user_name.chars().take(4).collect::<String>())
    } else {
        String::new()
    };

    let [info, input, kind, status] = Layout::vertical([
        Constraint::Length(6),
        Constraint::Length(3),
        Constraint::Length(4),
        Constraint::Min(3),
    ])
    .areas(area);

    let lines = vec![
        Line::from(vec![
            "SMTP   ".dark_gray(),
            format!("{}:{}", e.host, e.port).bold(),
            format!("  (STARTTLS: {})", e.enable_ssl).into(),
        ]),
        Line::from(vec![
            "From   ".dark_gray(),
            format!("{} <{}>", e.from_name, e.from_email).into(),
        ]),
        if creds_ok {
            Line::from(vec![
                "User   ".dark_gray(),
                user_masked.into(),
                "  ✔ credentials set".green(),
            ])
        } else {
            Line::from(vec![
                "User   ".dark_gray(),
                "✖ SMTP username/password not set — put them in .env"
                    .red()
                    .bold(),
            ])
        },
        Line::from(vec![
            "Alerts ".dark_gray(),
            app.settings.health_check.recipients.join(", ").into(),
        ]),
    ];
    f.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" Email sender ")),
        info,
    );

    let input_style = if app.email_editing {
        Style::new().fg(Color::Yellow)
    } else {
        Style::new()
    };
    let cursor = if app.email_editing { "▏" } else { "" };
    f.render_widget(
        Paragraph::new(format!("{}{cursor}", app.email_input)).block(
            Block::bordered()
                .title(" Send test to (comma separated) — e to edit ")
                .border_style(input_style),
        ),
        input,
    );

    let choice = |label: &str, active: bool| {
        if active {
            Line::from(vec![" ● ".fg(ACCENT).bold(), label.to_string().bold()])
        } else {
            Line::from(vec![" ○ ".dark_gray(), label.to_string().dark_gray()])
        }
    };
    f.render_widget(
        Paragraph::new(vec![
            choice("Simple test email", !app.email_sample),
            choice(
                "Sample outage alert (fake DOWN + RECOVERED data)",
                app.email_sample,
            ),
        ])
        .block(Block::bordered().title(" Email type — s to switch ")),
        kind,
    );

    let status_line = if app.email_sending {
        Line::from(" ⏳ Sending…".yellow())
    } else {
        match &app.email_status {
            None => Line::from(" Press Enter to send.".dark_gray()),
            Some(Ok(m)) => Line::from(format!(" ✔ {m}").green().bold()),
            Some(Err(m)) => Line::from(format!(" ✖ {m}").red().bold()),
        }
    };
    f.render_widget(
        Paragraph::new(status_line)
            .wrap(Wrap { trim: false })
            .block(Block::bordered().title(" Result ")),
        status,
    );
}

// ───────────────────────────── 6. Config ─────────────────────────────

fn config(f: &mut Frame, area: Rect, app: &App) {
    let h = &app.settings.health_check;
    let m = &app.settings.monitoring;
    let e = &app.settings.email_sender;
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(area);

    let kv = |k: &str, v: String| Line::from(vec![format!("{k:<18}").dark_gray(), v.into()]);
    let lines = vec![
        Line::from("App".bold().fg(ACCENT)),
        kv("Name", app.settings.app.name.clone()),
        kv("Time zone", app.settings.app.time_zone.clone()),
        kv("Version", env!("CARGO_PKG_VERSION").to_string()),
        Line::from(""),
        Line::from("Domain checks".bold().fg(ACCENT)),
        kv("Interval", duration_text(h.interval_seconds)),
        kv("Timeout", format!("{}s", h.timeout_seconds)),
        kv("Follow redirects", h.follow_redirects.to_string()),
        kv("Recipients", h.recipients.join(", ")),
        kv("Report file", app.report_store.path.display().to_string()),
        kv("Ignore (config)", h.ignore.join(", ")),
        kv(
            "Ignored in UI",
            format!(
                "{} site(s), {} container(s)  ({})",
                app.ignore_list.urls.len(),
                app.ignore_list.containers.len(),
                app.ignore_store.path.display()
            ),
        ),
        Line::from(""),
        Line::from("Email".bold().fg(ACCENT)),
        kv(
            "SMTP",
            format!("{}:{} (STARTTLS: {})", e.host, e.port, e.enable_ssl),
        ),
        kv("From", format!("{} <{}>", e.from_name, e.from_email)),
        Line::from(""),
        Line::from("Server monitoring".bold().fg(ACCENT)),
        kv("Enabled", m.enabled.to_string()),
        kv("Sample every", format!("{}s", m.sample_seconds)),
        kv("Keep history", format!("{}h", m.history_hours)),
        kv(
            "Alert limits",
            crate::usage_alert::limits_text(&app.alert_limits()),
        ),
        kv("Host /proc", m.host_proc_path.clone()),
        kv("Host root", m.host_root_path.clone()),
        kv("Docker", m.docker_endpoint.clone()),
        kv("History file", app.metrics_store.path.display().to_string()),
        Line::from(""),
        Line::from("Auto-discovery".bold().fg(ACCENT)),
        kv("Enabled", app.settings.discovery.enabled.to_string()),
        kv(
            "Runs",
            format!(
                "at start, daily {} ({}), d in Domains tab",
                app.settings.discovery.time, app.settings.app.time_zone
            ),
        ),
        kv(
            "Last run",
            match app.discovered.last_run_utc {
                Some(t) => format!(
                    "{} ({} ago), {} site(s)",
                    local(t, "%m-%d %H:%M"),
                    ago(Utc::now() - t),
                    app.discovered.sites.len()
                ),
                None => "never".into(),
            },
        ),
        kv(
            "Sources",
            [
                (app.settings.discovery.docker, "docker"),
                (app.settings.discovery.nginx, "nginx"),
                (app.settings.discovery.caddy, "caddy"),
            ]
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, n)| *n)
            .collect::<Vec<_>>()
            .join(", "),
        ),
    ];
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(Block::bordered().title(" Settings ")),
        left,
    );

    let targets = app.all_targets();
    let rows = targets.iter().map(|d| {
        let configured = h.domains.iter().any(|c| c.url == d.url);
        let ignored = crate::ignore::reason(d, &h.ignore, &app.ignore_list);
        Row::new(vec![
            Cell::from(d.url.clone()),
            Cell::from(d.container.clone()).fg(Color::Gray),
            if let Some(r) = ignored {
                Cell::from(format!("ignored ({})", r.label())).dark_gray()
            } else if !configured {
                Cell::from(match h.discovered_health_path.trim() {
                    "" => "200 auto".to_string(),
                    path => format!("200 auto, or {path}"),
                })
                .fg(ACCENT)
            } else if d.expected_status == 200 {
                Cell::from("200").dark_gray()
            } else {
                Cell::from(d.expected_status.to_string()).yellow()
            },
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Percentage(50),
            Constraint::Percentage(28),
            Constraint::Length(19),
        ],
    )
    .header(header(&["Domain", "Container", "Expects"]))
    .block(Block::bordered().title(format!(" Monitored domains ({}) ", targets.len())));
    f.render_widget(table, right);
}

// ───────────────────────────── 7. Usage alerts ─────────────────────────────

fn alerts(f: &mut Frame, area: Rect, app: &App) {
    let [limits_area, history_area] =
        Layout::vertical([Constraint::Length(8), Constraint::Min(4)]).areas(area);

    let limits = app.alert_limits();
    let now = app.host.as_ref().map(|h| {
        [
            (h.cpu_percent, limits.cpu_alert_percent),
            (h.mem_percent(), limits.memory_alert_percent),
            (h.disk_percent(), limits.disk_alert_percent),
        ]
    });
    let rows = ALERT_ROWS.iter().enumerate().map(|(i, name)| {
        let value = app.alert_value(i);
        let editing = app.alert_sel == i && app.alert_edit.is_some();
        let value_cell = match (&app.alert_edit, editing, i, value) {
            (Some(input), true, 3, _) => Cell::from(format!("{input}▏ min")).yellow().bold(),
            (Some(input), true, _, _) => Cell::from(format!("{input}▏ %")).yellow().bold(),
            (_, _, 3, _) => Cell::from(match limits.alert_after_seconds {
                0 => "none".to_string(),
                s if s.is_multiple_of(60) => format!("{} min", s / 60),
                s => format!("{s}s"),
            }),
            (_, _, _, 0) => Cell::from("off").dark_gray(),
            (_, _, _, v) => Cell::from(format!("{v}%")),
        };
        let now_cell = match now.and_then(|n| n.get(i).copied()) {
            Some((used, limit)) if limit > 0 && used >= f64::from(limit) => {
                Cell::from(format!("{used:.1}%  above the limit"))
                    .red()
                    .bold()
            }
            Some((used, _)) => Cell::from(format!("{used:.1}%")).green(),
            None if i == 3 => Cell::from(""),
            None => Cell::from("…").dark_gray(),
        };
        Row::new(vec![
            Cell::from(name.to_string()),
            value_cell,
            now_cell,
            if app.alert_changed_here(i) {
                Cell::from("set here").fg(ACCENT)
            } else {
                Cell::from("config").dark_gray()
            },
        ])
    });
    let to = if app.settings.email_enabled() {
        format!(
            "emails go to {}",
            app.settings.health_check.recipients.join(", ")
        )
    } else {
        "email not configured, alerts go to the log only".to_string()
    };
    let table = Table::new(
        rows,
        [
            Constraint::Length(20),
            Constraint::Length(12),
            Constraint::Length(26),
            Constraint::Min(8),
        ],
    )
    .header(header(&["Setting", "Value", "Now", "From"]))
    .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED))
    .block(Block::bordered().title(format!(" Usage alert limits — {to} ")));
    let mut state = TableState::default().with_selected(Some(app.alert_sel));
    f.render_stateful_widget(table, limits_area, &mut state);
    set_table_hit(app, limits_area, &state);

    let email_on = app.settings.email_enabled();
    let events = &app.usage_history.events;
    let rows: Vec<Row> = events
        .iter()
        .rev()
        .map(|e| {
            Row::new(vec![
                Cell::from(local(e.time_utc, "%Y-%m-%d %H:%M")),
                if e.kind == "HIGH" {
                    Cell::from("HIGH").red().bold()
                } else {
                    Cell::from("RECOVERED").green().bold()
                },
                Cell::from(e.resource.clone()),
                Cell::from(format!("{:.1}%", e.value)),
                Cell::from(format!("{}%", e.limit)).fg(Color::Gray),
                if e.email_sent {
                    Cell::from("sent").green()
                } else if !email_on {
                    Cell::from("-").dark_gray()
                } else {
                    Cell::from("failed").red()
                },
            ])
        })
        .collect();
    let title = if rows.is_empty() {
        " Previous alerts — none yet ".to_string()
    } else {
        format!(" Previous alerts ({}) ", rows.len())
    };
    let table = Table::new(
        rows,
        [
            Constraint::Length(18),
            Constraint::Length(11),
            Constraint::Length(10),
            Constraint::Length(9),
            Constraint::Length(7),
            Constraint::Min(7),
        ],
    )
    .header(header(&[
        "Time", "Event", "Resource", "Usage", "Limit", "Email",
    ]))
    .block(Block::bordered().title(title));
    f.render_widget(table, history_area);
}

// ───────────────────────────── helpers ─────────────────────────────

/// Remember where a bordered, selectable table was drawn, for mouse clicks.
fn set_table_hit(app: &App, area: Rect, state: &TableState) {
    let inner = Block::bordered().inner(area);
    app.hit.borrow_mut().table = Some((inner, state.offset()));
}

fn header(cols: &[&str]) -> Row<'static> {
    Row::new(
        cols.iter()
            .map(|c| Cell::from(c.to_string()))
            .collect::<Vec<_>>(),
    )
    .style(Style::new().fg(ACCENT).add_modifier(Modifier::BOLD))
    .bottom_margin(0)
}

fn badge(healthy: bool) -> Cell<'static> {
    if healthy {
        Cell::from(Line::from(" UP ".bold().fg(Color::Black).bg(Color::Green)))
    } else {
        Cell::from(Line::from("DOWN".bold().fg(Color::White).bg(Color::Red)))
    }
}

fn health_cell(c: &ContainerUsage) -> Cell<'static> {
    match c.health() {
        "healthy" => Cell::from("healthy").green(),
        "unhealthy" => Cell::from("unhealthy").red().bold(),
        "starting" => Cell::from("starting").yellow(),
        _ => Cell::from("-").dark_gray(),
    }
}

pub fn level_color(percent: f64) -> Color {
    if percent >= 90.0 {
        Color::Red
    } else if percent >= 70.0 {
        Color::Yellow
    } else {
        Color::Green
    }
}

fn bar_text(percent: f64, width: usize) -> String {
    let filled = ((percent.clamp(0.0, 100.0) / 100.0) * width as f64).round() as usize;
    format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max - 1).collect::<String>() + "…"
    }
}

pub fn bytes(mut b: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut i = 0;
    while b.abs() >= 1024.0 && i < UNITS.len() - 1 {
        b /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b:.0} {}", UNITS[i])
    } else {
        format!("{b:.1} {}", UNITS[i])
    }
}

fn rate(b: f64) -> String {
    format!("{}/s", bytes(b))
}

fn local(t: DateTime<Utc>, fmt: &str) -> String {
    t.with_timezone(&crate::config::time_zone())
        .format(fmt)
        .to_string()
}

fn ago(d: ChronoDuration) -> String {
    let s = d.num_seconds().max(0);
    if s >= 86_400 {
        format!("{}d {}h", s / 86_400, (s % 86_400) / 3600)
    } else if s >= 3600 {
        format!("{}h {}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m {}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

fn uptime_text(secs: u64) -> String {
    ago(ChronoDuration::seconds(secs as i64))
}

fn duration_text(secs: u64) -> String {
    if secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else if secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}
