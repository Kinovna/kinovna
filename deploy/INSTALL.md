# Installing Kinovna as a systemd service

1. Dependencies: MariaDB 10.5+ (10.11+ recommended), ffmpeg 7+ (static build or jellyfin-ffmpeg),
   MediaInfo CLI from the MediaArea repository.
2. Database and user: `scripts/create-db.sql` (replace the password).
3. System user:
   ```sh
   useradd --system --home /var/lib/kinovna --shell /usr/sbin/nologin kinovna
   ```
4. Binary: `cargo build --release` in `server/`, then
   `install -m 755 server/target/release/kinovna /usr/local/bin/kinovna`.
5. Configuration:
   ```sh
   install -d -m 755 /etc/kinovna
   install -m 600 deploy/env.example /etc/kinovna/env   # and edit the values
   ```
6. Service:
   ```sh
   install -m 644 deploy/kinovna.service /etc/systemd/system/kinovna.service
   systemctl daemon-reload && systemctl enable --now kinovna
   curl -s http://127.0.0.1:8096/ready
   ```
7. Add storage roots that should be writable (`writable`) to `ReadWritePaths`
   in the unit (`systemctl edit kinovna`). The server needs read access to all roots.

DB migrations run automatically on startup. Further settings are made in the admin UI.

## Rocky Linux / RHEL 9 (scripts)

1. `deploy/install-rocky9.sh` – MariaDB 11.4 LTS, MediaInfo (MediaArea), jellyfin-ffmpeg, build
   tools, the `kinovna` user and directories. Repeatable.
2. Sources to the server **without line-ending conversion** (otherwise the migration checksums do not match):
   ```sh
   git -c core.autocrlf=false archive --format=tar.gz -o kinovna-src.tar.gz HEAD Cargo.toml Cargo.lock rust-toolchain.toml crates migrations web web-packages openapi deploy package.json pnpm-lock.yaml pnpm-workspace.yaml
   ```
   On the server build the web UI (`pnpm install && pnpm build`, it is embedded in the binary) and
   then `cargo build --release -p kinovna`. Plugins are installed from the catalog in the UI.
3. `deploy/setup-kinovna.sh <binary> <media_base> [user]` – on the first run it creates a local DB and user
   with a random password and `/etc/kinovna/env`; otherwise it only replaces the binary and restarts the service.

### Migrating from another server

- DB: `mariadb-dump --single-transaction kinovna | mariadb kinovna` (before the first start of the service,
  the migrations are then only verified).
- Data directory (`secrets.json` – without it the secret settings cannot be decrypted, `images`, `audio`,
  `plugins`) to `/var/lib/kinovna`, owned by `kinovna`, `restorecon -R` because of SELinux.
- Plugins from another platform: replace the binary in `plugins/<id>/<version>/` with the Linux one, and fix
  `executable` (without `.exe`) in its `kinovna-plugin.json` and in the `plugins` table.
- Set `general.public_url` to the address of the new server; edit storage roots with paths of the old
  server in the administration.

### Media on NFS

- The service must run under the UID that owns the media (typically 1000 on a NAS), otherwise it cannot read
  folders with `700` permissions: the third parameter of `setup-kinovna.sh` (systemd drop-in `User=`/`Group=`, owner of
  `/var/lib/kinovna`). Alternative: map all users on the NAS for the NFS export.
- Storage roots over NFS read-only and without change watching (inotify does not see changes made on the NAS,
  and with large libraries it would exhaust the limits); new titles via scan or manual addition.

## Updating (manual deploy from Windows)

`scripts\deploy.bat` deploys the **latest commit** (not uncommitted changes) to `root@your-server`
(set the server with `scripts\deploy.bat -Server root@host`). On the server `deploy/deploy.sh`:

1. sources into `/root/kinovna` (incremental build, `target` and `node_modules` are kept),
2. builds the web UI (Node 24, pnpm) and runs `cargo build --release` for the server and plugins,
3. DB backup to `/var/backups/kinovna/` (the last 14),
4. plugins: same version → binary replaced; new version → package to `dist\plugins-linux`
   to be uploaded in the administration,
5. new binary and restart, `/ready` check (60 s),
6. if the server does not come up: the previous binary (`kinovna.prev`) and the DB from the backup.

The deployed commit is in `/etc/kinovna/deployed`. The deploy does not touch the media (`/mnt/media`).
