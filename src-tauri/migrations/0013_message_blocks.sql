-- Persist ordered assistant message timeline blocks (thinking, text, toolCall)
-- to support interleaved thinking across multi-block and tool-call turns.

ALTER TABLE messages ADD COLUMN blocks TEXT;
