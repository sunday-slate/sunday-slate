# NFL Data Sources

The primary data source for NFL stats is the excellent [nflverse](https://github.com/nflverse).
This is a freely available repo of historical NFL stats that gets updated regularly.

Optionally, you can also subscribe to the paid
[Tank01 NFL Live Stats](https://rapidapi.com/tank01/api/tank01-nfl-live-in-game-real-time-statistics-nfl).
If you add a Tank01 API key to your environment, Sunday Slate will use it to update fantasy points while
the contest is running.

nflverse does not publish stats until the conclusion of the game. Tank01 provides live stats.
Not required for Sunday Slate, but useful on gameday. The app considers nflverse the official stats, however.

A Tank01 key adds three things: live scores, injury designations, and projected
points.

## Live Scores

If you have a Tank01 key, Sunday Slate checks Tank01 box scores from lineup
lock until the official stats arrive. When the nflverse stats come in, they
replace the live scores everywhere.

It follows one slate at a time, the earliest one that week without official
stats. On Thanksgiving week, it moves on to the Sunday main slate once the
Thanksgiving games are official.

To test live scoring without a key, set `SUNDAY_SLATE__LIVE_DEV_FEED=true`. It
replays a slate that has already been played, one step every
`SUNDAY_SLATE__LIVE_DEV_FEED_TICK_MS` (3000 by default). To watch it, set
`SUNDAY_SLATE_NOW` to a time during that slate (an RFC 3339 timestamp). If a
Tank01 key is set, the dev feed is ignored.

## Injury Designations

You'll see each player's injury designation for the current week next to their
name.

## Projected Points

The player picker shows each player's projected FanDuel points for the week,
refreshed every 30 minutes until their game kicks off. Projections use our
scoring rules without the yardage bonuses, because counting bonuses would
inflate an average projection. While the slate is live, contest and entry pages
show a projected total for each lineup.

## Databases

Sunday Slate keeps four SQLite databases in `storage/`. Back up these three;
they can't be rebuilt:

- `sunday-slate.db`: users, leagues, contests, entries, and salaries.
- `fanduel-data.db`: the original FanDuel salary uploads.
- `nfl-data.db`: player links between FanDuel and nflverse, and stored
  projections.

The fourth, `nflverse-cache.db`, is a local copy of nflverse. You can delete it
and rebuild it from nflverse any time. To refresh NFL data, rebuild the nflverse
cache. Don't delete the other three.

### Fresh Cache Setup

To build a fresh cache, run this from the repo root:

```sh
mkdir -p storage
just db-migrate
just nfl-sync
```

## Application Settings

Settings live in `config.toml`; `config.example.toml` shows them.

## NFL Data Administration

Global admins can open NFL Data Admin from `/admin`, or go straight to
`/nfl-data-admin`. The nflverse page, `/nfl-data-admin/nflverse`, shows when
each dataset last synced and has a button to sync right away.

## Command-Line Refresh

`just nfl-sync` runs one nflverse sync and exits. The cache holds only the
server's season (`season` in `config.toml`, `SUNDAY_SLATE_SEASON`, or the date),
and each sync deletes every other season except games with a manual kickoff
override. If a dataset fails, the others still
update, but the command exits with a nonzero status. See `just nfl-sync --help`
for its options.

`just tank01-capture NAME --game GAME_ID,TANK01_GAME_ID,KICKOFF` records live
games' Tank01 scoreboards and box scores through the live poller into
`storage/captures/NAME-<time>/`, for building test fixtures. Repeat `--game` for
each game on one Eastern date, for example
`--game 2026_15_SF_LAC,20261217_SF@LAC,2026-12-18T01:15:00Z`. It needs
`SUNDAY_SLATE_TANK01_API_KEY`, starts 10 minutes before the first kickoff, and
stops after every game's final follow-ups. A capture keeps response headers
such as RapidAPI request ids, so copy only the response bodies into fixtures.
See `cargo run -p tank01-data --bin tank01-capture -- --help` for its options.
