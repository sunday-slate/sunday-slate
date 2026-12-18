{
  description = "Sunday Slate";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      pkgs = nixpkgs.legacyPackages.x86_64-linux;
      sunday-slate = pkgs.callPackage ./nix/package.nix {
        src = self;
        tailwindcss = pkgs.tailwindcss_4;
      };
    in {
      devShells = nixpkgs.lib.genAttrs [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ] (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in {
          default = pkgs.mkShell {
            packages = with pkgs;
              [
                rustup
                pkg-config
                sqlite
                sqlx-cli
                tailwindcss_4
                just
                secretspec # optional secrets for `just dev`; see secretspec.toml
                bacon
                cargo-deny
                cargo-machete
                cargo-outdated
                cargo-edit
                rust-analyzer
                typos-lsp
                uv # for datasette. replace with datasette pkg and update justfile call when upstream fixed
                python3Packages.mkdocs-material # docs previewer/build, see justfile 'docs' recipes
              ]
              # .cargo/config.toml links with `-fuse-ld=mold` on Linux; mold is
              # Linux-only, so keep it out of the darwin shell.
              ++ nixpkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [ mold ];
          };
        }
      );

      packages.x86_64-linux = {
        inherit sunday-slate;
        default = sunday-slate;
      };

      nixosModules.default = import ./nix/module.nix;

      checks.x86_64-linux =
        let
          lib = nixpkgs.lib;
          system = module: (lib.nixosSystem {
            system = "x86_64-linux";
            modules = [
              self.nixosModules.default
              {
                system.stateVersion = "26.05";
                services.sunday-slate.enable = true;
              }
              module
            ];
          }).config;
          unit = config: config.systemd.units."sunday-slate.service";
          plainSystem = system { };
          plain = unit plainSystem;
          withCredentials = unit (system {
            services.sunday-slate.smtpPasswordFile = "/run/secrets/smtp-password";
            services.sunday-slate.tank01ApiKeyFile = "/run/secrets/tank01-api-key";
          });
          has = text: lib.assertMsg (lib.hasInfix text withCredentials.text)
            "sunday-slate.service should contain ${text}";
        in {
          service-unit =
            assert lib.assertMsg
              (builtins.pathExists "${plainSystem.services.sunday-slate.package.src}/Cargo.lock")
              "Sunday Slate package source must include Cargo.lock";
            assert lib.assertMsg (!lib.hasInfix "LoadCredential" plain.text)
              "no credentials without secret files";
            plain.unit;
          credential-options =
            assert has "LoadCredential=smtp-password:/run/secrets/smtp-password";
            assert has "LoadCredential=tank01-api-key:/run/secrets/tank01-api-key";
            assert has "SUNDAY_SLATE_SMTP_PASSWORD_FILE=%d/smtp-password";
            assert has "SUNDAY_SLATE_TANK01_API_KEY_FILE=%d/tank01-api-key";
            withCredentials.unit;
        };
    };
}
