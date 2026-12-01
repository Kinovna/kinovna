-- Profily pod jedním účtem a rodičovský zámek.
-- users.owner_id: profil patří účtu (hlavní uživatel má NULL); profil se nepřihlašuje heslem,
-- přepíná se na něj ze zařízení účtu. display_name a avatar_color: jak se profil ukazuje.
-- pin_hash: PIN účtu (jen u hlavního uživatele), odemyká zamčené tituly v omezených profilech.
-- max_age, allow_unrated, block_adult, blocked_genres: omezení profilu – tituly nad limitem
-- jsou vidět se zámkem a přehrají se až po zadání PINu.
ALTER TABLE users
  ADD COLUMN owner_id BINARY(16) NULL AFTER id,
  ADD COLUMN display_name VARCHAR(64) NULL AFTER username,
  ADD COLUMN avatar_color VARCHAR(16) NULL AFTER display_name,
  ADD COLUMN pin_hash VARCHAR(255) NULL AFTER password_hash,
  ADD COLUMN max_age TINYINT UNSIGNED NULL,
  ADD COLUMN allow_unrated BOOL NOT NULL DEFAULT TRUE,
  ADD COLUMN block_adult BOOL NOT NULL DEFAULT FALSE,
  ADD COLUMN blocked_genres JSON NULL,
  ADD CONSTRAINT fk_users_owner FOREIGN KEY (owner_id) REFERENCES users (id) ON DELETE CASCADE;

-- media_items.adult: obsah pro dospělé (TMDB `adult`, klíčová slova z TMDB nebo ručně).
ALTER TABLE media_items ADD COLUMN adult BOOL NOT NULL DEFAULT FALSE AFTER age_rating;

-- Odemčené tituly (film nebo seriál) v profilu po zadání PINu, do vypršení.
CREATE TABLE profile_unlocks (
  user_id BINARY(16) NOT NULL,
  media_item_id BINARY(16) NOT NULL,
  expires_at DATETIME(6) NOT NULL,
  PRIMARY KEY (user_id, media_item_id),
  CONSTRAINT fk_profile_unlocks_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE,
  CONSTRAINT fk_profile_unlocks_item FOREIGN KEY (media_item_id) REFERENCES media_items (id) ON DELETE CASCADE
);
