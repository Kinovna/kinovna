-- Nastavení rozšíření per uživatel (např. token k trackovací službě); tajné hodnoty šifrovaně.
CREATE TABLE user_settings (
  user_id BINARY(16) NOT NULL,
  `key` VARCHAR(191) NOT NULL,
  value JSON NOT NULL,
  updated_at DATETIME(6) NOT NULL,
  PRIMARY KEY (user_id, `key`),
  INDEX idx_user_settings_key (`key`),
  CONSTRAINT fk_user_settings_user FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
