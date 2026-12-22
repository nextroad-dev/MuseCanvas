-- Forward migration (v26):
-- B01 artifact tab layouts, B02 message branching columns, B03 @-mentions,
-- B04 project brands, B05 local templates, B06 context item policies & editable summaries.

CREATE TABLE IF NOT EXISTS artifact_tab_layouts (
    conversation_id TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
    tab_ids_json TEXT NOT NULL DEFAULT '[]',
    pinned_json TEXT NOT NULL DEFAULT '[]',
    split INTEGER NOT NULL DEFAULT 0 CHECK (split IN (0, 1)),
    active_id TEXT,
    expanded INTEGER NOT NULL DEFAULT 0 CHECK (expanded IN (0, 1)),
    updated_at INTEGER NOT NULL
);

ALTER TABLE messages ADD COLUMN parent_message_id TEXT;
ALTER TABLE messages ADD COLUMN variant_id TEXT;
CREATE INDEX IF NOT EXISTS idx_messages_parent_variant
    ON messages(conversation_id, parent_message_id, variant_id);

CREATE TABLE IF NOT EXISTS message_mentions (
    id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    message_id TEXT REFERENCES messages(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    version_id TEXT,
    scope TEXT NOT NULL,
    excerpt_hash TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_message_mentions_conv
    ON message_mentions(conversation_id, message_id);

CREATE TABLE IF NOT EXISTS project_brands (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    palette_json TEXT NOT NULL DEFAULT '{}',
    font_refs_json TEXT NOT NULL DEFAULT '[]',
    asset_ids_json TEXT NOT NULL DEFAULT '[]',
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS local_templates (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    schema_version INTEGER NOT NULL DEFAULT 1,
    artifact_type TEXT NOT NULL,
    content TEXT NOT NULL,
    params_json TEXT NOT NULL DEFAULT '[]',
    defaults_json TEXT NOT NULL DEFAULT '{}',
    asset_hashes_json TEXT NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS conversation_context_items (
    id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    item_id TEXT NOT NULL,
    item_kind TEXT NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
    excluded INTEGER NOT NULL DEFAULT 0 CHECK (excluded IN (0, 1)),
    token_estimate INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    UNIQUE(conversation_id, item_id)
);

CREATE TABLE IF NOT EXISTS context_summaries (
    conversation_id TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL DEFAULT 1,
    summary_text TEXT NOT NULL DEFAULT '',
    previous_summary_text TEXT,
    updated_at INTEGER NOT NULL
);
