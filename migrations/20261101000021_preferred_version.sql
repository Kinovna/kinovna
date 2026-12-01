-- Verze zvolená uživatelem (štítek „4K DV“, „1080p“…) per seriál/film; u seriálu platí
-- pro všechny epizody, protože každá epizoda má vlastní soubory.
ALTER TABLE track_preferences ADD COLUMN version_label VARCHAR(128) NULL AFTER subtitles_off;
