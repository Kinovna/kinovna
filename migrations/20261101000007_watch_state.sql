-- Sledování (zadání serveru 5.16): preference zvuku a titulků per uživatel a seriál/film,
-- aby další epizoda začala se stejnými stopami.
CREATE TABLE track_preferences (
  user_id BINARY(16) NOT NULL,
  item_id BINARY(16) NOT NULL,
  audio_language CHAR(3) NULL,
  subtitle_language CHAR(3) NULL,
  subtitles_off BOOL NOT NULL DEFAULT FALSE,
  updated_at DATETIME(6) NOT NULL,
  PRIMARY KEY (user_id, item_id),
  CONSTRAINT fk_track_preferences_user FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
  CONSTRAINT fk_track_preferences_item FOREIGN KEY (item_id) REFERENCES media_items(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- „Pokračovat ve sledování“ řadí podle posledního přehrání, ne podle ruční změny.
ALTER TABLE playback_state ADD COLUMN last_played_at DATETIME(6) NULL AFTER subtitle_language;
