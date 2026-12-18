-- M1: streaming status, error details and producing model for messages.
ALTER TABLE messages ADD COLUMN status TEXT NOT NULL DEFAULT 'done'
  CHECK (status IN ('pending', 'streaming', 'done', 'error', 'cancelled'));
ALTER TABLE messages ADD COLUMN error TEXT;      -- JSON AppError
ALTER TABLE messages ADD COLUMN model_id TEXT;   -- models.id; no FK so deleting a model keeps history
