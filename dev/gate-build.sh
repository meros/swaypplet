#!/usr/bin/env bash
# The release binary for the frame gate, built in one tree all worktrees
# share instead of in each worktree's own target/.
#
#   dev/gate-build.sh OUT     build the checkout it is run in, copy the binary to OUT
#
# A fresh worktree has an empty target/, and sccache cannot fill the gap for
# our own crates: it never caches an incremental build, and its key holds
# the working directory, so a crate built in one worktree misses in the next
# (as does every dependency above serde, whose key holds its OUT_DIR). At
# one fixed path, cargo's own incremental build does the work: a push
# compiles the crates that differ from the last one.
#
# The sources are compared by content, and a file that differs is written
# with the time of the sync, so cargo rebuilds exactly what changed, whatever
# branch was built before. Sharing target/ itself between worktrees would not
# do: cargo compares times, and an older file in another worktree looks
# already built.
#
# One build at a time (flock); OUT is a copy, so the next build cannot
# replace a binary that is being measured.
set -euo pipefail
out="$(realpath -m "${1:?usage: dev/gate-build.sh OUT}")"
cd "$(git rev-parse --show-toplevel)"

tree="${SWPP_GATE_TREE:-${XDG_CACHE_HOME:-$HOME/.cache}/swaypplet-gate}"
mkdir -p "$tree" "$(dirname "$out")"

# -o: the lock's descriptor is not inherited, so a daemon the build starts
# (sccache) cannot hold the lock after it.
exec flock -o "$tree.lock" bash -euo pipefail -c '
  src="$1" tree="$2" out="$3"
  rsync -rlp --checksum --delete \
    --exclude=/.git --exclude=/.claude --exclude=/target --exclude="/result*" \
    "$src/" "$tree/"
  cd "$tree"
  CARGO_TARGET_DIR="$tree/target" cargo build --release --quiet
  cp -f target/release/swaypplet "$out"
' gate-build "$PWD" "$tree" "$out"
