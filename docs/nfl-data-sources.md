# NFL data

Schedules, rosters and official stats come from
[nflverse](https://github.com/nflverse), a free public dataset. FanDuel salaries
are imported from a CSV file each week. Live scoring is optional and requires a
paid Tank01 subscription.

## nflverse

The server downloads the current season on first start, then checks for updates
every hour. nflverse publishes stats after games end, so without Tank01 there are
no scores until then.

Admins can view the last sync time of each dataset and start a sync at
`/nfl-data-admin/nflverse`.

Player photos and NFL team logos are not downloaded automatically. Admins can
fetch them at `/admin/avatars`.

## Salaries

Lineups can only include players with a salary. Each week, download the FanDuel
player list as a CSV file and upload it at `/nfl-data-admin/salary-imports`.
Players that can't be matched to nflverse are listed there and can be linked
manually.

Live scoring follows the latest week with salaries. Import the next week's file
only after the current week has official stats.

## Tank01

[Tank01](https://rapidapi.com/tank01/api/tank01-nfl-live-in-game-real-time-statistics-nfl)
is a paid service on RapidAPI. Set the API key as
[`SUNDAY_SLATE_TANK01_API_KEY`](configuration.md#secrets). It adds:

- live scores from kickoff until the official nflverse stats replace them
- projected points for players and lineups
- injury designations
- additional details on player pages (news comes from ESPN and does not require a
  key)

## Databases

Back up these three databases, with any `-wal` files next to them, and the
`media/` folder; they can't be rebuilt:

- `sunday-slate.db`: users, leagues, teams and entries.
- `fanduel-data.db`: the imported FanDuel salaries.
- `nfl-data.db`: slates, player links between FanDuel and nflverse, and stored
  projections.

`nflverse-cache.db` is a local copy of nflverse. To rebuild it, stop the server,
delete it and its `-wal` and `-shm` files, and start the server again. Do not
delete the other databases.
