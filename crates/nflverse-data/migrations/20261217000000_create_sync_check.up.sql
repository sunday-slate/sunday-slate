-- When a sync last finished asking upstream for changes, whether or not anything
-- changed; restarts use it to avoid repeating a recent sync.
CREATE TABLE sync_check (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    checked_at TEXT NOT NULL
);

-- An existing cache was at least as fresh as its newest stored asset.
INSERT INTO sync_check (id, checked_at)
SELECT 1, MAX(synced_at) FROM sync_state HAVING MAX(synced_at) IS NOT NULL;
