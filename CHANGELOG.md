# Changelog

What changed in each release of Sunday Slate, newest first.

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

- Settings were renamed or removed. See
  [changed settings](https://docs.sundayslate.org/configuration/#changed-settings).
- If your databases or media are outside `./storage`, stop the server and move
  them into the storage folder, with the
  [expected names](https://docs.sundayslate.org/configuration/#storage-folder),
  before you start the new version.
- On NixOS, see
  [replacing `environmentFile`](https://docs.sundayslate.org/deploy-with-nix/#upgrading-from-environmentfile).
