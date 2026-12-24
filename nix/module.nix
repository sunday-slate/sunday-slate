{ lib, pkgs, config, ... }:

let
  cfg = config.services.sunday-slate;
  format = pkgs.formats.toml { };
  configFile = format.generate "sunday-slate-config.toml" cfg.settings;

  # Each secret reaches the service as a systemd credential, which the app
  # reads through the matching *_FILE variable.
  secrets = lib.filter (secret: secret.file != null) [
    {
      file = cfg.smtpPasswordFile;
      credential = "smtp-password";
      variable = "SUNDAY_SLATE_SMTP_PASSWORD_FILE";
    }
    {
      file = cfg.tank01ApiKeyFile;
      credential = "tank01-api-key";
      variable = "SUNDAY_SLATE_TANK01_API_KEY_FILE";
    }
  ];

  secretFileOption = description: example: lib.mkOption {
    type = lib.types.nullOr lib.types.str;
    default = null;
    inherit example;
    description = ''
      Absolute path to a file holding the ${description}, such as a sops-nix
      or agenix secret path. systemd reads it as root and passes it to the
      service as a credential, so the file can stay readable only by root.
      Use a quoted string, not a Nix path literal, so the secret never enters
      the Nix store.
    '';
  };
in {
  imports = [
    (lib.mkRemovedOptionModule [ "services" "sunday-slate" "environmentFile" ] ''
      Use services.sunday-slate.smtpPasswordFile and tank01ApiKeyFile for
      secrets, and services.sunday-slate.settings for everything else. The
      GitHub token is no longer used.
    '')
  ];

  options.services.sunday-slate = {
    enable = lib.mkEnableOption "Sunday Slate server";

    package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.callPackage ./package.nix {
        src = ../.;
        tailwindcss = pkgs.tailwindcss_4;
      };
      description = "The Sunday Slate server package.";
    };

    settings = lib.mkOption {
      type = format.type;
      default = { };
      description = ''
        Non-secret config.toml settings, using the application's snake_case
        names. Omitted settings use application defaults. This file enters
        the Nix store; provide secrets through smtpPasswordFile and
        tank01ApiKeyFile.
      '';
    };

    smtpPasswordFile = secretFileOption "SMTP password" "/run/secrets/sunday-slate/smtp-password";

    tank01ApiKeyFile = secretFileOption "Tank01 API key" "/run/secrets/sunday-slate/tank01-api-key";
  };

  config = lib.mkIf cfg.enable {
    assertions =
      map (secret: {
        assertion = lib.hasPrefix "/" secret.file && !lib.hasPrefix builtins.storeDir secret.file;
        message = "services.sunday-slate: ${secret.file} must be an absolute path outside the Nix store.";
      }) secrets
      ++ [
        {
          assertion = !(cfg.settings ? tank01_api_key) && !((cfg.settings.smtp or { }) ? password);
          message = "services.sunday-slate.settings must not hold secrets; use smtpPasswordFile and tank01ApiKeyFile.";
        }
      ];

    # For commands run by hand, such as `sunday-slate reset-password`.
    environment.systemPackages = [ cfg.package ];

    systemd.services.sunday-slate = {
      description = "Sunday Slate fantasy football server";
      wantedBy = [ "multi-user.target" ];
      after = [ "network-online.target" ];
      wants = [ "network-online.target" ];

      environment = lib.listToAttrs (map (secret:
        lib.nameValuePair secret.variable "%d/${secret.credential}") secrets);

      preStart = ''
        install -m 600 ${configFile} /var/lib/sunday-slate/config.toml
      '';

      serviceConfig = {
        User = "sunday-slate";
        Group = "sunday-slate";
        # The app's default storage_dir, ./storage, is /var/lib/sunday-slate/storage.
        WorkingDirectory = "/var/lib/sunday-slate";
        StateDirectory = "sunday-slate";
        StateDirectoryMode = "0700";
        ExecStart = "${cfg.package}/bin/sunday-slate";
        LoadCredential = map (secret: "${secret.credential}:${secret.file}") secrets;
        Restart = "on-failure";
        UMask = "0077";

        NoNewPrivileges = true;
        PrivateTmp = true;
        ProtectHome = true;
        ProtectSystem = "strict";
      };
    };

    users.users.sunday-slate = {
      isSystemUser = true;
      group = "sunday-slate";
    };
    users.groups.sunday-slate = { };
  };
}
