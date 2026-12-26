# Deploy with Nix

The flake provides a NixOS module that runs Sunday Slate as a systemd service.
There is no binary cache, so the first build compiles from source. The package
supports x86-64 and arm64 Linux. The service is tested on x86-64 only.

To run the server with Nix on other Linux distributions, see
[Run it](https://github.com/sunday-slate/sunday-slate/blob/main/README.md#run-it) in the README.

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

Migrations run at startup. Back up the storage folder as described in
[Configuration](configuration.md#storage-folder); the nflverse cache can be
rebuilt. Updates are not automatic; to upgrade, update the flake lock and rebuild.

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
