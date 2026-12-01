#!/usr/bin/env bash
# Installs or updates Kinovna as a systemd service (run as root, repeatable).
#   setup-kinovna.sh <kinovna binary> [media_base] [user]
# `user` = the user the service runs as (default `kinovna`); for media on NFS the owner of the
# files (e.g. UID 1000), otherwise the service cannot read them.
# On the first run it creates the database and the `kinovna` user (local MariaDB, random password)
# and /etc/kinovna/env. On updates it only replaces the binary and the unit and restarts the service.
set -euo pipefail

BIN="${1:?usage: setup-kinovna.sh <kinovna binary> [media_base]}"
MEDIA_BASE="${2:-/mnt}"
RUN_AS="${3:-kinovna}"
ENV_FILE=/etc/kinovna/env
HERE="$(cd "$(dirname "$0")" && pwd)"

install -d -m 755 /etc/kinovna
id kinovna >/dev/null 2>&1 || useradd --system --home /var/lib/kinovna --shell /usr/sbin/nologin kinovna
# do not change the owner of an existing directory (the service may run as another user, see setup-kinovna.sh)
[ -d /var/lib/kinovna ] || install -d -o kinovna -g kinovna -m 750 /var/lib/kinovna

if [ ! -f "$ENV_FILE" ]; then
  echo "==> Database and configuration"
  PASS="$(head -c 48 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 32)"
  mariadb <<SQL
CREATE DATABASE IF NOT EXISTS kinovna CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;
CREATE USER IF NOT EXISTS 'kinovna'@'localhost' IDENTIFIED BY '${PASS}';
ALTER USER 'kinovna'@'localhost' IDENTIFIED BY '${PASS}';
GRANT ALL PRIVILEGES ON kinovna.* TO 'kinovna'@'localhost';
FLUSH PRIVILEGES;
SQL
  umask 077
  cat > "$ENV_FILE" <<EOF
# Kinovna bootstrap configuration (everything else in the admin UI).
KINOVNA_BIND=0.0.0.0:8096
KINOVNA_DATABASE_URL=mysql://kinovna:${PASS}@127.0.0.1:3306/kinovna
KINOVNA_DATA_DIR=/var/lib/kinovna
KINOVNA_MEDIA_BASE=${MEDIA_BASE}
KINOVNA_LOG=info
KINOVNA_INTERNAL_BIND=127.0.0.1:8097
EOF
  chmod 600 "$ENV_FILE"
fi

echo "==> Binary and service (runs as ${RUN_AS})"
install -m 755 "$BIN" /usr/local/bin/kinovna
install -m 644 "$HERE/kinovna.service" /etc/systemd/system/kinovna.service
DROPIN=/etc/systemd/system/kinovna.service.d/user.conf
if [ "$RUN_AS" = "kinovna" ]; then
  rm -f "$DROPIN"
else
  install -d /etc/systemd/system/kinovna.service.d
  printf '[Service]\nUser=%s\nGroup=%s\n' "$RUN_AS" "$(id -gn "$RUN_AS")" > "$DROPIN"
fi
chown -R "$RUN_AS:$(id -gn "$RUN_AS")" /var/lib/kinovna
systemctl daemon-reload
systemctl enable kinovna >/dev/null
if systemctl is-active --quiet kinovna; then
  systemctl restart kinovna
fi
echo "done: systemctl start kinovna && curl -s http://127.0.0.1:8096/ready"
