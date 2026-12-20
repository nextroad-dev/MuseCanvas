-- Forward migration (v8):
-- 1. Account/endpoint/protocol/auth-mode isolated cache for remote model capability metadata.
--    No secrets are stored here. Sessions without a stable account_id stay in-memory only.
-- 2. Per-provider remote model sync status (distinguishes preset vs refreshed, tracks stale/errors).
-- 3. Multi-provider web search configurations (Tavily / Exa / Brave). API keys remain in CredentialStore.
-- 4. Structured search sources column on `messages` so user bubbles stay free of excerpt markers.

CREATE TABLE model_capability_cache (
  provider_id       TEXT NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
  endpoint          TEXT NOT NULL,
  protocol          TEXT NOT NULL,
  auth_mode         TEXT NOT NULL,
  account_id        TEXT NOT NULL DEFAULT '',
  remote_model_id   TEXT NOT NULL,
  display_name      TEXT,
  context_tokens    INTEGER,
  max_input_tokens  INTEGER,
  max_output_tokens INTEGER,
  reasoning_levels  TEXT NOT NULL DEFAULT '[]',
  is_chat_model     INTEGER,
  source            TEXT NOT NULL,
  rule_version      TEXT NOT NULL,
  fetched_at        INTEGER NOT NULL,
  PRIMARY KEY (provider_id, endpoint, protocol, auth_mode, account_id, remote_model_id)
);

CREATE TABLE model_sync_state (
  provider_id     TEXT NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
  endpoint        TEXT NOT NULL,
  protocol        TEXT NOT NULL,
  auth_mode       TEXT NOT NULL,
  account_id      TEXT NOT NULL DEFAULT '',
  last_synced_at  INTEGER,
  last_attempt_at INTEGER,
  source          TEXT NOT NULL CHECK (source IN ('preset', 'remote', 'unknown')),
  last_error      TEXT,
  PRIMARY KEY (provider_id, endpoint, protocol, auth_mode, account_id)
);

CREATE TABLE search_providers (
  id               TEXT PRIMARY KEY,
  kind             TEXT NOT NULL CHECK (kind IN ('tavily', 'exa', 'brave')),
  name             TEXT NOT NULL,
  revision         INTEGER NOT NULL DEFAULT 1,
  credential_ref   TEXT NOT NULL,
  last_test_at     INTEGER,
  last_test_status TEXT CHECK (last_test_status IS NULL OR last_test_status IN ('ok', 'authFailed', 'rateLimited', 'error')),
  last_test_error  TEXT,
  created_at       INTEGER NOT NULL,
  updated_at       INTEGER NOT NULL
);

ALTER TABLE messages ADD COLUMN sources TEXT;
