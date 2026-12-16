-- Pregame projected FanDuel points per week. A row stops updating once its
-- game kicks off, so it keeps the projection the slate started from.
CREATE TABLE projections (
    season_week INTEGER NOT NULL,
    kind        TEXT    NOT NULL CHECK (kind IN ('player', 'defense')),
    -- An ESPN player id, or a team abbreviation for a defense.
    subject_id  TEXT    NOT NULL,
    points      REAL    NOT NULL,
    updated_at  TEXT    NOT NULL,
    PRIMARY KEY (season_week, kind, subject_id)
);
