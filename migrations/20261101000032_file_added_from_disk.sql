-- Soubory z disku: přibyly, kdy vznikly na disku (čas změny souboru), ne kdy je Kinovna
-- převzala (scan a synchronizace přidaly desítky tisíc souborů během pár dní).
UPDATE media_files SET added_at = mtime
WHERE source_kind = 'local' AND mtime IS NOT NULL AND mtime < added_at;

UPDATE media_items t
JOIN (SELECT f.media_item_id AS id, MAX(f.added_at) AS at FROM media_files f GROUP BY f.media_item_id) x
  ON x.id = t.id
SET t.content_added_at = x.at
WHERE t.kind = 'movie';

UPDATE media_items t
JOIN (SELECT s.parent_id AS id, MAX(f.added_at) AS at
      FROM media_files f
      JOIN media_items e ON e.id = f.media_item_id
      JOIN media_items s ON s.id = e.parent_id
      GROUP BY s.parent_id) x
  ON x.id = t.id
SET t.content_added_at = x.at
WHERE t.kind = 'series';
