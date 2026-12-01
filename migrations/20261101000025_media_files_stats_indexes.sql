-- Statistiky souborů (přehled administrace, počty u úložišť) bez čtení celých řádků:
-- `media_files` nese velké rozbory z ffprobe a MediaInfo (u velké knihovny gigabajty), souhrnné
-- dotazy pak stačí spočítat z malého indexu.
CREATE INDEX IF NOT EXISTS idx_media_files_root_status ON media_files (root_id, status);
CREATE INDEX IF NOT EXISTS idx_media_files_resolution ON media_files (resolution_class);
CREATE INDEX IF NOT EXISTS idx_media_files_stats ON media_files (status, source_kind, hdr_formats, size, plain_size);
