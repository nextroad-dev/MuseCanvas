-- 0028: Agent routing, parallel compare budgets, task step checkpoints/revisions,
-- evidence claim checks, and source refresh diff/rebind records (D01-D05).

CREATE TABLE IF NOT EXISTS task_routing_rules (
  task_kind TEXT PRIMARY KEY,
  primary_id TEXT,
  allowed_fallbacks_json TEXT NOT NULL DEFAULT '[]',
  consent INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS parallel_compare_runs (
  id TEXT PRIMARY KEY,
  conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  run_ids_json TEXT NOT NULL,
  budget_tokens INTEGER NOT NULL,
  reserved_tokens INTEGER NOT NULL DEFAULT 0,
  used_tokens INTEGER NOT NULL DEFAULT 0,
  synthesis_id TEXT,
  status TEXT NOT NULL DEFAULT 'running',
  branches_json TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_parallel_compare_conv ON parallel_compare_runs(conversation_id, created_at DESC);

ALTER TABLE conversation_task_steps ADD COLUMN revision INTEGER NOT NULL DEFAULT 1;
ALTER TABLE conversation_task_steps ADD COLUMN checkpoint TEXT;
ALTER TABLE conversation_task_steps ADD COLUMN attempt INTEGER NOT NULL DEFAULT 0;
ALTER TABLE conversation_task_steps ADD COLUMN output_version_id TEXT;

CREATE TABLE IF NOT EXISTS evidence_claim_checks (
  claim_id TEXT PRIMARY KEY,
  conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  snapshot_id TEXT,
  range_json TEXT,
  fetched_at INTEGER,
  published_at TEXT,
  verdict TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_evidence_claims_conv ON evidence_claim_checks(conversation_id, created_at DESC);

CREATE TABLE IF NOT EXISTS source_refresh_records (
  id TEXT PRIMARY KEY,
  binding_id TEXT NOT NULL,
  old_snapshot_id TEXT NOT NULL,
  new_snapshot_id TEXT,
  old_hash TEXT NOT NULL,
  new_hash TEXT NOT NULL,
  diff_json TEXT NOT NULL DEFAULT '[]',
  changed INTEGER NOT NULL DEFAULT 0,
  confirmed INTEGER NOT NULL DEFAULT 0,
  offline_fallback INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_source_refresh_binding ON source_refresh_records(binding_id, created_at DESC);
