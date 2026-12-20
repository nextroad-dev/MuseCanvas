-- Forward migration (v11):
-- 1. Persist per-conversation tool authorization policy ('ask' | 'allow' | 'deny', default 'ask')
--    and per-conversation web search toggle (default 1 = enabled).
-- 2. Heal existing legacy settings rows left as 'off' / 'manual' / 'false' after global tool and
--    web search mode switches were removed from Settings, preventing an unrecoverable closed loop
--    while keeping fresh databases free of synthetic settings rows.

ALTER TABLE conversations ADD COLUMN tool_approval_policy TEXT NOT NULL DEFAULT 'ask';
ALTER TABLE conversations ADD COLUMN web_search_enabled INTEGER NOT NULL DEFAULT 1;

UPDATE settings SET value = 'model' WHERE key = 'web.search.mode' AND value IN ('off', 'manual');
UPDATE settings SET value = 'true' WHERE key = 'web.search.enabled' AND value <> 'true';
UPDATE settings SET value = 'true' WHERE key = 'agent.tools.enabled' AND value <> 'true';
UPDATE settings SET value = 'true' WHERE key = 'artifact.enabled' AND value <> 'true';
