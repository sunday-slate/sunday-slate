# Development

For the dev shell, common commands and crate layout, see
[Development](https://github.com/sunday-slate/sunday-slate/blob/main/README.md#development) in the README. `just --list` shows all
commands.

We aren't accepting pull requests for now, but ideas for improvement and bug
reports are welcome as
[GitHub issues](https://github.com/sunday-slate/sunday-slate/issues).

API docs: [nfl-data](https://docs.sundayslate.org/rustdoc/nfl_data/),
[nflverse-data](https://docs.sundayslate.org/rustdoc/nflverse_data/),
[fanduel-data](https://docs.sundayslate.org/rustdoc/fanduel_data/),
[tank01-data](https://docs.sundayslate.org/rustdoc/tank01_data/),
[nfl-model](https://docs.sundayslate.org/rustdoc/nfl_model/) and
[utils](https://docs.sundayslate.org/rustdoc/utils/). To build them locally, run
`just rustdoc`.

## Configuration

`just dev` and `just serve` read [settings and secrets](configuration.md) from the
environment. They listen on all interfaces on port 3000; to use another port, run
`just dev 4000`. The public URL defaults to the machine's LAN address; to change
it, set `SUNDAY_SLATE_BASE_URL`.

Data is stored in `./storage`. The server syncs the nflverse cache automatically.
The cache holds one season.

## Documentation

The pages are Markdown files in `docs/`. `just docs` serves them at
<http://localhost:8000> with live reload. `just docs-build` runs the same strict
build as CI. Changes are published when pushed to `main`.
