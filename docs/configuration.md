# Configuration

Sunday Slate runs without any configuration. Start the server in an empty
folder and it creates `./storage`, fetches NFL data in the background, and
shows the setup page at <http://localhost:3000>. On a real server, set its
public URL (`base_url`), and add email and live scoring if you want them.

## Where settings come from

Each setting uses the first value it finds:

1. an environment variable, such as `SUNDAY_SLATE_BASE_URL`
2. `config.toml` in the folder the server runs from
   (see [config.example.toml](https://github.com/sunday-slate/sunday-slate/blob/main/config.example.toml))
3. the built-in default

The [container image](deploy-with-docker.md#configuration) presets some of
these variables.

An empty variable counts as unset. `config.toml` is for non-secret settings
only. The server refuses to start, and says why, if it finds an unknown key in
`config.toml`, an unknown `SUNDAY_SLATE_*` variable, or an old setting name.

| `config.toml` key | Environment variable | Default |
| --- | --- | --- |
| `base_url` | `SUNDAY_SLATE_BASE_URL` | `http://localhost:3000` |
| `bind_addr` | `SUNDAY_SLATE_BIND_ADDR` | `127.0.0.1:3000` |
| `storage_dir` | `SUNDAY_SLATE_STORAGE_DIR` | `./storage` |
| `season` | `SUNDAY_SLATE_SEASON` | Based on the date (see [Season](#season)) |
| `nflverse_sync_interval_secs` | `SUNDAY_SLATE_NFLVERSE_SYNC_INTERVAL_SECS` | `3600` (hourly); `0` turns it off |
| `mail_from` | `SUNDAY_SLATE_MAIL_FROM` | The SMTP username, if it is an email address |
| `smtp.host` | `SUNDAY_SLATE_SMTP_HOST` | Unset: no email is sent |
| `smtp.port` | `SUNDAY_SLATE_SMTP_PORT` | `587` (`465` uses implicit TLS) |
| `smtp.username` | `SUNDAY_SLATE_SMTP_USERNAME` | Required if `smtp.host` is set |
| `live_dev_feed` | `SUNDAY_SLATE_LIVE_DEV_FEED` | `false` (development only) |
| `live_dev_feed_tick_ms` | `SUNDAY_SLATE_LIVE_DEV_FEED_TICK_MS` | `3000` |
| — | `SUNDAY_SLATE_NOW` | Unset; fixes the clock for development |

### Public URL

`base_url` is the address people use to reach the site, and links in emails
start with it. With an `https://` address, sign-in works only over HTTPS. Use an
`http://` address only on a trusted local network.

### Storage folder

`storage_dir` holds:

- `sunday-slate.db`
- `sunday-slate-sessions.db`
- `fanduel-data.db`
- `nfl-data.db`
- `nflverse-cache.db`
- `media/`

If the folder is missing, the server creates it, readable only by its owner.
The path must not contain `?`, `#` or `%`. Back up everything in it except
`nflverse-cache.db`, which can be rebuilt, and `sunday-slate-sessions.db`.

If you used the old database settings to keep files somewhere else, stop the
server and move them into one folder with these names:

| Old setting | New name |
| --- | --- |
| `database_url` | `sunday-slate.db` (its `-sessions` file becomes `sunday-slate-sessions.db`) |
| `nflverse_database_url` | `nflverse-cache.db` |
| `fanduel_database_url` | `fanduel-data.db` |
| `nfl_data_database_url` | `nfl-data.db` |
| `media_dir` | `media/` |

### Season

The season is based on the date and rolls over on **June 1**, so January
through May count as the previous year's season. The new schedule is out by
June, and a finished league keeps its standings through the spring. Set
`season` to override it.

### NFL data refresh

The server refreshes the nflverse cache every hour. At startup, it syncs right
away if the cache has never synced or the last sync is older than the
interval. Otherwise it waits for the rest of the interval, so restarting does
not trigger an extra sync.

Each sync makes 5 GitHub API requests (one per dataset) and downloads only
changed files. GitHub allows 60 unauthenticated requests per hour per IP
address, which leaves room for a startup sync and several manual syncs from the
admin page. If GitHub refuses a sync, the cached data stays, the admin sync
page shows the error, and the next refresh tries again.

## Secrets

Both secrets are optional:

| Secret | Variable | File variable |
| --- | --- | --- |
| SMTP password | `SUNDAY_SLATE_SMTP_PASSWORD` | `SUNDAY_SLATE_SMTP_PASSWORD_FILE` |
| Tank01 API key | `SUNDAY_SLATE_TANK01_API_KEY` | `SUNDAY_SLATE_TANK01_API_KEY_FILE` |

Set the variable, or set the `_FILE` variable to the path of a file containing
the secret (for Docker secrets or systemd credentials). Setting both is an
error. One trailing newline in the file is ignored. The server rejects secrets
in `config.toml`.

For development, `just dev` and `just serve` pass your environment through to
the server, so export the variables in your shell first, for example
`export SUNDAY_SLATE_TANK01_API_KEY=...`.

## Changed settings

Older releases used `SUNDAY_SLATE__*` names with double underscores, a separate
setting for each database, and a `.env` file. If the server finds an old name,
it stops and names the replacement. It never prints the old value.

| Old | New |
| --- | --- |
| `database_url`, `SUNDAY_SLATE__DATABASE_URL` | `storage_dir`, `SUNDAY_SLATE_STORAGE_DIR` |
| `nflverse_database_url`, `SUNDAY_SLATE__NFLVERSE_DATABASE_URL` | `storage_dir`, `SUNDAY_SLATE_STORAGE_DIR` |
| `fanduel_database_url`, `SUNDAY_SLATE__FANDUEL_DATABASE_URL` | `storage_dir`, `SUNDAY_SLATE_STORAGE_DIR` |
| `nfl_data_database_url`, `SUNDAY_SLATE__NFL_DATA_DATABASE_URL` | `storage_dir`, `SUNDAY_SLATE_STORAGE_DIR` |
| `media_dir`, `SUNDAY_SLATE__MEDIA_DIR` | `storage_dir`, `SUNDAY_SLATE_STORAGE_DIR` (media is `<storage_dir>/media`) |
| `nflverse_github_token`, `SUNDAY_SLATE__NFLVERSE_GITHUB_TOKEN` | Removed; nflverse data needs no token. Only warns. |
| `GITHUB_TOKEN` (`nfl-sync`) | Removed |
| `NFLVERSE_DATABASE_URL`, `--database-url` (`nfl-sync`) | `--storage-dir`, `SUNDAY_SLATE_STORAGE_DIR`, or `storage_dir` in `config.toml` |
| `--earliest-season`, `NFLVERSE_EARLIEST_SEASON` (`nfl-sync`) | `--season` or `SUNDAY_SLATE_SEASON`; the cache keeps only that season |
| `tank01_api_key` in `config.toml`, `SUNDAY_SLATE__TANK01_API_KEY` | `SUNDAY_SLATE_TANK01_API_KEY` or `SUNDAY_SLATE_TANK01_API_KEY_FILE` |
| `smtp.password` in `config.toml`, `SUNDAY_SLATE__SMTP__PASSWORD` | `SUNDAY_SLATE_SMTP_PASSWORD` or `SUNDAY_SLATE_SMTP_PASSWORD_FILE` |
| `SUNDAY_SLATE__SMTP__HOST`, `__PORT`, `__USERNAME` | `SUNDAY_SLATE_SMTP_HOST`, `_PORT`, `_USERNAME` |
| Every other `SUNDAY_SLATE__NAME` | `SUNDAY_SLATE_NAME` (one underscore) |
| `season` default `2026` | Based on the date |
| `nflverse_sync_interval_secs` default `0` (off) | `3600` (hourly) |
| `mail_from` default `no-reply@example.com` | The SMTP username, if it is an email address |
| `config.json`, `config.yaml` and other formats | `config.toml` only |
| `.env` and `.env.example` | Environment variables or `_FILE` |
| NixOS `environmentFile` | `smtpPasswordFile` and `tank01ApiKeyFile`; see [Deploy with Nix](deploy-with-nix.md) |
