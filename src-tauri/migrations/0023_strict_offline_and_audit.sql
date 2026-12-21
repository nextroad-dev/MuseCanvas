-- Forward migration (v23):
-- Local-only outbound network audit log (metadata only: never stores bodies, headers, paths, or credentials).

CREATE TABLE IF NOT EXISTS outbound_audit_logs (
    id TEXT PRIMARY KEY,
    timestamp INTEGER NOT NULL,
    destination TEXT NOT NULL,
    category TEXT NOT NULL,
    bytes INTEGER NOT NULL DEFAULT 0,
    outcome TEXT NOT NULL,
    conversation_id TEXT,
    request_id TEXT
);

CREATE INDEX IF NOT EXISTS idx_outbound_audit_logs_ts
    ON outbound_audit_logs(timestamp DESC, id DESC);
