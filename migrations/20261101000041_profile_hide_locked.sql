-- Restricted profile: titles locked by the parental lock are left out of the library, Home, search
-- and lists instead of being shown with a lock (a title unlocked with the PIN is visible). On by default.
ALTER TABLE users ADD COLUMN hide_locked BOOL NOT NULL DEFAULT TRUE AFTER blocked_genres;
