-- Nainstalované pluginy (procesy, jako Terraform providery). Řádek = nainstalovaná verze.
CREATE TABLE plugins (
  id VARCHAR(64) PRIMARY KEY,
  name VARCHAR(200) NOT NULL,
  version VARCHAR(64) NOT NULL,
  description TEXT NOT NULL,
  author VARCHAR(200) NOT NULL,
  homepage VARCHAR(1024) NOT NULL,
  executable VARCHAR(255) NOT NULL,
  -- `file` = nahraný balíček, `catalog` = z katalogu (catalog_url)
  source ENUM('file','catalog') NOT NULL,
  catalog_url VARCHAR(1024) NULL,
  sha256 CHAR(64) NOT NULL,
  -- oprávnění schválená při instalaci
  permissions JSON NOT NULL,
  enabled BOOL NOT NULL DEFAULT TRUE,
  last_error TEXT NULL,
  installed_at DATETIME(6) NOT NULL,
  updated_at DATETIME(6) NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
