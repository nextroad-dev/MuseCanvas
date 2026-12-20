-- Forward migration (v10):
-- 1. Persistent icon identifier on projects (default 'folder').
-- 2. Local SQLite cache for third-party model capability catalog (e.g. models.dev).
--    Contains only public model metadata (zero credentials/user data).

ALTER TABLE projects ADD COLUMN icon TEXT NOT NULL DEFAULT 'folder';

CREATE TABLE model_capability_catalog (
  catalog_source    TEXT NOT NULL,
  provider_key      TEXT NOT NULL,
  model_id          TEXT NOT NULL,
  normalized_id     TEXT NOT NULL,
  display_name      TEXT,
  tool_call         INTEGER,
  vision            INTEGER,
  reasoning         INTEGER,
  temperature       INTEGER,
  context_tokens    INTEGER,
  max_input_tokens  INTEGER,
  max_output_tokens INTEGER,
  fetched_at        INTEGER NOT NULL,
  PRIMARY KEY (catalog_source, provider_key, model_id)
);

CREATE INDEX idx_model_capability_catalog_norm
  ON model_capability_catalog(catalog_source, normalized_id);
