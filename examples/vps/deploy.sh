#!/bin/bash
# Deploys (or updates) Buoy on this server. Safe to run again: it only pulls and restarts.
#
#   DEPLOY_DIR   folder with docker-compose.yml + buoy.json   (default: the folder of this script)
#   BUOY_TAG     image tag to run                             (default: latest)
#   EMAIL_USERNAME / EMAIL_PASSWORD   SMTP login, written to .env when given (e.g. from CI secrets)
set -euo pipefail

DEPLOY_DIR="${DEPLOY_DIR:-$(cd "$(dirname "$0")" && pwd)}"
cd "$DEPLOY_DIR"

# Set KEY=value in .env (only when a value is given), keeping other lines.
upsert_env() {
  local key="$1" val="${2:-}"
  [ -z "$val" ] && return 0
  touch .env
  grep -v "^${key}=" .env > .env.tmp || true
  printf '%s=%s\n' "$key" "$val" >> .env.tmp
  mv .env.tmp .env
  chmod 600 .env
}

# 1. Secrets and image tag
upsert_env EmailSender__UserName "${EMAIL_USERNAME:-}"
upsert_env EmailSender__Password "${EMAIL_PASSWORD:-}"
upsert_env BUOY_TAG "${BUOY_TAG:-}"

# 2. Networks the compose file joins (only if used there)
if grep -qE '^\s+- monitoring-network' docker-compose.yml; then
  docker network inspect monitoring-network >/dev/null 2>&1 || docker network create monitoring-network
fi
mkdir -p data

# 3. Check the config, then start or update
docker compose pull
docker compose run --rm buoy check-config
docker compose up -d --remove-orphans
docker image prune -f >/dev/null

# 4. `buoy` command on the server: no arguments opens the UI, otherwise runs a buoy command
#    (buoy version, buoy discover, ...). Needs sudo without a password; skipped otherwise.
cat <<'SH' | sudo -n tee /usr/local/bin/buoy >/dev/null && sudo -n chmod 755 /usr/local/bin/buoy \
  || echo "Note: could not install /usr/local/bin/buoy (no passwordless sudo); use: docker exec -it buoy buoy ui"
#!/bin/sh
[ $# -eq 0 ] && set -- ui
if [ -t 0 ]; then exec docker exec -it buoy buoy "$@"; else exec docker exec -i buoy buoy "$@"; fi
SH

# 5. Verify
sleep 10
if [ "$(docker inspect -f '{{.State.Running}}' buoy 2>/dev/null)" != "true" ]; then
  echo "Buoy is not running:"
  docker logs --tail 50 buoy || true
  exit 1
fi
docker exec buoy buoy version
docker logs --tail 30 buoy
echo "Buoy deployed in $DEPLOY_DIR"
