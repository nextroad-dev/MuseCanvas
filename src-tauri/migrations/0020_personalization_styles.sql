-- 0020_personalization_styles.sql
-- Custom named style packs and optional project-level style override.

CREATE TABLE IF NOT EXISTS style_packs (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  config_json TEXT NOT NULL,
  created_at  INTEGER NOT NULL,
  updated_at  INTEGER NOT NULL
);

ALTER TABLE projects ADD COLUMN style_override_json TEXT;
