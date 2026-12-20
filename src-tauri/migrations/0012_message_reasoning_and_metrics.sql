-- Persist model reasoning/thinking summary text alongside assistant messages.
-- Extended usage metrics (reasoningTokens, durationMs, tps) live inside the existing JSON `usage` column.

ALTER TABLE messages ADD COLUMN reasoning_content TEXT;
