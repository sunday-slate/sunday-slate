# Sunday Slate

Sunday Slate is a self-hosted server for season-long fantasy football leagues.
Each team submits one lineup a week for the Sunday afternoon games.

[sundayslate.org](https://sundayslate.org) ·
[Documentation](https://docs.sundayslate.org) ·
[Changelog](CHANGELOG.md)

<img src="docs/img/leaderboard.png" width="300" alt="A week's leaderboard on a phone during the Sunday games, with each team's live score next to its projected finish">

## Installation

### Docker

Each release is published as a container image for x86-64 and arm64 Linux. See
[Deploy with Docker](docs/deploy-with-docker.md).

### NixOS

The flake includes a NixOS module. See [Deploy with Nix](docs/deploy-with-nix.md).

### Nix

On x86-64 or arm64 Linux with [Nix](https://nixos.org/download/) and flakes
enabled, run this in an empty folder:

```sh
nix run github:sunday-slate/sunday-slate
```

The server stores its data in `./storage` and listens on <http://localhost:3000>.
The first build compiles from source, except on x86-64 with the
[binary cache](docs/deploy-with-nix.md#binary-cache).

## First run

After installing, follow [First run](docs/first-run.md) to create the admin
account and the league.

## Documentation

- [Configuration](docs/configuration.md)
- [Backup and upgrade](docs/backup-and-upgrade.md)
- [NFL data](docs/nfl-data-sources.md)
- [Development](docs/development.md)

## Status

2026 is the first season. There is no stable release yet.

## Development

Sunday Slate is written in Rust with axum, HTMX, Alpine.js and SQLite. The Nix dev
shell provides the toolchain on Linux and Apple Silicon Macs:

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

`just --list` shows all commands. For settings and test data, see
[Development](docs/development.md).

To run a release build from source:

```sh
SQLX_OFFLINE=true cargo run --release -p sunday-slate
```

The crates are in `crates/`:

- `sunday-slate`: the web app and server.
- `nfl-data`: players, slates, salaries and scoring, live data from ESPN and
  Sleeper, and the NFL data admin.
- `nflverse-data`: syncs and caches nflverse data.
- `fanduel-data`: parses and stores FanDuel salary files.
- `tank01-data`: gets FanDuel salaries and projected points from Tank01, and stores
  the salaries.
- `nfl-model`: shared NFL records and Eastern-time helpers.
- `nfl-fakes`: local stand-ins for nflverse and other sources, for tests.
- `utils`: shared credentials and background-job helpers.

## Contributing

Report bugs and suggest features in
[GitHub issues](https://github.com/sunday-slate/sunday-slate/issues). Pull
requests are not accepted for now.

## License

The code is licensed under the
[GNU Affero General Public License v3.0 or later](https://spdx.org/licenses/AGPL-3.0-or-later.html)
(SPDX-License-Identifier: AGPL-3.0-or-later); see [LICENSE](LICENSE). Everything
under [`docs/`](docs/) is licensed under
[Creative Commons Attribution-ShareAlike 4.0 International](https://creativecommons.org/licenses/by-sa/4.0/);
see [docs/LICENSE](docs/LICENSE).

Sunday Slate isn't affiliated with the NFL, nflverse, ESPN, Sleeper or
Tank01.
