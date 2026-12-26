#!/usr/bin/env bash
# Regenerate Cargo.nix (one Nix derivation per crate, nix/package.nix) and
# the stamp the build compares against the manifests. Run after any change
# to a Cargo.toml or Cargo.lock; the pre-commit hook runs it for you.
#
#   dev/cargo-nix.sh            write both
#   dev/cargo-nix.sh --check    only say whether they match the manifests
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
# The same bytes, in the same order, as nix/package.nix hashes: the root
# manifest, the lock, then each crate's manifest by directory name.
stamp() {
  local LC_ALL=C crates=(crates/*)
  # Not crates/*/Cargo.toml, where `settings/` sorts after `settings-bar/`.
  cat Cargo.toml Cargo.lock "${crates[@]/%//Cargo.toml}" | sha256sum | cut -d' ' -f1
}
if [ "${1:-}" = --check ]; then
  [ "$(stamp)" = "$(cat nix/cargo-nix.stamp)" ] ||
    { echo "Cargo.nix is older than the manifests: run dev/cargo-nix.sh"; exit 1; }
  exit
fi
nix shell nixpkgs#crate2nix nixpkgs#cargo --command crate2nix generate >/dev/null
stamp >nix/cargo-nix.stamp
