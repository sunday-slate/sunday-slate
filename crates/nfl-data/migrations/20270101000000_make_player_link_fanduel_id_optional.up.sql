-- SQLite cannot drop a NOT NULL constraint, so the table is rebuilt.
CREATE TABLE new_player_links (
    id                 INTEGER PRIMARY KEY,
    fd_player_id       INTEGER UNIQUE,
    gsis_player_id     TEXT    NOT NULL UNIQUE,
    espn_player_id     TEXT    UNIQUE,
    sleeper_player_id  TEXT    UNIQUE,
    rotowire_player_id TEXT    UNIQUE,
    created_at         TEXT    NOT NULL DEFAULT (datetime('now','subsec')),
    updated_at         TEXT    NOT NULL DEFAULT (datetime('now','subsec'))
);

INSERT INTO new_player_links
    (id, fd_player_id, gsis_player_id, espn_player_id, sleeper_player_id, rotowire_player_id,
     created_at, updated_at)
SELECT id, fd_player_id, gsis_player_id, espn_player_id, sleeper_player_id, rotowire_player_id,
       created_at, updated_at
FROM player_links;

DROP TABLE player_links;
ALTER TABLE new_player_links RENAME TO player_links;

CREATE TRIGGER tg_player_links_updated_at
    AFTER UPDATE ON player_links FOR EACH ROW
    WHEN NEW.updated_at IS OLD.updated_at
BEGIN
    UPDATE player_links SET updated_at = datetime('now','subsec') WHERE id = NEW.id;
END;
