-- 0030: Project freeform boards, artifact dependency graph, parameterized workflows,
-- storage cleanup previews, declarative custom artifact types, and opt-in E2E encrypted sync (F01-F08).

CREATE TABLE IF NOT EXISTS project_boards (
  project_id     TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
  nodes_json     TEXT NOT NULL DEFAULT '[]',
  edges_json     TEXT NOT NULL DEFAULT '[]',
  transform_json TEXT NOT NULL DEFAULT '{"x":0,"y":0,"scale":1}',
  updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS artifact_dependencies (
  id                 TEXT PRIMARY KEY,
  source_artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  target_artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  pinned_version_id  TEXT,
  stale              INTEGER NOT NULL DEFAULT 0,
  created_at         INTEGER NOT NULL,
  UNIQUE(source_artifact_id, target_artifact_id)
);
CREATE INDEX IF NOT EXISTS idx_art_dep_source ON artifact_dependencies(source_artifact_id);
CREATE INDEX IF NOT EXISTS idx_art_dep_target ON artifact_dependencies(target_artifact_id);

CREATE TABLE IF NOT EXISTS project_workflows (
  id          TEXT PRIMARY KEY,
  project_id  TEXT REFERENCES projects(id) ON DELETE CASCADE,
  name        TEXT NOT NULL,
  steps_json  TEXT NOT NULL DEFAULT '[]',
  params_json TEXT NOT NULL DEFAULT '[]',
  created_at  INTEGER NOT NULL,
  updated_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS workflow_runs (
  run_id                  TEXT PRIMARY KEY,
  workflow_id             TEXT NOT NULL REFERENCES project_workflows(id) ON DELETE CASCADE,
  input_refs_json         TEXT NOT NULL DEFAULT '[]',
  param_values_json       TEXT NOT NULL DEFAULT '{}',
  status                  TEXT NOT NULL DEFAULT 'running',
  completed_step_ids_json TEXT NOT NULL DEFAULT '[]',
  checkpoint              TEXT,
  outputs_json            TEXT NOT NULL DEFAULT '{}',
  created_at              INTEGER NOT NULL,
  updated_at              INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS storage_cleanup_previews (
  preview_id              TEXT PRIMARY KEY,
  quarantined_hashes_json TEXT NOT NULL DEFAULT '[]',
  reclaimable_bytes       INTEGER NOT NULL DEFAULT 0,
  committed               INTEGER NOT NULL DEFAULT 0,
  created_at              INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS custom_artifact_types (
  type_key          TEXT PRIMARY KEY,
  schema_version    INTEGER NOT NULL DEFAULT 1,
  renderer_json     TEXT NOT NULL,
  export_modes_json TEXT NOT NULL DEFAULT '["raw"]',
  active            INTEGER NOT NULL DEFAULT 1,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sync_projects (
  project_id             TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
  enabled                INTEGER NOT NULL DEFAULT 0,
  selected_versions_json TEXT NOT NULL DEFAULT '[]',
  include_assets         INTEGER NOT NULL DEFAULT 1,
  include_board          INTEGER NOT NULL DEFAULT 1,
  updated_at             INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sync_cursors (
  endpoint   TEXT PRIMARY KEY,
  cursor     TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sync_tombstones (
  id               TEXT PRIMARY KEY,
  project_id       TEXT NOT NULL,
  object_id        TEXT NOT NULL,
  deleted_at       INTEGER NOT NULL,
  remote_confirmed INTEGER NOT NULL DEFAULT 0,
  receipt_id       TEXT
);
CREATE INDEX IF NOT EXISTS idx_sync_tombstones_project ON sync_tombstones(project_id, deleted_at DESC);
