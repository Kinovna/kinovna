-- Exception from the general limit of library pages per minute (setting `api.list_pages_per_minute`):
-- NULL = the general limit, 0 = no limit at all. Set on the account, its profiles follow it.
ALTER TABLE users ADD COLUMN list_rate_limit SMALLINT UNSIGNED NULL AFTER access_until;

-- Exception from the general limit of videos playing at once (setting `playback.max_streams_per_user`):
-- NULL = the general limit, 0 = unlimited. Also set on the account and shared by its profiles.
ALTER TABLE users ADD COLUMN max_streams SMALLINT UNSIGNED NULL AFTER list_rate_limit;
