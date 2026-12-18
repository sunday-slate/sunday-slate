# Sunday Slate

Season-long DFS-style fantasy football for friends and family. Community-owned, 
privacy-first alternative to the large sportsbook-owned model.

Self-hostable and fully open source via AGPL-3.0. No tricks. No "pro" version. 

Built with Rust (axum), HTMX, Alpine.js and backed by SQLite.

## Status

This is very much in active development. The initial commit was a spike to get
the app in hands of friends and family at the start of the NFL season. It's
largely feature complete but certainly not bug free.

While everything here was steered by me, large chunks of implementation were done
via agents. The goal over the next few weeks is to audit and refactor the code
in to something to build from moving forward. 

Once the expunging of any slop is complete, I'll release a stable version. Until
then, it's low risk to use but it's entirely *your* risk if you do so.

## Documentation

See [Documentation](https://docs.sundayslate.org).

Docs are published from the source in [docs/](./docs)


## Development

The [Nix flake](flake.nix) provides a dev shell with the Rust toolchain and the
project's build, database and docs tools. With Nix installed and flakes enabled:

```sh
nix develop         # enter the dev shell
just db-migrate
just dev            # or `just serve 3000` for no bacon TUI
just docs           # serve the docs site at localhost:8000
just rustdoc        # build and open API docs for all workspace crates, without dependency docs
```

`just --list` shows the useful commands.

Both secrets are optional. Without `SUNDAY_SLATE_TANK01_API_KEY` the app runs on
nflverse data, with live scoring, injury reports and Tank01 projections off. To
work on those, export your own [Tank01](https://rapidapi.com/tank01/api/tank01-nfl-live-in-game-real-time-statistics-nfl)
RapidAPI key as `SUNDAY_SLATE_TANK01_API_KEY` (or put it in a file named by
`SUNDAY_SLATE_TANK01_API_KEY_FILE`) before `just dev`. The SMTP password works
the same way. See [docs/configuration.md](docs/configuration.md#secrets).

## License

### Code
All source code in this repository is licensed under the
**GNU Affero General Public License v3.0 or later**
([AGPL-3.0-or-later](https://spdx.org/licenses/AGPL-3.0-or-later.html)).

See [LICENSE](./LICENSE) for the full text.

SPDX-License-Identifier: AGPL-3.0-or-later

### Documentation
All files under [`docs/`](./docs/) are licensed under the
**Creative Commons Attribution-ShareAlike 4.0 International License**
([CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/)).

See [docs/LICENSE](./docs/LICENSE) for the full text.