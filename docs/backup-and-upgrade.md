# Backup and upgrade

A backup is a copy of the whole [storage folder](configuration.md#storage-folder),
made while the server is stopped. Do not copy only the `.db` files: recent changes
can be in the `-wal` files next to them.

Back up before every upgrade. Database migrations run at startup, and older
versions do not start on migrated databases. To downgrade, restore the backup made
before the upgrade. Changes made after the backup are lost.

## Docker

These commands work with a volume or a host folder. With Compose, replace
`sunday-slate` with the container name shown by `docker compose ps -a`.

### Backup

The backup is saved in the current folder:

```sh
docker stop sunday-slate
docker run --rm --volumes-from sunday-slate -v "$PWD:/backup" alpine \
  cp -a /data "/backup/sunday-slate-$(date +%F-%H%M)"
docker start sunday-slate
```

### Restore

Restoring replaces all current data. Change the example backup name to yours:

```sh
docker stop sunday-slate
docker run --rm --volumes-from sunday-slate -v "$PWD:/backup" alpine \
  sh -c 'cd /backup/sunday-slate-2027-01-08-0930 && rm -rf /data/* && cp -a . /data'
docker start sunday-slate
```

### Upgrade

Back up, then replace the container, using the same options as before:

```sh
docker pull ghcr.io/sunday-slate/sunday-slate:latest
docker rm -f sunday-slate
docker run ... ghcr.io/sunday-slate/sunday-slate:latest
```

With Compose:

```sh
docker compose pull
docker compose up -d
```

### Downgrade

Follow the restore steps, but leave out `docker start`. Then replace the
container, using the old version as the tag:

```sh
docker rm sunday-slate
docker run ... ghcr.io/sunday-slate/sunday-slate:0.3.0
```

With Compose, restore the same way, then set the old version in the `image` line of
`compose.yaml` and run `docker compose up -d`.

## NixOS

### Backup

The backup is saved in the current folder:

```sh
sudo systemctl stop sunday-slate
sudo cp -a /var/lib/sunday-slate/storage "sunday-slate-$(date +%F-%H%M)"
sudo systemctl start sunday-slate
```

### Restore

Restoring replaces all current data. Change the example backup name to yours:

```sh
sudo systemctl stop sunday-slate
sudo rm -rf /var/lib/sunday-slate/storage
sudo cp -a sunday-slate-2027-01-08-0930 /var/lib/sunday-slate/storage
sudo systemctl start sunday-slate
```

### Upgrade

Back up, then set the new version in the input URL in `flake.nix` and run
`sudo nixos-rebuild switch`:

```nix
inputs.sunday-slate.url = "github:sunday-slate/sunday-slate/v0.3.0";
```

### Downgrade

Follow the restore steps, but leave out `systemctl start`. Then set the old version
in the input URL and run `sudo nixos-rebuild switch`.
