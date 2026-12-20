ALTER TABLE memory_proposals RENAME TO old_proposals;
ALTER TABLE user_memories RENAME TO old_memories;
DROP INDEX idx_user_memories_injectable;
DROP INDEX idx_memory_proposals_conversation;
-- User-confirmed local memories and pending memory proposals.
-- Neither table stores credentials or secrets; runtime filters enforce this as well.

CREATE TABLE user_memories (
    id TEXT PRIMARY KEY,
    category TEXT NOT NULL CHECK (category IN ('name', 'language', 'style', 'preference','profile_context','workflow_format','creative_style','constraints')),
    content TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    send_to_model INTEGER NOT NULL DEFAULT 1 CHECK (send_to_model IN (0, 1)),
    source_conversation_id TEXT REFERENCES conversations(id) ON DELETE SET NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX idx_user_memories_injectable
    ON user_memories (enabled, send_to_model, category);

CREATE TABLE memory_proposals (
    id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    message_id TEXT REFERENCES messages(id) ON DELETE SET NULL,
    category TEXT NOT NULL CHECK (category IN ('name', 'language', 'style', 'preference','profile_context','workflow_format','creative_style','constraints')),
    proposed_content TEXT NOT NULL,
    existing_memory_id TEXT REFERENCES user_memories(id) ON DELETE SET NULL,
    existing_content TEXT,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'confirmed', 'rejected')),
    created_at INTEGER NOT NULL,
    resolved_at INTEGER
);

CREATE INDEX idx_memory_proposals_conversation
    ON memory_proposals (conversation_id, status, created_at DESC);

ALTER TABLE user_memories ADD COLUMN hit_count INTEGER NOT NULL DEFAULT 1;
ALTER TABLE user_memories ADD COLUMN source_title TEXT;
INSERT INTO user_memories SELECT id,CASE category WHEN 'name' THEN 'profile_context' WHEN 'style' THEN 'creative_style' ELSE 'workflow_format' END,content,enabled,send_to_model,source_conversation_id,created_at,updated_at,1,(SELECT title FROM conversations WHERE id=source_conversation_id) FROM old_memories;
INSERT INTO memory_proposals SELECT id,conversation_id,message_id,CASE category WHEN 'name' THEN 'profile_context' WHEN 'style' THEN 'creative_style' ELSE 'workflow_format' END,proposed_content,existing_memory_id,existing_content,status,created_at,resolved_at FROM old_proposals;
DROP TABLE old_proposals;
DROP TABLE old_memories;

CREATE TABLE smart_settings(id INTEGER PRIMARY KEY CHECK(id=1), enabled INTEGER NOT NULL);
INSERT INTO smart_settings VALUES(1,0);
CREATE TABLE private_sessions(id TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE);
CREATE TABLE learning_queue(message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE, user_id TEXT REFERENCES messages(id) ON DELETE CASCADE);
CREATE TABLE eligible_users(id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE);
CREATE TRIGGER mark_eligible AFTER INSERT ON messages WHEN NEW.role='user' AND (SELECT enabled FROM smart_settings)=1 AND NOT EXISTS(SELECT 1 FROM private_sessions WHERE id=NEW.conversation_id)
BEGIN INSERT INTO eligible_users VALUES(NEW.id); END;
CREATE TRIGGER queue_learning AFTER INSERT ON messages WHEN NEW.role='assistant' AND (SELECT enabled FROM smart_settings)=1 AND NOT EXISTS(SELECT 1 FROM private_sessions WHERE id=NEW.conversation_id)
BEGIN
 INSERT INTO learning_queue SELECT NEW.id,id FROM eligible_users WHERE id=(SELECT id FROM messages WHERE conversation_id=NEW.conversation_id AND role='user' ORDER BY rowid DESC LIMIT 1);
END;
CREATE TABLE memory_changes(message_id TEXT REFERENCES messages(id) ON DELETE CASCADE, memory_id TEXT PRIMARY KEY REFERENCES user_memories(id) ON DELETE CASCADE, previous TEXT);
CREATE TRIGGER invalidate_change AFTER UPDATE ON user_memories BEGIN DELETE FROM memory_changes WHERE memory_id=NEW.id; END;
CREATE TRIGGER scrub_proposal BEFORE DELETE ON user_memories BEGIN DELETE FROM memory_proposals WHERE existing_memory_id=OLD.id; END;
