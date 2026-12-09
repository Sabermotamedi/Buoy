# Buoy — Plan for v0.1.0

> A tiny beacon for your servers.

Buoy starts from a private, single-project health checker (Rust, ~3 MB RAM, small `scratch` image) and becomes a
**general, configurable app published on Docker Hub**. This plan covers the first public release (v0.1.0).
Later features are in [ROADMAP.md](ROADMAP.md).

## Starting point (inherited)

- Domain checks (interval, timeout, redirects, expected status, container name per domain)
- Alert emails on state change (DOWN / RECOVERED), retried when sending fails
- VPS metrics from host `/proc` + per-container usage via the Docker API, 24 h history
- Full-screen terminal UI (`ui`): Domains, VPS live, Containers, History, Email, Config
- Static musl binary on `scratch`, TLS roots + time zones compiled in

## Steps

### Step 1 — Bootstrap the repository ✅
- [x] Copy the generic source only (no project config, credentials, deploy scripts or private domains)
- [x] Write `PLAN.md` and `ROADMAP.md`
- [x] `git init`, remote `git@github.com:Sabermotamedi/Buoy.git`

### Step 2 ✅ — Rename and remove project-specific code
- [x] Crate and binary `buoy`; UI title, User-Agent (`Buoy/<version>`), email footer use the app name
- [x] Neutral sample alert data (`example.com`)
- [x] No hard-coded time zone: `App.TimeZone` (IANA name, default `UTC`), still compiled in (no tzdata)
- [x] `App.Name` (default `Buoy`) for branding in emails and UI

### Step 3 ✅ — General configuration
- [x] Config file path from `BUOY_CONFIG` (default `./buoy.json`, in Docker `/config/buoy.json`); missing file is allowed
- [x] Everything configurable with environment variables only (`HealthCheck__Domains__0__Url=…`)
- [x] Startup validation with clear errors (invalid URL, missing SMTP host when recipients are set, nothing to do)
- [x] Email optional: without SMTP/recipients, alerts are logged only (no retry loop)
- [x] VPS / container monitoring auto-disables when `/proc` or the Docker socket is not available
- [x] `buoy check-config` command: print the effective config (secrets masked) and exit

### Step 4 ✅ — Image and examples
- [x] Dockerfile: no config baked in, `WORKDIR /data`, `VOLUME /data`, OCI labels, version from `Cargo.toml`
- [x] `examples/buoy.json`, `examples/docker-compose.yml` (domains only, and full with VPS monitoring)
- [x] `.env.example` for SMTP credentials

### Step 5 ✅ — Documentation
- [x] `README.md`: what it is, features, quick start (`docker run` + compose), config reference, env overrides,
      terminal UI keys, security notes (Docker socket), comparison with alternatives
- [x] `LICENSE` (MIT), `CHANGELOG.md`

### Step 6 ✅ — CI/CD
- [x] `ci.yml` on push / PR: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, Docker build
- [x] `release.yml` on tag `v*`: native builds for `linux/amd64` and `linux/arm64` (no QEMU), push to
      **Docker Hub** and **GHCR**, multi-arch manifest, tags `X.Y.Z`, `X.Y`, `X`, `latest`;
      Docker Hub description synced from README
- [x] Secrets needed in the GitHub repo: `DOCKERHUB_USERNAME`, `DOCKERHUB_TOKEN`

### Step 7 ✅ — Tests
- [x] Unit tests: config overrides + validation, state-change/alert logic, templates contain no project data
- [ ] Integration test in CI (image against a local HTTP server + fake SMTP) — moved to ROADMAP; done manually for v0.1.0

### Step 8 — Release v0.1.0
- [x] Verify locally: clippy, 9 unit tests, image 8.2 MB, ~2 MB RAM; env-only, example-config, invalid-config,
      bad-time-zone and nothing-to-do runs; UI snapshot
- [x] Push `main`
- [ ] Tag `v0.1.0` once `DOCKERHUB_USERNAME` / `DOCKERHUB_TOKEN` secrets are set

## Decisions

| Topic | Decision | Why |
|---|---|---|
| Language | Rust | ~2–3 MB RAM, ~8 MB image, no runtime |
| Config format | JSON + env overrides (`Section__Key`) | already implemented; env-only works for Docker |
| Image base | `scratch` | smallest possible; TLS roots and time zones compiled in |
| Registries | Docker Hub (main) + GHCR | discoverability + free mirror |
| Architectures | amd64 + arm64 | VPS + Raspberry Pi / ARM cloud |
| License | MIT | simplest permissive license |
| Data | JSON files in `/data` | no database needed |
