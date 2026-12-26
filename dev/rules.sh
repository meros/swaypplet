#!/usr/bin/env bash
# The rules that need no compiler: format, shell scripts, and a Cargo.nix that
# matches the manifests. Seconds. GitHub runs it on every pull request.
#
# Wants on PATH: cargo, rustfmt, shellcheck (the dev shell has them).
set -uo pipefail
cd "$(git rev-parse --show-toplevel)" || exit 2
status=0
cargo fmt --all --check >/dev/null || { echo "rules: not formatted (cargo fmt --all)"; status=1; }
shellcheck --severity=error .githooks/* dev/*.sh nix/*.sh crates/*/scripts/*.sh || status=1
dev/cargo-nix.sh --check || status=1
[ "$status" = 0 ] && echo "rules: good"
exit "$status"
