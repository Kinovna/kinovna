-- Role spravované administrátorem: pojmenovaná sada vzorů oprávnění (JSON pole klíčů, např.
-- "library.manage", "plugin.*.use"). Vestavěné: admin (vše, neměnná) a user (výchozí, upravitelná).
CREATE TABLE roles (
  `key` VARCHAR(64) PRIMARY KEY,
  name VARCHAR(128) NOT NULL,
  description TEXT NOT NULL,
  builtin BOOL NOT NULL DEFAULT FALSE,
  permissions JSON NOT NULL,
  created_at DATETIME(6) NOT NULL,
  updated_at DATETIME(6) NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

INSERT INTO roles (`key`, name, description, builtin, permissions, created_at, updated_at) VALUES
  ('admin', 'Administrator', 'Everything, including users, roles and server settings.', TRUE,
   '["*"]', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
  ('user', 'User', 'Watches the library, keeps own lists and connects own services.', TRUE,
   '["playback.download", "lists.share", "plugin.*.use"]', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));

-- uživatel odkazuje na klíč role (dosud výčet admin/user)
ALTER TABLE users MODIFY role VARCHAR(64) NOT NULL DEFAULT 'user';
ALTER TABLE users ADD CONSTRAINT fk_users_role FOREIGN KEY (role) REFERENCES roles (`key`);
