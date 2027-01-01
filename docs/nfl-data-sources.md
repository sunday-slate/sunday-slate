# NFL data

Schedules, rosters and official stats come from
[nflverse](https://github.com/nflverse), a free public dataset. Live
scores, injury designations and projected points come from ESPN and Sleeper,
which need no account or setting. FanDuel salaries come from Tank01, which is
optional, or from a CSV file an admin uploads each week. Tank01 also adds
projected points in the playoffs.

## nflverse

The server downloads the current season on first start, then checks for updates
every hour. nflverse publishes stats after games end. They replace the live
scores. The snap shares and the RotoWire links on player pages also come from
nflverse.

Admins can view the last sync time of each dataset and start a sync at
`/nfl-data-admin/nflverse`.

Player photos and NFL team logos are not downloaded automatically. Admins can
fetch them at `/admin/avatars`.

## Salaries

Lineups can only include players with a salary. A week uses the FanDuel
salary file an admin uploaded, or [Tank01's](#tank01) salaries if there is no
file. The two are never mixed within a week. For the steps, see
[Weekly tasks](first-run.md#weekly-tasks).

Tank01's salaries load from Tuesday to Saturday, after one of the hourly nflverse
checks. The first load of a week waits until the previous week has official stats,
because live scoring follows the latest week with salaries. After that, the server
loads the list once a day and adds new players. A salary never changes after it is
loaded, so saved lineups stay under the cap.

Earlier weeks of the season without a list from Tank01 are loaded too, each from the
list of its Saturday.

The link between a player in the salaries and the NFL data is saved for later
weeks, and applies to both sources.

## ESPN

ESPN has several separate sources. The server uses four of them.

| Data | ESPN source | Updated |
| --- | --- | --- |
| Live player and defense stats | fantasy football data | every 20 seconds while games are played |
| Clock and score of live games | scoreboard | every 20 seconds while games are played |
| Projected points, [averaged with Sleeper's](#projected-points) | fantasy football data | every 30 minutes until kickoff |
| Injury designations | fantasy football data | every 30 minutes |
| Injury notes and return dates on player pages | injuries list | when a page is opened, at most every 10 minutes |
| Expected team points on player pages, until kickoff | scoreboard | when a page is opened, at most every 10 minutes |
| News on player pages | player news | when a page is opened, at most every 10 minutes |

The stats in ESPN's fantasy football data end with week 18. In the playoffs, player and
defense stats come from [Sleeper](#sleeper), while the clock and the score of the game
still come from ESPN.

## Sleeper

The server gets live scores from [Sleeper](https://sleeper.com) in two cases:

- in the playoffs
- when three requests to ESPN in a row fail, until ESPN answers again

These scores are updated every 20 seconds while games are played. The clock and the
score of the game still come from ESPN, and are not shown while ESPN does not answer.

If Sleeper does not answer either, the last scores stay on the page with the message
"Live score updates delayed".

After the last regular season game of a day, the server compares the points from ESPN
and Sleeper, and logs a warning for each player or defense that differs. The scores do
not change.

## Projected points

The pregame projection is the average of ESPN's and Sleeper's projections, scored with
the FanDuel rules and updated every 30 minutes until kickoff. If only one of them has a
player or answers, its projection is used. The server logs a warning when they are 5
points or more apart.

During a game, a player's live projection is the points so far plus the part of the
pregame projection for the time that is left. For quarterbacks, receivers and tight
ends, that part is smaller when their team leads and larger when it trails. A player who
is ruled out during the game adds nothing more.

ESPN and Sleeper have no projections for the playoffs. Without a [Tank01](#tank01) key,
there are no projected points then.

## Tank01

[Tank01](https://rapidapi.com/tank01/api/tank01-nfl-live-in-game-real-time-statistics-nfl)
is an optional service on RapidAPI. With an API key, the server gets these from it:

- The week's FanDuel [salaries](#salaries), once a day from Tuesday to Saturday.
- Projected points for the playoffs, every 6 hours.

The free plan, with 1,000 requests a month, is enough.

Set the key as [`SUNDAY_SLATE_TANK01_API_KEY`](configuration.md#secrets).

## Databases

To back up the databases, see [Backup and upgrade](backup-and-upgrade.md).

`nflverse-cache.db` is a local copy of nflverse. To rebuild it, stop the server,
delete it and its `-wal` and `-shm` files, and start the server again. Do not
delete the other databases.
