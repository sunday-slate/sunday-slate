-- NULL for games uploaded before this column.
ALTER TABLE games ADD COLUMN uploaded_at TEXT;
