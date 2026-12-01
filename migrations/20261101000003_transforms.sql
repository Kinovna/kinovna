-- Transformace streamu (zadání serveru 5.24).

CREATE TABLE transform_rules (
  id BINARY(16) PRIMARY KEY,
  name VARCHAR(128) NOT NULL,
  transform_id VARCHAR(64) NOT NULL,
  scope ENUM('global','root','http_domain') NOT NULL,
  scope_value VARCHAR(512) NULL,
  auto_detect BOOL NOT NULL DEFAULT FALSE,
  config BLOB NOT NULL,
  priority INT NOT NULL DEFAULT 0,
  enabled BOOL NOT NULL DEFAULT TRUE,
  created_at DATETIME(6) NOT NULL,
  updated_at DATETIME(6) NOT NULL,
  CONSTRAINT chk_transform_rules_scope CHECK (
    (scope = 'global' AND scope_value IS NULL) OR (scope <> 'global' AND scope_value IS NOT NULL)
  )
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

ALTER TABLE media_files
  ADD COLUMN transform_id VARCHAR(64) NULL AFTER etag,
  ADD COLUMN transform_config BLOB NULL AFTER transform_id,
  ADD COLUMN transform_rule_id BINARY(16) NULL AFTER transform_config,
  ADD COLUMN plain_size BIGINT NULL AFTER size,
  ADD CONSTRAINT fk_media_files_transform_rule FOREIGN KEY (transform_rule_id) REFERENCES transform_rules(id) ON DELETE SET NULL;
