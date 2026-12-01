#!/usr/bin/env bash
# Direct installation of a locally built plugin on the production server (without downloading from GitHub):
# the package from dist/publish/<id>/ (built by publish-plugins.ps1) is uploaded and unpacked to
# /var/lib/kinovna/plugins/<id>/<version>/, the version is switched in the DB and the service is restarted.
#   scripts/install-plugin.sh <id> [version]      (without a version: the version from plugins/<id>/kinovna-plugin.json)
set -euo pipefail

ID="${1:?usage: install-plugin.sh <id> [version]}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${2:-$(python -c "import json,sys;print(json.load(open(sys.argv[1]))['version'])" "$ROOT/plugins/$ID/kinovna-plugin.json")}"
SERVER="${KINOVNA_DEPLOY_SERVER:?set KINOVNA_DEPLOY_SERVER=root@host}"
ZIP="$ROOT/dist/publish/$ID/kinovna-plugin-${ID}_${VERSION}_linux_x86_64.zip"

[ -f "$ZIP" ] || { echo "missing $ZIP (run scripts/publish-plugins.ps1 -Plugins $ID first)" >&2; exit 1; }
SHA="$(sha256sum "$ZIP" | cut -d' ' -f1)"
echo "==> $ID $VERSION → $SERVER"

scp -q -o BatchMode=yes "$ZIP" "$SERVER:/tmp/kinovna-plugin-$ID.zip"
ssh -o BatchMode=yes "$SERVER" bash -s -- "$ID" "$VERSION" "$SHA" <<'REMOTE'
set -euo pipefail
ID="$1"; VERSION="$2"; SHA="$3"
BASE=/var/lib/kinovna/plugins/$ID
DIR=$BASE/$VERSION
ZIP=/tmp/kinovna-plugin-$ID.zip
OLD=$(mariadb -N kinovna -e "SELECT version FROM plugins WHERE id='$ID'")
[ -n "$OLD" ] || { echo "plugin $ID is not installed on the server (install it once in Settings → Plugins)" >&2; exit 1; }
rm -rf "$DIR"; mkdir -p "$DIR"
python3 -c 'import sys,zipfile; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])' "$ZIP" "$DIR"
chmod +x "$DIR"/kinovna-plugin-*
chown -R cloud-user:cloud-user "$BASE"
mariadb kinovna -e "UPDATE plugins SET version='$VERSION', sha256='$SHA', updated_at=NOW(6), last_error=NULL WHERE id='$ID'"
systemctl restart kinovna
for _ in $(seq 1 60); do curl -sf -o /dev/null http://127.0.0.1:8096/ready && break; sleep 1; done
systemctl is-active kinovna
[ "$OLD" != "$VERSION" ] && rm -rf "${BASE:?}/$OLD"
rm -f "$ZIP"
journalctl -u kinovna --since '-2min' | grep -o "\"plugin started\",\"plugin\":\"$ID\",\"version\":\"[^\"]*\"" | tail -1
REMOTE
