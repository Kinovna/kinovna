-- Upozornění pro uživatele (od jádra nebo pluginů): titulek, text a odkaz v Kinovně.
-- Zobrazuje je zvonek v hlavičce; nové přichází živě přes SSE (`notification_created`).
CREATE TABLE notifications (
  id BINARY(16) PRIMARY KEY,
  user_id BINARY(16) NOT NULL,
  -- Kdo upozornění poslal: `core`, nebo `plugin:<id>`.
  source VARCHAR(80) NOT NULL,
  title VARCHAR(200) NOT NULL,
  body VARCHAR(1000) NULL,
  -- Cesta v Kinovně (`/items/…`, `/plugins/…`), nikdy cizí adresa.
  link VARCHAR(500) NULL,
  created_at DATETIME(6) NOT NULL,
  read_at DATETIME(6) NULL,
  KEY idx_notifications_user (user_id, created_at),
  CONSTRAINT fk_notifications_user FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
