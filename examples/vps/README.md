# Deploy Buoy to a VPS

A ready-to-copy setup for running Buoy on your own server, by hand or from GitHub Actions.
Nothing here is specific to one server: change `buoy.json` and the secrets, and it works anywhere.

| File | What it is |
|---|---|
| `docker-compose.yml` | The Buoy service: config file, data folder, read-only host mounts for monitoring and discovery |
| `buoy.json` | Your sites, alert recipients and SMTP server (no secrets in it) |
| `.env.example` | Secrets and image tag; copy to `.env` on the server |
| `deploy.sh` | Runs on the server: writes secrets to `.env`, checks the config, pulls, starts, verifies, installs the `buoy` command |
| `deploy-buoy.yml` | GitHub Actions workflow that copies the files to the server and runs `deploy.sh` |

## Option 1: by hand

On the server (needs Docker with the Compose plugin):

```bash
sudo mkdir -p /opt/buoy && sudo chown "$USER" /opt/buoy && cd /opt/buoy
for f in docker-compose.yml buoy.json deploy.sh .env.example; do
  curl -fsSO "https://raw.githubusercontent.com/Sabermotamedi/Buoy/main/examples/vps/$f"
done
chmod +x deploy.sh
cp .env.example .env && chmod 600 .env
nano buoy.json   # your sites, recipients, SMTP host and sender
nano .env        # SMTP user name and password
./deploy.sh
```

Run `./deploy.sh` again after any change, or to update to a newer image.

## Option 2: GitHub Actions

1. In your own repository, create a `buoy/` folder with `docker-compose.yml`, `buoy.json` and `deploy.sh` from here.
2. Copy `deploy-buoy.yml` to `.github/workflows/deploy-buoy.yml`.
3. Add repository secrets:

   | Secret | Value |
   |---|---|
   | `VPS_HOST` | Server address |
   | `VPS_USER` | SSH user; must be able to run `docker` (in the `docker` group) |
   | `VPS_SSH_KEY` | Private SSH key for that user |
   | `EMAIL_USERNAME` / `EMAIL_PASSWORD` | SMTP login (optional) |

4. Push to `main` (any change under `buoy/`), or run the workflow by hand and choose an image tag.

The files go to `/opt/buoy` on the server (`DEPLOY_DIR` in the workflow).

## Open the UI

`deploy.sh` installs a `buoy` command on the server (needs passwordless `sudo`; otherwise it prints a note):

```bash
buoy              # terminal UI
buoy discover     # any other buoy command
```

From your own computer, add an alias to `~/.bashrc` (replace `my-vps` with your SSH host):

```bash
alias buoy='ssh my-vps -t buoy'
```

## Email

Any SMTP server works. Examples for `buoy.json` (`EmailSender`) and `.env`:

| Provider | Host / Port | User name | Password |
|---|---|---|---|
| Resend | `smtp.resend.com` / `587` | `resend` | API key (`re_...`) |
| Amazon SES | `email-smtp.<region>.amazonaws.com` / `587` | SES SMTP user | SES SMTP password |
| Gmail | `smtp.gmail.com` / `587` | your address | App Password |

`FromEmail` must be an address your provider lets you send from (for Resend: a verified domain).
Several recipients: add them to `HealthCheck.Recipients`.

## Optional: log collection (Promtail / Loki)

Uncomment `labels`, `networks` and the `networks:` block in `docker-compose.yml`. `deploy.sh` creates the
`monitoring-network` Docker network if it does not exist.

## For AI agents

To set up Buoy on a user's VPS:

1. Ask for: SSH host, the sites to check (or rely on auto-discovery), alert recipients, SMTP provider and login.
2. Copy the files in this folder to `/opt/buoy` (or the user's repo `buoy/` folder for Option 2).
3. Edit `buoy.json`: `HealthCheck.Domains` (`Url`, `Container`, optional `ExpectedStatus`), `Recipients`,
   `EmailSender.Host/Port/FromEmail/FromName`. Leave `UserName`/`Password` empty; put them in `.env` or
   pass `EMAIL_USERNAME`/`EMAIL_PASSWORD` to `deploy.sh`. Never commit secrets.
4. Run `deploy.sh` and read its output: `check-config` must pass and the container must be running.
5. Confirm with `docker logs buoy` (first check results) and `docker exec buoy buoy discover` (found sites).
6. All settings: [docs/GUIDE.md](../../docs/GUIDE.md).
