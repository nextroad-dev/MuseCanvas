-- Persist the user-selected targeted-edit context on the user message so a
-- retry (`chat_retry`) can re-apply the same edit target note and runtime
-- injection after the previous reply failed or was cancelled. Nullable: rows
-- without targeted edit keep NULL.

ALTER TABLE messages ADD COLUMN edit_target_json TEXT;