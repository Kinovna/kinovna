-- Metadata v jazyce uživatele (cs, sk, en). Sloupce media_items zůstávají výchozí verzí
-- (jazyk metadat serveru) pro řazení a jako poslední záloha.
CREATE TABLE media_item_translations (
  media_item_id BINARY(16) NOT NULL,
  language VARCHAR(8) NOT NULL,
  title VARCHAR(512) NULL,
  overview TEXT NULL,
  genres JSON NULL,
  updated_at DATETIME(6) NOT NULL,
  PRIMARY KEY (media_item_id, language),
  INDEX idx_media_item_translations_title (title(191)),
  CONSTRAINT fk_media_item_translations_item FOREIGN KEY (media_item_id) REFERENCES media_items(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Jazyk rozhraní a metadat uživatele (NULL = výchozí jazyk serveru).
ALTER TABLE users ADD COLUMN language VARCHAR(8) NULL AFTER role;
