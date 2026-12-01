-- Hodnocení titulů z TMDB: průměr hlasů (0–10) a počet hlasů, u filmů a seriálů.
ALTER TABLE media_items
  ADD COLUMN rating FLOAT NULL AFTER age_rating,
  ADD COLUMN rating_votes INT UNSIGNED NULL AFTER rating;
