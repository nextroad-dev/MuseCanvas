-- Do not silently delete file snapshots or their private annotation threads.
-- This precondition fails atomically if the feature has been used.
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM agent_artifact_snapshots WHERE kind='file') THEN
    RAISE EXCEPTION 'File artifact annotations exist; archive them before rolling back migration 0048';
  END IF;
END
$$;

ALTER TABLE agent_artifact_snapshots
  DROP CONSTRAINT agent_artifact_snapshots_artifact_id_check,
  DROP CONSTRAINT agent_artifact_snapshots_kind_check,
  DROP CONSTRAINT agent_artifact_snapshots_check,
  DROP COLUMN filename,
  ADD CONSTRAINT agent_artifact_snapshots_artifact_id_check
    CHECK(artifact_id ~ '^(text|media):[0-9a-f-]{36}$'),
  ADD CONSTRAINT agent_artifact_snapshots_kind_check
    CHECK(kind IN ('text','image','video')),
  ADD CONSTRAINT agent_artifact_snapshots_check
    CHECK((kind='text' AND content IS NOT NULL AND asset_id IS NULL AND artifact_id='text:' || source_item_id::text)
      OR (kind IN ('image','video') AND content IS NULL AND asset_id IS NOT NULL AND artifact_id='media:' || asset_id::text));
