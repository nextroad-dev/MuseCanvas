-- The first sandbox only projects bounded, owner-private Markdown. An annotation
-- snapshot preserves the file after Agent history retention, like existing text.
ALTER TABLE agent_artifact_snapshots
  ADD COLUMN IF NOT EXISTS filename text,
  DROP CONSTRAINT agent_artifact_snapshots_artifact_id_check,
  DROP CONSTRAINT agent_artifact_snapshots_kind_check,
  DROP CONSTRAINT agent_artifact_snapshots_check,
  ADD CONSTRAINT agent_artifact_snapshots_artifact_id_check
    CHECK(artifact_id ~ '^(text|media|file):[0-9a-f-]{36}$'),
  ADD CONSTRAINT agent_artifact_snapshots_kind_check
    CHECK(kind IN ('text','image','video','file')),
  ADD CONSTRAINT agent_artifact_snapshots_check
    CHECK((kind='text' AND content IS NOT NULL AND asset_id IS NULL AND filename IS NULL
             AND artifact_id='text:' || source_item_id::text)
      OR (kind IN ('image','video') AND content IS NULL AND asset_id IS NOT NULL AND filename IS NULL
             AND artifact_id='media:' || asset_id::text)
      OR (kind='file' AND content IS NOT NULL AND octet_length(content) BETWEEN 1 AND 12288
             AND asset_id IS NULL AND filename IS NOT NULL AND filename ~ '^[A-Za-z0-9][A-Za-z0-9_-]{0,79}[.]md$'
             AND width IS NULL AND height IS NULL AND duration_ms IS NULL AND artifact_id='file:' || source_item_id::text));
