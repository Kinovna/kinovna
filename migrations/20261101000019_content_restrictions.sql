-- Omezení obsahu rolí a věkové hodnocení titulů.
-- media_items.age_rating: minimální věk diváka (0 = pro všechny) u filmů a seriálů, z TMDB nebo ručně.
ALTER TABLE media_items ADD COLUMN age_rating TINYINT UNSIGNED NULL AFTER imdb_id;

-- roles.library_access: JSON pole { root_id, path } (null = celá knihovna); max_age: nejvyšší
-- povolený věk (null = bez omezení); allow_unrated: tituly bez hodnocení při věkovém omezení.
ALTER TABLE roles
  ADD COLUMN library_access JSON NULL AFTER permissions,
  ADD COLUMN max_age TINYINT UNSIGNED NULL AFTER library_access,
  ADD COLUMN allow_unrated BOOL NOT NULL DEFAULT TRUE AFTER max_age;
