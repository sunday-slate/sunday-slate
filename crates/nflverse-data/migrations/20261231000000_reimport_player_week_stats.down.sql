-- Download the player stats again at the next sync, even if they have not changed.
DELETE FROM sync_state WHERE release_tag = 'stats_player';
