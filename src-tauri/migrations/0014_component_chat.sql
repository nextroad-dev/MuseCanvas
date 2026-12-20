CREATE TABLE component_chat_turns (
  seq INTEGER PRIMARY KEY,
  artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  component_id TEXT NOT NULL,
  version_id TEXT NOT NULL REFERENCES artifact_versions(id) ON DELETE CASCADE,
  question TEXT NOT NULL,
  answer TEXT NOT NULL
);
CREATE INDEX component_chat_history ON component_chat_turns(artifact_id,component_id,seq);
