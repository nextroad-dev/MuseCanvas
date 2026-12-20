-- requires-foreign-keys-off
-- Expand source_snapshots.snippet_basis CHECK constraint to allow 'webPageBody'
-- for bounded static webpage reads via web.fetch.

CREATE TABLE source_snapshots_new (
  id                         TEXT PRIMARY KEY,
  kind                       TEXT NOT NULL CHECK (kind IN ('web', 'manual', 'attachmentPage', 'tableRow')),
  origin_key                 TEXT,
  title                      TEXT NOT NULL,
  safe_url                   TEXT,
  canonical_url              TEXT,
  domain                     TEXT,
  retrieved_at               INTEGER NOT NULL,
  published_at               TEXT,
  provider_id                TEXT,
  provider_display_name      TEXT,
  provider_kind              TEXT,
  batch_id                   TEXT REFERENCES search_batches(id) ON DELETE SET NULL,
  run_id                     TEXT REFERENCES research_runs(id) ON DELETE SET NULL,
  query_text                 TEXT,
  snippet                    TEXT NOT NULL DEFAULT '',
  snippet_basis              TEXT NOT NULL CHECK (snippet_basis IN ('searchSnippet', 'webPageBody', 'linkLeadOnly', 'attachmentExcerpt', 'tableRow', 'manualEntry')),
  supports_facts             INTEGER NOT NULL DEFAULT 1 CHECK (supports_facts IN (0, 1)),
  asset_id                   TEXT REFERENCES assets(id) ON DELETE SET NULL,
  asset_sha256               TEXT,
  asset_name                 TEXT,
  locator_json               TEXT,
  warnings_json              TEXT NOT NULL DEFAULT '[]',
  duplicate_of_source_id     TEXT,
  republication_of_source_id TEXT,
  created_at                 INTEGER NOT NULL
);

INSERT INTO source_snapshots_new (
  id,
  kind,
  origin_key,
  title,
  safe_url,
  canonical_url,
  domain,
  retrieved_at,
  published_at,
  provider_id,
  provider_display_name,
  provider_kind,
  batch_id,
  run_id,
  query_text,
  snippet,
  snippet_basis,
  supports_facts,
  asset_id,
  asset_sha256,
  asset_name,
  locator_json,
  warnings_json,
  duplicate_of_source_id,
  republication_of_source_id,
  created_at
)
SELECT
  id,
  kind,
  origin_key,
  title,
  safe_url,
  canonical_url,
  domain,
  retrieved_at,
  published_at,
  provider_id,
  provider_display_name,
  provider_kind,
  batch_id,
  run_id,
  query_text,
  snippet,
  snippet_basis,
  supports_facts,
  asset_id,
  asset_sha256,
  asset_name,
  locator_json,
  warnings_json,
  duplicate_of_source_id,
  republication_of_source_id,
  created_at
FROM source_snapshots;

DROP TABLE source_snapshots;
ALTER TABLE source_snapshots_new RENAME TO source_snapshots;

CREATE INDEX source_snapshots_canonical
  ON source_snapshots(canonical_url)
  WHERE canonical_url IS NOT NULL;
CREATE INDEX source_snapshots_asset
  ON source_snapshots(asset_id)
  WHERE asset_id IS NOT NULL;
CREATE INDEX source_snapshots_run
  ON source_snapshots(run_id)
  WHERE run_id IS NOT NULL;
