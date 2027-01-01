CREATE TABLE new_player_links (
    id                 INTEGER PRIMARY KEY,
    fd_player_id       INTEGER NOT NULL UNIQUE,
    gsis_player_id     TEXT    NOT NULL UNIQUE,
    created_at         TEXT    NOT NULL DEFAULT (datetime('now','subsec')),
    updated_at         TEXT    NOT NULL DEFAULT (datetime('now','subsec')),
    espn_player_id     TEXT,
    sleeper_player_id  TEXT,
    rotowire_player_id TEXT
);

INSERT INTO new_player_links
SELECT id, fd_player_id, gsis_player_id, created_at, updated_at,
       espn_player_id, sleeper_player_id, rotowire_player_id
FROM player_links;

DROP TABLE player_links;
ALTER TABLE new_player_links RENAME TO player_links;

CREATE UNIQUE INDEX idx_player_links_espn_player_id
    ON player_links(espn_player_id)
    WHERE espn_player_id IS NOT NULL;
CREATE UNIQUE INDEX idx_player_links_sleeper_player_id
    ON player_links(sleeper_player_id)
    WHERE sleeper_player_id IS NOT NULL;
CREATE UNIQUE INDEX idx_player_links_rotowire_player_id
    ON player_links(rotowire_player_id)
    WHERE rotowire_player_id IS NOT NULL;

CREATE TRIGGER tg_player_links_updated_at
    AFTER UPDATE ON player_links FOR EACH ROW
    WHEN NEW.updated_at IS OLD.updated_at
BEGIN
    UPDATE player_links SET updated_at = datetime('now','subsec') WHERE id = NEW.id;
END;
