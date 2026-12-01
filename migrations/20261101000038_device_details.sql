-- Podrobnosti zařízení pro správu: kdy a jak se přihlásilo a z jaké adresy naposledy.
ALTER TABLE devices
  ADD COLUMN created_at DATETIME(6) NULL AFTER app_version,
  ADD COLUMN origin VARCHAR(16) NULL AFTER created_at,
  ADD COLUMN last_ip VARCHAR(45) NULL AFTER last_seen_at;
