-- Kdy do titulu (film, seriál) naposledy přibyl soubor: řazení „Naposledy přidané“.
ALTER TABLE media_items ADD COLUMN content_added_at DATETIME(6) NULL;
CREATE INDEX idx_media_items_content_added ON media_items (kind, content_added_at);

-- filmy: nejnovější soubor
UPDATE media_items t
JOIN (SELECT f.media_item_id AS id, MAX(f.added_at) AS at FROM media_files f GROUP BY f.media_item_id) x
  ON x.id = t.id
SET t.content_added_at = x.at
WHERE t.kind = 'movie';

-- seriály: nejnovější soubor epizody
UPDATE media_items t
JOIN (SELECT s.parent_id AS id, MAX(f.added_at) AS at
      FROM media_files f
      JOIN media_items e ON e.id = f.media_item_id
      JOIN media_items s ON s.id = e.parent_id
      GROUP BY s.parent_id) x
  ON x.id = t.id
SET t.content_added_at = x.at
WHERE t.kind = 'series';
