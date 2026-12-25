-- 0033: Remove opt-in E2E cross-device sync tables and legacy settings keys.

DROP INDEX IF EXISTS idx_sync_tombstones_project;
DROP TABLE IF EXISTS sync_tombstones;
DROP TABLE IF EXISTS sync_cursors;
DROP TABLE IF EXISTS sync_projects;

DELETE FROM settings WHERE key IN ('sync.enabled', 'sync.endpoint', 'sync.paired_device_id');
