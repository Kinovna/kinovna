-- Složky kořene, které sken a hlídání změn vynechají (relativní cesty, např. ["Temp"]).
ALTER TABLE storage_roots ADD COLUMN excluded_paths JSON NOT NULL DEFAULT ('[]');
