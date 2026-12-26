#!/usr/bin/env bash
# Everything that says whether a change is right, in one command: format,
# every test in the workspace with real widgets, and clippy with warnings as
# errors. Run it after an edit instead of picking crates by hand.
#
#   dev/check.sh            all three
#   dev/check.sh --tests    the tests alone
#
# Always the whole workspace: cargo compiles only the crates an edit reaches,
# and running all the tests takes about half a minute. `cargo test -p one-crate` is
# the slow way, because cargo then picks other features for the dependencies
# and compiles about sixty crates again.
#
# The widget tests get a headless sway of their own (nix/headless-session.sh),
# never the session's. A full run that passes leaves the tree it checked in
# target/passed-tests, and the push hook does not check the same files again.
#
# PSTR_JOBS sets how many crates compile at once: two.
# After an edit in `ui` eight took 5.4 GB and two 1.3 GB, and a third job
# added memory and no speed (2026-12-25, a busy laptop).
set -uo pipefail
self="$(realpath "$0")"
cd "$(git rev-parse --show-toplevel)" || exit 2
# Always this repo's own dev shell: IN_NIX_SHELL may be another project's.
if [ -z "${PSTR_CHECK_SHELL:-}" ]; then
  exec env PSTR_CHECK_SHELL=1 nix develop -c "$self" "$@"
fi
tests_only=""
case "${1:-}" in
  "") ;;
  --tests) tests_only=1 ;;
  *) echo "usage: dev/check.sh [--tests]" >&2; exit 2 ;;
esac
export CARGO_BUILD_JOBS="${PSTR_JOBS:-2}"
target="${CARGO_TARGET_DIR:-target}"
mkdir -p "$target"
log="$target/check-tests.log" lint="$target/check-clippy.log"
status=0
# Before anything runs: an edit made meanwhile is not in it. A checkout older
# than dev/changed.sh has none.
tree="$(dev/changed.sh --tree 2>/dev/null || true)"

if [ -z "$tests_only" ] && ! cargo fmt --all --check >/dev/null 2>&1; then
  echo "check: not formatted (cargo fmt --all)"; status=1
fi

if ! cargo test --workspace --no-run --quiet >"$log" 2>&1; then
  grep -E '^(error|warning)|^ *-->' "$log" | head -n 60 | grep . || tail -n 20 "$log"
  echo "check: does not compile (whole log: $log)"; exit 1
fi

# Clippy needs the build directory, which the tests, once compiled, do not.
if [ -z "$tests_only" ]; then
  nice cargo clippy --workspace --all-targets --quiet -- -D warnings >"$lint" 2>&1 &
  clippy=$!
fi

# In a subshell: the session changes the environment (HOME's cache, the
# runtime directory), which clippy must not see.
if (
  TMPDIR="$(mktemp -d /tmp/pstr-check-XXXXXX)" || exit 1
  export TMPDIR HEADLESS_SWAY_CONFIG="$PWD/nix/headless-sway.conf"
  trap 'headless_session_stop 2>/dev/null; rm -rf --one-file-system "$TMPDIR"' EXIT
  # shellcheck source=nix/headless-session.sh
  source nix/headless-session.sh || exit 1
  cargo test --workspace --quiet --no-fail-fast
) >"$log" 2>&1; then
  awk '/^test result: ok/ { n += $4 } END { print "check: " n " tests passed" }' "$log"
else
  grep -vE '^(running [0-9]+ tests?|test result: ok\..*|[.iF]+( [0-9]+/[0-9]+)?|)$' "$log" | tail -n 300
  sed -nE 's/^---- (.*) stdout ----$/  failed: \1/p' "$log"
  echo "check: tests failed (whole log: $log)"; status=1
fi

if [ -z "$tests_only" ]; then
  if wait "$clippy"; then
    echo "check: clippy is clean"
  else
    grep -E '^(error|warning)|^ *-->' "$lint" | head -n 60
    echo "check: clippy failed (whole log: $lint)"; status=1
  fi
  if [ "$status" = 0 ] && [ -n "$tree" ] && [ "$tree" = "$(dev/changed.sh --tree)" ]; then
    echo "$tree" >"$target/passed-tests"
  fi
fi
exit "$status"
