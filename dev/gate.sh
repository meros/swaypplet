#!/usr/bin/env bash
# Is this fit to install? Mostly what only a computer with a GPU can say, and
# only while it is calm:
#
#   dev/gate.sh     build the release binary, then
#                   leak soak        no widget type grows with use, as on
#                                    GitHub, here on the binary that is
#                                    installed (dev/leak-soak.sh)
#                   hidden buffers   no surface keeps a screen of GPU memory
#                                    once it is hidden (dev/hidden-buffers.sh)
#                   live pictures    every picture of a video is shown, and
#                                    nothing is drawn for a window at rest
#                                    (dev/live-bench.sh --gate)
#                   frame times      the panel and the notifications drop no
#                                    frames (dev/frame-bench.sh --gate)
#
# Run it before an install or a release, and after a change to how something
# is drawn. It is not part of a push: on a busy computer every build fails
# the frame times, also the one that is installed. The frame times are here
# because a stutter once reached the session with every test green.
#
# Everything runs in nested headless sways, never in the session. About five
# minutes. Exit 1 when a measurement failed. One that cannot be taken here
# (no GPU) is named, and is not a pass: exit 2.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)" || exit 2

# Measured outside the dev shell, as the installed program runs. Another
# project's shell may have left its libraries.
if [ -d /run/opengl-driver ]; then
  unset __EGL_VENDOR_LIBRARY_FILENAMES LD_LIBRARY_PATH
fi
sway="${POSTURE_SWAY:-$(command -v sway)}" || { echo "gate: no sway on PATH" >&2; exit 2; }
bin="${CARGO_TARGET_DIR:-target}/gate/posture"

CARGO_BUILD_JOBS="${PSTR_JOBS:-2}" nix develop -c dev/gate-build.sh "$bin" &&
  nix develop -c cargo build --quiet -p posture-jump --example video ||
  { echo "gate: does not build"; exit 1; }

failed="" missing=""
# measure NAME TRIES COMMAND...: a failed try is repeated, since one run can
# be noisy and a real regression fails them all.
measure() {
  local name="$1" tries="$2" code log="${bin%/*}/${1// /-}.log"; shift 2
  while :; do
    calm
    timeout 300 "$@" 2>"$log" | tail -n 20
    code="${PIPESTATUS[0]}"
    case "$code" in
      0) echo "gate: $name: good"; return ;;
      2) tail -n 2 "$log"; echo "gate: $name: could not be measured here"; missing=1; return ;;
    esac
    tries=$((tries - 1))
    [ "$tries" -gt 0 ] || break
    echo "gate: $name: failed, trying again"
  done
  tail -n 5 "$log"
  echo "gate: $name: FAILED (all it said: $log)"; failed=1
}
# Wait up to five minutes until under a fifth of the last ten seconds had
# something waiting for a CPU.
calm() {
  local until=$((SECONDS + 300)) busy
  while busy="$(sed -nE 's/^some avg10=([0-9]+).*/\1/p' /proc/pressure/cpu 2>/dev/null)"
    [ "${busy:-0}" -ge 20 ]; do
    if [ "$SECONDS" -ge "$until" ]; then
      echo "gate: the computer is busy (CPU pressure $busy %), which alone can fail this"
      return
    fi
    sleep 5
  done
}
# nix develop for notify-send; the session's sway stays on PATH.
if timeout 600 nix develop -c dev/leak-soak.sh --bin "$bin" --reps 10 --split 2>&1 | tail -n 30; then
  echo "gate: leak soak: good"
else
  echo "gate: leak soak: FAILED"; failed=1
fi
measure "hidden buffers" 1 dev/hidden-buffers.sh --bin "$bin" --sway "$sway"
measure "live pictures" 2 dev/live-bench.sh --bin "$bin" --gate
measure "frame times" 2 dev/frame-bench.sh --bin "$bin" --sway "$sway" --gate
[ -z "$failed" ] || exit 1
[ -z "$missing" ] || exit 2
echo "gate: passed at $(git describe --always --dirty)"
