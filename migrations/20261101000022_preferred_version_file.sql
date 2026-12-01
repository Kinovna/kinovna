-- Zvolená verze přesně: soubor (titul s více verzemi se stejným štítkem, např. lokální
-- a externí 1080p) a druh zdroje pro přenos volby na další epizody seriálu.
ALTER TABLE track_preferences
  ADD COLUMN version_file_id BINARY(16) NULL AFTER version_label,
  ADD COLUMN version_remote BOOL NULL AFTER version_file_id,
  ADD CONSTRAINT fk_track_preferences_version_file FOREIGN KEY (version_file_id)
    REFERENCES media_files(id) ON DELETE SET NULL;
