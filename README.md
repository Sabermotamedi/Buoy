# ⚓ Buoy

**A tiny beacon for your servers.** Buoy checks your websites, emails you when one goes down (and when it
comes back), and watches your server and Docker containers — with an `htop`-style terminal UI.

- **Tiny:** one static binary, **~3 MB RAM**, **~8 MB Docker image**, near-zero CPU
- **Website checks:** status code, redirects, timeouts, expected status per URL, container name per URL
- **Alerts on change only:** one email when a site goes DOWN, one when it RECOVERS — retried if sending fails
- **Server monitoring:** CPU, RAM, swap, disk, load, network, plus CPU / memory / network / disk I/O per container
- **24 h history** with graphs (1 h / 6 h / 24 h)
- **Terminal UI** over SSH — no web port, no login page, nothing exposed
- **No database, no runtime:** state is two small JSON files; TLS roots and time zones are compiled in

![Buoy terminal UI: containers](https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/docs/screenshots/containers.png)

## Quick start

📖 **New here? Read the full [User Guide](https://github.com/Sabermotamedi/Buoy/blob/main/docs/GUIDE.md)** — install, configure websites and email, server
monitoring, the terminal UI, updates and troubleshooting.


Website checks only (no config file needed):

```bash
docker run -d --name buoy --restart unless-stopped \
  -e HealthCheck__Domains__0__Url=https://example.com \
  -e HealthCheck__Domains__1__Url=https://api.example.com/health \
  -v buoy-data:/data \
  sabermm/buoy
```

Without email settings Buoy logs alerts only (`docker logs buoy`). Open the UI:

```bash
docker exec -it buoy buoy ui
```

Full setup with email alerts and server + container monitoring:
[`examples/docker-compose.yml`](examples/docker-compose.yml) and [`examples/buoy.json`](examples/buoy.json).

```bash
mkdir buoy && cd buoy
curl -O https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/examples/docker-compose.yml
curl -O https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/examples/buoy.json
# edit buoy.json; put SMTP credentials in .env (see .env.example)
docker compose up -d
docker exec -it buoy buoy ui
```

Tip — open the UI like `htop`: `alias buoy='docker exec -it buoy buoy ui'`

## Terminal UI

| Key | Action |
|---|---|
| `1`–`6`, `Tab`, `←` `→` | switch tab |
| `r` | Domains: run all checks now (not saved, no email) · `Esc` back |
| `h` | History: switch range 1 h / 6 h / 24 h |
| `e` / `s` / `Enter` | Email: edit recipients / switch simple test ↔ sample outage alert / send |
| `q` | quit |

| Domains | History |
|---|---|
| ![Domains tab](https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/docs/screenshots/domains.png) | ![History tab](https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/docs/screenshots/history.png) |
| **Containers** | **Config** |
| ![Containers tab](https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/docs/screenshots/containers.png) | ![Config tab](https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/docs/screenshots/config.png) |

Tabs: **Domains** (status, response, since when, recent alerts) · **VPS live** (gauges, trends, top containers) ·
**Containers** (all containers, health, linked domain status, CPU, memory, net, disk I/O, PIDs) ·
**History** (CPU/RAM, disk, load, network charts, per-container averages) · **Email** (send a test) · **Config**.

## Configuration

Buoy reads, in order (later wins):

1. Built-in defaults
2. JSON file at `BUOY_CONFIG` (default `./buoy.json`; in Docker `/config/buoy.json`) — optional
3. `.env` in the working directory — optional
4. Environment variables `Section__Key` (case-insensitive), lists by index: `HealthCheck__Recipients__0=…`

Check what Buoy actually uses (secrets masked): `docker exec buoy buoy check-config`

| Setting | Default | Description |
|---|---|---|
| `App.Name` | `Buoy` | Name in the UI, emails and User-Agent |
| `App.TimeZone` | `UTC` | IANA time zone for emails and the UI, e.g. `Europe/Berlin` |
| `App.DataDir` | `data` (Docker: `/data`) | Where `report.json` and `metrics.json` are kept |
| `HealthCheck.Domains[]` | – | `{ "Url", "Container", "ExpectedStatus" (200) }` |
| `HealthCheck.IntervalSeconds` | `300` | Time between checks |
| `HealthCheck.TimeoutSeconds` | `15` | Timeout per check |
| `HealthCheck.FollowRedirects` | `true` | Follow up to 5 redirects |
| `HealthCheck.Recipients[]` | – | Alert email recipients; empty = log only |
| `HealthCheck.MaxEvents` | `200` | Alert history kept in the report |
| `EmailSender.Host` / `Port` | – / `587` | SMTP server (STARTTLS when `EnableSSL` is true) |
| `EmailSender.UserName` / `Password` | – | SMTP credentials — prefer env vars / `.env` |
| `EmailSender.FromEmail` / `FromName` | – | Sender |
| `Monitoring.Enabled` | `true` | Server + container monitoring (auto-off when `/proc` is not mounted) |
| `Monitoring.SampleSeconds` | `60` | Sample interval |
| `Monitoring.HistoryHours` | `24` | History kept |
| `Monitoring.HostProcPath` / `HostRootPath` | `/proc` / `/` (Docker: `/host/proc` / `/host/root`) | Host paths |
| `Monitoring.DockerEndpoint` | `unix:///var/run/docker.sock` | Docker API |

`ExpectedStatus` is for endpoints that normally answer something else — e.g. an API whose root returns `404`:
the check still fails on `502`, timeouts or DNS errors.

## Commands

```
buoy                  monitor (default)
buoy ui               terminal UI
buoy check-config     print the effective configuration (secrets masked)
buoy preview <dir>    write the email templates as HTML files
buoy version
```

## Security notes

- Mounting `/var/run/docker.sock` (even read-only) gives full control over Docker. Leave it out if you only need
  website checks; container stats are then unavailable.
- `/proc` and `/` are mounted read-only and are used only to read usage numbers.
- Keep SMTP credentials in `.env` or env vars, not in `buoy.json`.

## Buoy vs. alternatives

| | Buoy | Gatus | Uptime Kuma | Beszel | Glances |
|---|---|---|---|---|---|
| Website checks + alerts | ✅ | ✅ | ✅ | – | – |
| Server + container usage | ✅ | – | – | ✅ | ✅ |
| Terminal UI | ✅ | – | – | – | ✅ |
| RAM | ~3 MB | ~20 MB | ~100 MB+ | ~10–25 MB | ~50 MB |

See [ROADMAP.md](ROADMAP.md) for what's next (webhook/Slack/Telegram alerts, SSL expiry, root-cause alerts,
auto-restart, multi-server mesh).

## Build from source

```bash
cargo build --release          # target/release/buoy
docker build -t buoy .
```

## Documentation

- [User Guide](https://github.com/Sabermotamedi/Buoy/blob/main/docs/GUIDE.md) — step-by-step setup and configuration
- [Changelog](CHANGELOG.md) · [Roadmap](ROADMAP.md)

## License

[MIT](LICENSE)
