-- Forward migration (v18): Conversation task progress checklist.
-- Tracks lightweight multi-step task plans per conversation, strictly separate from
-- staged `research_runs`. Deleting a conversation cascades cleanly to tasks and steps.

CREATE TABLE conversation_tasks (
  id                   TEXT PRIMARY KEY,
  conversation_id      TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  title                TEXT NOT NULL,
  status               TEXT NOT NULL CHECK (status IN ('pending', 'running', 'completed', 'failed', 'cancelled', 'interrupted')),
  request_id           TEXT,
  assistant_message_id TEXT REFERENCES messages(id) ON DELETE SET NULL,
  created_at           INTEGER NOT NULL,
  updated_at           INTEGER NOT NULL
);

CREATE INDEX conversation_tasks_conversation_updated
  ON conversation_tasks(conversation_id, updated_at DESC);

CREATE TABLE conversation_task_steps (
  id                    TEXT PRIMARY KEY,
  task_id               TEXT NOT NULL REFERENCES conversation_tasks(id) ON DELETE CASCADE,
  seq                   INTEGER NOT NULL CHECK (seq >= 1),
  title                 TEXT NOT NULL,
  status                TEXT NOT NULL CHECK (status IN ('pending', 'running', 'completed', 'failed', 'cancelled', 'interrupted')),
  detail                TEXT,
  tool_call_id          TEXT,
  side_effect_committed INTEGER NOT NULL DEFAULT 0 CHECK (side_effect_committed IN (0, 1)),
  updated_at            INTEGER NOT NULL,
  UNIQUE (task_id, seq)
);

CREATE INDEX conversation_task_steps_task_seq
  ON conversation_task_steps(task_id, seq ASC);
