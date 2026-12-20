-- requires-foreign-keys-off
-- Artifact Workspace migration (v7):
-- 1. Expands `artifacts.type` CHECK constraint to include `composition`.
-- 2. Adds nullable `title`, `change_summary`, and `reverted_from_version_id`
--    columns to `artifact_versions`, backfilling `title` from `artifacts`.
-- 3. Rebuilds both tables atomically while preserving every ID, foreign key,
--    parent chain, file path, SHA-256 hash, idempotency column, and index.

CREATE TABLE artifacts_new (
  id                 TEXT PRIMARY KEY,
  conversation_id    TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  type               TEXT NOT NULL CHECK (type IN ('markdown', 'code', 'html', 'svg', 'chart', 'composition')),
  title              TEXT NOT NULL,
  current_version_id TEXT,
  created_at         INTEGER NOT NULL,
  updated_at         INTEGER NOT NULL
);

INSERT INTO artifacts_new (id, conversation_id, type, title, current_version_id, created_at, updated_at)
SELECT id, conversation_id, type, title, current_version_id, created_at, updated_at
FROM artifacts;

CREATE TABLE artifact_versions_new (
  id                       TEXT PRIMARY KEY,
  artifact_id              TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  parent_id                TEXT REFERENCES artifact_versions(id),
  source                   TEXT NOT NULL CHECK (source IN ('agent', 'user')),
  message_id               TEXT REFERENCES messages(id) ON DELETE SET NULL,
  language                 TEXT,
  content                  TEXT,
  file_path                TEXT,
  sha256                   TEXT,
  created_at               INTEGER NOT NULL,
  request_id               TEXT,
  tool_call_id             TEXT,
  call_hash                TEXT,
  title                    TEXT,
  change_summary           TEXT,
  reverted_from_version_id TEXT REFERENCES artifact_versions(id) ON DELETE SET NULL
);

INSERT INTO artifact_versions_new (
  id, artifact_id, parent_id, source, message_id, language, content, file_path,
  sha256, created_at, request_id, tool_call_id, call_hash, title, change_summary,
  reverted_from_version_id
)
SELECT
  v.id, v.artifact_id, v.parent_id, v.source, v.message_id, v.language, v.content, v.file_path,
  v.sha256, v.created_at, v.request_id, v.tool_call_id, v.call_hash, a.title, NULL, NULL
FROM artifact_versions v
LEFT JOIN artifacts a ON a.id = v.artifact_id;

DROP TABLE artifact_versions;
DROP TABLE artifacts;

ALTER TABLE artifacts_new RENAME TO artifacts;
ALTER TABLE artifact_versions_new RENAME TO artifact_versions;

CREATE INDEX artifacts_conversation ON artifacts(conversation_id);
CREATE INDEX artifact_versions_artifact ON artifact_versions(artifact_id, created_at);
CREATE UNIQUE INDEX artifact_versions_request_tool_call
  ON artifact_versions(request_id, tool_call_id)
  WHERE request_id IS NOT NULL AND tool_call_id IS NOT NULL;
