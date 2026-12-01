-- Seznamy uživatelů: oblíbené, chci vidět (jeden od každého druhu na uživatele) a vlastní seznamy.
-- `source` + `external_id`: seznam synchronizovaný s rozšířením (např. histra a ID seznamu tam).
CREATE TABLE lists (
  id BINARY(16) PRIMARY KEY,
  user_id BINARY(16) NOT NULL,
  kind ENUM('favorites','watchlist','custom') NOT NULL,
  name VARCHAR(200) NOT NULL,
  description TEXT NOT NULL,
  -- `private` = jen vlastník, `shared` = vidí všichni uživatelé serveru
  visibility ENUM('private','shared') NOT NULL DEFAULT 'private',
  source VARCHAR(64) NULL,
  external_id VARCHAR(128) NULL,
  created_at DATETIME(6) NOT NULL,
  updated_at DATETIME(6) NOT NULL,
  INDEX idx_lists_user (user_id, kind),
  INDEX idx_lists_source (source, external_id),
  CONSTRAINT fk_lists_user FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE list_items (
  list_id BINARY(16) NOT NULL,
  media_item_id BINARY(16) NOT NULL,
  position INT NOT NULL,
  added_at DATETIME(6) NOT NULL,
  PRIMARY KEY (list_id, media_item_id),
  INDEX idx_list_items_item (media_item_id),
  CONSTRAINT fk_list_items_list FOREIGN KEY (list_id) REFERENCES lists(id) ON DELETE CASCADE,
  CONSTRAINT fk_list_items_item FOREIGN KEY (media_item_id) REFERENCES media_items(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
