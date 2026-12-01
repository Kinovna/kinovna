-- Přístup do (předplatné): po tomto okamžiku a odkladu z nastavení `auth.access_grace_days`
-- uživatel nepřehraje. Profily účtu mají stejnou hodnotu jako účet. NULL = bez omezení.
ALTER TABLE users ADD COLUMN access_until DATETIME(6) NULL AFTER disabled;
