-- Forward migration (v22):
-- Support conversation archiving with optional archive timestamp and index for active/archived listing.

ALTER TABLE conversations ADD COLUMN archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1));
ALTER TABLE conversations ADD COLUMN archived_at INTEGER;

CREATE INDEX IF NOT EXISTS idx_conversations_archived_updated
    ON conversations(archived, updated_at DESC, id DESC);
