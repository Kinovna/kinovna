#!/usr/bin/env bash
# Deploys Kinovna on this server from a source package (run as root; called by scripts/deploy.ps1).
#   deploy.sh <sources.tar.gz> [commit]
# Steps: sources into the build tree → build web and server → DB backup → new binary
# → restart → /ready check. Plugins are deployed from the catalog (plugin repositories, CI), not from here. If the server does not come up, it restores the previous binary and the DB.
# Does not touch the media (/mnt/media).
set -euo pipefail

ARCHIVE="${1:?usage: deploy.sh <sources.tar.gz> [commit]}"
COMMIT="${2:-unknown}"
WORK=/root/kinovna
BACKUPS=/var/backups/kinovna
KEEP_BACKUPS=14
DATA=/var/lib/kinovna
BIN=/usr/local/bin/kinovna
DROPIN=/etc/systemd/system/kinovna.service.d/user.conf
export PATH="/root/.cargo/bin:$PATH"

log() { printf '\n==> %s\n' "$*"; }

RUN_AS=kinovna
if [ -f "$DROPIN" ]; then
  RUN_AS="$(sed -n 's/^User=//p' "$DROPIN")"
fi
RUN_GROUP="$(id -gn "$RUN_AS")"

log "Sources ${COMMIT}"
INCOMING="$(mktemp -d)"
trap 'rm -rf "$INCOMING"' EXIT
tar -xzf "$ARCHIVE" -C "$INCOMING"
mkdir -p "$WORK"
# without preserving times: changed files get the current time (cargo notices the change), unchanged
# ones stay as they are, so the build is incremental; build outputs and dependencies are not deleted
rsync -rlD --checksum --delete \
  --exclude '/target/' --exclude 'node_modules/' \
  --exclude '/web/build/' --exclude '/web/.svelte-kit/' --exclude '/dist/' \
  "$INCOMING/" "$WORK/"

log "Web"
cd "$WORK"
# without --frozen-lockfile: a minor lockfile/package.json mismatch does not stop the deploy
pnpm install --prefer-offline --reporter=append-only 2>&1 | grep -vE '^(Progress|Packages:|\+{3,})' || true
[ -x web/node_modules/.bin/vite ] || { echo "pnpm install failed"; exit 1; }
# the vite output is long: whole on error, otherwise only the tail
if ! pnpm -C web -s build > /tmp/kinovna-web-build.log 2>&1; then
  cat /tmp/kinovna-web-build.log
  exit 1
fi
tail -n 2 /tmp/kinovna-web-build.log
# the web UI is embedded in the binary: make sure the app is rebuilt even when only the web changed
touch "$WORK/crates/app/src/web.rs"

log "Server (cargo build --release)"
cd "$WORK"
cargo build --release -q -p kinovna

log "Database backup"
install -d -m 700 "$BACKUPS"
DUMP="$BACKUPS/kinovna-$(date +%Y%m%d-%H%M%S)-${COMMIT}.sql.gz"
# large values (plugin state in plugin_kv, up to tens of MB) exceed the default client limit of 16 MB
mariadb-dump --single-transaction --max-allowed-packet=1G --default-character-set=utf8mb4 kinovna | gzip > "$DUMP"
chmod 600 "$DUMP"
ls -1t "$BACKUPS"/kinovna-*.sql.gz | tail -n +$((KEEP_BACKUPS + 1)) | xargs -r rm -f
echo "$DUMP"

[ -x "$BIN" ] && cp -p "$BIN" "$BIN.prev"

log "Install and restart (runs as ${RUN_AS})"
# setup replaces the binary and restarts a running service; a stopped one has to be started
bash "$WORK/deploy/setup-kinovna.sh" "target/release/kinovna" /mnt "$RUN_AS" >/dev/null
systemctl is-active --quiet kinovna || systemctl start kinovna

ready() {
  for _ in $(seq 1 30); do
    if curl -fsS http://127.0.0.1:8096/ready 2>/dev/null | grep -q '"status":"ok"'; then
      return 0
    fi
    sleep 2
  done
  return 1
}

if ready; then
  echo "$COMMIT $(date -Is)" > /etc/kinovna/deployed
  log "Done: ${COMMIT} is running"
  curl -s http://127.0.0.1:8096/ready
  echo
  exit 0
fi

log "Server did not come up – restoring the previous version"
journalctl -u kinovna --no-pager -n 30 -o cat || true
systemctl stop kinovna
if [ -x "$BIN.prev" ]; then
  install -m 755 "$BIN.prev" "$BIN"
fi
gunzip -c "$DUMP" | mariadb kinovna
systemctl start kinovna
if ready; then
  echo "Previous version restored (DB from backup $DUMP)."
else
  echo "WARNING: the previous version did not come up either, check journalctl -u kinovna."
fi
exit 1
