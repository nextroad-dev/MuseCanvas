-- requires-foreign-keys-off
-- 0029: Expand artifacts.type for Image / Sheet / Slides (and custom types),
-- plus chart_data_bindings (E04) and image_candidates (E01).

CREATE TABLE artifacts_v29 (
  id                 TEXT PRIMARY KEY,
  conversation_id    TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  type               TEXT NOT NULL CHECK (
    type IN ('markdown', 'code', 'html', 'svg', 'chart', 'composition', 'image', 'sheet', 'slides')
    OR type LIKE 'custom:%'
  ),
  title              TEXT NOT NULL,
  current_version_id TEXT,
  created_at         INTEGER NOT NULL,
  updated_at         INTEGER NOT NULL
);

INSERT INTO artifacts_v29 (id, conversation_id, type, title, current_version_id, created_at, updated_at)
SELECT id, conversation_id, type, title, current_version_id, created_at, updated_at
FROM artifacts;

DROP TABLE artifacts;
ALTER TABLE artifacts_v29 RENAME TO artifacts;
CREATE INDEX IF NOT EXISTS artifacts_conversation ON artifacts(conversation_id);

CREATE TABLE IF NOT EXISTS chart_data_bindings (
  id                  TEXT PRIMARY KEY,
  artifact_id         TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  dataset_artifact_id TEXT REFERENCES artifacts(id) ON DELETE SET NULL,
  dataset_version     TEXT NOT NULL,
  range_spec          TEXT NOT NULL,
  script_hash         TEXT NOT NULL,
  series_map_json     TEXT NOT NULL DEFAULT '{}',
  stale               INTEGER NOT NULL DEFAULT 0,
  updated_at          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_chart_bindings_artifact ON chart_data_bindings(artifact_id);
CREATE INDEX IF NOT EXISTS idx_chart_bindings_dataset ON chart_data_bindings(dataset_artifact_id);

CREATE TABLE IF NOT EXISTS image_candidates (
  id                 TEXT PRIMARY KEY,
  conversation_id    TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  prompt             TEXT NOT NULL,
  reference_ids_json TEXT NOT NULL DEFAULT '[]',
  seed               INTEGER,
  model_id           TEXT NOT NULL,
  status             TEXT NOT NULL,
  png_base64         TEXT,
  width              INTEGER,
  height             INTEGER,
  error              TEXT,
  created_at         INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_image_candidates_conv ON image_candidates(conversation_id, created_at DESC);
