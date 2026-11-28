#!/usr/bin/env bash
# Screenshot timing, in numbers: how long the region selector takes to
# appear, how its frames keep up while a selection is dragged and while the
# colour loupe follows the pointer, and how long a confirmed selection takes
# to reach the clipboard, the disk and the card.
#
# It boots a nested headless sway (never the session's) at a laptop-like
# resolution and scale, runs swaypplet with SWAYPPLET_FRAME_STATS and the
# screenshot module's debug log, and drives the pointer with
# a virtual pointer.
#
#   cargo build --release -p swaypplet-displays --example fake-pointer
#   dev/screenshot-bench.sh --bin target/release/swaypplet --sway "$(command -v sway)"
#
# A headless sway has no input device, so `swaymsg seat - cursor` moves a
# cursor no client hears; the pointer here is a virtual one
# (crates/displays/examples/fake-pointer.rs), fed through a FIFO.
#
# Numbers from the headless backend are not the laptop's; differences
# between two binaries on it are. In a sandboxed shell, give it a short
# private runtime dir: XDG_RUNTIME_DIR=/tmp/x (mode 0700).
set -uo pipefail

if [ -z "${SWPP_DBUS:-}" ]; then
  exec env SWPP_DBUS=1 dbus-run-session -- "$0" "$@"
fi

BIN="target/release/swaypplet"
POINTER="${SWPP_FAKE_POINTER:-target/release/examples/fake-pointer}"
SWAY_BIN="${SWAYPPLET_SWAY:-sway}"
ROUNDS=3
RES="3840x2160"
SCALE="1.5"
while [ $# -gt 0 ]; do
  case "$1" in
    --bin) BIN="$2"; shift 2;; --sway) SWAY_BIN="$2"; shift 2;;
    --rounds) ROUNDS="$2"; shift 2;; --res) RES="$2"; shift 2;;
    --scale) SCALE="$2"; shift 2;;
    *) echo "unknown arg: $1" >&2; exit 2;;
  esac
done
W="${RES%x*}"; H="${RES#*x}"
# Logical size, which is what the pointer's absolute motion is in.
LW="$(awk -v w="$W" -v s="$SCALE" 'BEGIN { printf "%d", w / s }')"
LH="$(awk -v h="$H" -v s="$SCALE" 'BEGIN { printf "%d", h / s }')"
RUNTIME="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
CFG="$(mktemp /tmp/swpp-sbench-XXXX.conf)"
LOG="$(mktemp /tmp/swpp-sbench-XXXX.log)"
APP="$(mktemp /tmp/swpp-sbench-XXXX.app)"
STATS="$(mktemp /tmp/swpp-sbench-XXXX.stats)"
SHOTS="$(mktemp -d /tmp/swpp-sbench-shots-XXXX)"
SOCK="$RUNTIME/sway-sbench-$$.sock"
FIFO="$RUNTIME/sbench-pointer-$$"

{
  printf 'output HEADLESS-1 resolution %sx%s position 0 0 scale %s\n' "$W" "$H" "$SCALE"
  printf 'output HEADLESS-1 bg #505860 solid_color\n'
  printf 'default_border none\nxwayland disable\n'
} > "$CFG"

PIDFILE="$RUNTIME/swaypplet.pid"
SAVED_PID="$(cat "$PIDFILE" 2>/dev/null)"
cleanup() {
  exec 7>&- 2>/dev/null
  [ -n "${PTR_PID:-}" ] && kill "$PTR_PID" 2>/dev/null
  [ -n "${APP_PID:-}" ] && kill "$APP_PID" 2>/dev/null
  [ -n "${SWAY_PID:-}" ] && kill "$SWAY_PID" 2>/dev/null
  [ -n "${SAVED_PID:-}" ] && printf '%s' "$SAVED_PID" > "$PIDFILE"
  [ -n "${SWPP_BENCH_APPLOG:-}" ] && cp "$APP" "$SWPP_BENCH_APPLOG"
  [ -n "${SWPP_BENCH_KEEP:-}" ] && cp "$STATS" "$SWPP_BENCH_KEEP"
  [ -n "${SWPP_BENCH_SHOTS:-}" ] && cp -r "$SHOTS" "$SWPP_BENCH_SHOTS"
  rm -rf "$CFG" "$LOG" "$APP" "$STATS" "$SHOTS" "$FIFO"
  return 0
}
trap cleanup EXIT

export SWAYSOCK="$SOCK"
unset I3SOCK
WLR_BACKENDS=headless WLR_RENDERER=gles2 WLR_LIBINPUT_NO_DEVICES=1 \
  "$SWAY_BIN" -d --config "$CFG" >"$LOG" 2>&1 &
SWAY_PID=$!
for _ in $(seq 1 80); do swaymsg -t get_version >/dev/null 2>&1 && break; sleep 0.1; done
swaymsg -t get_version >/dev/null 2>&1 || { echo "sway IPC never came up"; tail -20 "$LOG"; exit 1; }
WD=""
for _ in $(seq 1 40); do
  WD="$(grep -oE "wayland display '[^']+'" "$LOG" | head -1 | sed "s/.*'\(.*\)'/\1/")"
  [ -n "$WD" ] && break; sleep 0.1
done
[ -n "$WD" ] || { echo "no WAYLAND_DISPLAY"; exit 1; }
export WAYLAND_DISPLAY="$WD"

rm -f "$PIDFILE"
export GTK_A11Y=none NO_AT_BRIDGE=1 SWAYPPLET_DRY_SESSION=1 SWAYPPLET_SCREENS=HEADLESS-1
# Shots land in a throwaway home, not ~/Pictures, with default settings.
HOME="$SHOTS" RUST_LOG="warn,swaypplet_screenshot=debug" SWAYPPLET_FRAME_STATS="$STATS" \
  "$BIN" >"$APP" 2>&1 &
APP_PID=$!
p=""
for _ in $(seq 1 100); do p="$(cat "$PIDFILE" 2>/dev/null)"; [ -n "$p" ] && break; sleep 0.1; done
[ -n "$p" ] || { echo "no pid file"; tail -20 "$APP"; exit 1; }
sleep 2

mkfifo "$FIFO"
"$POINTER" "$LW" "$LH" < "$FIFO" > /dev/null &
PTR_PID=$!
exec 7> "$FIFO"
cursor() { # set x y | press | release
  case "$1" in
    set) printf 'move %s %s\n' "$2" "$3" >&7;;
    press) echo down >&7;;
    release) echo up >&7;;
  esac
}

# Wait until the log has one more line matching $1 than it had ($2).
wait_for() {
  for _ in $(seq 1 100); do
    [ "$(grep -c "$1" "$APP")" -gt "$2" ] && return 0; sleep 0.05
  done
  return 1
}

# A selector is up once its first frame has painted.
open_selector() {
  local seen; seen="$(grep -c 'selector painted' "$APP")"
  "$BIN" screenshot "$1" >/dev/null 2>&1
  wait_for 'selector painted' "$seen" || { echo "selector never painted"; tail -20 "$APP"; exit 1; }
  sleep 0.5
}

mark() { printf '%s\n' "$1" >> "$STATS.marks"; wc -l < "$STATS" >> "$STATS.marks"; }

: > "$STATS.marks"
mark bench
i=0
while [ "$i" -lt "$ROUNDS" ]; do
  # ── Region: drag a rectangle across most of the screen, ~60 steps ──
  open_selector region
  cursor set $((LW / 10)) $((LH / 10))
  sleep 0.2
  mark drag-start
  cursor press
  for s in $(seq 1 60); do
    cursor set $((LW / 10 + s * LW / 80)) $((LH / 10 + s * LH / 90))
    sleep 0.016
  done
  mark drag-end
  seen="$(grep -c 'saved and carded' "$APP")"
  cursor release
  wait_for 'saved and carded' "$seen" || echo "no card"
  sleep 1.5

  # ── Pick: the loupe follows the pointer, ~60 steps ──
  open_selector pick
  mark loupe-start
  for s in $(seq 1 60); do
    cursor set $((LW / 5 + s * LW / 100)) $((LH / 3 + s * LH / 200))
    sleep 0.016
  done
  mark loupe-end
  cursor press; cursor release
  sleep 1.5
  i=$((i + 1))
done

# Windows that existed before the first selector (the bar, the panel) are
# not the selector; their frames are left out.
STARTUP_LINE="$(sed -n 2p "$STATS.marks")"
OLD_WINDOWS="$(head -n "${STARTUP_LINE:-0}" "$STATS" | awk '{ print $2 }' | sort -u | tr '\n' ' ')"
summary() { # label, then the stats lines of that phase on stdin
  awk -v label="$1" -v old="$OLD_WINDOWS" '
    function sort(a, n,   i, j, v) { for (i = 2; i <= n; i++) { v = a[i]; j = i - 1; while (j > 0 && a[j] > v) { a[j + 1] = a[j]; j-- } a[j + 1] = v } }
    BEGIN { split(old, o, " "); for (k in o) skip[o[k]] = 1 }
    ($2 in skip) { next }
    { split($3, iv, "="); split($4, wk, "="); i = iv[2] + 0; w = wk[2] + 0
      if (i == 0 || i > 150) next
      n++; work[n] = w; if (i > 25) late++ }
    END {
      if (n == 0) { printf "%-7s no frames\n", label; exit }
      sort(work, n)
      printf "%-7s frames %d  late %d (%.1f%%)  work p50 %.2f p95 %.2f max %.2f ms\n", label, n, late, 100 * late / n, work[int(n * 0.5) + 1], work[int(n * 0.95) + 1], work[n]
    }'
}

phase() { # name: concatenate every round's slice of the stats between its marks
  awk -v s="$1-start" -v e="$1-end" 'NR % 2 == 1 { k = $0; next } { if (k == s) a = $0; if (k == e) print a, $0 }' "$STATS.marks" |
    while read -r from to; do sed -n "$((from + 1)),${to}p" "$STATS"; done
}

ms() { # pattern → "p50 max" of the ms number on matching lines
  grep "$1" "$APP" | grep -oE '[0-9]+\.[0-9]+ ms' | awk '{ v[++n] = $1 } END { if (!n) { print "-"; exit } for (i = 2; i <= n; i++) { x = v[i]; j = i - 1; while (j > 0 && v[j] > x) { v[j + 1] = v[j]; j-- } v[j + 1] = x } printf "p50 %.1f max %.1f ms (%d)", v[int((n + 1) / 2)], v[n], n }'
}

echo "screenshot bench  ${W}x${H} @${SCALE}  rounds $ROUNDS"
phase drag | summary drag
phase loupe | summary loupe
echo "capture, per output        $(ms 'screenshot: captured')"
echo "request → selector painted $(ms 'selector painted')"
echo "release → main thread free $(ms 'main thread done')"
echo "release → saved, card up   $(ms 'saved and carded')"
rm -f "$STATS.marks"
