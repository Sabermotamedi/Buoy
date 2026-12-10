# Contributing to Buoy

Thanks for helping. Buoy aims to stay **one tiny binary** (a few MB of RAM, a small `scratch` image)
that watches sites and servers. Please keep that goal in mind with every change.

## Where to start

- Open tasks are listed in [ROADMAP.md](ROADMAP.md). Pick an unchecked item, or open an issue for a bug
  or idea.
- For anything bigger than a small fix, open an issue first to agree on the approach before you write code.
- Comment on the issue you are working on so no one else does the same work.

## Development setup

You need a stable Rust toolchain (edition 2024) with `rustfmt` and `clippy`, and Docker if you want to
build the image.

```bash
git clone git@github.com:Sabermotamedi/Buoy.git
cd Buoy
cargo build                      # debug build
cargo run -- check-config        # print the effective config
cargo run -- ui                  # terminal UI
docker build -t buoy .           # image
```

Use [`examples/buoy.json`](examples/buoy.json) and [`.env.example`](.env.example) as a starting config
(`BUOY_CONFIG=examples/buoy.json`). Never commit real domains, SMTP credentials or other private data.

## Project layout

| File | Purpose |
|---|---|
| `src/main.rs` | Commands and startup |
| `src/config.rs` | JSON config, env overrides (`Section__Key`), validation |
| `src/checker.rs` | Website checks |
| `src/monitor.rs` | Check loop and state changes (DOWN / RECOVERED) |
| `src/email.rs`, `src/templates.rs` | Email alerts and HTML templates |
| `src/host.rs`, `src/metrics.rs`, `src/docker.rs` | Server metrics from `/proc` and container stats |
| `src/discovery.rs` | Auto-discovery from nginx, Caddy, Traefik and Docker labels |
| `src/ignore.rs` | Ignored sites |
| `src/report.rs` | Reports |
| `src/ui/` | Terminal UI (ratatui) |

## Before you open a pull request

CI runs these, so run them locally first. All must pass:

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
docker build -t buoy .
```

Checklist:

- [ ] Add or update unit tests (`#[cfg(test)] mod tests` next to the code)
- [ ] New settings work from **both** the JSON file and environment variables, have a sensible default,
      are validated at startup and appear in `buoy check-config` (secrets masked)
- [ ] New features are **optional** and off or harmless by default; Buoy must still run with no config
      file, no SMTP and no Docker socket
- [ ] Update `README.md` / `docs/GUIDE.md` for user-visible changes
- [ ] Add a line to the top of `CHANGELOG.md`
- [ ] Tick the item in `ROADMAP.md` if you finished one

## Guidelines

- **Stay small.** Think twice before adding a dependency; prefer ones with `default-features = false`.
  The image must keep building as a static musl binary on `scratch` (no OpenSSL, no system tzdata).
- **No database.** State goes into JSON files under the data folder.
- **Keep features separate.** One module per concern; alert channels, checks and UI should not depend
  on each other's internals.
- **Clear errors.** Config mistakes should fail at startup with a message that says what to fix.

## Commits and pull requests

- Use [Conventional Commits](https://www.conventionalcommits.org/): `feat(scope): …`, `fix(scope): …`,
  `docs: …`, `refactor: …`, `test: …`, `ci: …`
- One topic per pull request; keep it small enough to review.
- Describe what changed, why, and how you tested it. Add a screenshot for UI changes.
- Branch from `main` and open the pull request against `main`.

## Releases

Maintainers release by bumping `version` in `Cargo.toml`, updating `CHANGELOG.md` and pushing a tag
`vX.Y.Z`; the release workflow builds and publishes the images.

## License

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE).
