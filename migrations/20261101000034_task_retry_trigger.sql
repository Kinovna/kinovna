-- Opakování úlohy po chybě (spadlý plugin, nedostupná služba).
ALTER TABLE task_runs MODIFY trigger_kind ENUM('schedule', 'manual', 'retry') NOT NULL;
