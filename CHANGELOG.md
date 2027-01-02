# Changelog

What changed in each release of Sunday Slate, newest first.

## 0.4.2 - 2027-01-02

### Added

- FanDuel salaries load automatically on a server with a Tank01 key, also for
  earlier weeks of the season.
- The admin page for a week shows whether its salaries are from a FanDuel upload or
  Tank01.
- The admin page for a week lists where a FanDuel upload and Tank01 differ.

## 0.4.1 - 2027-01-01

### Changed

- Requests to ESPN download about a tenth as much data.

## 0.4.0 - 2026-12-31

### Added

- The commissioner can rename the league.
- Live scores, injury designations and projected points without a Tank01 key.
- Snap shares, injury notes and expected team points on player pages without a
  Tank01 key.
- Log warnings when ESPN and Sleeper differ on a player's points, or by 5 or more
  on projected points.
- Signed Nix binary cache with the newest builds of `main`, for x86-64 Linux.

### Changed

- Live scores come from ESPN, or from Sleeper in the playoffs and when ESPN stops
  answering.
- Injury designations come from ESPN.
- Projected points are the average of ESPN's and Sleeper's projections.
- A Tank01 key is only used for projected points in the playoffs, and the free plan
  is enough.
- Live projections for quarterbacks, receivers and tight ends account for the score
  of the game.
- Live projections stop adding points for a player ruled out during the game.
- Player pages show expected team points only until kickoff.
- Player pages show projected points only for weeks in which the player had a salary.
- The NixOS module uses the flake's own package by default.
- The `nfl-sync` command was removed.

### Fixed

- Live projections for defenses account for the points they are expected to allow.
- Players lose 2 points for a fumble lost on a return, in past contests too.
- The contest page no longer shows entries as open and live scores together at
  kickoff.

### Upgrading

- The server does not start while `SUNDAY_SLATE_LIVE_DEV_FEED`,
  `SUNDAY_SLATE_LIVE_DEV_FEED_TICK_MS` or `SUNDAY_SLATE_NOW` is set, or while
  `live_dev_feed` or `live_dev_feed_tick_ms` is in `config.toml`.

## 0.3.0 - 2026-12-26

### Added

- Projected total on the lineup page and in the lineup editor before kickoff.
- Container image published with each release, at
  `ghcr.io/sunday-slate/sunday-slate`.

### Changed

- Player cards show the pregame projection once the player's game is final.

### Fixed

- Links on the built-in mail page, `/_dev/mail`, open the right message.
- Salary imports and player links survive a browser disconnecting mid-save.
- If a salary import or player link fails partway, the page says what was saved.
- Automatic player linking still works when a game leaves that week's schedule.

### Security

- On sites with an `https://` address, sign-in works only over HTTPS.

### Upgrading

- With Docker, change the image name to
  `ghcr.io/sunday-slate/sunday-slate:latest`.

## 0.2.0 - 2026-12-23

First tagged release.

### Added

- Player pages with a season summary, game log and news.
- Projected points before and during a slate, and on finished entries.
  Requires a Tank01 API key.
- Top Players tab on the contest page.
- Admin tool to fill in missing weekly projections.
- Container image, built with Nix, and arm64 Linux support.

### Changed

- The server starts without any configuration.
- All server data is in one folder, `storage_dir` (default `./storage`).
- The season changes at the first server start on or after June 1.
- NFL data refreshes hourly by default, and only the current season is kept.
- Fewer live scores show as unavailable.

### Fixed

- A browser disconnecting mid-save no longer blocks later saves.
- Live scores no longer disappear after a salary upload or NFL data refresh.
- Minutes remaining and projected totals are correct at the end of a quarter.

### Security

- `/_dev/mail`, which can show password reset emails, requires an admin sign-in.

### Upgrading

- Settings were renamed or removed. The server does not start if a renamed
  setting is still set, and the error gives the new name.
- If your databases or media are outside `./storage`, stop the server and move
  them into the storage folder, with the
  [expected names](https://docs.sundayslate.org/configuration/#storage-folder),
  before you start the new version.
- On NixOS, `environmentFile` was removed. Use `smtpPasswordFile` and
  `tank01ApiKeyFile` for secrets, and `settings` for everything else.
