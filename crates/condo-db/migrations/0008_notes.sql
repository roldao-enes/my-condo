-- The administrator's post-its and backlog. A note is a free-form post-it; a task is a post-it
-- that can be ticked off. Both live in one table so a note can become a task and back.
-- They belong to the condominium, not to a year.

CREATE TABLE notes (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  kind        TEXT NOT NULL CHECK (kind IN ('note', 'task')),
  title       TEXT NOT NULL CHECK (length(title) BETWEEN 1 AND 160),
  body        TEXT CHECK (body IS NULL OR length(body) <= 2000),
  -- Which of the theme's soft colours the post-it is drawn in.
  color       TEXT NOT NULL DEFAULT 'sand' CHECK (color IN ('sand', 'green', 'blue', 'rose')),
  status      TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'done')),
  pinned      INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
  created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  -- When the task was ticked off; set exactly while it is done. Only tasks can be done.
  done_at     TEXT,
  CHECK ((status = 'done') = (done_at IS NOT NULL)),
  CHECK (kind = 'task' OR status = 'open')
);
CREATE INDEX notes_by_status ON notes (kind, status);
