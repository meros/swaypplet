#!/usr/bin/env bash
# Does a hidden surface still hold a screen's worth of GPU memory?
#
# Boots a nested headless sway (as dev/leak-soak.sh does) with a 4K output,
# starts the panel in it, opens and closes every surface that spans its
# output, and counts the buffers the panel holds once all of them are
# hidden. A buffer as large as the output is one too many: nothing at rest
# covers the screen. GTK keeps a hidden window's four swapchain images until
# the window is unrealized (crates/ui/src/shell/surface.rs, `release_buffers`),
# which once left 256 MiB behind the first Helm of the day.
#
# The buffers are the dmabufs among the panel's file descriptors, whose size
# the kernel gives in /proc/PID/fdinfo. On a machine without a GPU there are
# none, open or closed; the open Helm must show some, or the run proves
# nothing and exits 2.
#
# Usage:
#   dev/hidden-buffers.sh [--bin PATH] [--sway PATH] [--res WxH] [--rest MS]
#
# Exit 0: no full-size buffer at rest. 1: some, named by the step they came
# with. 2: harness, or no GPU buffers to count.
set -uo pipefail

# It counts GPU buffers, so on the GPU (dev/private-session.sh).
export PSTR_GPU=1
# A session of its own: runtime directory, bus, cache and state.
. "$(dirname "$0")/private-session.sh"
WORK="$PSTR_SESSION"

BIN="${POSTURE_BIN:-target/release/posture}"; SWAY_BIN="${POSTURE_SWAY:-sway}"
RES=3840x2160; REST=500
while [ $# -gt 0 ]; do
  case "$1" in
    --bin) BIN="$2"; shift 2;; --sway) SWAY_BIN="$2"; shift 2;;
    --res) RES="$2"; shift 2;; --rest) REST="$2"; shift 2;;
    *) echo "unknown arg: $1" >&2; exit 2;;
  esac
done
FULL=$(( ${RES%x*} * ${RES#*x} * 4 ))
SOCK="$WORK/run/sway.sock"
printf 'output HEADLESS-1 resolution %s position 0 0 scale 1.5\nxwayland disable\n' "$RES" > "$WORK/sway.conf"

cleanup() {
  [ -n "${APP_PID:-}" ] && kill "$APP_PID" 2>/dev/null
  [ -n "${SWAY_PID:-}" ] && kill "$SWAY_PID" 2>/dev/null
  wait 2>/dev/null
}
trap cleanup EXIT

export SWAYSOCK="$SOCK"
unset I3SOCK  # the nested socket only (see dev/render.sh)
WLR_BACKENDS=headless WLR_RENDERER=gles2 WLR_LIBINPUT_NO_DEVICES=1 \
  "$SWAY_BIN" -d --config "$WORK/sway.conf" >"$WORK/sway.log" 2>&1 &
SWAY_PID=$!
for _ in $(seq 80); do swaymsg -t get_version >/dev/null 2>&1 && break; sleep 0.1; done
WD=""
for _ in $(seq 40); do
  WD="$(grep -oE "wayland display '[^']+'" "$WORK/sway.log" | head -1 | sed "s/.*'\(.*\)'/\1/")"
  [ -n "$WD" ] && break; sleep 0.1
done
[ -n "$WD" ] || { echo "sway never came up" >&2; tail -20 "$WORK/sway.log" >&2; exit 2; }
export WAYLAND_DISPLAY="$WD"

# Never the real thing (see dev/render.sh), and the one output is a screen.
export POSTURE_DRY_SESSION=1 POSTURE_SCREENS=HEADLESS-1
mkdir -p "$WORK/conf"
export XDG_CONFIG_HOME="$WORK/conf" GTK_A11Y=none NO_AT_BRIDGE=1
POSTURE_REST_AFTER_MS="$REST" \
  RUST_LOG="${RUST_LOG:-warn,posture_jump=info,posture::metrics=debug}" "$BIN" >"$WORK/app.log" 2>&1 &
APP_PID=$!
for _ in $(seq 100); do "$BIN" census 2>/dev/null | grep -q 'live widgets' && break; sleep 0.1; done
kill -0 "$APP_PID" 2>/dev/null || { echo "the panel never came up" >&2; tail -20 "$WORK/app.log" >&2; exit 2; }
sleep 2

# "FULL TOTAL MIB": the buffers as large as the output, all of them, and
# their memory. One buffer can be open under several descriptors: by inode.
buffers() {
  find "/proc/$APP_PID/fd" -lname '*dmabuf*' -printf "/proc/$APP_PID/fdinfo/%f\n" 2>/dev/null |
    xargs -r cat 2>/dev/null | awk -v full="$FULL" '
      /^size:/ { s = $2 } /^ino:/ { i = $2 }
      /^exp_name:/ { if (!(i in had)) { had[i]; n++; b += s; if (s >= full) f++ } }
      END { printf "%d %d %d\n", f, n, b / 1048576 }'
}
# Whether every surface that spans its output is down.
hidden() { ! "$BIN" census windows 2>/dev/null | grep -qE '^[0-9]+ posture(/|-launcher|-jump).* visible$'; }
quiet() { "$BIN" "$@" >/dev/null 2>&1; }

bad=0; seen=0
printf '%-10s %18s %18s\n' surface "open: full/all/MiB" "rest: full/all/MiB"
row() { # NAME OPEN REST
  printf '%-10s %18s %18s\n' "$1" "${2// // }" "${3// // }"
  [ "${3%% *}" -gt 0 ] && bad=1
}
row startup "- - -" "$(buffers)"
# step NAME OPEN... -- CLOSE...
step() {
  local name="$1" open rest on=() ; shift
  while [ "$1" != -- ]; do on+=("$1"); shift; done; shift
  quiet "${on[@]}"
  # Up, and past its first frame: that is when its buffers exist.
  for _ in $(seq 20); do sleep 0.2; hidden || break; done
  sleep "${HOLD:-0.8}"; open="$(buffers)"
  [ "${open%% *}" -gt 0 ] && seen=1
  quiet "$@"
  # They go one by one, after the exit and REST: wait for the last. What
  # is held for good is still there at the deadline.
  local until=$((SECONDS + 8))
  while sleep 0.3; [ "$SECONDS" -lt "$until" ]; do
    [ "$(buffers | cut -d' ' -f1)" = 0 ] && hidden && break
  done
  rest="$(buffers)"
  row "$name" "$open" "$rest"
}
step helm toggle -- toggle
step launcher launcher -- launcher
step settings page :look -- toggle
# The Displays page shows the screens live, from a capture the size of each.
# Three times: what it leaves behind depends on when it is cut off.
for i in 1 2 3; do HOLD="0.$((i * 3))" step displays page :monitor -- toggle; done
step jump jump step -- jump cancel
step helm toggle -- toggle

[ -n "${PSTR_BUFFERS_APPLOG:-}" ] && cp "$WORK/app.log" "$PSTR_BUFFERS_APPLOG"
if ! kill -0 "$APP_PID" 2>/dev/null; then
  echo "the panel died" >&2; tail -20 "$WORK/app.log" >&2; exit 2
fi
if [ "$seen" = 0 ]; then
  echo "no full-size buffer even while open: no GPU here, nothing was measured" >&2; exit 2
fi
if [ "$bad" = 1 ]; then
  echo "BUFFERS: a hidden surface still holds buffers the size of the screen" >&2; exit 1
fi
echo "no full-size buffer at rest"
