CREATE TABLE snap_counts (
    id            INTEGER PRIMARY KEY,
    season        INTEGER NOT NULL,
    game_id       TEXT    NOT NULL,
    pfr_id        TEXT    NOT NULL,
    offense_share REAL    NOT NULL,
    UNIQUE (season, game_id, pfr_id)
);

ALTER TABLE players ADD COLUMN pfr_id TEXT;

-- Download the players again at the next sync, even if they have not changed.
DELETE FROM sync_state WHERE release_tag = 'players';
