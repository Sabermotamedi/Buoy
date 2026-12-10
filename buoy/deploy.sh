#!/bin/bash
set -euo pipefail

# Runs on the ijary VPS, called by .github/workflows/deploy-buoy.yml.
# Optional env: BUOY_TAG (default latest), EMAIL_USERNAME, EMAIL_PASSWORD

DEPLOY_DIR="/opt/ijary/buoy"
OLD_DIR="/opt/ijary/healthchecker"
OLD_CONTAINER="ijary-healthchecker"

cd "$DEPLOY_DIR"

upsert_env() {
  local key="$1" val="${2:-}"
  [ -z "$val" ] && return 0
  touch .env
  chmod 600 .env
  grep -v "^${key}=" .env > .env.tmp || true
  printf '%s=%s\n' "$key" "$val" >> .env.tmp
  mv .env.tmp .env
  chmod 600 .env
}

# 1. Carry the SMTP credentials over from the old HealthChecker (once), unless secrets provide them
if [ -f "$OLD_DIR/.env" ] && [ ! -f .env ]; then
  echo "Migrating SMTP credentials from $OLD_DIR/.env"
  grep -E '^EmailSender__(UserName|Password)=' "$OLD_DIR/.env" > .env || true
  chmod 600 .env
fi
upsert_env EmailSender__UserName "${EMAIL_USERNAME:-}"
upsert_env EmailSender__Password "${EMAIL_PASSWORD:-}"
upsert_env BUOY_TAG "${BUOY_TAG:-latest}"

# 2. Remove the old HealthChecker
if [ -d "$OLD_DIR" ]; then
  echo "Removing old HealthChecker in $OLD_DIR"
  (cd "$OLD_DIR" && docker compose -f docker-compose.yml -f docker-compose.prod.yml down --remove-orphans) || true
fi
docker rm -f "$OLD_CONTAINER" >/dev/null 2>&1 || true
docker images --format '{{.Repository}}:{{.Tag}}' | grep -E '^ghcr.io/estamedi/healthchecker:' | xargs -r docker rmi -f || true
rm -rf "$OLD_DIR"

# 3. Deploy Buoy
docker network inspect monitoring-network >/dev/null 2>&1 || docker network create monitoring-network
mkdir -p data

docker compose pull
docker compose up -d --remove-orphans
docker image prune -f

# `buoy` on the server opens the UI (or runs a command: buoy version, buoy discover, ...)
cat <<'SH' | sudo -n tee /usr/local/bin/buoy >/dev/null && sudo -n chmod 755 /usr/local/bin/buoy || echo "⚠️  Could not install /usr/local/bin/buoy"
#!/bin/sh
# Buoy on this server: no arguments opens the terminal UI, otherwise runs a buoy command
[ $# -eq 0 ] && set -- ui
if [ -t 0 ]; then exec docker exec -it buoy buoy "$@"; else exec docker exec -i buoy buoy "$@"; fi
SH

# 4. Verify
sleep 10
if [ "$(docker inspect -f '{{.State.Running}}' buoy 2>/dev/null)" != "true" ]; then
  echo "❌ Buoy is not running"
  docker logs --tail 50 buoy || true
  exit 1
fi
docker exec buoy buoy version
docker logs --tail 30 buoy
echo "✅ Buoy deployed"
