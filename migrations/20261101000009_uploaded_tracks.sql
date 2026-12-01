-- Titulky nahrané administrátorem z počítače.
ALTER TABLE external_tracks
  MODIFY source ENUM('library','http','generated','provider','upload') NOT NULL;
