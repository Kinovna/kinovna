-- User registration: invitation links created by an administrator and open registration
-- (settings `auth.registration_*`), optionally waiting for approval.

-- Account registered by itself and waiting for an administrator's approval (it is also `disabled`).
ALTER TABLE users ADD COLUMN approval_pending BOOLEAN NOT NULL DEFAULT FALSE AFTER disabled;

CREATE TABLE invites (
  id BINARY(16) PRIMARY KEY,
  -- Secret part of the link `/register?invite=<code>`.
  code VARCHAR(64) NOT NULL,
  -- Role of the new account.
  role VARCHAR(64) NOT NULL,
  -- Administrator's note (who the invitation is for).
  note VARCHAR(200) NULL,
  -- How many accounts the link creates; NULL = unlimited.
  max_uses INT NULL,
  uses INT NOT NULL DEFAULT 0,
  -- The link stops working after this moment; NULL = never.
  expires_at DATETIME(6) NULL,
  -- Access (subscription) of the new account in days; NULL = unrestricted.
  access_days INT NULL,
  created_by BINARY(16) NULL,
  created_at DATETIME(6) NOT NULL,
  UNIQUE KEY uq_invites_code (code),
  CONSTRAINT fk_invites_creator FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
