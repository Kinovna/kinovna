-- Datum vysílání epizody z TMDB: párování souborů z jiného číslování (Jellyfin/TVDB řadí
-- sezóny jinak než TMDB) podle data. Přidání sloupce na konec je v MariaDB okamžité.
ALTER TABLE media_items ADD COLUMN IF NOT EXISTS air_date DATE NULL;
