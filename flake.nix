{
  description = "Posture – a beautiful control center for Sway";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs =
    { self, nixpkgs }:
    let
      forAllSystems = nixpkgs.lib.genAttrs [
        "x86_64-linux"
        "aarch64-linux"
      ];

      pkgsFor = system: nixpkgs.legacyPackages.${system};

      runtimeDepsFor =
        pkgs: with pkgs; [
          gtk4
          gtk4-layer-shell
          glib
          cairo
          pango
          harfbuzz
          gdk-pixbuf
          graphene
          hicolor-icon-theme
          adwaita-icon-theme
          # org.gnome.desktop.interface, which `theme::apps` writes the
          # appearance to for the desktop portal to serve.
          gsettings-desktop-schemas
          polkit
          pam
          # Audio: crates/services/src/audio.rs speaks the PulseAudio protocol to
          # PipeWire's pulse server instead of parsing `wpctl status`.
          libpulseaudio
          # Live frames on the GPU (crates/jump/src/jump/gpu.rs): EGL through libglvnd,
          # buffers through GBM.
          libglvnd
          libgbm
        ];
    in
    {
      overlays.default = final: prev: {
        posture = self.packages.${final.stdenv.hostPlatform.system}.posture;
      };

      # `programs.posture.enable`: docs/INSTALL.md.
      nixosModules.default = import ./nix/modules/nixos.nix self;

      packages = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
          # One derivation per crate (nix/package.nix): a rebuild compiles
          # only what changed.
          posturePkg = pkgs.callPackage ./nix/package.nix {
            runtimeDeps = runtimeDepsFor pkgs;
            rev = self.rev or self.dirtyRev or "";
          };
        in
        {
          default = posturePkg;
          posture = posturePkg;
          # A VM, so not among `checks`: nix build -L .#install-test
          install-test = import ./nix/install-test.nix {
            inherit pkgs;
            module = self.nixosModules.default;
          };
        }
      );

      devShells = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
          runtimeDeps = runtimeDepsFor pkgs;
          # The compiler and what build scripts look at. Nothing else belongs
          # here: a package in this list can move PKG_CONFIG_PATH, and then
          # cargo compiles GTK's bindings and all above them again.
          compile = with pkgs; [
            cargo
            rustc
            clippy
            rustfmt
            pkg-config
            clang
            mold
            # pam-sys generates its libpam bindings at build time
            rustPlatform.bindgenHook
          ];
          # Programs to run, on PATH and nowhere else.
          programs =
            list:
            pkgs.buildEnv {
              name = "posture-programs";
              paths = list;
              pathsToLink = [
                "/bin"
                "/share/dbus-1"
                "/share/fonts"
              ];
            };
          # What the checks run.
          tools = with pkgs; [
            shellcheck
            libnotify
            dbus
          ];
          build = {
            buildInputs = runtimeDeps;
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath runtimeDeps;
            RUSTFLAGS = "-C linker=clang -C link-arg=-fuse-ld=mold";
          };
        in
        {
          # The shell of .github/workflows: no editor tools and no compiler
          # cache, but the compositor and the font that a computer without a
          # desktop does not have.
          ci = pkgs.mkShell (
            build
            // {
              nativeBuildInputs = compile ++ [ (programs (tools ++ [ pkgs.sway ])) ];
              FONTCONFIG_FILE = pkgs.makeFontsConf { fontDirectories = [ pkgs.dejavu_fonts ]; };
            }
          );

          default = pkgs.mkShell (
            build
            // {
              nativeBuildInputs = compile ++ [
                (programs (
                  tools
                  ++ (with pkgs; [
                    rust-analyzer
                    sccache
                    # dev/gate-build.sh
                    rsync
                    util-linux
                    # Cargo.nix, the per-crate Nix build (dev/cargo-nix.sh)
                    crate2nix

                    # Visual harnesses (dev/render.sh, dev/filmstrip.sh): something
                    # to grab frames with, and something to turn them into a contact
                    # sheet. The compositor is deliberately NOT here: these harnesses
                    # need the session's swayfx for the frost, and a plain sway on
                    # PATH would shadow it and quietly render everything unblurred.
                    grim
                    # dev/render.sh's PSTR_KEYS: keys typed into the nested
                    # compositor through its virtual keyboard.
                    wtype
                    imagemagick
                    # montage labels the frames, and ImageMagick has no font to do
                    # it with unless one is on the path.
                    dejavu_fonts
                    ffmpeg
                  ])
                ))
              ];

              RUSTC_WRAPPER = "sccache";
              # A cache and server of our own. The default ones are shared
              # with every project on the machine, and at 10 GiB they dropped
              # our dependencies within two days; a new worktree then compiled
              # them all again. The server reads its directory only when it
              # starts, so a separate directory needs a separate port.
              SCCACHE_SERVER_PORT = "4227";
              shellHook = ''
                # Another project's dev shell (Poise's) points EGL at its own Mesa.
                # On NixOS libgbm loads its backend from the system's Mesa, and the
                # two in one process jump to a null pointer (crates/jump/src/jump/gpu.rs).
                if [ -d /run/opengl-driver ]; then
                  unset __EGL_VENDOR_LIBRARY_FILENAMES
                fi
                export SCCACHE_DIR="''${XDG_CACHE_HOME:-$HOME/.cache}/sccache-posture"
                # Two crates at a time (dev/check.sh has the numbers): several
                # agents build here at once, and memory is what they run out of.
                export CARGO_BUILD_JOBS="''${CARGO_BUILD_JOBS:-2}"
                # A new worktree's empty target/ starts from the last push's.
                posture_root="$(git rev-parse --show-toplevel 2>/dev/null || true)"
                if [ -z "''${CARGO_TARGET_DIR:-}" ] && [ -x "$posture_root/dev/warm.sh" ]; then
                  "$posture_root/dev/warm.sh" load || true
                fi
                unset posture_root
              '';
            }
          );
        }
      );

      # What a build sandbox can say about the package. Format, clippy and the
      # tests are dev/check.sh, here and on GitHub.
      checks = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
        in
        {
          build = self.packages.${system}.posture;

          # dev/leak-soak.sh against the package as the session runs it: every
          # scenario ten times between two widget censuses; a type that grows
          # with the repetitions fails the check (docs/LEAKS.md). Software
          # rendering.
          soak =
            pkgs.runCommand "posture-soak"
              {
                nativeBuildInputs = [
                  pkgs.sway
                  pkgs.dbus
                  pkgs.libnotify
                  self.packages.${system}.posture
                ];
                # One known font, so text measures the same on every machine.
                FONTCONFIG_FILE = pkgs.makeFontsConf { fontDirectories = [ pkgs.dejavu_fonts ]; };
                HEADLESS_ENV_ONLY = 1;
              }
              ''
                source ${./nix/headless-session.sh}
                # It runs itself again in a session of its own: a runnable
                # copy with a shebang the sandbox has, and what it sources
                # beside it.
                install -m755 ${./dev/leak-soak.sh} soak.sh
                install -m644 ${./dev/private-session.sh} private-session.sh
                patchShebangs soak.sh
                ./soak.sh --bin posture --reps 10
                touch $out
              '';
        }
      );
    };
}
