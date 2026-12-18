-- Provider authentication mode (API key vs ChatGPT/Codex OAuth) and non-sensitive account metadata.
ALTER TABLE providers ADD COLUMN auth_mode TEXT NOT NULL DEFAULT 'api-key' CHECK (auth_mode IN ('api-key', 'codex-oauth'));
ALTER TABLE providers ADD COLUMN account_meta TEXT;
