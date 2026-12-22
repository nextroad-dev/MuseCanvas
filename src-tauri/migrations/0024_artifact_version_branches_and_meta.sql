-- Forward migration (v24):
-- Support Artifact version naming (label), milestone flagging without altering content hash,
-- and branching from historical versions (branch_id).

ALTER TABLE artifact_versions ADD COLUMN label TEXT;
ALTER TABLE artifact_versions ADD COLUMN milestone INTEGER NOT NULL DEFAULT 0 CHECK (milestone IN (0, 1));
ALTER TABLE artifact_versions ADD COLUMN branch_id TEXT;

CREATE INDEX IF NOT EXISTS idx_artifact_versions_branch
    ON artifact_versions(artifact_id, branch_id, created_at DESC, id DESC);
