# ⚓ Buoy

**A tiny beacon for your servers.** Buoy checks your websites, emails you when one goes down (and when it
comes back), and watches your server and Docker containers — with an `htop`-style terminal UI.

- **Tiny:** one static binary, **~3 MB RAM**, **~8 MB Docker image**, near-zero CPU
- **Easy install:** `sudo apt install buoy` on Debian / Ubuntu, or one `docker run`
- **Website checks:** status code, redirects, timeouts, expected status per URL, container name per URL
- **Auto-discovery:** finds your sites in nginx / Caddy configs and Traefik, nginx-proxy and Caddy Docker labels —
  no need to list every URL (`buoy discover`)
- **Alerts on change only:** one email when a site goes DOWN, one when it RECOVERS — retried if sending fails
- **Server monitoring:** CPU, RAM, swap, disk, load, network, plus CPU / memory / network / disk I/O per container
- **Usage alerts:** email when CPU, RAM or disk stays above a limit (default 90 %), and when it is back to normal
- **24 h history** with graphs (1 h / 6 h / 24 h)
- **Terminal UI** over SSH — no web port, no login page, nothing exposed
- **No database, no runtime:** state is two small JSON files; TLS roots and time zones are compiled in

![Buoy terminal UI: containers](https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/docs/screenshots/containers.png)

## Quick start

📖 **New here? Read the full [User Guide](https://github.com/Sabermotamedi/Buoy/blob/main/docs/GUIDE.md)** — install, configure websites and email, server
monitoring, the terminal UI, updates and troubleshooting.

Two ways to install: **apt** (Debian / Ubuntu, no Docker needed) or **Docker**.

### Install with apt (Debian / Ubuntu)

```bash
curl -fsSL https://sabermotamedi.github.io/Buoy/key.gpg | sudo tee /usr/share/keyrings/buoy.gpg >/dev/null
echo "deb [signed-by=/usr/share/keyrings/buoy.gpg] https://sabermotamedi.github.io/Buoy stable main" | sudo tee /etc/apt/sources.list.d/buoy.list
sudo apt update && sudo apt install buoy
```

Buoy starts as a systemd service and already watches the server and the sites it discovers. Open the UI with
`sudo buoy ui`. For your own URLs and email alerts, edit `/etc/buoy/buoy.json` and run
`sudo systemctl restart buoy`. Updates come with `sudo apt upgrade`.

Prefer a single file? Download `buoy_amd64.deb` or `buoy_arm64.deb` from the
[latest release](https://github.com/Sabermotamedi/Buoy/releases/latest) and run `sudo apt install ./buoy_amd64.deb`.

### Docker: website checks only (one command)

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

### Full setup with Docker Compose (email alerts + server and container monitoring)

**1. Create a folder:**

```bash
mkdir -p ~/buoy && cd ~/buoy
```

**2. Create `docker-compose.yml`** — change the URLs, emails and SMTP server to yours:

```yaml
services:
  buoy:
    image: sabermm/buoy:latest
    container_name: buoy
    restart: unless-stopped
    env_file: .env                     # SMTP user + password (step 3)
    environment:
      App__Name: Buoy
      App__TimeZone: UTC               # e.g. Europe/Berlin, Asia/Dubai

      # Websites to check (add __2__, __3__, ...)
      HealthCheck__IntervalSeconds: 300
      HealthCheck__Domains__0__Url: https://example.com
      HealthCheck__Domains__0__Container: website        # optional: container behind this URL
      HealthCheck__Domains__1__Url: https://api.example.com/health
      HealthCheck__Domains__1__Container: api

      # Sites in nginx / Caddy configs and Traefik / nginx-proxy labels are also found automatically
      # (needs the mounts below; turn off with Discovery__Enabled: "false").
      # Skip sites: URL, host or container name, * wildcard (or press i in the UI)
      # HealthCheck__Ignore__0: "*.staging.example.com"

      # Who gets the alert emails (add __1__, __2__, ...)
      HealthCheck__Recipients__0: you@example.com

      # SMTP server (port 587, STARTTLS)
      EmailSender__Host: smtp.gmail.com
      EmailSender__Port: 587
      EmailSender__FromEmail: you@gmail.com
      EmailSender__FromName: Buoy
    volumes:
      - ./data:/data
      # Server + container monitoring (read-only). Remove these 3 lines for website checks only.
      - /proc:/host/proc:ro
      - /:/host/root:ro
      - /var/run/docker.sock:/var/run/docker.sock:ro
```

**3. Create `.env`** with your SMTP login (kept out of the compose file):

```bash
cat > .env <<'END'
EmailSender__UserName=you@gmail.com
EmailSender__Password=your-smtp-password
END
chmod 600 .env
```

| Provider | `EmailSender__Host` | Login |
|---|---|---|
| Gmail | `smtp.gmail.com` | Gmail address + [App Password](https://myaccount.google.com/apppasswords) (not your normal password) |
| Outlook / Microsoft 365 | `smtp.office365.com` | your address + password |
| Amazon SES | `email-smtp.<region>.amazonaws.com` | SES SMTP credentials |
| Mailgun | `smtp.mailgun.org` | SMTP user + password |
| Brevo | `smtp-relay.brevo.com` | SMTP login + SMTP key |
| Resend | `smtp.resend.com` (port 587) | `resend` + API key |

**4. Check and start:**

```bash
docker compose run --rm buoy check-config   # shows the settings, "email alerts: enabled"
docker compose up -d
docker logs buoy                            # first check results
```

**5. Open the UI and send a test email:** `docker exec -it buoy buoy ui` → press `5` → `Enter`.

Prefer a JSON config file? See [`examples/docker-compose.yml`](examples/docker-compose.yml) +
[`examples/buoy.json`](examples/buoy.json). Every option is explained in the
[User Guide](https://github.com/Sabermotamedi/Buoy/blob/main/docs/GUIDE.md).

Deploying to a VPS (by hand or with GitHub Actions)? See [`examples/vps/`](examples/vps/): compose file,
config, deploy script, workflow and a `buoy` command for the UI.

Tip — open the UI like `htop`: `alias buoy='docker exec -it buoy buoy ui'`

## Terminal UI

| Key | Action |
|---|---|
| `1`–`7`, `Tab`, `←` `→` | switch tab |
| `↑` `↓` | Domains / Containers: select a row |
| `i` | Domains: ignore / un-ignore the site · Containers: ignore / un-ignore all sites of the container |
| `d` | Domains: discover sites now (new ones are checked from the next run) |
| `r` | Domains: run all checks now (not saved, no email) · `Esc` back |
| `h` | History: switch range 1 h / 6 h / 24 h |
| `e` / `s` / `Enter` | Email: edit recipients / switch simple test ↔ sample outage alert / send |
| `↑` `↓` / `e` / `d` | Usage alerts: select a limit / change it / back to the config value |
| `q` | quit |

| Domains | History |
|---|---|
| ![Domains tab](https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/docs/screenshots/domains.png) | ![History tab](https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/docs/screenshots/history.png) |
| **Containers** | **Config** |
| ![Containers tab](https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/docs/screenshots/containers.png) | ![Config tab](https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/docs/screenshots/config.png) |

Tabs: **Domains** (status, response, since when, recent alerts) · **VPS live** (gauges, trends, top containers) ·
**Containers** (all containers, health, linked domain status, CPU, memory, net, disk I/O, PIDs) ·
**History** (CPU/RAM, disk, load, network charts, per-container averages) · **Email** (send a test) · **Config** ·
**Usage alerts** (limits you can change, previous usage alerts).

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
| `App.ServerIp` | detected | This server's IP address as shown in emails; empty = detected automatically |
| `HealthCheck.Domains[]` | – | `{ "Url", "Container", "ExpectedStatus" (200) }` |
| `HealthCheck.IntervalSeconds` | `300` | Time between checks |
| `HealthCheck.TimeoutSeconds` | `15` | Timeout per check |
| `HealthCheck.FollowRedirects` | `true` | Follow up to 5 redirects |
| `HealthCheck.Recipients[]` | – | Alert email recipients; empty = log only |
| `HealthCheck.Ignore[]` | – | Sites not to check: URL, host or container name, `*` wildcard (also `i` in the UI) |
| `HealthCheck.MaxEvents` | `200` | Alert history kept in the report |
| `HealthCheck.DiscoveredHealthPath` | `/health` | Discovered sites only: also checked when `/` answers 404; a 200 there counts as up. Empty = off |
| `EmailSender.Host` / `Port` | – / `587` | SMTP server (STARTTLS when `EnableSSL` is true) |
| `EmailSender.UserName` / `Password` | – | SMTP credentials — prefer env vars / `.env` |
| `EmailSender.FromEmail` / `FromName` | – | Sender |
| `Monitoring.Enabled` | `true` | Server + container monitoring (auto-off when `/proc` is not mounted) |
| `Monitoring.SampleSeconds` | `60` | Sample interval |
| `Monitoring.HistoryHours` | `24` | History kept |
| `Monitoring.CpuAlertPercent` / `MemoryAlertPercent` / `DiskAlertPercent` | `90` | Email when server usage stays at or above this percentage; `0` = off |
| `Monitoring.AlertAfterSeconds` | `300` | How long usage must stay above the limit before the email is sent |
| `Monitoring.HostProcPath` / `HostRootPath` | `/proc` / `/` (Docker: `/host/proc` / `/host/root`) | Host paths |
| `Monitoring.DockerEndpoint` | `unix:///var/run/docker.sock` | Docker API |
| `Discovery.Enabled` | `true` | Also check sites found automatically (see `buoy discover`) |
| `Discovery.Time` | `06:00` | Daily discovery time (`App.TimeZone`); also runs at start, `buoy discover` and `d` in the UI |
| `Discovery.Docker` / `Nginx` / `Caddy` | `true` | Sources to read |
| `Discovery.NginxPaths[]` / `CaddyPaths[]` | `/etc/nginx` / `/etc/caddy/Caddyfile` | Host paths of the configs |

`ExpectedStatus` is for endpoints that normally answer something else — e.g. an API whose root returns `404`:
the check still fails on `502`, timeouts or DNS errors.

## Commands

```
buoy                  monitor (default)
buoy ui               terminal UI
buoy discover         find sites in nginx / Caddy configs and Docker labels now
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
cargo deb                      # target/debian/buoy_*.deb (needs cargo-deb)
docker build -t buoy .
```

## Documentation

- [User Guide](https://github.com/Sabermotamedi/Buoy/blob/main/docs/GUIDE.md) — step-by-step setup and configuration
- [Changelog](CHANGELOG.md) · [Roadmap](ROADMAP.md) · [Contributing](CONTRIBUTING.md)

## License

[MIT](LICENSE)
