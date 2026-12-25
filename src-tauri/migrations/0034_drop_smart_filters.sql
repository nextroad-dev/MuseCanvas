-- Forward migration (v34):
-- Remove smart_filters table following removal of the Smart Filter feature.
-- Preserves messages.favorite (per-message favorites) and all other v25 tables.

DROP TABLE IF EXISTS smart_filters;
