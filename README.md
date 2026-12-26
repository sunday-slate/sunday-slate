# Sunday Slate

Season-long fantasy football for friends and family, without the sportsbook.
Everyone picks one lineup a week for the Sunday afternoon games and plays in the
same league all season.

[sundayslate.org](https://sundayslate.org) ·
[Documentation](https://docs.sundayslate.org) ·
[Changelog](CHANGELOG.md)

<img src="docs/img/leaderboard.png" width="300" alt="A week's leaderboard on a phone during the Sunday games, with each team's live score next to its projected finish">

## Run it

You need [Nix](https://nixos.org/download/) with flakes turned on, on x86-64 or
arm64 Linux. In an empty folder, run:

```sh
nix run github:sunday-slate/sunday-slate
```

There is no binary cache, so the first build compiles from source. The app keeps
its data in `./storage` and serves <http://localhost:3000>.

To run it on a server:

- Docker: run the image published with each release; this doesn't need Nix. See
  [Deploy with Docker](docs/deploy-with-docker.md).
- NixOS: enable the service from the flake. See
  [Deploy with Nix](docs/deploy-with-nix.md).

NFL stats come free from nflverse. Live scoring during games is optional and
needs a third-party Tank01 subscription, about $25 a month. See
[Configuration](docs/configuration.md#secrets).

## First run

Whoever creates the first account on a new server becomes its admin, so do this
before you share the address.

1. Open the site and create the first account.
2. Create your league, then your own team.
3. Once NFL data has synced, upload the week's FanDuel salary file under More >
   Admin Tools > NFL Data Admin > Salary imports.
4. Set [`base_url`](docs/configuration.md) to your public address, because
   invite links use it. Then invite everyone else from More > Invites. If email
   isn't set up, copy each invite link and send it yourself.

## Where the details are

- [Configuration](docs/configuration.md): settings, secrets, email and backups.
- [Deploy with Docker](docs/deploy-with-docker.md) and
  [Deploy with Nix](docs/deploy-with-nix.md): running it on a server.
- [NFL data sources](docs/nfl-data-sources.md): where stats, projections and
  live scores come from.

## Status

2026 is our first season. It's been shown to work, and we're working towards a
stable release.

## Development

Sunday Slate is written in Rust with axum, HTMX, Alpine.js and SQLite. The dev
shell includes the toolchain and the project's tools, and also works on Apple
Silicon Macs:

```sh
git clone https://github.com/sunday-slate/sunday-slate
cd sunday-slate
nix develop
just db-migrate     # create the databases in ./storage
just dev            # dev server with live rebuilds (`just serve` skips bacon's TUI)
just test           # Rust tests
just lint           # formatting and clippy
just docs           # docs site at localhost:8000
```

`just dev` and `just serve` listen on your local network, so you can try the
app on a phone. `just --list` shows the other commands.

Two optional secrets turn on extra features: `SUNDAY_SLATE_TANK01_API_KEY` for
live scoring, and `SUNDAY_SLATE_SMTP_PASSWORD`, with the SMTP settings, for
email. Export them before `just dev`. See
[Configuration](docs/configuration.md#secrets).

To run a release build from source:

```sh
SQLX_OFFLINE=true cargo run --release -p sunday-slate
```

The code is split into these crates in `crates/`:

- `sunday-slate`: the web app and server.
- `nfl-data`: players, slates, salaries and scoring, and the NFL data admin.
- `nflverse-data`: syncs and caches nflverse data, and includes the `nfl-sync`
  tool.
- `fanduel-data`: parses and stores FanDuel salary files.
- `tank01-data`: polls Tank01 for live data, with capture and replay.
- `nfl-model`: shared NFL records and Eastern-time helpers.
- `utils`: shared credentials and background-job helpers.

## Ideas and bugs

One developer builds Sunday Slate. We aren't accepting pull requests for now,
but ideas for improvement and bug reports are welcome as
[GitHub issues](https://github.com/sunday-slate/sunday-slate/issues).

## License

The code is licensed under the
[GNU Affero General Public License v3.0 or later](https://spdx.org/licenses/AGPL-3.0-or-later.html)
(SPDX-License-Identifier: AGPL-3.0-or-later); see [LICENSE](LICENSE). Everything
under [`docs/`](docs/) is licensed under
[Creative Commons Attribution-ShareAlike 4.0 International](https://creativecommons.org/licenses/by-sa/4.0/);
see [docs/LICENSE](docs/LICENSE).

Sunday Slate isn't affiliated with the NFL, nflverse or Tank01.
