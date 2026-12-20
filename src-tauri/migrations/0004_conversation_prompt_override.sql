-- Session prompt overrides preserve NULL (inherit) vs empty string (explicitly blank).
ALTER TABLE conversations ADD COLUMN system_prompt_override TEXT;
