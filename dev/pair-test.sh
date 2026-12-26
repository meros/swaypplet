#!/usr/bin/env bash
# The trial of Posture with Poise (nix/pair-test.nix): both as a stranger
# installs them, in a VM. OUTDIR gets a picture of each step, also when one
# fails.
#
#   dev/pair-test.sh OUTDIR [nix build's options]
#
# Poise is the newest on its main branch, and no input of this flake: who
# installs Posture for sway does not get it. Another one:
#   POISE_FLAKE=github:meros/poise/some-branch dev/pair-test.sh OUTDIR
set -euo pipefail
out="$(realpath -m "${1:?usage: dev/pair-test.sh OUTDIR [nix build options]}")"
shift
cd "$(dirname "$0")/.."
export POISE_FLAKE="${POISE_FLAKE:-github:meros/poise}"
export POSTURE_FLAKE="git+file://$PWD"
# One Poise for the whole run, whatever lands meanwhile.
POISE_FLAKE="$(nix flake metadata --refresh --json "$POISE_FLAKE" | grep -o '"url":"[^"]*"' | tail -n 1 | cut -d '"' -f 4)"
mkdir -p "$out"
printf 'Posture: %s\nPoise: %s\n' "$(git describe --always --dirty --abbrev=40 --exclude '*')" "$POISE_FLAKE" |
  tee "$out/versions.txt"
# --impure: a flake that no lock file names.
driver="$(nix build --no-link --print-out-paths --print-build-logs --impure "$@" --expr '
  let
    posture = builtins.getFlake (builtins.getEnv "POSTURE_FLAKE");
    poise = builtins.getFlake (builtins.getEnv "POISE_FLAKE");
  in
  (import ./nix/pair-test.nix {
    inherit posture poise;
    pkgs = posture.inputs.nixpkgs.legacyPackages.${builtins.currentSystem};
  }).driver')"
# The machine's disk: a folder of its own each time.
TMPDIR="$(mktemp -d)"
export TMPDIR
trap 'rm -rf "$TMPDIR"' EXIT
"$driver/bin/nixos-test-driver" --output_directory "$out" 2>&1 | tee "$out/log.txt"
