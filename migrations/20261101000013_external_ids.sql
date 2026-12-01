-- Externí ID titulů od dalších poskytovatelů (histra, tvdb, trakt, csfd…); TMDB a IMDb zůstávají
-- ve sloupcích media_items (párování a obnova metadat).
CREATE TABLE media_item_external_ids (
  media_item_id BINARY(16) NOT NULL,
  provider VARCHAR(32) NOT NULL,
  external_id VARCHAR(128) NOT NULL,
  updated_at DATETIME(6) NOT NULL,
  PRIMARY KEY (media_item_id, provider),
  INDEX idx_external_ids_lookup (provider, external_id),
  CONSTRAINT fk_external_ids_item FOREIGN KEY (media_item_id) REFERENCES media_items(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
