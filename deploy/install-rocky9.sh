#!/usr/bin/env bash
# Prepares a Rocky Linux / RHEL 9 server for Kinovna (run as root, repeatable):
# MariaDB 11.4 LTS, MediaInfo (MediaArea), jellyfin-ffmpeg, build tools,
# system user and directories. The database and the service are set up by `setup-kinovna.sh`.
set -euo pipefail

FFMPEG_VERSION="${FFMPEG_VERSION:-8.1.3-1}"
MARIADB_VERSION="${MARIADB_VERSION:-11.4}"

echo "==> Build packages"
dnf install -y -q gcc gcc-c++ make cmake perl tar xz curl

echo "==> Node.js 24 and pnpm (web build during deploy)"
dnf module reset -y -q nodejs
dnf module enable -y -q nodejs:24
dnf install -y -q nodejs rsync
command -v pnpm >/dev/null || npm install -g -s pnpm@10

echo "==> MariaDB ${MARIADB_VERSION}"
cat > /etc/yum.repos.d/MariaDB.repo <<EOF
[mariadb]
name = MariaDB ${MARIADB_VERSION}
baseurl = https://rpm.mariadb.org/${MARIADB_VERSION}/rhel/\$releasever/\$basearch
gpgkey = https://rpm.mariadb.org/RPM-GPG-KEY-MariaDB
gpgcheck = 1
module_hotfixes = 1
EOF
dnf install -y -q MariaDB-server MariaDB-client
systemctl enable --now mariadb

echo "==> MediaInfo (MediaArea)"
if ! rpm -q repo-MediaArea >/dev/null 2>&1; then
  dnf install -y -q https://mediaarea.net/repo/rpm/releases/repo-MediaArea-1.0-27.noarch.rpm
fi
dnf install -y -q mediainfo

echo "==> jellyfin-ffmpeg ${FFMPEG_VERSION}"
if [ ! -x /usr/lib/jellyfin-ffmpeg/ffmpeg ] || ! /usr/lib/jellyfin-ffmpeg/ffmpeg -version | grep -q "${FFMPEG_VERSION%-*}"; then
  tmp=$(mktemp -d)
  curl -fsSL -o "$tmp/ffmpeg.tar.xz" \
    "https://github.com/jellyfin/jellyfin-ffmpeg/releases/download/v${FFMPEG_VERSION}/jellyfin-ffmpeg_${FFMPEG_VERSION}_portable_linux64-gpl.tar.xz"
  rm -rf /usr/lib/jellyfin-ffmpeg && mkdir -p /usr/lib/jellyfin-ffmpeg
  tar -xJf "$tmp/ffmpeg.tar.xz" -C /usr/lib/jellyfin-ffmpeg
  rm -rf "$tmp"
fi
ln -sf /usr/lib/jellyfin-ffmpeg/ffmpeg /usr/local/bin/ffmpeg
ln -sf /usr/lib/jellyfin-ffmpeg/ffprobe /usr/local/bin/ffprobe

echo "==> User and directories"
id kinovna >/dev/null 2>&1 || useradd --system --home /var/lib/kinovna --shell /usr/sbin/nologin kinovna
# do not change the owner of an existing directory (the service may run as another user, see setup-kinovna.sh)
[ -d /var/lib/kinovna ] || install -d -o kinovna -g kinovna -m 750 /var/lib/kinovna
install -d -m 755 /etc/kinovna

echo "==> Versions"
node --version
pnpm --version
mariadb --version
mediainfo --Version | tail -1
ffmpeg -hide_banner -version | head -1
