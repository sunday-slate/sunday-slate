DROP INDEX idx_player_links_rotowire_player_id;
DROP INDEX idx_player_links_sleeper_player_id;

ALTER TABLE player_links DROP COLUMN rotowire_player_id;
ALTER TABLE player_links DROP COLUMN sleeper_player_id;
