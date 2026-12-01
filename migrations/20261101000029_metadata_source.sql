-- Odkud titul bere metadata a strukturu: NULL = TMDB (nebo ručně), `jellyfin` = kopie 1:1
-- z Jellyfinu (obnova z TMDB takový titul nemění). Přidání sloupce je v MariaDB okamžité.
ALTER TABLE media_items ADD COLUMN IF NOT EXISTS metadata_source VARCHAR(16) NULL;
