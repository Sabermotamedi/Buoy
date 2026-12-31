# Buoy — User Guide

This guide shows how to install Buoy, configure it, and use it every day.
For a short overview, see the [README](../README.md).

**Contents**

1. [What you need](#1-what-you-need)
2. [Choose a setup](#2-choose-a-setup)
3. [Setup A — website checks only (one command)](#3-setup-a--website-checks-only-one-command)
4. [Setup B — full setup with Docker Compose](#4-setup-b--full-setup-with-docker-compose)
5. [Configure websites](#5-configure-websites)
6. [Configure email alerts](#6-configure-email-alerts)
7. [Server and container monitoring](#7-server-and-container-monitoring)
8. [Use the terminal UI](#8-use-the-terminal-ui)
9. [Environment variables instead of a file](#9-environment-variables-instead-of-a-file)
10. [All settings](#10-all-settings)
11. [Data, logs and backups](#11-data-logs-and-backups)
12. [Update, pin a version, uninstall](#12-update-pin-a-version-uninstall)
13. [Several servers](#13-several-servers)
14. [Troubleshooting](#14-troubleshooting)
15. [Run without Docker](#15-run-without-docker)

---

## 1. What you need

- A Linux server (amd64 or arm64, e.g. a VPS or a Raspberry Pi) with **Docker** installed.
  Check: `docker --version` and `docker compose version`.
- Optional: an SMTP account to send alert emails (Gmail, Amazon SES, Mailgun, your mail provider, …).

Buoy needs about 3 MB of RAM and almost no CPU. The image is about 8 MB.

## 2. Choose a setup

| You want… | Use |
|---|---|
| Just check if some websites are up, see results in the logs | [Setup A](#3-setup-a--website-checks-only-one-command) |
| Websites **+ email alerts + server and container usage + history graphs** | [Setup B](#4-setup-b--full-setup-with-docker-compose) |

You can start with A and move to B later. Data stays in the same volume.

## 3. Setup A — website checks only (one command)

```bash
docker run -d --name buoy --restart unless-stopped \
  -e HealthCheck__Domains__0__Url=https://example.com \
  -e HealthCheck__Domains__1__Url=https://api.example.com/health \
  -e HealthCheck__IntervalSeconds=300 \
  -v buoy-data:/data \
  sabermm/buoy
```

Replace the URLs with your own. Add more with `__2__`, `__3__`, …

Check that it works:

```bash
docker logs buoy
```

You should see:

```
INFO Buoy 0.2.0 starting: 2 domain(s), email alerts off (log only), server monitoring off
INFO Checking 2 domains every 300s, report: /data/report.json
INFO OK   https://example.com -> 200 OK (82 ms)
```

Open the UI: `docker exec -it buoy buoy ui` (press `q` to quit).

Without email settings, alerts are only written to the log:
`WARN ALERT: 🚨 DOWN: 1 service(s) — … (email not configured, logged only)`.

## 4. Setup B — full setup with Docker Compose

**Step 1 — make a folder and download the example files**

```bash
mkdir -p ~/buoy && cd ~/buoy
curl -O https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/examples/docker-compose.yml
curl -O https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/examples/buoy.json
```

**Step 2 — edit `buoy.json`**: your websites ([section 5](#5-configure-websites)), your SMTP server and
recipients ([section 6](#6-configure-email-alerts)), and your time zone:

```json
"App": { "Name": "My Servers", "TimeZone": "Europe/Berlin" }
```

**Step 3 — put the SMTP password in `.env`** (not in `buoy.json`):

```bash
cat > .env <<'EOF'
EmailSender__UserName=your-smtp-user
EmailSender__Password=your-smtp-password
EOF
chmod 600 .env
```

**Step 4 — check the configuration before starting**

```bash
docker compose run --rm buoy check-config
```

This prints the settings Buoy will use (passwords are shown as `********`) and says if email alerts are on.
If something is wrong, it prints a clear error, e.g.
`HealthCheck.Domains[0].Url 'notaurl' is not an http(s) URL`.

**Step 5 — start**

```bash
docker compose up -d
docker logs -f buoy          # Ctrl+C to stop watching
```

**Step 6 — send a test email**: open the UI (`docker exec -it buoy buoy ui`), press `5` (Email tab),
then `Enter`. Check your inbox (and the spam folder).

Your folder now looks like this:

```
~/buoy/
├── docker-compose.yml
├── buoy.json          # settings
├── .env               # SMTP user/password
└── data/              # report.json + metrics.json (created by Buoy)
```

After changing `buoy.json` or `.env`, restart: `docker compose up -d --force-recreate`.

## 5. Configure websites

Each entry in `HealthCheck.Domains` is one URL to check:

```json
"HealthCheck": {
  "IntervalSeconds": 300,
  "TimeoutSeconds": 15,
  "FollowRedirects": true,
  "Domains": [
    { "Url": "https://example.com",            "Container": "website" },
    { "Url": "https://api.example.com/health", "Container": "api" },
    { "Url": "https://legacy.example.com",     "Container": "legacy", "ExpectedStatus": 404 }
  ]
}
```

| Field | Required | Meaning |
|---|---|---|
| `Url` | yes | `http://` or `https://` address. Use a health endpoint if you have one (`/health`). |
| `Container` | no | Name of the Docker container that serves this URL. Shown in alerts and linked in the **Containers** tab. Without it, alerts show the host name. |
| `ExpectedStatus` | no (default `200`) | The HTTP status that means "up". Use it for URLs that normally answer something else, e.g. an API root that returns `404`. Timeouts, DNS errors and other status codes still count as down. |

How a check works:

- A URL is **UP** when it answers with the expected status in time, otherwise **DOWN**.
- With `FollowRedirects: true`, Buoy follows up to 5 redirects (e.g. `http` → `https`) and checks the final answer.
- All URLs are checked in parallel every `IntervalSeconds` (default 300 = 5 minutes).

**Alerts are sent only when the state changes**: one email when a site goes DOWN and one when it is UP again.
No repeated emails while it stays down. If sending fails, Buoy tries again at the next check.

### Find websites automatically (auto-discovery)

Instead of listing every URL, Buoy can find your sites. It reads (read-only):

| Source | What it reads | Container name |
|---|---|---|
| **nginx** | `server_name` in `/etc/nginx` (`nginx.conf`, `conf.d/*.conf`, `sites-enabled/*`; disabled sites in `sites-available` are ignored) | from `proxy_pass`: a container name, or a `localhost:PORT` a container publishes |
| **Caddy** | site addresses in `/etc/caddy/Caddyfile` | from `reverse_proxy`, same as nginx |
| **Traefik** | container labels ``traefik.http.routers.<name>.rule=Host(`a.com`)`` | the labelled container |
| **nginx-proxy** | container env `VIRTUAL_HOST` / `LETSENCRYPT_HOST` | the container |
| **caddy-docker-proxy** | container labels `caddy=a.com` | the container |

It needs the same mounts as server monitoring: `/:/host/root:ro` (for the config files) and the Docker
socket (for labels and container names).

**Step 1 — see what it finds:**

```bash
docker exec buoy buoy discover
```

```
Found 3 URL(s):

  URL                        Container  Source
  https://api.example.com    api        nginx /etc/nginx/conf.d/api.conf
  https://blog.example.com   blog       docker traefik label
  https://shop.example.com   shop       nginx /etc/nginx/sites-available/shop  (already configured)
```

It also prints a ready-to-paste `"Domains": [...]` block, if you prefer a fixed list.

**Step 2 — nothing to do:** auto-discovery is **on by default** (turn it off with `Discovery__Enabled=false`).

Discovery runs:

- when Buoy starts,
- **every morning** at `Discovery.Time` (default `06:00`, in `App.TimeZone`),
- **any time you want**: `docker exec buoy buoy discover`, or press `d` in the UI (Domains tab).

New sites are checked from the next check run, without a restart. Sites whose container was removed are
dropped; sites whose container only **stopped** stay checked, so you still get the DOWN alert. Your own `HealthCheck.Domains` always win: if you configured `https://api.example.com/health`, the
discovered `https://api.example.com` is not added.

Skipped on purpose: wildcards (`*.example.com`), regex names, `_`, `localhost`, IP addresses, and local names
(`.local`, `.internal`, `.lan`, `.test`). Skip more with patterns:

```
HealthCheck__Ignore__0=*.staging.example.com
HealthCheck__Ignore__1=www.*
```

(see [Ignore sites](#ignore-sites-config-or-ui) — you can also press `i` in the UI)

HTTPS is used when the site listens on 443 / `ssl` (nginx), has TLS (Traefik), `LETSENCRYPT_HOST`
(nginx-proxy), or is a normal Caddy site. Otherwise `http://`.

Configs in another place (e.g. an nginx container with its config in `/srv/proxy/nginx`)? Use host paths:

```
Discovery__NginxPaths__0=/srv/proxy/nginx
Discovery__CaddyPaths__0=/srv/caddy/Caddyfile
```

> Many VPS providers drop traffic from a server to its own public IP (hairpin NAT), so a check from the
> server itself times out although the site works. For discovered sites Buoy handles this by itself: when
> the public address cannot be connected to, it checks the site against this server directly (same name,
> certificate and `Host` header) and shows the answer with "(via this server)". No `extra_hosts` needed.

> Discovered URLs are expected to answer `200` at `/`. An API often has no page there and answers `404`;
> for a discovered site Buoy then also asks `/health`, and a `200` there counts as up (shown as
> `200 OK at /health (/ is 404)`). Change the path with `HealthCheck.DiscoveredHealthPath`; empty turns it off.
>
> A `404` at both stays DOWN, because a proxy also answers `404` when the container behind a site is gone.
> For a site that normally answers something else, add it to `HealthCheck.Domains` with its own URL or
> `ExpectedStatus` (or ignore it). Sites in `HealthCheck.Domains` are checked exactly as written.

### Ignore sites (config or UI)

Ignored sites are **not checked and never alert**. Two ways, use either or both:

**1. In the config** — `HealthCheck.Ignore`, patterns with `*`, matched against the URL, its host or the
container name:

```json
"HealthCheck": {
  "Ignore": [ "*.staging.example.com", "https://example.com/admin*", "pgadmin" ]
}
```

or `HealthCheck__Ignore__0=*.staging.example.com`.

**2. In the UI** — no restart needed:

- **Domains** tab: select a site with `↑` `↓`, press `i`. Press `i` again to check it again.
- **Containers** tab: select a container, press `i` to ignore **all sites of that container**
  (its CPU / memory stats are still shown).

The choice is saved in `data/ignored.json` and used from the next check run. Ignored sites are shown grey as
`IGN` with the reason: `config`, `ui` or `container`. Sites ignored in the config can only be changed in the
config.

## 6. Configure email alerts

Email is optional. It turns on when `HealthCheck.Recipients` has at least one address.
Then `EmailSender.Host` and `EmailSender.FromEmail` are required.

```json
"HealthCheck": { "Recipients": [ "ops@example.com", "me@example.com" ] },
"EmailSender": {
  "Host": "smtp.example.com",
  "Port": 587,
  "EnableSSL": true,
  "FromEmail": "buoy@example.com",
  "FromName": "Buoy"
}
```

Put `UserName` and `Password` in `.env` or environment variables:

```
EmailSender__UserName=...
EmailSender__Password=...
```

Buoy uses **STARTTLS on port 587** (`EnableSSL: true`). Port 465 (implicit TLS) is not supported; most
providers offer 587.

Examples for common providers:

| Provider | Host | Port | User / password |
|---|---|---|---|
| Gmail | `smtp.gmail.com` | 587 | your Gmail address / an **App Password** (needs 2-step verification; your normal password does not work) |
| Outlook / Microsoft 365 | `smtp.office365.com` | 587 | your address / password or app password (SMTP AUTH must be enabled for the mailbox) |
| Amazon SES | `email-smtp.<region>.amazonaws.com` | 587 | SES SMTP credentials (not your AWS keys); `FromEmail` must be a verified identity |
| Mailgun | `smtp.mailgun.org` | 587 | SMTP user / password from the Mailgun domain settings |
| Brevo | `smtp-relay.brevo.com` | 587 | SMTP login / SMTP key |

`FromEmail` should be an address your provider allows you to send from, or emails may land in spam.

**What the emails look like**: a red "DOWN" email lists each failed URL with its error and container,
and a green "RECOVERED" email lists what came back and how long it was down. To see them without waiting for
an outage, use the **Email** tab in the UI (`s` switches between a simple test and a sample outage alert), or
write them as HTML files:

```bash
docker exec buoy buoy preview /data/preview      # then open ./data/preview/*.html
```

## 7. Server and container monitoring

With three read-only mounts, Buoy also shows how busy the server is:

```yaml
volumes:
  - /proc:/host/proc:ro                              # CPU, RAM, swap, load, network
  - /:/host/root:ro                                  # disk usage
  - /var/run/docker.sock:/var/run/docker.sock:ro     # containers: state, health, CPU, memory, net, disk I/O
```

- Every `Monitoring.SampleSeconds` (default 60 s) Buoy saves one sample. It keeps `Monitoring.HistoryHours`
  (default 24 h) in `/data/metrics.json` for the History graphs.
- Without `/proc`, monitoring turns off by itself and the log says `Server monitoring off`.
  Website checks keep working.
- Without the Docker socket, server numbers still work, but the **Containers** tab is empty.
- To turn monitoring off on purpose: `Monitoring__Enabled=false`.

### Usage alerts

Buoy sends an email when the server's CPU, RAM or disk usage stays high, and one more when it is back to
normal. It works out of the box with these defaults; change them only if you need to:

```json
"Monitoring": {
  "CpuAlertPercent": 90,
  "MemoryAlertPercent": 90,
  "DiskAlertPercent": 90,
  "AlertAfterSeconds": 300
}
```

- Or with environment variables, e.g. `Monitoring__CpuAlertPercent=80`.
- `0` turns the alert for that resource off.
- Usage must stay at or above the limit for `AlertAfterSeconds` (default 5 minutes) before the email is sent,
  so a short spike does not alert. The RECOVERED email waits the same time below the limit.
- The emails go to `HealthCheck.Recipients`. Without email configured, the alert is written to the log only.
- If sending fails, Buoy tries again at the next sample.

**Change the limits in the UI.** The **Usage alerts** tab (`7`) shows the limits, the usage right now and the
previous usage alerts (time, HIGH / RECOVERED, usage, limit, whether the email was sent).

- `↑` `↓` select a limit or the wait, `e` or `Enter` change it, type the number, `Enter` to save.
- Limits are percentages (`0` = off). The wait is in minutes.
- A value set here wins over the config and is used from the next sample; no restart is needed.
  `d` goes back to the config value.
- Values set here are saved in `/data/alert-settings.json`, the previous alerts (last 200) in
  `/data/usage-alerts.json`.

> **Security:** access to the Docker socket, even read-only, is like root access to Docker. Buoy only reads
> from it, but leave the mount out if you do not need container stats.

## 8. Use the terminal UI

The UI runs inside the container, over SSH, like `htop`. No web port is opened.

```bash
ssh my-server
docker exec -it buoy buoy ui
```

Make it one word — add this line to `~/.bashrc` on the server, then run `source ~/.bashrc`:

```bash
alias buoy='docker exec -it buoy buoy ui'
```

Now just type `buoy`.

| Key | Action |
|---|---|
| `1`–`7`, `Tab`, `←` `→` | switch tab |
| `↑` `↓` | Domains / Containers / Usage alerts tab: select a row |
| `i` | Domains: ignore / un-ignore the site · Containers: ignore / un-ignore all sites of the container |
| `d` | Domains tab: discover sites now |
| `r` | Domains tab: check all URLs now (result is not saved, no email). `Esc` to go back |
| `h` | History tab: range 1 h / 6 h / 24 h |
| `e` | Email tab: edit the test recipients |
| `s` | Email tab: switch simple test ↔ sample outage alert |
| `Enter` | Email tab: send the test email |
| `e` / `Enter` | Usage alerts tab: change the selected limit (percent) or wait (minutes) |
| `d` | Usage alerts tab: selected value back to the config value |
| `q` | quit |

| Tab | Shows |
|---|---|
| 1 Domains | each URL: UP/DOWN, response, time, since when, last check; recent alerts |
| 2 VPS live | CPU, RAM, swap, disk, load, network gauges and trends, top containers |
| 3 Containers | all containers: state, health, linked URL status, CPU, memory, network, disk I/O, PIDs |
| 4 History | CPU/RAM, disk, load and network charts; average and peak per container |
| 5 Email | send a test email to check your SMTP settings |
| 6 Config | the settings in use |

The UI reads the files the monitor writes, so it updates live and can be opened and closed at any time.
Closing it does not stop monitoring.

## 9. Environment variables instead of a file

Every setting can be an environment variable. This is handy for `docker run`, Kubernetes, or CI.

Rule: `Section__Key`, with **two underscores**. Lists use an index. Names are not case-sensitive.

| JSON | Environment variable |
|---|---|
| `"App": { "TimeZone": "Asia/Dubai" }` | `App__TimeZone=Asia/Dubai` |
| `"HealthCheck": { "IntervalSeconds": 120 }` | `HealthCheck__IntervalSeconds=120` |
| `Domains[0].Url` | `HealthCheck__Domains__0__Url=https://example.com` |
| `Domains[0].Container` | `HealthCheck__Domains__0__Container=website` |
| `Domains[0].ExpectedStatus` | `HealthCheck__Domains__0__ExpectedStatus=404` |
| `Recipients[1]` | `HealthCheck__Recipients__1=me@example.com` |
| `EmailSender.Password` | `EmailSender__Password=…` |

Order (later wins): built-in defaults → `buoy.json` → `.env` → environment variables.
So you can keep most settings in `buoy.json` and override one value with an env var.

A full Compose file with **no** `buoy.json`:

```yaml
services:
  buoy:
    image: sabermm/buoy:latest
    container_name: buoy
    restart: unless-stopped
    environment:
      App__TimeZone: Europe/Berlin
      HealthCheck__IntervalSeconds: 300
      HealthCheck__Domains__0__Url: https://example.com
      HealthCheck__Domains__0__Container: website
      HealthCheck__Domains__1__Url: https://api.example.com/health
      HealthCheck__Recipients__0: ops@example.com
      EmailSender__Host: smtp.example.com
      EmailSender__FromEmail: buoy@example.com
      EmailSender__FromName: Buoy
    env_file: .env          # EmailSender__UserName / EmailSender__Password
    volumes:
      - ./data:/data
      - /proc:/host/proc:ro
      - /:/host/root:ro
      - /var/run/docker.sock:/var/run/docker.sock:ro
```

## 10. All settings

| Setting | Default | Description |
|---|---|---|
| `App.Name` | `Buoy` | Name in the UI and emails |
| `App.TimeZone` | `UTC` | [IANA time zone](https://en.wikipedia.org/wiki/List_of_tz_database_time_zones) for times in emails and the UI |
| `App.DataDir` | `/data` in Docker | Folder for `report.json` and `metrics.json` |
| `App.ServerIp` | detected | This server's IP address as shown in emails. Empty = detected automatically (behind NAT that is the private address; set the public one here) |
| `HealthCheck.Domains[]` | – | URLs to check: `Url`, `Container`, `ExpectedStatus` |
| `HealthCheck.IntervalSeconds` | `300` | Time between checks |
| `HealthCheck.TimeoutSeconds` | `15` | Max wait per URL |
| `HealthCheck.FollowRedirects` | `true` | Follow up to 5 redirects |
| `HealthCheck.Recipients[]` | – | Alert recipients; empty = alerts in the log only |
| `HealthCheck.MaxEvents` | `200` | Number of past alerts kept |
| `HealthCheck.DiscoveredHealthPath` | `/health` | Discovered sites only: also checked when `/` answers `404`; a `200` there counts as up. Empty = off |
| `EmailSender.Host` | – | SMTP server |
| `EmailSender.Port` | `587` | SMTP port |
| `EmailSender.EnableSSL` | `true` | Use STARTTLS |
| `EmailSender.UserName` / `Password` | – | SMTP login (use `.env`) |
| `EmailSender.FromEmail` / `FromName` | – | Sender address and name |
| `Monitoring.Enabled` | `true` | Server + container monitoring |
| `Monitoring.SampleSeconds` | `60` | Time between samples |
| `Monitoring.HistoryHours` | `24` | How much history to keep |
| `Monitoring.CpuAlertPercent` | `90` | Email when CPU usage stays at or above this percentage; `0` = off |
| `Monitoring.MemoryAlertPercent` | `90` | Same for RAM |
| `Monitoring.DiskAlertPercent` | `90` | Same for disk |
| `Monitoring.AlertAfterSeconds` | `300` | How long usage must stay above the limit before the email is sent |
| `Monitoring.HostProcPath` | `/host/proc` in Docker | Where the host `/proc` is mounted |
| `Monitoring.HostRootPath` | `/host/root` in Docker | Where the host `/` is mounted (disk usage) |
| `Monitoring.DockerEndpoint` | `unix:///var/run/docker.sock` | Docker API |
| `Discovery.Enabled` | `true` | Also check URLs found automatically ([section 5](#find-websites-automatically-auto-discovery)) |
| `Discovery.Time` | `06:00` | Daily discovery time, `HH:MM` in `App.TimeZone` |
| `Discovery.Docker` / `Nginx` / `Caddy` | `true` | Sources to read |
| `Discovery.NginxPaths[]` | `/etc/nginx` | Host paths of nginx configs (folder or file) |
| `Discovery.CaddyPaths[]` | `/etc/caddy/Caddyfile` | Host paths of Caddyfiles |
| `HealthCheck.Ignore[]` | – | Sites not to check: URL, host or container name, `*` wildcard (or `i` in the UI) |
| `BUOY_CONFIG` (env only) | `/config/buoy.json` in Docker | Path of the JSON file |

## 11. Data, logs and backups

| File | Content |
|---|---|
| `/data/report.json` | last result of every URL and the list of past alerts |
| `/data/discovered.json` | last discovery result (sites found) |
| `/data/ignored.json` | sites and containers ignored in the UI |
| `/data/metrics.json` | server and container samples for the History tab |

- Logs: `docker logs buoy` (add `-f` to follow, `--since 1h` to limit).
- More detail in the logs: `RUST_LOG=debug`.
- Backup: copy the `data/` folder. It is safe to delete; Buoy starts fresh (history and alert list are lost,
  and every URL is treated as new).
- Only one Buoy should write to a `data/` folder at a time.

## 12. Update, pin a version, uninstall

Update to the newest version:

```bash
docker compose pull && docker compose up -d        # Compose
# or
docker pull sabermm/buoy && docker rm -f buoy && docker run … (same command as before)
```

Pin a version so updates only happen when you choose: `sabermm/buoy:0.2.0` (exact), `sabermm/buoy:0.2`
(bug fixes only) or `sabermm/buoy:0`. The same image is also on `ghcr.io/sabermotamedi/buoy`.

Check the running version: `docker exec buoy buoy version`.

Uninstall:

```bash
docker compose down            # or: docker rm -f buoy
rm -rf ~/buoy                  # or: docker volume rm buoy-data
```

## 13. Several servers

Run one Buoy on each server. Each one watches its own server and containers and sends its own alerts.
Give each a clear name so you know where an email came from:

```
App__Name=Buoy · web-1
```

Tip: let each server also check one URL of another server, so you still get an email if a whole server
goes down.

## 14. Troubleshooting

| Problem | Cause and fix |
|---|---|
| `nothing to do: no domains configured … and server monitoring is unavailable` | No URLs and no `/proc` mount. Add `HealthCheck__Domains__0__Url=…` or the monitoring mounts. |
| `invalid configuration: … is not an http(s) URL` | The URL must start with `http://` or `https://`. |
| `Recipients is set but EmailSender.Host is empty` | Set `EmailSender.Host` and `EmailSender.FromEmail`, or remove the recipients. |
| `App.TimeZone 'X' is not a valid IANA time zone` | Use a name like `UTC`, `Europe/Berlin`, `Asia/Dubai`, `America/New_York`. |
| `cannot read config file …` | `BUOY_CONFIG` points to a missing file. Check the volume path in `docker-compose.yml`. |
| `SMTP send failed: … Authentication required` / `535` | User or password missing or wrong. Check `.env` is next to `docker-compose.yml` and run `check-config` (it shows `********` when a password is set). Gmail needs an App Password. |
| `SMTP send failed: Connection refused` / timeout | Wrong host or port, or your server provider blocks outgoing SMTP. Use port 587; some VPS providers block SMTP until you ask them. |
| Test email works but goes to spam | Send from an address of a domain you own and set SPF/DKIM for it with your provider. |
| `buoy discover` finds nothing | Mount `/:/host/root:ro` and the Docker socket. If nginx/Caddy configs are not in `/etc`, set `Discovery__NginxPaths__0` / `Discovery__CaddyPaths__0`. |
| `Server monitoring off: /host/proc/stat not found` | The `/proc:/host/proc:ro` mount is missing. |
| Own sites show `Timeout` but work from outside | Hairpin NAT. Discovered sites are retried via this server automatically; for sites only in `HealthCheck.Domains` that discovery does not find, add `extra_hosts: ["site.example.com:host-gateway"]` to the Buoy service. |
| Containers tab is empty | The Docker socket mount is missing. |
| Disk shows 0 or the wrong disk | The `/:/host/root:ro` mount is missing. |
| A URL is DOWN with `failed to lookup address` | DNS: the name does not exist or the server cannot resolve it. Test with `curl -I <url>` on the server. |
| A URL you know is fine shows `404`/`401` | It answers something other than `200` (and, for a discovered site, `/health` does not answer `200` either). Add it to `HealthCheck.Domains` with a health endpoint, or set `ExpectedStatus`. |
| Times in the UI or emails are wrong | Set `App.TimeZone`. |
| `the input device is not a TTY` when opening the UI | Use `docker exec -it` (with `-it`). |

Still stuck? Run `docker exec buoy buoy check-config` and `docker logs buoy`, and open an issue on
[GitHub](https://github.com/Sabermotamedi/Buoy/issues) with the output (remove passwords and private names).

## 15. Run without Docker

### Debian / Ubuntu package

Add the Buoy apt repository once, then install:

```bash
curl -fsSL https://sabermotamedi.github.io/Buoy/key.gpg | sudo tee /usr/share/keyrings/buoy.gpg >/dev/null
echo "deb [signed-by=/usr/share/keyrings/buoy.gpg] https://sabermotamedi.github.io/Buoy stable main" | sudo tee /etc/apt/sources.list.d/buoy.list
sudo apt update && sudo apt install buoy
```

Or install one file without the repository (`buoy_arm64.deb` on ARM):

```bash
wget https://github.com/Sabermotamedi/Buoy/releases/latest/download/buoy_amd64.deb
sudo apt install ./buoy_amd64.deb
```

The package starts Buoy as a systemd service (`buoy.service`). Server monitoring and auto-discovery work
right away; for your own URLs and email alerts edit the config and restart:

```bash
sudo nano /etc/buoy/buoy.json
sudo systemctl restart buoy
sudo buoy ui                     # the terminal UI, from any directory
sudo buoy check-config           # the settings Buoy uses
journalctl -u buoy -f            # the log
```

| What | Where |
|---|---|
| Config | `/etc/buoy/buoy.json` (kept on upgrade) |
| Data | `/var/lib/buoy` |
| Update | `sudo apt update && sudo apt upgrade` |
| Remove | `sudo apt remove buoy` (`purge` also removes the config) |

### Build from source

Build the binary with Rust ([rustup.rs](https://rustup.rs)):

```bash
git clone https://github.com/Sabermotamedi/Buoy.git && cd Buoy
cargo build --release
sudo cp target/release/buoy /usr/local/bin/
```

Run it with a config file, for example as a systemd service:

```ini
# /etc/systemd/system/buoy.service
[Unit]
Description=Buoy
After=network-online.target

[Service]
WorkingDirectory=/var/lib/buoy
Environment=BUOY_CONFIG=/etc/buoy/buoy.json
Environment=App__DataDir=/var/lib/buoy
ExecStart=/usr/local/bin/buoy
Restart=always

[Install]
WantedBy=multi-user.target
```

```bash
sudo mkdir -p /etc/buoy /var/lib/buoy
sudo cp examples/buoy.json /etc/buoy/      # then edit it
sudo systemctl daemon-reload && sudo systemctl enable --now buoy
cd /var/lib/buoy && BUOY_CONFIG=/etc/buoy/buoy.json App__DataDir=/var/lib/buoy buoy ui
```

To build the package yourself: `cargo install cargo-deb && cargo deb` (writes `target/debian/buoy_*.deb`).

Outside Docker, Buoy reads the host `/proc` and `/` directly, so no extra settings are needed for monitoring.
