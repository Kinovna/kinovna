-- Naposledy přidané tituly (přehled administrace) bez třídění tisíců řádků:
-- index čtený od konce, druh se filtruje přímo z indexu.
CREATE INDEX IF NOT EXISTS idx_media_items_created ON media_items (created_at, kind);
