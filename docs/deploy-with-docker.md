# Deploy with Docker

The Sunday Slate image runs the whole app in one container, with no separate
database or other services. Every database and uploaded image lives in one
volume mounted at `/data`.

Each release publishes the image for amd64 and arm64 Linux as
`ghcr.io/sunday-slate/sunday-slate`. The `latest` tag is the newest release. To
stay on one version, use its number as the tag, such as `:0.3.0`.

## Run with `docker run`

```sh
docker run -d --name sunday-slate --restart unless-stopped \
  -p 127.0.0.1:3000:3000 \
  -v sunday-slate:/data \
  -e SUNDAY_SLATE_BASE_URL=http://localhost:3000 \
  ghcr.io/sunday-slate/sunday-slate:latest
```

Open <http://localhost:3000> and create the admin account. Until it exists,
anyone who can reach the server can create it, so the example publishes the
port only on this machine. On a remote server, create the admin account first
(for example through `ssh -L 3000:localhost:3000 you@server`),
then serve it through an HTTPS reverse proxy (see [HTTPS](#https)). Publish
plain HTTP on every interface (`-p 3000:3000`) only on a trusted local
network. Also set
`SUNDAY_SLATE_BASE_URL` to the address people use to reach it, such as
`https://slate.example.com`. The server applies database migrations and starts
fetching NFL data on its own at startup.

## Run with Compose

The repository has an example
[compose.yaml](https://github.com/sunday-slate/sunday-slate/blob/main/compose.yaml).
Copy it, set `SUNDAY_SLATE_BASE_URL`, and start it with
`docker compose up -d`.

## Storage

Everything the server keeps is in `/data`; the files are listed in
[Configuration](configuration.md#storage-folder). Keep that volume when you
replace the container, and back it up. Stop the container before copying the
databases so the copy is consistent.

The server runs as user and group `1000`, not root, so anything you mount
into the container must be readable or writable by that user. A new named volume gets the
right owner automatically. To use a host folder instead, make it writable by
that user first:

```sh
mkdir storage && sudo chown 1000:1000 storage
docker run ... -v "$PWD/storage:/data" ghcr.io/sunday-slate/sunday-slate:latest
```

Or keep the folder owned by you and add `--user "$(id -u):$(id -g)"`.

## Configuration

Configure the container with environment variables, using the names in
[Configuration](configuration.md). The image sets two of them:

| Variable | Image value |
| --- | --- |
| `SUNDAY_SLATE_BIND_ADDR` | `0.0.0.0:3000` |
| `SUNDAY_SLATE_STORAGE_DIR` | `/data` |

To serve on another container port, change `SUNDAY_SLATE_BIND_ADDR` and the
port mapping together.

If you prefer a file, mount `config.toml` read-only at
`/etc/sunday-slate/config.toml`. Environment variables override the file, so
the two settings above stay as the image sets them unless you also pass the
variables.

## Secrets

Both secrets are optional and nothing secret is built into the image. Pass them
as variables:

```sh
docker run ... -e SUNDAY_SLATE_TANK01_API_KEY=... ghcr.io/sunday-slate/sunday-slate:latest
```

Or keep them in files and point the `_FILE` variables at them, for example
with Compose secrets, which appear under `/run/secrets/`. The example
`compose.yaml` shows how. Each file holds only the secret. For SMTP, also set `SUNDAY_SLATE_SMTP_HOST` and
`SUNDAY_SLATE_SMTP_USERNAME`; see [Configuration](configuration.md#secrets).

## HTTPS

The container serves plain HTTP. Put a reverse proxy such as Caddy or nginx in
front of it for HTTPS, and set `SUNDAY_SLATE_BASE_URL` to the `https://`
address. Signing in over plain HTTP then stops working; see
[Public URL](configuration.md#public-url).

## Health and logs

The image has a health check: Docker periodically runs
`sunday-slate healthcheck`, which asks the server for `/healthz`.
`docker ps` shows the container as `healthy` once the server answers.
Reverse proxies and monitors can request `/healthz` directly; it answers `ok`.

The server logs to stdout, so `docker logs sunday-slate` shows them. Set
`RUST_LOG` to change what is logged; see
[Logging](deploy-with-nix.md#logging) for the default filter and request IDs.

## Upgrade

Back up the volume, pull the new image, then replace the container:

```sh
docker pull ghcr.io/sunday-slate/sunday-slate:latest
docker stop sunday-slate && docker rm sunday-slate
# Use the same options as before.
docker run ... ghcr.io/sunday-slate/sunday-slate:latest
```

With Compose:

```sh
docker compose pull
docker compose up -d
```

The server applies any new migrations when it starts.

## Build the image with Nix

To run code that isn't released, build the image with
[Nix](https://nixos.org/download/) (flakes enabled) and load it:

```sh
nix build github:sunday-slate/sunday-slate#container
docker load < result
```

This builds the image for the machine you build on. To build the arm64 image
on an amd64 machine, use `#container-aarch64` instead; it cross-compiles, so
no emulation is needed. Either way the image loads as `sunday-slate:latest`;
use that name in place of `ghcr.io/sunday-slate/sunday-slate:latest`.
