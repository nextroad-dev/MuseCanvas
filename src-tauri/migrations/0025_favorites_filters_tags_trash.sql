-- Forward migration (v25):
-- A09 message favorites & smart filters, A10 conversation tags & idempotent batch requests,
-- A11 conversation soft-delete trash distinct from archive.

ALTER TABLE messages ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0 CHECK (favorite IN (0, 1));
CREATE INDEX IF NOT EXISTS idx_messages_favorite
    ON messages(conversation_id, favorite, created_at DESC);

CREATE TABLE IF NOT EXISTS smart_filters (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    filter_ast TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS conversation_tags (
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    tag TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (conversation_id, tag)
);

CREATE TABLE IF NOT EXISTS conversation_batch_requests (
    request_id TEXT PRIMARY KEY,
    action TEXT NOT NULL,
    result_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

ALTER TABLE conversations ADD COLUMN deleted_at INTEGER;
ALTER TABLE conversations ADD COLUMN original_project_id TEXT;
CREATE INDEX IF NOT EXISTS idx_conversations_deleted
    ON conversations(deleted_at, updated_at DESC);
