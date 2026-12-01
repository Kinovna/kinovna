-- Rozšiřitelnost (Docs/rozsiritelnost-pluginy.md, kap. 4):
-- typ zdroje je identifikátor SourceProvideru, ne pevný výčet; data nových typů zdrojů jsou v source_config.

ALTER TABLE media_files DROP CONSTRAINT chk_media_files_source;

ALTER TABLE media_files
  MODIFY source_kind VARCHAR(32) NOT NULL,
  ADD COLUMN source_config JSON NULL AFTER delivery_mode,
  ADD CONSTRAINT chk_media_files_source CHECK (
    (source_kind <> 'local' OR (root_id IS NOT NULL AND rel_path IS NOT NULL AND url IS NULL))
    AND (source_kind <> 'http' OR (url IS NOT NULL AND root_id IS NULL AND rel_path IS NULL))
  );

-- Key-value úložiště rozšíření ve vlastním jmenném prostoru.
CREATE TABLE plugin_kv (
  plugin_id VARCHAR(64) NOT NULL,
  `key` VARCHAR(191) NOT NULL,
  value JSON NOT NULL,
  updated_at DATETIME(6) NOT NULL,
  PRIMARY KEY (plugin_id, `key`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
