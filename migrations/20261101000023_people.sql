-- Lidé (herci a tvůrci) z poskytovatele metadat a jejich role v titulech.

CREATE TABLE people (
  id BINARY(16) PRIMARY KEY,
  provider VARCHAR(32) NOT NULL,
  provider_id VARCHAR(64) NOT NULL,
  name VARCHAR(255) NOT NULL,
  -- fotka u poskytovatele; stažená a zmenšená se drží v data_dir/images/people
  profile_url VARCHAR(512) NULL,
  -- podrobnosti (stránka osoby), načtené až při prvním otevření
  birthday DATE NULL,
  deathday DATE NULL,
  place_of_birth VARCHAR(255) NULL,
  known_for VARCHAR(64) NULL,
  imdb_id VARCHAR(16) NULL,
  details_at DATETIME(6) NULL,
  created_at DATETIME(6) NOT NULL,
  updated_at DATETIME(6) NOT NULL,
  UNIQUE KEY uq_people_provider (provider, provider_id),
  INDEX idx_people_name (name)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Životopis podle jazyka (cache, obnovuje se po 30 dnech).
CREATE TABLE person_bios (
  person_id BINARY(16) NOT NULL,
  language VARCHAR(8) NOT NULL,
  biography TEXT NULL,
  fetched_at DATETIME(6) NOT NULL,
  PRIMARY KEY (person_id, language),
  CONSTRAINT fk_person_bios_person FOREIGN KEY (person_id) REFERENCES people(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Role osoby v titulu: herec (`cast`, postava) nebo tvůrce (`crew`, práce).
CREATE TABLE item_credits (
  media_item_id BINARY(16) NOT NULL,
  person_id BINARY(16) NOT NULL,
  kind ENUM('cast', 'crew') NOT NULL,
  -- práce tvůrce (`Director`, `Screenplay`…), u herce prázdné
  job VARCHAR(64) NOT NULL DEFAULT '',
  character_name VARCHAR(255) NULL,
  sort_order SMALLINT UNSIGNED NOT NULL DEFAULT 0,
  PRIMARY KEY (media_item_id, person_id, kind, job),
  INDEX idx_item_credits_person (person_id),
  CONSTRAINT fk_item_credits_item FOREIGN KEY (media_item_id) REFERENCES media_items(id) ON DELETE CASCADE,
  CONSTRAINT fk_item_credits_person FOREIGN KEY (person_id) REFERENCES people(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
