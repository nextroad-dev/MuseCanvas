-- Initial schema. Secrets never live here: API keys go to Windows Credential Manager.

CREATE TABLE agents (
  id            TEXT PRIMARY KEY,
  name          TEXT NOT NULL,
  system_prompt TEXT NOT NULL DEFAULT '',
  model_id      TEXT,
  config        TEXT NOT NULL DEFAULT '{}',   -- JSON: temperature, tools, ...
  created_at    INTEGER NOT NULL,
  updated_at    INTEGER NOT NULL
);

CREATE TABLE conversations (
  id          TEXT PRIMARY KEY,
  agent_id    TEXT REFERENCES agents(id) ON DELETE SET NULL,
  title       TEXT NOT NULL,
  split_ratio REAL,                            -- remembered chat/artifact split
  created_at  INTEGER NOT NULL,
  updated_at  INTEGER NOT NULL
);

CREATE TABLE messages (
  id              TEXT PRIMARY KEY,
  conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  role            TEXT NOT NULL CHECK (role IN ('system', 'user', 'assistant', 'tool')),
  content         TEXT NOT NULL,
  tool_calls      TEXT,                        -- JSON
  usage           TEXT,                        -- JSON
  created_at      INTEGER NOT NULL
);
CREATE INDEX messages_conversation ON messages(conversation_id, created_at);

CREATE TABLE artifacts (
  id                 TEXT PRIMARY KEY,
  conversation_id    TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  type               TEXT NOT NULL CHECK (type IN ('markdown', 'code', 'html', 'svg', 'chart')),
  title              TEXT NOT NULL,
  current_version_id TEXT,
  created_at         INTEGER NOT NULL,
  updated_at         INTEGER NOT NULL
);
CREATE INDEX artifacts_conversation ON artifacts(conversation_id);

CREATE TABLE artifact_versions (
  id          TEXT PRIMARY KEY,
  artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  parent_id   TEXT REFERENCES artifact_versions(id),
  source      TEXT NOT NULL CHECK (source IN ('agent', 'user')),
  message_id  TEXT REFERENCES messages(id) ON DELETE SET NULL,
  language    TEXT,
  content     TEXT,                            -- inline when small
  file_path   TEXT,                            -- on disk when large
  sha256      TEXT,
  created_at  INTEGER NOT NULL
);
CREATE INDEX artifact_versions_artifact ON artifact_versions(artifact_id, created_at);

CREATE TABLE providers (
  id         TEXT PRIMARY KEY,
  preset_id  TEXT,                             -- built-in preset, NULL for custom
  name       TEXT NOT NULL,
  protocol   TEXT NOT NULL CHECK (protocol IN ('openai-chat', 'openai-responses', 'anthropic', 'gemini')),
  base_url   TEXT NOT NULL,
  enabled    INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL
);

CREATE TABLE models (
  id          TEXT PRIMARY KEY,
  provider_id TEXT NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
  remote_id   TEXT NOT NULL,
  name        TEXT NOT NULL,
  config      TEXT NOT NULL DEFAULT '{}',
  UNIQUE (provider_id, remote_id)
);

CREATE TABLE settings (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
