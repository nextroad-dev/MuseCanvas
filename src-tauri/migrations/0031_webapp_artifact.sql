-- requires-foreign-keys-off
-- Web application artifacts contain a typed immutable file manifest in the existing
-- version history. File bytes live in the content-addressed artifact blob store.
CREATE TABLE artifacts_v31 (
  id                 TEXT PRIMARY KEY,
  conversation_id    TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  type               TEXT NOT NULL CHECK (
    type IN ('markdown', 'code', 'html', 'svg', 'chart', 'composition', 'image', 'sheet', 'slides', 'webapp')
    OR type LIKE 'custom:%'
  ),
  title              TEXT NOT NULL,
  current_version_id TEXT,
  created_at         INTEGER NOT NULL,
  updated_at         INTEGER NOT NULL
);

INSERT INTO artifacts_v31 (id, conversation_id, type, title, current_version_id, created_at, updated_at)
SELECT id, conversation_id, type, title, current_version_id, created_at, updated_at FROM artifacts;
DROP TABLE artifacts;
ALTER TABLE artifacts_v31 RENAME TO artifacts;
CREATE INDEX artifacts_conversation ON artifacts(conversation_id);
