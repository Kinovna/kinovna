-- Výchozí schéma (zadání kap. 5.3).
-- Všechna ID jsou UUID v7 uložená jako BINARY(16) (MariaDB 10.5 nemá typ UUID, viz Docs/decisions.md).
-- Časy jsou v UTC, DATETIME(6). Spojení nastavuje time_zone = '+00:00'.

-- Uživatelé a autentizace
CREATE TABLE users (
  id BINARY(16) PRIMARY KEY,
  username VARCHAR(64) NOT NULL UNIQUE,
  password_hash VARCHAR(255) NOT NULL,
  role ENUM('admin','user') NOT NULL DEFAULT 'user',
  created_at DATETIME(6) NOT NULL,
  disabled BOOL NOT NULL DEFAULT FALSE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE devices (
  id BINARY(16) PRIMARY KEY,
  user_id BINARY(16) NOT NULL,
  name VARCHAR(128) NOT NULL,
  platform ENUM('web','windows','macos','linux','webos','tizen','tvos','ios','androidtv','android') NOT NULL,
  app_version VARCHAR(32),
  capabilities JSON,
  last_seen_at DATETIME(6),
  CONSTRAINT fk_devices_user FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE refresh_tokens (
  id BINARY(16) PRIMARY KEY,
  device_id BINARY(16) NOT NULL,
  token_hash BINARY(32) NOT NULL UNIQUE,
  expires_at DATETIME(6) NOT NULL,
  revoked_at DATETIME(6),
  CONSTRAINT fk_refresh_tokens_device FOREIGN KEY (device_id) REFERENCES devices(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE pairing_codes (
  code CHAR(6) PRIMARY KEY,
  device_name VARCHAR(128) NOT NULL,
  platform VARCHAR(16) NOT NULL,
  approved_by BINARY(16) NULL,
  device_id BINARY(16) NULL,
  expires_at DATETIME(6) NOT NULL,
  CONSTRAINT fk_pairing_codes_user FOREIGN KEY (approved_by) REFERENCES users(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Úložiště
CREATE TABLE storage_roots (
  id BINARY(16) PRIMARY KEY,
  name VARCHAR(128) NOT NULL,
  mount_path VARCHAR(1024) NOT NULL,
  writable BOOL NOT NULL DEFAULT FALSE,
  active BOOL NOT NULL DEFAULT TRUE,
  scan_enabled BOOL NOT NULL DEFAULT FALSE,
  watch_enabled BOOL NOT NULL DEFAULT FALSE,
  created_at DATETIME(6) NOT NULL,
  updated_at DATETIME(6) NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Nastavení serveru (spravuje se z UI)
CREATE TABLE settings (
  `key` VARCHAR(128) PRIMARY KEY,
  value JSON NOT NULL,
  updated_at DATETIME(6) NOT NULL,
  updated_by BINARY(16) NULL,
  CONSTRAINT fk_settings_user FOREIGN KEY (updated_by) REFERENCES users(id) ON DELETE SET NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE settings_audit (
  id BINARY(16) PRIMARY KEY,
  `key` VARCHAR(128) NOT NULL,
  old_value JSON NULL,
  new_value JSON NULL,
  changed_by BINARY(16) NULL,
  changed_at DATETIME(6) NOT NULL,
  INDEX idx_settings_audit_changed_at (changed_at),
  CONSTRAINT fk_settings_audit_user FOREIGN KEY (changed_by) REFERENCES users(id) ON DELETE SET NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Knihovna
CREATE TABLE media_items (
  id BINARY(16) PRIMARY KEY,
  kind ENUM('movie','series','season','episode') NOT NULL,
  parent_id BINARY(16) NULL,
  title VARCHAR(512) NOT NULL,
  original_title VARCHAR(512),
  sort_title VARCHAR(512),
  year SMALLINT,
  season_number SMALLINT,
  episode_number SMALLINT,
  episode_number_end SMALLINT,
  overview TEXT,
  runtime_minutes SMALLINT,
  genres JSON,
  tmdb_id INT,
  imdb_id VARCHAR(16),
  metadata_locked BOOL NOT NULL DEFAULT FALSE,
  created_at DATETIME(6) NOT NULL,
  updated_at DATETIME(6) NOT NULL,
  INDEX idx_media_items_parent (parent_id),
  INDEX idx_media_items_tmdb (tmdb_id),
  INDEX idx_media_items_kind_sort (kind, sort_title),
  CONSTRAINT fk_media_items_parent FOREIGN KEY (parent_id) REFERENCES media_items(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE media_files (
  id BINARY(16) PRIMARY KEY,
  media_item_id BINARY(16) NOT NULL,
  source_kind ENUM('local','http') NOT NULL,
  -- local
  root_id BINARY(16) NULL,
  rel_path VARCHAR(2048) NULL,
  -- http
  url VARCHAR(4096) NULL,
  http_headers BLOB NULL,
  delivery_mode ENUM('proxy','redirect') NOT NULL DEFAULT 'proxy',
  etag VARCHAR(256) NULL,
  --
  label VARCHAR(64),
  size BIGINT NULL,
  mtime DATETIME(6) NULL,
  quick_hash BINARY(8) NULL,
  container VARCHAR(32),
  duration_ms BIGINT,
  bitrate BIGINT,
  probe JSON NOT NULL,
  mediainfo JSON NULL,
  analyzed_at DATETIME(6) NOT NULL,
  -- denormalizovaný souhrn (počítá se z media_streams)
  resolution_class ENUM('sd','720p','1080p','1440p','2160p','4320p'),
  video_codec VARCHAR(32),
  hdr_formats SET('hdr10','hdr10plus','hlg','dv'),
  dv_profile TINYINT,
  best_audio VARCHAR(64),
  has_atmos BOOL NOT NULL DEFAULT FALSE,
  has_dtsx BOOL NOT NULL DEFAULT FALSE,
  has_lossless_audio BOOL NOT NULL DEFAULT FALSE,
  audio_languages JSON,
  subtitle_languages JSON,
  chapters_count SMALLINT,
  status ENUM('ok','missing','unreachable') NOT NULL DEFAULT 'ok',
  failed_checks INT NOT NULL DEFAULT 0,
  added_at DATETIME(6) NOT NULL,
  checked_at DATETIME(6),
  UNIQUE KEY uq_media_files_root_path (root_id, rel_path(512)),
  INDEX idx_media_files_item (media_item_id),
  INDEX idx_media_files_quick_hash (quick_hash),
  CONSTRAINT fk_media_files_item FOREIGN KEY (media_item_id) REFERENCES media_items(id) ON DELETE CASCADE,
  CONSTRAINT fk_media_files_root FOREIGN KEY (root_id) REFERENCES storage_roots(id),
  CONSTRAINT chk_media_files_source CHECK (
    (source_kind = 'local' AND root_id IS NOT NULL AND rel_path IS NOT NULL AND url IS NULL)
    OR (source_kind = 'http' AND url IS NOT NULL AND root_id IS NULL AND rel_path IS NULL)
  )
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE media_streams (
  id BINARY(16) PRIMARY KEY,
  media_file_id BINARY(16) NOT NULL,
  stream_index INT NOT NULL,
  type ENUM('video','audio','subtitle','attachment') NOT NULL,
  codec VARCHAR(32) NOT NULL,
  codec_commercial VARCHAR(128),
  profile VARCHAR(64),
  level VARCHAR(16),
  bitrate BIGINT,
  language CHAR(3),
  title VARCHAR(256),
  is_default BOOL NOT NULL DEFAULT FALSE,
  is_forced BOOL NOT NULL DEFAULT FALSE,
  -- video
  width INT, height INT,
  frame_rate DOUBLE, is_vfr BOOL,
  bit_depth TINYINT, chroma VARCHAR(8),
  scan_type ENUM('progressive','interlaced','mbaff'),
  color_primaries VARCHAR(16), color_transfer VARCHAR(16), color_matrix VARCHAR(16),
  hdr_formats SET('hdr10','hdr10plus','hlg','dv'),
  dv_profile TINYINT, dv_level TINYINT,
  dv_bl_compat TINYINT,
  dv_has_el BOOL,
  mastering_display VARCHAR(128),
  max_cll SMALLINT, max_fall SMALLINT,
  -- audio
  channels TINYINT, channel_layout VARCHAR(64),
  sample_rate INT, audio_bit_depth TINYINT,
  is_lossless BOOL,
  `spatial` ENUM('none','atmos','dtsx','auro3d') NOT NULL DEFAULT 'none',
  is_commentary BOOL NOT NULL DEFAULT FALSE,
  -- titulky
  is_text BOOL,
  is_sdh BOOL NOT NULL DEFAULT FALSE,
  element_count INT,
  UNIQUE KEY uq_media_streams_file_index (media_file_id, stream_index),
  CONSTRAINT fk_media_streams_file FOREIGN KEY (media_file_id) REFERENCES media_files(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Ruční úpravy stop; re-analýza je nepřepíše (zadání 5.3, poznámky)
CREATE TABLE stream_overrides (
  stream_id BINARY(16) NOT NULL,
  field VARCHAR(32) NOT NULL,
  value JSON NOT NULL,
  updated_at DATETIME(6) NOT NULL,
  PRIMARY KEY (stream_id, field),
  CONSTRAINT fk_stream_overrides_stream FOREIGN KEY (stream_id) REFERENCES media_streams(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE external_tracks (
  id BINARY(16) PRIMARY KEY,
  media_file_id BINARY(16) NOT NULL,
  type ENUM('subtitle','audio') NOT NULL,
  source ENUM('library','http','generated') NOT NULL,
  root_id BINARY(16) NULL,
  path VARCHAR(4096) NOT NULL,
  codec VARCHAR(32) NOT NULL,
  language CHAR(3), title VARCHAR(256),
  is_forced BOOL NOT NULL DEFAULT FALSE,
  derived_from_stream INT NULL,
  INDEX idx_external_tracks_file (media_file_id),
  CONSTRAINT fk_external_tracks_file FOREIGN KEY (media_file_id) REFERENCES media_files(id) ON DELETE CASCADE,
  CONSTRAINT fk_external_tracks_root FOREIGN KEY (root_id) REFERENCES storage_roots(id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE images (
  id BINARY(16) PRIMARY KEY,
  media_item_id BINARY(16) NOT NULL,
  kind ENUM('poster','backdrop','logo','still') NOT NULL,
  source_url VARCHAR(1024),
  local_path VARCHAR(1024) NOT NULL,
  width INT, height INT,
  is_primary BOOL NOT NULL DEFAULT FALSE,
  INDEX idx_images_item (media_item_id),
  CONSTRAINT fk_images_item FOREIGN KEY (media_item_id) REFERENCES media_items(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Fronta ke schválení (scan/watcher)
CREATE TABLE pending_files (
  id BINARY(16) PRIMARY KEY,
  root_id BINARY(16) NOT NULL,
  rel_path VARCHAR(2048) NOT NULL,
  size BIGINT NOT NULL,
  detected_at DATETIME(6) NOT NULL,
  parsed JSON,
  suggested_tmdb JSON,
  dismissed BOOL NOT NULL DEFAULT FALSE,
  UNIQUE KEY uq_pending_files_root_path (root_id, rel_path(512)),
  CONSTRAINT fk_pending_files_root FOREIGN KEY (root_id) REFERENCES storage_roots(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Sledování
CREATE TABLE playback_state (
  user_id BINARY(16) NOT NULL,
  media_item_id BINARY(16) NOT NULL,
  media_file_id BINARY(16) NULL,
  position_ms BIGINT NOT NULL DEFAULT 0,
  duration_ms BIGINT,
  watched BOOL NOT NULL DEFAULT FALSE,
  watch_count INT NOT NULL DEFAULT 0,
  audio_language CHAR(3), subtitle_language CHAR(3),
  updated_at DATETIME(6) NOT NULL,
  PRIMARY KEY (user_id, media_item_id),
  INDEX idx_playback_state_user_updated (user_id, updated_at),
  CONSTRAINT fk_playback_state_user FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE,
  CONSTRAINT fk_playback_state_item FOREIGN KEY (media_item_id) REFERENCES media_items(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Úlohy
CREATE TABLE jobs (
  id BINARY(16) PRIMARY KEY,
  kind VARCHAR(32) NOT NULL,
  payload JSON NOT NULL,
  status ENUM('queued','running','done','failed','cancelled') NOT NULL,
  attempts INT NOT NULL DEFAULT 0,
  max_attempts INT NOT NULL DEFAULT 3,
  run_after DATETIME(6) NOT NULL,
  progress DOUBLE,
  error TEXT,
  created_at DATETIME(6) NOT NULL,
  updated_at DATETIME(6) NOT NULL,
  INDEX idx_jobs_status_run_after (status, run_after)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
