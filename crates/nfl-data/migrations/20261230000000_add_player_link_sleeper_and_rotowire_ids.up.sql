ALTER TABLE player_links ADD COLUMN sleeper_player_id TEXT;
ALTER TABLE player_links ADD COLUMN rotowire_player_id TEXT;

CREATE UNIQUE INDEX idx_player_links_sleeper_player_id
    ON player_links(sleeper_player_id)
    WHERE sleeper_player_id IS NOT NULL;

CREATE UNIQUE INDEX idx_player_links_rotowire_player_id
    ON player_links(rotowire_player_id)
    WHERE rotowire_player_id IS NOT NULL;
