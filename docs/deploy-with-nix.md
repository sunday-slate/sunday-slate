# Deploy with Nix

The flake provides a NixOS module that runs Sunday Slate as a systemd service.
The package supports x86-64 and arm64 Linux. The service is tested on x86-64
only.

To run the server with Nix on other Linux distributions, see
[Nix](https://github.com/sunday-slate/sunday-slate/blob/main/README.md#nix) in the README.

## Binary cache

The `main-builds` release on GitHub is a signed Nix binary cache with the newest
20 `main` builds, for x86-64 Linux only. Anything else, including arm64 and older
versions, compiles from source.

To use the cache on NixOS, add it to `configuration.nix`:

```nix
nix.settings = {
  substituters = [ "https://github.com/sunday-slate/sunday-slate/releases/download/main-builds" ];
  trusted-public-keys = [ "sunday-slate-main-builds-1:CSpgkUVR6e3n6wivyIyhjMTJ1p3Jq7Tbuisp8GscG7s=" ];
};
```

Run `nixos-rebuild switch` before enabling the service, because the settings apply
only to later builds.

By default, the module builds the package with your nixpkgs, which doesn't match
the cached build. To use the cached build, also add
`{ services.sunday-slate.package = sunday-slate.packages.x86_64-linux.default; }`
to `modules` in the `flake.nix` below.

On other distributions, add the same values to `extra-substituters` and
`extra-trusted-public-keys` in `/etc/nix/nix.conf`, then restart the Nix daemon.

## NixOS service

Add the input and the module to `flake.nix`:

```nix
{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.sunday-slate.url = "github:sunday-slate/sunday-slate";

  outputs = { nixpkgs, sunday-slate, ... }: {
    nixosConfigurations.myhost = nixpkgs.lib.nixosSystem { # your hostname
      system = "x86_64-linux";
      modules = [
        ./configuration.nix
        sunday-slate.nixosModules.default
      ];
    };
  };
}
```

This input follows `main`. To pin a release, add its tag to the URL, such as
`github:sunday-slate/sunday-slate/v0.3.0`.

Enable the service in `configuration.nix`. This example also configures Caddy as
an HTTPS reverse proxy:

```nix
{ config, ... }:
{
  services.sunday-slate = {
    enable = true;
    settings = {
      base_url = "https://slate.example.com";
      # smtp.host = "smtp.example.com";
      # smtp.username = "slate@example.com";
    };
    # smtpPasswordFile = config.sops.secrets."sunday-slate/smtp-password".path;
    # tank01ApiKeyFile = config.sops.secrets."sunday-slate/tank01-api-key".path;
  };

  services.caddy = {
    enable = true;
    virtualHosts."slate.example.com".extraConfig = "reverse_proxy localhost:3000";
  };
  networking.firewall.allowedTCPPorts = [ 80 443 ];
}
```

Run `nixos-rebuild switch`, then open the site and create the admin account. The
first account created becomes the admin, so create it before sharing the address.

`settings` accepts every setting in the [Configuration](configuration.md) table,
by its `config.toml` name.

## Secrets

`settings` is written to the Nix store, which is world-readable. Store the SMTP
password and Tank01 key in files outside the store, for example with sops-nix or
agenix, and set `smtpPasswordFile` and `tank01ApiKeyFile` to their paths as
strings. The files can be owned by root with mode `0400`.

After changing a secret file, run `systemctl restart sunday-slate`.

## Storage and updates

The service runs as the `sunday-slate` user and stores its data in
`/var/lib/sunday-slate/storage`.

To back it up or upgrade, see [Backup and upgrade](backup-and-upgrade.md).

## Logs

View the logs with `journalctl -u sunday-slate`. To change the
[log level](configuration.md#logs), set
`systemd.services.sunday-slate.environment.RUST_LOG` and rebuild.

## Upgrading from `environmentFile`

Version 0.2.0 removed `environmentFile`. To upgrade:

1. Store the SMTP password and Tank01 key in separate files, and set
   `smtpPasswordFile` and `tank01ApiKeyFile`.
2. Move the other variables into `settings`. Move `RUST_LOG` to
   `systemd.services.sunday-slate.environment`.
3. Remove `environmentFile`, and remove the `*_database_url` keys, `media_dir` and
   `nflverse_github_token` from `settings`.

If the databases are not in `/var/lib/sunday-slate/storage`, move them there
first, as described in [Changed settings](configuration.md#changed-settings).
