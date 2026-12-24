# Deploy with Nix

The flake provides a Sunday Slate package for **x86-64 and arm64 Linux** and a
NixOS service module, which is checked on x86-64 only. There is no binary cache
for the project, so the first build compiles from source.

## NixOS service

Add the flake input:

```nix
inputs.sunday-slate.url = "github:sunday-slate/sunday-slate";
```

Then import and enable the module:

```nix
{ inputs, ... }:
{
  imports = [ inputs.sunday-slate.nixosModules.default ];

  services.sunday-slate = {
    enable = true;
    settings = {
      base_url = "https://slate.example.com";
      # bind_addr = "0.0.0.0:3000"; # if serving without a local reverse proxy
    };
    # Optional secrets, for example sops-nix paths:
    # smtpPasswordFile = config.sops.secrets."sunday-slate/smtp-password".path;
    # tank01ApiKeyFile = config.sops.secrets."sunday-slate/tank01-api-key".path;
  };
}
```

The service runs as the `sunday-slate` user in `/var/lib/sunday-slate`, so
databases and media go in `/var/lib/sunday-slate/storage` (the default
`storage_dir`). Migrations run at startup. Back up the storage folder as
described in [Configuration](configuration.md#storage-folder); the nflverse
cache can be rebuilt. The service listens on `127.0.0.1:3000` by default. To
expose it, set up a reverse proxy or firewall rules separately.

The module has five options: `enable`, `package`, `settings`,
`smtpPasswordFile` and `tank01ApiKeyFile`. `settings` uses the same names and
structure as
[config.example.toml](https://github.com/sunday-slate/sunday-slate/blob/main/config.example.toml);
[Configuration](configuration.md) lists every setting. Settings you leave out
use the application defaults: NFL data refreshes hourly and the season follows
the date.

## Secrets

Don't put passwords or keys in `settings`. Generated configuration ends up in
the world-readable Nix store, and the module rejects them. Point
`smtpPasswordFile` and `tank01ApiKeyFile` at files outside the store, such as
sops-nix or agenix secret paths. Use **quoted strings** or `.path` values, not
Nix path literals. Each file holds only the secret; one trailing newline is
ignored.

systemd reads the files as root with `LoadCredential` and passes them to the
service through `SUNDAY_SLATE_SMTP_PASSWORD_FILE` and
`SUNDAY_SLATE_TANK01_API_KEY_FILE`, so the files can stay owned by root with
mode `0400`.

Set only the secrets you use. For SMTP, also set `smtp.host` and
`smtp.username` in `settings`, and `smtp.port` if it isn't 587.

Without SMTP, no email leaves the server. Password resets and other messages
stay in memory until restart, and only a signed-in admin can read them at
`/_dev/mail` to pass links on by hand. If no admin can sign in, see
[Reset a password](#reset-a-password).

### Upgrading from `environmentFile`

`environmentFile` has been removed, and evaluation fails if it is still set.

1. Put each secret in its own file and set `smtpPasswordFile` and
   `tank01ApiKeyFile`. Move any other settings the environment file set, such
   as `base_url` or the SMTP host and username, into `settings` under their new
   names. Then remove `environmentFile`.
2. Remove `SUNDAY_SLATE__NFLVERSE_GITHUB_TOKEN`; no token is needed.
3. Remove `database_url`, `media_dir` and the other `*_database_url` keys from
   `settings`. If they used the default `./storage` paths, the data stays where
   it is. If any pointed elsewhere, stop the service, back up, move the
   databases and the `media` folder into one folder using the names in
   [Configuration](configuration.md#storage-folder), and set `storage_dir` to
   that folder before starting again.
4. Remove `nflverse_sync_interval_secs` and `season` unless you want something
   other than an hourly refresh and a season based on the date.
5. If the environment file set `RUST_LOG`, set
   `systemd.services.sunday-slate.environment.RUST_LOG` instead.

[Changed settings](configuration.md#changed-settings) lists every rename.

## Build and verify

```sh
nix build github:sunday-slate/sunday-slate#sunday-slate
```

CI builds the package and checks that the module generates a systemd unit. It
does not boot a deployment. After enabling the service and running
`nixos-rebuild switch`, check it on the host:

```sh
systemctl status sunday-slate
journalctl -u sunday-slate -n 50
curl -fsSL http://127.0.0.1:3000/
```

Change the URL if you set a different bind address. There is no scheduled
update job, so update the flake lock yourself.

## Reset a password

If someone can't sign in and the server doesn't send email, set a new password
on the host. The module puts `sunday-slate` on the system `PATH`; run it as the
service user from the service's folder:

```sh
sudo -u sunday-slate sh -c \
  'cd /var/lib/sunday-slate && sunday-slate reset-password you@example.com'
```

The command asks for the new password twice without showing it. The service can
keep running: the new password works right away, the user is signed out
everywhere, and any reset link already emailed stops working.

## Logging

The service logs structured text to stdout, and systemd stores it in the
journal. Color codes are turned off when stdout is not a terminal, so
`journalctl` shows plain text.

`RUST_LOG` chooses which events are logged. If it is unset, empty or only
whitespace, the service uses:

```text
warn,sunday_slate=info,nfl_data=info,nflverse_data=info,tank01_data=info,fanduel_data=info,utils=info
```

Setting `RUST_LOG` **replaces** this default, so include any crate directives
you still want. An invalid value stops startup with an error naming the filter.
`RUST_LOG` is read only at startup: set
`systemd.services.sunday-slate.environment.RUST_LOG`, rebuild, and run
`systemctl restart sunday-slate`.

### Request IDs

Every HTTP request gets a UUID, an `http_request` span, and an `x-request-id`
response header. If the filter hides INFO but allows ERROR, the span is
recorded at ERROR level, so error events still include `request_id`, `method`
and `path`.

The `request completed` event is logged when response headers are ready,
before the body is sent. Its `duration_ms` is the time to headers, not to the
last byte. Streaming (SSE) responses are logged when they open, and errors
while sending a body are logged separately.

To find the log for a response, search for its request ID:

```sh
journalctl -u sunday-slate -o cat --grep='<request UUID>'
```

Server errors return a generic `Internal server error` body. The cause is in
the log event with the same ID.

### Logging request input (opt-in)

To debug a malformed submission, add this to `RUST_LOG`:

```text
...,sunday_slate::http_input=debug
```

This logs the query string and the first 8192 bytes of `application/json`,
`application/x-www-form-urlencoded` and `application/*+json` bodies, escaped,
with a `truncated` or `complete` flag. Logging does not change what handlers
receive. For multipart uploads, it logs only the filename, content type and
size.

It never logs headers, cookies, authorization values, response bodies, or the
query or body of routes that carry credentials: `/login`, `/logout`,
`/forgot-password`, `/reset-password`, `/setup`, `/invite`, `/invite/*` and
`/__test/login/*`. The commissioner's `/invites` page is not one of these, so
it is logged. Form and JSON bodies can contain personal data, so leave this
off in normal use.

### Background jobs

Background jobs (`background_job` spans for avatar fetches and nflverse syncs)
log when they start, how they ended, and how long they took. Snapshot updates
log `snapshot published` once the new snapshot is live, or
`snapshot update failed` if the update fails and the previous snapshot stays
in use.

To check logging on a production host, confirm the effective `RUST_LOG`,
restart the service if you are allowed to, load a page, and check that the
journal event has the same UUID as the `x-request-id` response header.
