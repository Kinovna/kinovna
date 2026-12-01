-- Historie běhů naplánovaných úloh (stránka „Naplánované úlohy“).
CREATE TABLE task_runs (
  id BINARY(16) PRIMARY KEY,
  task_id VARCHAR(64) NOT NULL,
  trigger_kind ENUM('schedule','manual') NOT NULL,
  status ENUM('running','completed','failed') NOT NULL,
  message TEXT NULL,
  -- počty pro přeložený text výsledku v UI
  result JSON NULL,
  started_at DATETIME(6) NOT NULL,
  finished_at DATETIME(6) NULL,
  INDEX idx_task_runs_task_started (task_id, started_at)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
