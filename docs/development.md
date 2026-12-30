# Development

For the dev shell, common commands and crate layout, see
[Development](https://github.com/sunday-slate/sunday-slate/blob/main/README.md#development) in the README. `just --list` shows all
commands.

We aren't accepting pull requests for now, but ideas for improvement and bug
reports are welcome as
[GitHub issues](https://github.com/sunday-slate/sunday-slate/issues).

API docs: [sunday-slate](https://docs.sundayslate.org/rustdoc/sunday_slate/),
[nfl-data](https://docs.sundayslate.org/rustdoc/nfl_data/),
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

To fix the server's clock, set `SUNDAY_SLATE_NOW` to a time such as
`2026-12-20T19:00:00Z`.

## Tank01 captures

`just tank01-capture` records upcoming games for test fixtures into
`storage/captures/`. Its arguments are a capture name and, for each game, the
nflverse ID, Tank01 ID and kickoff time. All games must be on the same Eastern
date.

```sh
just tank01-capture 2026_15_SF_LAC \
  --game 2026_15_SF_LAC,20261217_SF@LAC,2026-12-18T01:15:00Z
```

It requires `SUNDAY_SLATE_TANK01_API_KEY`. Recording starts 10 minutes before the
first kickoff and stops about 15 minutes after the last game ends. Recorded
headers include RapidAPI request IDs, so copy only the response bodies into
fixtures.

## Documentation

The pages are Markdown files in `docs/`. `just docs` serves them at
<http://localhost:8000> with live reload. `just docs-build` runs the same strict
build as CI. Changes are published when pushed to `main`.
