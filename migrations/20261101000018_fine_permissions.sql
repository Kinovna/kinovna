-- Jemnější oprávnění: hrubá oprávnění rolí se rozdělí tak, aby role uměla totéž co dosud,
-- a všechny role kromě administrátora dostanou nová oprávnění běžného uživatele (převod zvuku,
-- seznamy, párování zařízení, vlastní heslo) – dosud je měl každý.
UPDATE roles SET permissions = REPLACE(permissions, '"library.manage"',
  '"library.add", "library.edit", "library.delete", "library.pending"');
UPDATE roles SET permissions = REPLACE(permissions, '"subtitles.manage"',
  '"subtitles.download", "subtitles.upload", "audio.generate"');
UPDATE roles SET permissions = REPLACE(permissions, '"tasks.manage"', '"tasks.run", "tasks.schedule"');
UPDATE roles SET permissions = REPLACE(permissions, '"plugins.manage"',
  '"plugins.install", "plugins.configure"');
UPDATE roles SET permissions = REPLACE(permissions, '"users.manage"',
  '"users.manage", "roles.manage", "devices.manage"');
UPDATE roles SET permissions = REPLACE(permissions, '"system.view"', '"system.info", "system.logs"');

UPDATE roles SET permissions = CONCAT(
  '["playback.transcode", "lists.create", "devices.pair", "profile.password"',
  IF(JSON_LENGTH(permissions) > 0, ', ', ''),
  SUBSTRING(TRIM(permissions), 2))
WHERE `key` <> 'admin';
