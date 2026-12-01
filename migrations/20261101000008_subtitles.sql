-- S7: titulky z rozšíření (SubtitleProvider) a vygenerované audio sidecary.
ALTER TABLE external_tracks
  MODIFY source ENUM('library','http','generated','provider') NOT NULL,
  ADD COLUMN provider VARCHAR(64) NULL AFTER source;
