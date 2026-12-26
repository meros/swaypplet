#!/usr/bin/env bash
# A new worktree starts from the output of one that passed its checks, not from
# an empty target/: cargo then builds only the crates whose files differ.
#
#   dev/warm.sh save       keep this worktree's target/debug
#   dev/warm.sh refresh    the same, when this branch starts from a newer main
#                          than what is kept (dev/check.sh, when it passed)
#   dev/warm.sh load       fill an empty target/debug from it (the dev shell, so
#                       before the first cargo command in a new worktree)
#
# Cargo decides by time: a crate is built when a source file is newer than its
# last build. A fresh checkout has only new files, so everything would be
# built. `load` compares each file's content with what was saved: one that is
# the same gets the time it had then, and any other is marked as changed now.
# So no file that differs can pass for built, however old it is.
#
# A crate's name in target/ does not hold the worktree's path, which is what
# makes this work, and also why no such path may be compiled into a crate:
# crates/posture/tests/layering.rs checks that.
#
# The incremental state stays behind: it is the larger half, and rustc drops
# it in another directory anyway.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
store="${PSTR_WARM_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/posture-warm}"

# Every file a build can read: path, content hash, time.
sources() {
  find Cargo.toml Cargo.lock crates -type f -print0 | LC_ALL=C sort -z |
    xargs -0 sh -c 'sha256sum -- "$@" | cut -c1-64 >"$0.h"; stat -c "%.9Y %n" -- "$@" >"$0.t"
                    paste -d" " "$0.h" "$0.t"; rm "$0.h" "$0.t"' "$1"
}

# copy FROM TO: a debug directory without its incremental state. The crates.io
# libraries are hard links: cargo writes one once, under a name that holds
# everything it was built from, and never again. All else is a real copy,
# since a build here must not write into the saved one or another worktree's.
copy() {
  local from=$1 to=$2
  mkdir -p "$to/deps"
  (cd "$from" && find deps -maxdepth 1 -type f -name 'lib*' ! -name 'libposture*' \
    \( -name '*.rlib' -o -name '*.rmeta' -o -name '*.so' \) -print0) >"$to.libs"
  (cd "$from" && xargs -0 -r cp -l -t "$to/deps" <"$to.libs") 2>/dev/null ||
    (cd "$from" && xargs -0 -r cp -a -t "$to/deps" <"$to.libs")   # another file system
  rm "$to.libs"
  rsync -a --ignore-existing --exclude=/incremental --exclude=/examples "$from/" "$to/"
}

# The commit on main that this branch starts from.
base="$(git merge-base origin/main HEAD 2>/dev/null || true)"
if [ "${1:-}" = refresh ]; then
  kept="$(cat "$store/current/base" 2>/dev/null || true)"
  # Kept from this commit already, or from a newer one.
  if [ -n "$kept" ] && git merge-base --is-ancestor "$base" "$kept" 2>/dev/null; then
    exit 0
  fi
  set -- save
fi

case "${1:-}" in
  save)
    [ -d target/debug/deps ] || { echo "warm: nothing built here" >&2; exit 1; }
    mkdir -p "$store"
    exec 9>"$store/lock"
    flock 9
    new="$store/new"
    rm -rf "$new"
    mkdir -p "$new"
    sources "$new/.s" >"$new/sources"
    copy "$PWD/target/debug" "$new/debug"
    echo "$base" >"$new/base"
    rm -rf "$store/old"
    [ ! -d "$store/current" ] || mv "$store/current" "$store/old"
    mv "$new" "$store/current"
    rm -rf "$store/old"
    ;;
  load)
    [ -d "$store/current" ] && [ ! -e target/debug ] || exit 0
    exec 9>"$store/lock"
    flock 9
    # Another shell of this worktree may have filled it while this one waited.
    [ ! -e target/debug ] || exit 0
    mkdir -p target
    part="$PWD/target/.warm.$$"
    trap 'rm -rf "$part"*' EXIT
    copy "$store/current/debug" "$part"
    sources "$part.s" >"$part.now"
    # "same<TAB>time<TAB>path" or "new<TAB>-<TAB>path"
    awk '{ p = $0; sub(/^[^ ]+ [^ ]+ /, "", p) }
         NR == FNR { h[p] = $1; t[p] = $2; next }
         h[p] == $1 { print "same\t" t[p] "\t" p; next }
         { print "new\t-\t" p }' "$store/current/sources" "$part.now" >"$part.plan"
    while IFS=$'\t' read -r what time path; do
      if [ "$what" = same ]; then touch -d "@$time" -- "$path"; else touch -- "$path"; fi
    done <"$part.plan"
    # Last, so an interrupted load leaves no target/debug that looks whole.
    mv "$part" target/debug
    echo "warm: target/ starts from saved output; $(grep -c '^new' "$part.plan" || true) files differ" >&2
    ;;
  *) echo "usage: dev/warm.sh save|refresh|load" >&2; exit 2 ;;
esac
