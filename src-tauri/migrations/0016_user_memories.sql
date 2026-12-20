-- User-confirmed local memories and pending memory proposals.
-- Neither table stores credentials or secrets; runtime filters enforce this as well.

CREATE TABLE user_memories (
    id TEXT PRIMARY KEY,
    category TEXT NOT NULL CHECK (category IN ('name', 'language', 'style', 'preference')),
    content TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    send_to_model INTEGER NOT NULL DEFAULT 1 CHECK (send_to_model IN (0, 1)),
    source_conversation_id TEXT REFERENCES conversations(id) ON DELETE SET NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX idx_user_memories_injectable
    ON user_memories (enabled, send_to_model, category);

CREATE TABLE memory_proposals (
    id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    message_id TEXT REFERENCES messages(id) ON DELETE SET NULL,
    category TEXT NOT NULL CHECK (category IN ('name', 'language', 'style', 'preference')),
    proposed_content TEXT NOT NULL,
    existing_memory_id TEXT REFERENCES user_memories(id) ON DELETE SET NULL,
    existing_content TEXT,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'confirmed', 'rejected')),
    created_at INTEGER NOT NULL,
    resolved_at INTEGER
);

CREATE INDEX idx_memory_proposals_conversation
    ON memory_proposals (conversation_id, status, created_at DESC);
