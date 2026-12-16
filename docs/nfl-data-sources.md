# NFL Data Sources

The primary data source for NFL stats is the excellent [nflverse](https://github.com/nflverse).
This is a freely available repo of historical NFL stats that gets updated regularly.

Optionally, you can also subscribe to the paid 
[Tank01 NFL Live Stats](https://rapidapi.com/tank01/api/tank01-nfl-live-in-game-real-time-statistics-nfl).
If you add a Tank01 API key to your environment, Sunday Slate will use it to update fantasy points while
the contest is running.

Nflverse does not publish stats until the conclusion of the game. Tank01 provides live stats. 
Not required for Sunday Slate, but useful on gameday. The app considers Nflverse the official stats however.

## Published Snapshot and Official Results

Official stats are from nflverse. They're added to the nfl-data Snapshot along with
scoring.

`nfl.snapshot()` returns one `Snapshot` that pairs the base data (slates,
salaries, official stats) with the live state of the current slate, if any.
Callers read scores through it and never choose between official and live
sources themselves:

- `score_status(slate, now)` and `slate_scores(slate, now)` say whether a
  slate is upcoming, live, final with official stats, or unavailable.
- `player_score` and `defense_score` return one pick's points, coverage,
  game clock, staleness, minutes remaining, and source (official or
  provisional).
- `nfl.subscribe()` signals every new publication, base or live.

Official stats win as soon as they exist: the same publication that adds a
slate's stats stops showing its live state.

### The Current Slate

The current slate is the first slate, in slate order, of the latest salaried
week that has no official stats. When every slate in that week has stats, it
is the week's last slate. Slates with an unknown kickoff are skipped. When a
slate's stats publish, the next slate of the week becomes current, so a
Thanksgiving slate hands off to the Sunday main slate once its games are
official.

## Live Scores

With `SUNDAY_SLATE__TANK01_API_KEY` configured, `nfl-data` polls Tank01 for
the current slate once it has locked, from kickoff until official stats
arrive. It keeps one Tank01 client for live scores and injuries. Polling
starts and stops with `start_background_tasks` and `stop_background_tasks`.

Tank01 box scores are matched to players by ESPN id, then by name, team, and
position. When the base snapshot is rebuilt during a live slate, `nfl-data`
replays the polled events against the new base, so live scores survive a
salary upload or nflverse refresh.

For local development, `SUNDAY_SLATE__LIVE_DEV_FEED=true` replaces Tank01
with a fake provider that replays a played slate's nflverse stats as a
ramp, one step every `SUNDAY_SLATE__LIVE_DEV_FEED_TICK_MS` (default 3000).
Because it needs played games, the dev feed follows the latest slate that has
kicked off by the app's clock, even one with official stats, instead of the
current slate. Pin the clock during a played slate with `SUNDAY_SLATE_NOW`
(RFC 3339) to watch it. A configured Tank01 key takes precedence over the
dev feed.

## Injury Designations

With `SUNDAY_SLATE__TANK01_API_KEY` configured, `nfl-data` polls Tank01 injuries
and publishes the latest injury designations on the SalariedPlayers for the
current week's slate.

## Projected Points

With `SUNDAY_SLATE__TANK01_API_KEY` configured, Sunday Slate shows projected
FanDuel points in two places.

**Pregame, in the player picker.** Every 30 minutes `nfl-data` fetches Tank01's
projections for the latest salaried week and scores each projected stat line
with the same FanDuel rules as official stats. Yardage bonuses are left out:
a projection is an average, and a bonus on every average that crosses 100
yards would overstate players. Defenses score their projected sacks,
turnovers, touchdowns, safeties and blocked kicks, plus the points-allowed
tier of their projected points against, rounded.

Projections are stored per week in `nfl-data.db`. A player's or defense's
row is refreshed on each poll until their game kicks off, then frozen, so the
live view keeps the projection the slate started from. A row first seen after
kickoff is still stored once, since Tank01 keeps serving pregame numbers.
A player's kickoff is their salaried game's, falling back to Tank01's team;
a player with neither is treated as kicked off, so their row is stored once
and never refreshed. A Tank01 response labelled with another week is rejected.
Players join through their ESPN id link; defenses join by team. A player
without a projection shows "—" in the picker's Proj column.

**Live, on contest and entry pages.** Box-score polling asks Tank01 for its
own fantasy points and a projected final under the same per-stat scoring.
Tank01 has no yardage bonuses, so a pick's live projection is our points so
far plus Tank01's rest-of-game estimate (its projection minus its points).
Otherwise:

- Before the pick's game kicks off, or while the player or defense has no
  box-score row: the stored pregame projection.
- A defense, which Tank01 does not project live: its points so far plus its
  pregame projection scaled by the game's minutes remaining.
- A player with a box-score row but no Tank01 projection: the same scaling.
- A final game: the pick's points.

A lineup's projected total sums its picks' projections; a pick with no
projection counts its points. Contest and entry pages show it next to the
live score and the minutes remaining while the slate is live.

With the dev feed, a player's Tank01-style projection is their points so far
plus their final line's share of the ramp still to play, so projections move
as stats land and end at the player's points.

## Fresh Cache Setup

The nflverse stores its rebuildable, disposable source cache in
`storage/nflverse-cache.db`. Sunday Slate's managed players, teams, contests,
salaries, and identifier links remain in `storage/sunday-slate.db`. Original
FanDuel salary uploads are retained separately in the durable
`storage/fanduel-data.db` source archive; deleting or rebuilding the nflverse
cache does not change the FanDuel archive. `nfl-data` owns the durable
`storage/nfl-data.db`, which holds the persisted FanDuel→GSIS player links; it
is created and migrated on startup or by `just db-migrate`, and rebuilding the
nflverse cache never touches it. Back up `fanduel-data.db` and `nfl-data.db`
alongside `sunday-slate.db`; only the nflverse cache is disposable.

For Rust consumers, `nfl-data` retains canonical read operations and re-exports shared model types, live contracts, and time helpers from `nfl-model`. Its public API has no lineup or roster types: hosts such as Sunday Slate total their own lineups from per-pick scores. nflverse synchronization operations and status types remain private to the crate; callers use its lifecycle methods and opaque `DataRevision` instead. Its distinct `NflDataConfig` takes default values from `NflverseDataConfig` so cache settings stay aligned.

From the workspace root, run:

```sh
mkdir -p storage
just db-migrate
just nfl-sync --earliest-season 2025
```

No legacy-cache conversion is supported. Only the nflverse cache may be removed
and recreated; never delete the application database to refresh NFL data. SQLx
preparation and the database browser use `NFLVERSE_DATABASE_URL` and
`storage/nflverse-cache.db`.

The schedule cache preserves a game's `kickoff` when `kickoff_override` is
true. Schedule sync still refreshes the game's other fields, including final
scores. Clear the flag to return that game to normal replacement on the next
schedule import.

## Application Settings

| TOML key | Environment variable | Default |
| --- | --- | --- |
| `nflverse_database_url` | `SUNDAY_SLATE__NFLVERSE_DATABASE_URL` | `sqlite://./storage/nflverse-cache.db` |
| `fanduel_database_url` | `SUNDAY_SLATE__FANDUEL_DATABASE_URL` | `sqlite://./storage/fanduel-data.db` |
| `nfl_data_database_url` | `SUNDAY_SLATE__NFL_DATA_DATABASE_URL` | `sqlite://./storage/nfl-data.db` |
| `nflverse_github_token` | `SUNDAY_SLATE__NFLVERSE_GITHUB_TOKEN` | Unset (public GitHub access) |
| `nflverse_sync_interval_secs` | `SUNDAY_SLATE__NFLVERSE_SYNC_INTERVAL_SECS` | `0` (manual only) |

A positive interval enables automatic refresh while the server runs. Sunday Slate maps this existing setting into `NflDataConfig::refresh_interval` and calls `start_background_tasks` at service startup and `stop_background_tasks` at shutdown. The first refresh occurs after one full interval, not at startup. Manual admin refreshes and scheduled refreshes share overlap prevention. Stopping the timer does not cancel an active refresh.

## NFL Data Administration

Global administrators can open NFL Data Admin from `/admin`, or directly at
`/nfl-data-admin`; the nflverse status and manual-refresh page is at
`/nfl-data-admin/nflverse`. The `nfl-data` admin router is not independently
authenticated. Hosts must mount it behind their session and global-admin
authorization middleware; Sunday Slate applies its existing login and admin
checks to the entire subtree. Access does not require a league or team.

`NflData::data_revision()` returns an opaque equality-comparable freshness hint
for invalidating derived identity caches. It is not an nflverse status API or a
monotonic version.

The nflverse database is a rebuildable cache and may be recreated from source.
The FanDuel database is durable source data and belongs in routine backups with
the Sunday Slate database. Keep all three stores separate; do not remove the
FanDuel archive when rebuilding the nflverse cache.

## Command-Line Refresh

`just nfl-sync` runs the nflverse-owned `nfl-sync` binary. It performs one awaited
sync and exits, without starting a timer. Existing flags are unchanged:

| Flag | Environment variable |
| --- | --- |
| `--database-url` | `NFLVERSE_DATABASE_URL` |
| `--earliest-season` | `NFLVERSE_EARLIEST_SEASON` |
| `--github-token` | `GITHUB_TOKEN` |

The default earliest season is the current UTC year minus two. Prefer storing
credentials in the environment rather than passing them on the command line.
The application token setting and CLI `GITHUB_TOKEN` are separate. Old
`NFL_DATABASE_URL` and `NFL_EARLIEST_SEASON` variables are not used.

The command prints a dataset report and returns success only when every dataset
succeeds. A failed dataset does not prevent the others from updating, but causes
a nonzero exit code. Database/setup errors also return a nonzero exit code.
