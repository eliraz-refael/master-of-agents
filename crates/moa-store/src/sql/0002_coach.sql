ALTER TABLE tasks ADD COLUMN parent_id INTEGER REFERENCES tasks(id) ON DELETE CASCADE;
ALTER TABLE tasks ADD COLUMN moved_at INTEGER NOT NULL DEFAULT 0;
UPDATE tasks SET moved_at = updated_at;
ALTER TABLE tasks ADD COLUMN look_at TEXT;
ALTER TABLE projects ADD COLUMN look_at TEXT;
ALTER TABLE projects ADD COLUMN hint TEXT;
CREATE TABLE task_history (id INTEGER PRIMARY KEY,
  task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE, at INTEGER NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('shown', 'carded', 'not_now', 'ignored', 'chose', 'skipped',
    'broke_down', 'handed', 'pruned')),
  detail TEXT) STRICT;
CREATE INDEX task_history_task ON task_history(task_id, at);
CREATE TABLE task_blocks (task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  blocks_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  PRIMARY KEY (task_id, blocks_id)) STRICT;
