# Changelog

## [0.2.0] — Unreleased

- Auto-discovery of URLs: nginx `server_name`, Caddyfile sites, Traefik router rules, nginx-proxy
  `VIRTUAL_HOST` / `LETSENCRYPT_HOST` and caddy-docker-proxy labels, with the container behind each site
- `buoy discover` command; `Discovery.Enabled` checks discovered sites automatically (new sites picked up
  on every run), `Discovery.Exclude` patterns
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
