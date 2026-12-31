# Changelog

## [0.3.6] — 2026-12-31

- `App.ServerIp`: set the server's IP address shown in emails yourself; empty = detected automatically

## [0.3.5] — 2026-12-31

- Every email (outage, recovery, usage and test) shows the server's hostname and IP address in the footer

## [0.3.4] — 2026-12-31

- Usage alert emails name the server by hostname and IP address, e.g. `web-1 (203.0.113.5)`, so servers
  with the same hostname can be told apart

## [0.3.3] — 2026-12-20

- UI: mouse support — click a tab to open it, click a row to select it, scroll the wheel to move the
  selection (Domains, Containers, Usage alerts). Hold Shift to select text in the terminal
- Docker images: SBOM attached next to the SLSA provenance, and the images on Docker Hub and GHCR are signed
  with cosign (keyless, GitHub OIDC)
- CI: the Docker image is scanned with Trivy; fixable HIGH / CRITICAL vulnerabilities fail the build

## [0.3.2] — 2026-12-15

- Debian / Ubuntu package: `buoy_amd64.deb` and `buoy_arm64.deb` on every release, and an apt repository
  (`sudo apt install buoy`). Installs a systemd service, config in `/etc/buoy/buoy.json`, data in `/var/lib/buoy`
- Without `BUOY_CONFIG` and without `./buoy.json`, Buoy reads `/etc/buoy/buoy.json` when it exists

## [0.3.1] — 2026-12-14

- Discovered sites whose `/` answers 404 (an API without a page there) are also checked at `/health`; a 200
  there counts as up. Path: `HealthCheck.DiscoveredHealthPath` (empty = off). Sites in `HealthCheck.Domains`
  are checked as before

## [0.3.0] — 2026-12-14

- Usage alerts: email when the server's CPU, RAM or disk usage stays at or above a limit, and again when it
  recovers. Defaults: 90 % for 5 minutes; change with `Monitoring.CpuAlertPercent`, `MemoryAlertPercent`,
  `DiskAlertPercent` (`0` = off) and `AlertAfterSeconds`
- UI: new **Usage alerts** tab (`7`) with the previous usage alerts and the limits; change a limit or the wait
  there (`e`), used from the next sample without a restart, saved in `data/alert-settings.json`

## [0.2.1] — 2026-12-10

- Sites served by this server that cannot be reached through their public IP from the server itself
  (hairpin NAT, shows as a timeout) are checked against the server directly, automatically; the result
  says "(via this server)"

## [0.2.0] — 2026-12-09

- Auto-discovery of URLs: nginx `server_name`, Caddyfile sites, Traefik router rules, nginx-proxy
  `VIRTUAL_HOST` / `LETSENCRYPT_HOST` and caddy-docker-proxy labels, with the container behind each site
- Auto-discovery is on by default (`Discovery.Enabled`): discovered sites are checked automatically, new
  runs at start, every morning (`Discovery.Time`, default 06:00) and on demand with `buoy discover` or
  `d` in the UI; new sites are checked from the next run
- Ignore sites in two ways: `HealthCheck.Ignore` patterns (URL, host or container name) and the `i` key in
  the UI (Domains: one site, Containers: all sites of a container), saved in `data/ignored.json`
- UI: manual check (`r`) and Config tab include discovered sites

## [0.1.0] — 2026-12-09

First public version.

- Website checks: interval, timeout, redirects (max 5), expected status and container name per URL
- Email alerts on state change (DOWN / RECOVERED) with HTML templates; retried when sending fails; optional
- Server monitoring from the host's `/proc` (CPU, RAM, swap, disk, load, network) and per-container usage
  via the Docker API; 24 h history
- Terminal UI (`buoy ui`): Domains, VPS live, Containers, History, Email test, Config
- Configuration from an optional JSON file (`BUOY_CONFIG`) and/or environment variables, with validation
- `buoy check-config`, `buoy preview <dir>`, `buoy version`
- Static musl binary on `scratch`, TLS roots and time zones compiled in; amd64 + arm64 images
