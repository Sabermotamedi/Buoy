# Buoy — Roadmap

What makes Buoy different from Gatus, Uptime Kuma, Beszel or Glances:
**one tiny binary** that watches your sites *and* your server, **explains** why something broke,
and can **fix** it — with an htop-style terminal UI instead of a web dashboard.

## v0.1 — General & published ✅  *(released 0.1.0, see [PLAN.md](PLAN.md))*
- Domain checks, email alerts, VPS + container metrics, terminal UI
- Fully configurable (file or env only), Docker Hub multi-arch image

## v0.2 — Zero config & better alerts  *(0.2.0 and 0.2.1 released)*
- [x] Auto-discover sites from nginx / Caddy configs and Traefik, nginx-proxy, Caddy Docker labels (`buoy discover`, `Discovery.Enabled`)
- [x] Ignore sites: `HealthCheck.Ignore` patterns and the `i` key in the UI (`data/ignored.json`)
- [x] Sites on this server that time out through their public IP (hairpin NAT) are checked via the server directly
- [ ] Alert channels: generic webhook, Slack, Discord, Telegram (each optional)
- [ ] Confirm failures: alert only after N failed checks in a row (no false alarms from one blip)
- [ ] Per-domain options: method, headers, "body must contain", custom timeout
- [ ] SSL certificate expiry warnings (30 / 14 / 7 days)
- [ ] Heartbeat ping URL (e.g. Healthchecks.io) so you know if Buoy itself dies
- [ ] `/health` HTTP endpoint (optional, off by default)

## v0.3 — Explains outages (root cause)
- [ ] Alert includes the container's state, restart count, OOM-killed flag and last 20 log lines
- [ ] Correlate: "site down + container restarting + RAM 98%" → one clear message
- [ ] Trend alerts: disk full in ~N days, RAM growing (possible leak), response time doubled
- [ ] Daily / weekly summary email: uptime %, slowest sites, busiest containers

## v0.4 — Zero config & auto-fix
- [ ] Own Docker labels (`buoy.url=…`, `buoy.expect=404`, `buoy.ignore=true`)
- [ ] Optional auto-restart of the container behind a down domain (with limits + cooldown),
      then report "restarted, back UP"

## v0.5 — Multi-server mesh
- [ ] Buoys on several servers watch each other — a dead server is reported by the others
- [ ] One Buoy can collect the others' data; UI gets a "Servers" tab
- [ ] Optional Prometheus `/metrics` endpoint

## Ongoing
- [ ] Run as non-root by default (documented `docker` group for socket access)
- [ ] Standalone binaries on GitHub Releases (amd64 / arm64)
- [x] Screenshots in README
- [ ] Demo GIF in README
- [ ] Integration tests with a fake SMTP server
