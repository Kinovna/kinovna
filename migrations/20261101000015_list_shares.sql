-- Sdílení vlastních seznamů s konkrétními uživateli: `can_edit` = smí přidávat, odebírat a
-- řadit položky (název, popis, sdílení a smazání zůstávají vlastníkovi).
CREATE TABLE list_shares (
  list_id BINARY(16) NOT NULL,
  user_id BINARY(16) NOT NULL,
  can_edit BOOL NOT NULL DEFAULT FALSE,
  created_at DATETIME(6) NOT NULL,
  PRIMARY KEY (list_id, user_id),
  INDEX idx_list_shares_user (user_id),
  CONSTRAINT fk_list_shares_list FOREIGN KEY (list_id) REFERENCES lists(id) ON DELETE CASCADE,
  CONSTRAINT fk_list_shares_user FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
