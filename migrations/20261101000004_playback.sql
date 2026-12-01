-- Direct play (zadání serveru 5.11): zdroj bez podpory Range se doručuje jen přes HLS.
ALTER TABLE media_files
  ADD COLUMN supports_range BOOL NOT NULL DEFAULT TRUE AFTER delivery_mode;
