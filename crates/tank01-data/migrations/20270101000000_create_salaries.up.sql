CREATE TABLE salaries (
    id INTEGER PRIMARY KEY,
    season_week INTEGER NOT NULL,
    -- NULL for a defense, which its team identifies.
    espn_player_id TEXT,
    name TEXT NOT NULL,
    team TEXT NOT NULL,
    position TEXT NOT NULL CHECK (position IN ('QB', 'RB', 'WR', 'TE', 'DST')),
    first_salary INTEGER NOT NULL,
    latest_salary INTEGER NOT NULL,
    added_at TEXT NOT NULL,
    last_seen_at TEXT NOT NULL,
    CHECK (espn_player_id IS NOT NULL OR position = 'DST')
);

CREATE INDEX idx_salaries_season_week ON salaries (season_week);

CREATE UNIQUE INDEX idx_salaries_week_player
    ON salaries (season_week, espn_player_id)
    WHERE position <> 'DST';

CREATE UNIQUE INDEX idx_salaries_week_dst_team
    ON salaries (season_week, team)
    WHERE position = 'DST';
