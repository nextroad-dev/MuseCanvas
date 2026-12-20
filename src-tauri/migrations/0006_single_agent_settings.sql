-- Single built-in Agent Runtime migration.
-- Preserves the legacy `agents` table and `conversations.agent_id` column intact for
-- recovery, while snapshotting each bound conversation's effective prompt, explicit
-- context budget, and still-existing preferred model directly onto `conversations`.
-- Legacy agent tool permissions are intentionally NOT merged or auto-granted.

ALTER TABLE conversations ADD COLUMN system_prompt_mode TEXT NOT NULL DEFAULT 'inherit';
ALTER TABLE conversations ADD COLUMN context_budget_tokens INTEGER;
ALTER TABLE conversations ADD COLUMN preferred_model_id TEXT;

-- 1. Snapshot explicit prompt overrides already present on any conversation.
UPDATE conversations
SET system_prompt_mode = 'empty'
WHERE system_prompt_override = '';

UPDATE conversations
SET system_prompt_mode = 'replace'
WHERE system_prompt_override IS NOT NULL AND system_prompt_override <> '';

-- 2. For conversations bound to a legacy agent that were still inheriting (override IS NULL),
-- snapshot that agent's non-empty system prompt directly onto the conversation as 'replace'.
UPDATE conversations
SET
  system_prompt_override = (
    SELECT a.system_prompt FROM agents a WHERE a.id = conversations.agent_id
  ),
  system_prompt_mode = 'replace'
WHERE agent_id IS NOT NULL
  AND system_prompt_override IS NULL
  AND EXISTS (
    SELECT 1 FROM agents a
    WHERE a.id = conversations.agent_id
      AND trim(coalesce(a.system_prompt, '')) <> ''
  );

-- 3. Snapshot each bound agent's valid explicit contextBudgetTokens (8192..=256000).
UPDATE conversations
SET context_budget_tokens = (
  SELECT CAST(json_extract(a.config, '$.contextBudgetTokens') AS INTEGER)
  FROM agents a
  WHERE a.id = conversations.agent_id
)
WHERE agent_id IS NOT NULL
  AND EXISTS (
    SELECT 1 FROM agents a
    WHERE a.id = conversations.agent_id
      AND json_valid(a.config)
      AND json_type(a.config, '$.contextBudgetTokens') = 'integer'
      AND CAST(json_extract(a.config, '$.contextBudgetTokens') AS INTEGER) BETWEEN 8192 AND 256000
  );

-- 4. Snapshot each bound agent's model_id only when that model still exists in `models`.
UPDATE conversations
SET preferred_model_id = (
  SELECT a.model_id FROM agents a
  JOIN models m ON m.id = a.model_id
  WHERE a.id = conversations.agent_id
)
WHERE agent_id IS NOT NULL
  AND EXISTS (
    SELECT 1 FROM agents a
    JOIN models m ON m.id = a.model_id
    WHERE a.id = conversations.agent_id
  );
