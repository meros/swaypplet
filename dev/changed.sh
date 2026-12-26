#!/usr/bin/env bash
# Which checks can the difference between two commits fail? The push hook and
# GitHub ask (.githooks/pre-push, .github/workflows/checks.yml).
#
#   dev/changed.sh FROM TO    prints a line for each kind that applies
#
#   tests     format, clippy and tests (dev/check.sh)
#   soak      the leak soak (dev/leak-soak.sh)
#   drawing   the measurements that need a GPU and a calm computer (dev/gate.sh)
#   scripts   a shell script, which must at least parse
#
# A path that no line below names counts as `tests`, so a new kind of file is
# checked until somebody says that it need not be.
set -euo pipefail
from="${1:?usage: dev/changed.sh FROM TO}" to="${2:?usage: dev/changed.sh FROM TO}"

# shellcheck disable=SC2034 # read through ${!kind}
tests="" soak="" drawing="" scripts=""
# Not `read < <(git …)`: a git that fails must fail this.
paths="$(git -c core.quotePath=false diff --name-only --no-renames "$from" "$to")"
# shellcheck disable=SC2034
while IFS= read -r path; do
  case "$path" in *.sh | .githooks/*) scripts=1 ;; esac
  case "$path" in
    "") ;;
    # Read by the design lint and by crates/posture/tests/layering.rs.
    docs/design-system.md | docs/DEVELOPMENT.md) tests=1 ;;
    # A change to the checks runs them all.
    .github/workflows/checks.yml) tests=1 soak=1 ;;
    docs/* | README.md | LICENSE | .gitignore | .gitattributes | .github/*) ;;
    .githooks/*) ;;
    dev/check.sh) tests=1 ;;
    dev/leak-soak.sh | dev/private-session.sh) soak=1 ;;
    dev/*) ;;
    # Only the Nix package reads these.
    Cargo.nix | nix/cargo-nix.stamp | nix/package.nix) ;;
    # flake.lock brings GTK and the compiler.
    Cargo.toml | Cargo.lock | flake.lock) tests=1 soak=1 drawing=1 ;;
    crates/*/tests/* | crates/*/examples/*) tests=1 ;;
    # No widget and no picture in them. The soak still runs: what they
    # publish is what makes the lists rebuild.
    crates/base-core/* | crates/model/* | crates/system/* | crates/audio/* | \
      crates/devices/* | crates/notifyd/* | crates/displays/*) tests=1 soak=1 ;;
    crates/*) tests=1 soak=1 drawing=1 ;;
    *) tests=1 ;;
  esac
done <<<"$paths"
for kind in tests soak drawing scripts; do
  [ -z "${!kind}" ] || echo "$kind"
done
