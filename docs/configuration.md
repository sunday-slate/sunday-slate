# Configuration

All settings are optional. For a server with other users, set the
[public URL](#public-url), and configure [email](#email) to send invites and
password resets.

Settings are read from environment variables and from `config.toml` in the
server's working directory ([example](https://github.com/sunday-slate/sunday-slate/blob/main/config.example.toml)). Environment
variables take precedence. Changes take effect after a restart. The server does
not start if it finds an unknown setting.

| `config.toml` | Environment variable | Default |
| --- | --- | --- |
| `base_url` | `SUNDAY_SLATE_BASE_URL` | `http://localhost:3000` |
| `bind_addr` | `SUNDAY_SLATE_BIND_ADDR` | `127.0.0.1:3000` |
| `storage_dir` | `SUNDAY_SLATE_STORAGE_DIR` | `./storage` |
| `smtp.host` | `SUNDAY_SLATE_SMTP_HOST` | none (email disabled) |
| `smtp.port` | `SUNDAY_SLATE_SMTP_PORT` | `587` |
| `smtp.username` | `SUNDAY_SLATE_SMTP_USERNAME` | none |
| `mail_from` | `SUNDAY_SLATE_MAIL_FROM` | the SMTP username |
| `season` | `SUNDAY_SLATE_SEASON` | the current season |
| `nflverse_sync_interval_secs` | `SUNDAY_SLATE_NFLVERSE_SYNC_INTERVAL_SECS` | `3600`; `0` disables it |

The default season changes the first time the server starts on or after June 1.

## Secrets

Secrets can't be set in `config.toml`. Set the variable, or set the `_FILE`
variable to the path of a file that contains the secret.

| Secret | Variable | File variable |
| --- | --- | --- |
| SMTP password | `SUNDAY_SLATE_SMTP_PASSWORD` | `SUNDAY_SLATE_SMTP_PASSWORD_FILE` |
| [Tank01](nfl-data-sources.md#tank01) API key | `SUNDAY_SLATE_TANK01_API_KEY` | `SUNDAY_SLATE_TANK01_API_KEY_FILE` |

## Public URL

`base_url` is the public address of the site, used in email and invite links. With
an `https://` address, login works only over HTTPS.

The server serves plain HTTP. For HTTPS, run a reverse proxy in front of it.
Example Caddyfile for [Caddy](https://caddyserver.com), which obtains certificates
automatically:

```text
slate.example.com {
    reverse_proxy localhost:3000
}
```

With nginx, set `client_max_body_size 6m;`. Team logos can be up to 5 MB, and the
nginx default limit is 1 MB.

## Email

The server sends invites and password resets by email. To enable email, set
`smtp.host`, `smtp.username` and the SMTP password. Port 465 uses implicit TLS;
all other ports require STARTTLS. If the SMTP username is not an email address,
also set `mail_from`.

Without email, copy invite links from the Invites page. For a password reset, the
user requests a reset with "Forgot your password?", and an admin copies the link
from `/_dev/mail`. Messages there are kept in memory until the server restarts.

## Storage folder

`storage_dir` contains all server data:

- `sunday-slate.db`: accounts, leagues, teams and lineups
- `fanduel-data.db`: imported FanDuel salaries
- `nfl-data.db`: weekly slates, player links and projections
- `media/`: team logos and player images
- `sunday-slate-sessions.db`: login sessions
- `nflverse-cache.db`: cached nflverse data

Back up everything in it except `nflverse-cache.db`, which can be rebuilt, and
`sunday-slate-sessions.db`.

## Logs

The server logs to standard output. The default level is `info` for Sunday Slate
and `warn` for libraries. To change it, set the `RUST_LOG` environment variable
and restart.

Each response has an `x-request-id` header, and log lines for the request include
the same ID. The cause of an "Internal server error" response is logged at `ERROR`
with that ID.

`RUST_LOG=debug` also logs form input, except on the login, password reset, setup
and invite acceptance pages. Use it only for debugging.

For health checks, `/healthz` returns `ok`.

## Changed settings

Settings were renamed in 0.2.0. If an old name is set, the server does not start,
and the error gives the new name.

Before 0.2.0, each database had its own path setting. All databases are now in the
[storage folder](#storage-folder), with the file names listed there. If the
databases have other paths or names, stop the server and move them, their `-wal`
files and the media folder before starting the new version. Otherwise the server
creates empty databases.
