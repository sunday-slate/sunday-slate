# Deploy with Docker

Each release is published as `ghcr.io/sunday-slate/sunday-slate` for amd64 and
arm64 Linux. The `latest` tag is the newest release. To pin a version, use its
number as the tag, such as `:0.3.0`. The app runs in one container and keeps its
data in a volume at `/data`.

## Run

```sh
docker run -d --name sunday-slate --restart unless-stopped \
  -p 127.0.0.1:3000:3000 \
  -v sunday-slate:/data \
  -e SUNDAY_SLATE_BASE_URL=http://localhost:3000 \
  ghcr.io/sunday-slate/sunday-slate:latest
```

With Compose, save the example [compose.yaml](https://github.com/sunday-slate/sunday-slate/blob/main/compose.yaml) and run
`docker compose up -d` in the same folder.

Open <http://localhost:3000> and create the admin account. The first account
created becomes the admin, so create it before sharing the address. For a remote
server, forward the port with `ssh -L 3000:localhost:3000 you@server` and open the
same address.

## HTTPS and network access

For public access, run an HTTPS reverse proxy on the same machine
([Caddy example](configuration.md#public-url)) and set `SUNDAY_SLATE_BASE_URL` to
the `https://` address.

For access on a trusted local network without HTTPS, publish the port with
`-p 3000:3000` and set `SUNDAY_SLATE_BASE_URL` to the server's address, such as
`http://192.168.1.20:3000`.

To apply the change, remove the container with `docker rm -f sunday-slate` and run
it again with the new options. The data stays in the volume. With Compose, edit
`compose.yaml` and run `docker compose up -d`.

## Configuration

Pass the environment variables listed in [Configuration](configuration.md) with
`-e`, or mount a `config.toml` at `/etc/sunday-slate/config.toml`. The image sets
`SUNDAY_SLATE_BIND_ADDR` to `0.0.0.0:3000` and `SUNDAY_SLATE_STORAGE_DIR` to
`/data`, so don't override them.

To read the SMTP password or Tank01 key from a file, mount the file and set the
matching `_FILE` variable. The example `compose.yaml` includes commented-out
settings for this, using Compose secrets.

## Storage

All server data is in `/data`; the files are listed in
[Configuration](configuration.md#storage-folder). Keep the volume when replacing
the container, and back it up. Stop the container before copying the databases so
the copy is consistent.

The server runs as user and group 1000. A host folder mounted at `/data` must be
writable by that user, and mounted secret files must be readable by it.

```sh
mkdir storage && sudo chown 1000:1000 storage
docker run ... -v "$PWD/storage:/data" ghcr.io/sunday-slate/sunday-slate:latest
```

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

## Logs

View the logs with `docker logs sunday-slate` or `docker compose logs`. To change
the log level, see [Logs](configuration.md#logs). `docker ps` shows the container
as `healthy` when the server is responding.

## Build from source

Building the image from `main` requires [Nix](https://nixos.org/download/) with
flakes enabled. The image loads as `sunday-slate:latest`.

```sh
nix build github:sunday-slate/sunday-slate#container
docker load < result
```
