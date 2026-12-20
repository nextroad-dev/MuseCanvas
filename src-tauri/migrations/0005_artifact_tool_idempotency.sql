-- Bind agent artifact writes to the request/call pair to avoid duplicate versions on retry.
ALTER TABLE artifact_versions ADD COLUMN request_id TEXT;
ALTER TABLE artifact_versions ADD COLUMN tool_call_id TEXT;
ALTER TABLE artifact_versions ADD COLUMN call_hash TEXT;

CREATE UNIQUE INDEX artifact_versions_request_tool_call
  ON artifact_versions(request_id, tool_call_id)
  WHERE request_id IS NOT NULL AND tool_call_id IS NOT NULL;
