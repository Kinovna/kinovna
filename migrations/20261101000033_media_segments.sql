-- Úseky v médiu z pluginů (úvod, rekapitulace, závěrečné titulky…): klient nabídne přeskočení.
-- Patří souboru (verze se v časech liší); každý plugin spravuje své úseky.
CREATE TABLE media_segments (
  id BINARY(16) PRIMARY KEY,
  media_file_id BINARY(16) NOT NULL,
  kind ENUM('intro', 'recap', 'credits', 'preview', 'commercial') NOT NULL,
  start_ms BIGINT NOT NULL,
  end_ms BIGINT NOT NULL,
  source VARCHAR(64) NOT NULL,
  created_at DATETIME(6) NOT NULL,
  KEY idx_media_segments_file (media_file_id),
  CONSTRAINT fk_media_segments_file FOREIGN KEY (media_file_id) REFERENCES media_files(id) ON DELETE CASCADE
);

-- Soubory, které plugin už prošel (i bez nalezených úseků), ať je nedostává znovu.
CREATE TABLE media_segment_scans (
  media_file_id BINARY(16) NOT NULL,
  source VARCHAR(64) NOT NULL,
  scanned_at DATETIME(6) NOT NULL,
  PRIMARY KEY (media_file_id, source),
  CONSTRAINT fk_media_segment_scans_file FOREIGN KEY (media_file_id) REFERENCES media_files(id) ON DELETE CASCADE
);
