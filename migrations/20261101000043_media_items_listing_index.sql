-- Library pages (`items::list`) sort every movie and series and keep one page. With all sort keys in one
-- index the sort never touches the wide rows (overviews): 2–4× faster. It starts with the columns of
-- `idx_media_items_kind_sort`, so it replaces it.
ALTER TABLE media_items
  ADD INDEX idx_media_items_listing (kind, sort_title, year, rating, content_added_at, created_at),
  DROP INDEX idx_media_items_kind_sort;
