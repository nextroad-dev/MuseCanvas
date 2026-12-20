-- Forward migration (v9): Complete creation workflow (Projects, Assets, Research/Citations,
-- Artifact proposals & provenance, Capability evidence, Search index metadata).
-- Never modifies migrations 0001-0008. Never stores secrets, tokens, raw probes, or credential hashes.

-- ---------------------------------------------------------------- D: Projects
CREATE TABLE projects (
  id                              TEXT PRIMARY KEY,
  name                            TEXT NOT NULL,
  description                     TEXT NOT NULL DEFAULT '',
  archived                        INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
  current_instruction_revision_id TEXT,
  created_at                      INTEGER NOT NULL,
  updated_at                      INTEGER NOT NULL
);
CREATE INDEX projects_archived_updated ON projects(archived, updated_at DESC);

CREATE TABLE project_instruction_revisions (
  id         TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  revision   INTEGER NOT NULL CHECK (revision >= 1),
  content    TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  UNIQUE (project_id, revision)
);
CREATE INDEX project_instruction_revisions_project ON project_instruction_revisions(project_id, revision DESC);

-- Independent conversations remain NULL. Removing a project unassigns (SET NULL)
-- and MUST NEVER cascade delete conversations or artifacts.
ALTER TABLE conversations ADD COLUMN project_id TEXT REFERENCES projects(id) ON DELETE SET NULL;
ALTER TABLE messages ADD COLUMN project_instruction_revision_id TEXT;
ALTER TABLE messages ADD COLUMN project_instruction_revision INTEGER;
CREATE INDEX conversations_project ON conversations(project_id, updated_at DESC);

-- ---------------------------------------------------------------- B: Assets
CREATE TABLE assets (
  id            TEXT PRIMARY KEY,
  sha256        TEXT NOT NULL UNIQUE,
  original_name TEXT NOT NULL,
  kind          TEXT NOT NULL CHECK (kind IN ('image', 'text', 'markdown', 'csv', 'pdf', 'xlsx', 'docx', 'other')),
  mime          TEXT NOT NULL,
  size_bytes    INTEGER NOT NULL CHECK (size_bytes >= 0),
  relative_path TEXT NOT NULL,
  parse_status  TEXT NOT NULL CHECK (parse_status IN ('pending', 'parsed', 'partial', 'unsupported', 'failed', 'cancelled')),
  parse_error   TEXT,
  meta_json     TEXT,
  ref_count     INTEGER NOT NULL DEFAULT 0 CHECK (ref_count >= 0),
  confirmed     INTEGER NOT NULL DEFAULT 0 CHECK (confirmed IN (0, 1)),
  created_at    INTEGER NOT NULL,
  updated_at    INTEGER NOT NULL
);
CREATE INDEX assets_kind_created ON assets(kind, created_at DESC);

CREATE TABLE message_assets (
  id                TEXT PRIMARY KEY,
  message_id        TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  asset_id          TEXT NOT NULL REFERENCES assets(id) ON DELETE RESTRICT,
  local_label       TEXT,
  slice_json        TEXT,
  selected_for_send INTEGER NOT NULL DEFAULT 1 CHECK (selected_for_send IN (0, 1)),
  created_at        INTEGER NOT NULL
);
CREATE INDEX message_assets_message ON message_assets(message_id);
CREATE INDEX message_assets_asset ON message_assets(asset_id);

CREATE TABLE project_assets (
  project_id           TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  asset_id             TEXT NOT NULL REFERENCES assets(id) ON DELETE RESTRICT,
  display_name         TEXT,
  selected_slice_json  TEXT,
  selected_for_context INTEGER NOT NULL DEFAULT 0 CHECK (selected_for_context IN (0, 1)),
  added_at             INTEGER NOT NULL,
  PRIMARY KEY (project_id, asset_id)
);
CREATE INDEX project_assets_asset ON project_assets(asset_id);

-- ---------------------------------------------------------------- E: Research & Citations
-- Provider columns are intentionally NOT foreign keys so deleting a search provider
-- never deletes historical research runs, batches, or evidence snapshots.
CREATE TABLE research_runs (
  id                        TEXT PRIMARY KEY,
  conversation_id           TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  request_id                TEXT,
  goal                      TEXT NOT NULL DEFAULT '',
  subquestions_json         TEXT NOT NULL DEFAULT '[]',
  expected_output           TEXT,
  mode                      TEXT NOT NULL CHECK (mode IN ('manual', 'model', 'research')),
  allowed_provider_id       TEXT,
  allowed_provider_name     TEXT,
  allowed_provider_kind     TEXT,
  allowed_provider_revision INTEGER,
  stage                     TEXT NOT NULL CHECK (stage IN ('draft', 'awaitingConfirm', 'searching', 'synthesizing', 'generating', 'completed', 'rejected', 'cancelled', 'partial', 'failed')),
  budget_limit              INTEGER NOT NULL DEFAULT 2 CHECK (budget_limit >= 0 AND budget_limit <= 6),
  budget_used               INTEGER NOT NULL DEFAULT 0 CHECK (budget_used >= 0),
  turn_cap                  INTEGER NOT NULL DEFAULT 2 CHECK (turn_cap >= 1 AND turn_cap <= 2),
  current_turn              INTEGER NOT NULL DEFAULT 0 CHECK (current_turn >= 0),
  reconfirm_required        INTEGER NOT NULL DEFAULT 0 CHECK (reconfirm_required IN (0, 1)),
  error_kind                TEXT,
  error_message             TEXT,
  created_at                INTEGER NOT NULL,
  updated_at                INTEGER NOT NULL
);
CREATE INDEX research_runs_conversation ON research_runs(conversation_id, created_at DESC);

CREATE TABLE search_batches (
  id                    TEXT PRIMARY KEY,
  run_id                TEXT NOT NULL REFERENCES research_runs(id) ON DELETE CASCADE,
  seq                   INTEGER NOT NULL CHECK (seq >= 1),
  turn_index            INTEGER NOT NULL DEFAULT 1 CHECK (turn_index >= 1),
  call_id               TEXT,
  query_hash            TEXT NOT NULL,
  query_text            TEXT NOT NULL DEFAULT '',
  filters_json          TEXT NOT NULL DEFAULT '{}',
  provider_id           TEXT,
  provider_name         TEXT,
  provider_kind         TEXT,
  provider_revision     INTEGER,
  status                TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'running', 'completed', 'reused', 'rejected', 'cancelled', 'failed', 'timeout')),
  counted_toward_budget INTEGER NOT NULL DEFAULT 0 CHECK (counted_toward_budget IN (0, 1)),
  reused_from_batch_id  TEXT,
  duration_ms           INTEGER NOT NULL DEFAULT 0 CHECK (duration_ms >= 0),
  error_kind            TEXT,
  error_message         TEXT,
  result_count          INTEGER NOT NULL DEFAULT 0 CHECK (result_count >= 0),
  created_at            INTEGER NOT NULL,
  completed_at          INTEGER,
  UNIQUE (run_id, seq)
);
CREATE UNIQUE INDEX search_batches_run_call
  ON search_batches(run_id, call_id)
  WHERE call_id IS NOT NULL;

CREATE TABLE source_snapshots (
  id                        TEXT PRIMARY KEY,
  kind                      TEXT NOT NULL CHECK (kind IN ('web', 'manual', 'attachmentPage', 'tableRow')),
  origin_key                TEXT,
  title                     TEXT NOT NULL,
  safe_url                  TEXT,
  canonical_url             TEXT,
  domain                    TEXT,
  retrieved_at              INTEGER NOT NULL,
  published_at              TEXT,
  provider_id               TEXT,
  provider_display_name     TEXT,
  provider_kind             TEXT,
  batch_id                  TEXT REFERENCES search_batches(id) ON DELETE SET NULL,
  run_id                    TEXT REFERENCES research_runs(id) ON DELETE SET NULL,
  query_text                TEXT,
  snippet                   TEXT NOT NULL DEFAULT '',
  snippet_basis             TEXT NOT NULL CHECK (snippet_basis IN ('searchSnippet', 'linkLeadOnly', 'attachmentExcerpt', 'tableRow', 'manualEntry')),
  supports_facts            INTEGER NOT NULL DEFAULT 1 CHECK (supports_facts IN (0, 1)),
  asset_id                  TEXT REFERENCES assets(id) ON DELETE SET NULL,
  asset_sha256              TEXT,
  asset_name                TEXT,
  locator_json              TEXT,
  warnings_json             TEXT NOT NULL DEFAULT '[]',
  duplicate_of_source_id    TEXT,
  republication_of_source_id TEXT,
  created_at                INTEGER NOT NULL
);
CREATE INDEX source_snapshots_canonical
  ON source_snapshots(canonical_url)
  WHERE canonical_url IS NOT NULL;
CREATE INDEX source_snapshots_asset
  ON source_snapshots(asset_id)
  WHERE asset_id IS NOT NULL;
CREATE INDEX source_snapshots_run
  ON source_snapshots(run_id)
  WHERE run_id IS NOT NULL;

CREATE TABLE message_sources (
  id          TEXT PRIMARY KEY,
  message_id  TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  source_id   TEXT NOT NULL REFERENCES source_snapshots(id) ON DELETE RESTRICT,
  local_label TEXT NOT NULL,
  label_group TEXT NOT NULL CHECK (label_group IN ('manual', 'autoBatch', 'attachment')),
  position    INTEGER,
  anchor_json TEXT,
  created_at  INTEGER NOT NULL,
  UNIQUE (message_id, local_label)
);
CREATE INDEX message_sources_source ON message_sources(source_id);

CREATE TABLE artifact_version_sources (
  id                  TEXT PRIMARY KEY,
  artifact_id         TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  version_id          TEXT NOT NULL REFERENCES artifact_versions(id) ON DELETE CASCADE,
  source_id           TEXT NOT NULL REFERENCES source_snapshots(id) ON DELETE RESTRICT,
  local_label         TEXT NOT NULL,
  label_group         TEXT NOT NULL CHECK (label_group IN ('manual', 'autoBatch', 'attachment')),
  position            INTEGER,
  anchor_json         TEXT,
  verification_status TEXT NOT NULL DEFAULT 'verified' CHECK (verification_status IN ('verified', 'unverified', 'assetMissing', 'linkLeadOnly')),
  created_at          INTEGER NOT NULL,
  UNIQUE (version_id, local_label)
);
CREATE INDEX artifact_version_sources_source ON artifact_version_sources(source_id);
CREATE INDEX artifact_version_sources_artifact ON artifact_version_sources(artifact_id, version_id);

-- ---------------------------------------------------------------- A: Artifact provenance & edit proposals
-- Copy provenance is nullable without cascading FKs so copies stay independent.
ALTER TABLE artifact_versions ADD COLUMN copied_from_artifact_id TEXT;
ALTER TABLE artifact_versions ADD COLUMN copied_from_version_id TEXT;
ALTER TABLE artifact_versions ADD COLUMN copied_from_conversation_id TEXT;
ALTER TABLE artifact_versions ADD COLUMN edit_target_json TEXT;

CREATE TABLE artifact_edit_proposals (
  id                TEXT PRIMARY KEY,
  conversation_id   TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  artifact_id       TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  base_version_id   TEXT NOT NULL REFERENCES artifact_versions(id) ON DELETE CASCADE,
  target_json       TEXT NOT NULL,
  original_hash     TEXT NOT NULL,
  original_fragment TEXT NOT NULL,
  proposed_fragment TEXT NOT NULL,
  proposed_title    TEXT,
  change_summary    TEXT NOT NULL DEFAULT '',
  request_id        TEXT,
  call_id           TEXT,
  status            TEXT NOT NULL CHECK (status IN ('pending', 'applied', 'rejected', 'stale', 'cancelled')),
  result_version_id TEXT REFERENCES artifact_versions(id) ON DELETE SET NULL,
  created_at        INTEGER NOT NULL,
  resolved_at       INTEGER
);
CREATE INDEX artifact_edit_proposals_artifact ON artifact_edit_proposals(artifact_id, created_at DESC);
CREATE INDEX artifact_edit_proposals_conversation ON artifact_edit_proposals(conversation_id, status);

-- ---------------------------------------------------------------- F: Capability verification evidence
-- Stores minimal non-sensitive probe facts (max 7 days TTL enforced by app).
-- Never stores tokens, raw probe payloads, authorization decisions, or credential hashes.
CREATE TABLE model_capability_evidence (
  provider_id     TEXT NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
  account_scope   TEXT NOT NULL CHECK (length(trim(account_scope)) > 0),
  endpoint        TEXT NOT NULL,
  protocol        TEXT NOT NULL,
  auth_mode       TEXT NOT NULL CHECK (auth_mode IN ('api-key', 'codex-oauth')),
  remote_model_id TEXT NOT NULL,
  capability      TEXT NOT NULL CHECK (capability IN ('toolCalling', 'vision')),
  state           TEXT NOT NULL CHECK (state IN ('supported', 'unsupported')),
  rule_version    TEXT NOT NULL,
  verified_at     INTEGER NOT NULL,
  expires_at      INTEGER NOT NULL CHECK (expires_at > verified_at),
  PRIMARY KEY (provider_id, account_scope, endpoint, protocol, auth_mode, remote_model_id, capability)
);

-- ---------------------------------------------------------------- C: Search index metadata
-- Rebuildable FTS5 virtual tables are created lazily by `local_search` after runtime capability probe
-- so migrations stay portable even on SQLite builds without trigram.
-- Permanent tables do NOT duplicate message bodies or artifact contents.
CREATE TABLE search_index_meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE search_index_entries (
  doc_id             TEXT PRIMARY KEY,
  entity_kind        TEXT NOT NULL CHECK (entity_kind IN ('message', 'artifact')),
  entity_id          TEXT NOT NULL,
  conversation_id    TEXT NOT NULL,
  project_id         TEXT,
  version_id         TEXT,
  version_number     INTEGER,
  is_current_version INTEGER NOT NULL DEFAULT 1 CHECK (is_current_version IN (0, 1)),
  artifact_type      TEXT,
  title              TEXT NOT NULL DEFAULT '',
  created_at         INTEGER NOT NULL,
  updated_at         INTEGER NOT NULL
);
CREATE INDEX search_index_entries_kind_current ON search_index_entries(entity_kind, is_current_version, updated_at DESC);
CREATE INDEX search_index_entries_project ON search_index_entries(project_id, updated_at DESC);
CREATE INDEX search_index_entries_conversation ON search_index_entries(conversation_id, updated_at DESC);
