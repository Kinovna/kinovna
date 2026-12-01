-- S9: nález, který je nejspíš přesunutý soubor knihovny (stejná velikost a quick_hash).
ALTER TABLE pending_files
  ADD COLUMN moved_file_id BINARY(16) NULL,
  ADD CONSTRAINT fk_pending_files_moved FOREIGN KEY (moved_file_id) REFERENCES media_files(id) ON DELETE SET NULL;
