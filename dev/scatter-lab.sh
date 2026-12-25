#!/usr/bin/env bash
# Frames of the gather/disperse experiment (crates/ui/src/scatter.rs), without
# a live session: boots a nested headless sway, runs the lab
# (crates/ui/examples/scatter_lab.rs) with --dump, and lays the frames out as
# two contact sheets (exit, enter) and one clip.
#
# Usage:
#   dev/scatter-lab.sh [--bin PATH] [--out DIR] [--frames N] [--preset mist|smoke|dust] [--set k=v,...] [--frost]
#
# --set takes the lab's knob names (tile, spread, jitter, swirl, drift_x,
# drift_y, stagger, rim_first, end_scale, round, spin, fade, glow, blur, rise,
# curl, curl_freq, desat, haze, soft, grain, bleed). It may be given more than
# once.
#
# In OUT, the frames (frames/exit-*.png, frames/enter-*.png), the sheets,
# the clip and the log are replaced; nothing else in it is touched.
#
# The lab's window is an ordinary toplevel, so there is no compositor glass
# in these frames. --frost draws a pale stand-in plate where the glass would
# be and fades card and plate the way the real surface alpha does.
#
# No `set -e`: polls with `cond && break`.
set -uo pipefail

# It shows an effect frame by frame, so on the GPU (dev/private-session.sh).
export PSTR_GPU=1
# A session of its own: runtime directory, bus, cache and state.
. "$(dirname "$0")/private-session.sh"

BIN=""
OUT="/tmp/posture-scatter"
FRAMES=12
EXTRA=()
while [ $# -gt 0 ]; do
  case "$1" in
    --bin) BIN="$2"; shift 2;;
    --out) OUT="$2"; shift 2;;
    --frames) FRAMES="$2"; shift 2;;
    --set) EXTRA+=(--set "$2"); shift 2;;
    --frost) EXTRA+=(--frost); shift;;
    --preset) EXTRA+=(--preset "$2"); shift 2;;
    *) echo "unknown arg: $1" >&2; exit 2;;
  esac
done
if [ -z "$BIN" ]; then
  BIN="${CARGO_TARGET_DIR:-$(git rev-parse --show-toplevel)/target}/debug/examples/scatter_lab"
fi
[ -n "$OUT" ] || { echo "--out needs a directory"; exit 2; }
# The lab clamps to 2 itself; the sheet layout below has to agree.
[ "$FRAMES" -ge 2 ] 2>/dev/null || FRAMES=2
[ -x "$BIN" ] || { echo "no lab binary at $BIN (cargo build -p posture-ui --example scatter_lab)"; exit 1; }

RUNTIME="$XDG_RUNTIME_DIR"
CFG="$(mktemp /tmp/pstr-scatter-XXXX.conf)"
LOG="$(mktemp /tmp/pstr-scatter-XXXX.log)"
SOCK="$RUNTIME/sway-scatter-$$.sock"
printf 'output HEADLESS-1 resolution 760x760 position 0 0 scale 1\ndefault_border none\nxwayland disable\n' > "$CFG"

cleanup() {
  [ -n "${SWAY_PID:-}" ] && kill "$SWAY_PID" 2>/dev/null
  rm -f "$CFG" "$LOG"
  return 0
}
trap cleanup EXIT

export SWAYSOCK="$SOCK"
# Never let the nested client talk to the live session (see dev/filmstrip.sh).
unset I3SOCK
WLR_BACKENDS=headless WLR_RENDERER=gles2 WLR_LIBINPUT_NO_DEVICES=1 \
  sway -d --config "$CFG" >"$LOG" 2>&1 &
SWAY_PID=$!
for _ in $(seq 1 80); do swaymsg -t get_version >/dev/null 2>&1 && break; sleep 0.1; done
swaymsg -t get_version >/dev/null 2>&1 || { echo "sway IPC never came up"; tail -20 "$LOG"; exit 1; }
WD=""
for _ in $(seq 1 40); do
  WD="$(grep -oE "wayland display '[^']+'" "$LOG" | head -1 | sed "s/.*'\(.*\)'/\1/")"
  [ -n "$WD" ] && break; sleep 0.1
done
[ -n "$WD" ] || { echo "could not determine WAYLAND_DISPLAY"; tail -20 "$LOG"; exit 1; }

# Only what this script writes: --out may name a directory that holds
# anything else.
mkdir -p "$OUT/frames" || { echo "cannot create $OUT/frames"; exit 1; }
rm -f "$OUT"/frames/exit-*.png "$OUT"/frames/enter-*.png
rm -f "$OUT/exit.png" "$OUT/enter.png" "$OUT/film.mp4" "$OUT/frames.log"
GTK_A11Y=none NO_AT_BRIDGE=1 WAYLAND_DISPLAY="$WD" GDK_BACKEND=wayland \
  timeout 60 "$BIN" --dump "$OUT/frames" --frames "$FRAMES" "${EXTRA[@]}" | tee "$OUT/frames.log"
# Every frame: ffmpeg's numbered input stops at the first gap, so one failed
# grab in the middle would quietly make a short sheet.
for dir in exit enter; do
  i=0
  while [ $i -lt "$FRAMES" ]; do
    f="$OUT/frames/$dir-$(printf '%02d' $i).png"
    [ -s "$f" ] || { echo "the lab did not finish: no $f"; exit 1; }
    i=$((i + 1))
  done
done

COLS=$(( FRAMES < 6 ? FRAMES : 6 ))
ROWS=$(( (FRAMES + COLS - 1) / COLS ))
for dir in exit enter; do
  ffmpeg -loglevel error -y -start_number 0 -i "$OUT/frames/$dir-%02d.png" \
    -vf "scale=380:-1,tile=${COLS}x${ROWS}:padding=4:color=0x202020" -frames:v 1 "$OUT/$dir.png" \
    || { echo "ffmpeg could not build the $dir sheet"; exit 1; }
done
# Exit, then the entrance: the order the eye judges them in. Numbered
# inputs, not a glob: a glob sorts exit-100 before exit-11.
ffmpeg -loglevel error -y -framerate 12 -start_number 0 -i "$OUT/frames/exit-%02d.png" \
  -framerate 12 -start_number 0 -i "$OUT/frames/enter-%02d.png" \
  -filter_complex "[0:v][1:v]concat=n=2:v=1[v]" -map "[v]" \
  -c:v libx264 -pix_fmt yuv420p "$OUT/film.mp4" \
  || { echo "ffmpeg could not build the clip"; exit 1; }
echo "wrote $OUT/exit.png $OUT/enter.png $OUT/film.mp4"
