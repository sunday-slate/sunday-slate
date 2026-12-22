{
  description = "Sunday Slate";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      lib = nixpkgs.lib;
      linuxSystems = [ "x86_64-linux" "aarch64-linux" ];
      # tailwindcss runs during the build, so a cross build takes it from the
      # build machine's package set; pkgsCross's buildPackages copy wraps it in
      # the target's bash.
      mkPackages = { pkgs, buildPkgs ? pkgs }: rec {
        sunday-slate = pkgs.callPackage ./nix/package.nix {
          src = self;
          tailwindcss = buildPkgs.tailwindcss_4;
        };
        container = pkgs.callPackage ./nix/container.nix { inherit sunday-slate; };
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
                bacon
                cargo-deny
                cargo-machete
                cargo-outdated
                uv # for datasette. replace with datasette pkg and update justfile call when upstream fixed
                python3Packages.mkdocs-material # docs previewer/build, see justfile 'docs' recipes
              ]
              # .cargo/config.toml links with `-fuse-ld=mold` on Linux; mold is
              # Linux-only, so keep it out of the darwin shell.
              ++ nixpkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [ mold ];
          };
        }
      );

      packages = lib.genAttrs linuxSystems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          packages = mkPackages { inherit pkgs; };
        in
        packages // { default = packages.sunday-slate; }
        # Builds the arm64 image on an amd64 machine without emulation.
        // lib.optionalAttrs (system == "x86_64-linux") {
          container-aarch64 = (mkPackages {
            pkgs = pkgs.pkgsCross.aarch64-multiplatform;
            buildPkgs = pkgs;
          }).container;
        });

      nixosModules.default = import ./nix/module.nix;

      checks.x86_64-linux =
        let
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
