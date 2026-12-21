-- Forward migration (v27):
-- C03 region annotations linked to base versions and batch edit proposals.

CREATE TABLE IF NOT EXISTS artifact_region_annotations (
    id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
    base_version_id TEXT NOT NULL,
    region_json TEXT NOT NULL,
    note TEXT NOT NULL,
    proposal_id TEXT,
    status TEXT NOT NULL DEFAULT 'open',
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_artifact_region_annotations_artifact
    ON artifact_region_annotations(artifact_id, base_version_id, created_at DESC);
