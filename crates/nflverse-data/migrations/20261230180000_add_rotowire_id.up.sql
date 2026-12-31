ALTER TABLE weekly_roster_entries ADD COLUMN rotowire_id TEXT;

-- Download the rosters again at the next sync, even if they have not changed.
DELETE FROM sync_state WHERE release_tag = 'weekly_rosters';
