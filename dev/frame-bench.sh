#!/usr/bin/env bash
# Frame timing for swaypplet's transitions, in numbers.
#
# filmstrip.sh shows what a transition looks like; this says whether it
# keeps up. It boots the same nested headless sway, runs swaypplet with
# GDK_DEBUG=frames, opens and closes the panel and pops notifications a few
# times, and summarises the per-frame log that `SWAYPPLET_FRAME_STATS`
# makes swaypplet write (crates/base-gtk/src/frame_stats.rs):
#
#   frames    frames drawn while something moved (a gap over 150 ms starts
#             a new animation and is not counted as an interval)
#   late      frames that came more than 25 ms after the previous one,
#             which is a skipped refresh at 60 Hz: what reads as a stutter
#   work p50/p95/max   ms of client work per frame (style, layout,
#             snapshot, render submit)
#   first p50/max      the same for a window's first frame, which is where
#             a surface that opens slowly shows
#
# Run it on two binaries on the same compositor to compare them:
#   dev/frame-bench.sh --bin ../swaypplet-old/target/release/swaypplet --sway …/bin/sway
#   dev/frame-bench.sh --bin target/release/swaypplet --sway …/bin/sway
#
# --pin first puts two terminals that redraw every 50 ms on workspace 24 and
# pins it, the way the binding does: the load a live pin puts on the
# compositor (a full-size capture per window frame) and on the main thread.
#
# --steps picks what it measures, in order (default: all of them):
#   open    open and close the Helm ROUNDS times
#   pages   the Helm open, a page switch typed: :wifi, Esc, :audio, Esc
#           (the Helm spec's B0, docs/helm/spec.md §11), ROUNDS times
#   theme   the Helm open on every page built, the mode flipped and back
#           (the 500 ms theme fade restyles every widget), twice
#   notify  pop a notification ROUNDS times
#   hidden  the Helm closed for 5 s: frames drawn and main-thread wakeups
#           then, where nothing at rest should poll, and the app's PSS;
#           reported, not gated
#   cold    not in the default list: the Helm closed, the cgroup the app
#           runs in told to reclaim 1 GB (memory.reclaim: its pages go to
#           swap or are dropped, as under memory pressure), then opened:
#           what an open costs when its pages were paged out. Needs a
#           cgroup of its own the user may write, so run the bench under
#           `systemd-run --user --scope -p MemoryAccounting=yes`.
#   keys    not in the default list: Super+F11 (`exec swaypplet toggle`)
#           and Super+F12 (`nop swaypplet toggle`) typed ROUNDS times each,
#           timed from the key to the Helm's first painted frame;
#           SWPP_BENCH_LOAD=N adds N busy loops. Reported, not gated.
# After the steps, one line times every Helm open from the key to its first
# painted frame, build included when the open had to build it ("helm: open
# to first frame" in the app's log, crates/app/src/surfaces.rs): the first
# open of the run, then the rest. Reported, not gated. The leak soak's
# SWAYPPLET_DROP_AFTER_MS=300 in the environment makes every open a fresh
# build, which is what an open after the old 45 s grace cost.
# Each step prints its own line; the last line, which the gate reads, is
# every step together.
# --scale N runs the output at that scale (the laptop's 2).
#
# --gate exits 1 when a limit below is crossed, for .githooks/pre-push. The
# limits sit above what the 2026-09-26 build measured over six runs (late
# 6.5-10.4 %, work p95 2.3-5.8 ms, first frame up to 270 ms), so noise does
# not trip them and a real regression does.
#
# The headless backend's refresh is simulated, so absolute numbers are not
# the laptop's; differences between two binaries on it are.
set -uo pipefail

if [ -z "${SWPP_DBUS:-}" ]; then
  exec env SWPP_DBUS=1 dbus-run-session -- "$0" "$@"
fi

BIN="target/release/swaypplet"
SWAY_BIN="${SWAYPPLET_SWAY:-sway}"
ROUNDS=6
RES="1400x900"
SCALE=1
STEPS="open,pages,theme,notify,hidden"
THEME="dark"
PIN=""
GATE=""
while [ $# -gt 0 ]; do
  case "$1" in
    --bin) BIN="$2"; shift 2;; --sway) SWAY_BIN="$2"; shift 2;;
    --rounds) ROUNDS="$2"; shift 2;; --res) RES="$2"; shift 2;;
    --theme) THEME="$2"; shift 2;;
    --scale) SCALE="$2"; shift 2;; --steps) STEPS="$2"; shift 2;;
    --pin) PIN=1; shift;;
    --gate) GATE=1; shift;;
    *) echo "unknown arg: $1" >&2; exit 2;;
  esac
done
W="${RES%x*}"; H="${RES#*x}"
RUNTIME="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
CFG="$(mktemp /tmp/swpp-bench-XXXX.conf)"
LOG="$(mktemp /tmp/swpp-bench-XXXX.log)"
APP="$(mktemp /tmp/swpp-bench-XXXX.app)"
SOCK="$RUNTIME/sway-bench-$$.sock"

{
  printf 'output HEADLESS-1 resolution %sx%s position 0 0 scale %s\n' "$W" "$H" "$SCALE"
  printf 'output HEADLESS-1 bg #505860 solid_color\n'
  printf 'default_border none\nxwayland disable\n'
  printf 'blur enable\nblur_passes 1\nblur_radius 5\n'
  # The `keys` step's two ways from a key to the panel: a client process
  # (what sway.nix bound until 2026-12), and sway's binding event.
  printf 'bindsym Mod4+F11 exec %s toggle\n' "$(realpath "$BIN")"
  printf 'bindsym Mod4+F12 nop swaypplet toggle\n'
} > "$CFG"

PIDFILE="$RUNTIME/swaypplet.pid"
SAVED_PID="$(cat "$PIDFILE" 2>/dev/null)"
cleanup() {
  [ -n "${APP_PID:-}" ] && kill "$APP_PID" 2>/dev/null
  [ -n "${SWAY_PID:-}" ] && kill "$SWAY_PID" 2>/dev/null
  # The pid file is shared with the live session; put its pid back.
  [ -n "${SAVED_PID:-}" ] && printf '%s' "$SAVED_PID" > "$PIDFILE"
  [ -n "${SWPP_BENCH_KEEP:-}" ] && cp "${STATS:-/dev/null}" "$SWPP_BENCH_KEEP"
  [ -n "${SWPP_BENCH_APPLOG:-}" ] && cp "$APP" "$SWPP_BENCH_APPLOG"
  rm -f "$CFG" "$LOG" "$APP" "${STATS:-}"
  [ -n "${CONF:-}" ] && rm -rf "$CONF"
  return 0
}
trap cleanup EXIT

export SWAYSOCK="$SOCK"
# swaypplet reads I3SOCK first; an inherited one reaches the live session.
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
# The mode comes from a settings file of the run's own, not SWAYPPLET_MODE,
# which would pin it: the theme step flips it there, as the Look pane does.
CONF="$(mktemp -d /tmp/swpp-bench-conf-XXXX)"
mkdir -p "$CONF/swaypplet"
SETTINGS="$CONF/swaypplet/settings.json"
printf '{"look":{"mode":"%s"}}\n' "$THEME" > "$SETTINGS"
export XDG_CONFIG_HOME="$CONF"
export GTK_A11Y=none NO_AT_BRIDGE=1
STATS="$(mktemp /tmp/swpp-bench-XXXX.stats)"
RUST_LOG="${RUST_LOG:-warn,swaypplet::metrics=info}" \
  SWAYPPLET_FRAME_STATS="$STATS" "$BIN" >"$APP" 2>&1 &
APP_PID=$!
p=""
for _ in $(seq 1 100); do p="$(cat "$PIDFILE" 2>/dev/null)"; [ -n "$p" ] && break; sleep 0.1; done
[ -n "$p" ] || { echo "no pid file"; tail -20 "$APP"; exit 1; }
sleep 2
if [ -n "$PIN" ]; then
  ticker='i=0; while :; do i=$((i+1)); printf "\033[4%dm %05d %s \033[0m\n" $((i%6+1)) $i "$(date +%T.%N)"; sleep 0.05; done'
  for _ in 1 2; do
    swaymsg "workspace number 24" >/dev/null 2>&1
    swaymsg exec "timeout 120 alacritty -e sh -c '${SWPP_BENCH_PIN_CMD:-$ticker}'" >/dev/null 2>&1
    sleep 1.2
  done
  "$BIN" pin >/dev/null 2>&1
  sleep 0.6
  swaymsg "workspace number 1" >/dev/null 2>&1
  sleep 2
fi
# Everything before this line is startup; the summary starts after it.
start=$(wc -l < "$STATS")

# Keys go through the nested compositor's virtual keyboard (wtype), so they
# take the path a real key takes. Its wait is inside the one wtype: a
# second keyboard appearing races the first key (dev/render.sh).
keys() { "${WTYPE_BIN:-wtype}" "$@" >/dev/null 2>&1 || echo "frame-bench: wtype failed" >&2; }
flip_mode() {
  local to="$1"
  printf '{"look":{"mode":"%s"}}\n' "$to" > "$SETTINGS.new" && mv "$SETTINGS.new" "$SETTINGS"
}
# Lines of the stats file each step owns: "name first last".
SEGMENTS=""
step_open() {
  local i=0
  while [ "$i" -lt "$ROUNDS" ]; do
    kill -USR1 "$p"; sleep 1.0
    kill -USR1 "$p"; sleep 1.0
    i=$((i + 1))
  done
}
step_pages() {
  local i=0
  while [ "$i" -lt "$ROUNDS" ]; do
    kill -USR1 "$p"
    keys -s 700 ":wifi" -s 700 -k Escape -s 500 ":audio" -s 700 -k Escape -s 500 -k Escape
    sleep 0.8
    i=$((i + 1))
  done
}
step_theme() {
  local other=light
  [ "$THEME" = light ] && other=dark
  kill -USR1 "$p"; sleep 1.2
  for _ in 1 2; do
    flip_mode "$other"; sleep 1.5
    flip_mode "$THEME"; sleep 1.5
  done
  kill -USR1 "$p"; sleep 1.0
}
step_notify() {
  local i=0
  while [ "$i" -lt "$ROUNDS" ]; do
    notify-send -t 1200 "bench $i" "a notification to animate in and out"
    sleep 2.0
    i=$((i + 1))
  done
}
# Key to first painted frame, through sway, for each way a binding can
# reach the panel: F11 execs `swaypplet toggle` (a process that forwards
# the word over D-Bus), F12 is `nop swaypplet toggle` (sway's binding
# event, read in-process). Timed from just before wtype, so both include
# wtype's own start; their difference is the path. SWPP_BENCH_LOAD=N runs
# N busy loops during the step: the same keys with every core contended.
KEYS=""
step_keys() {
  local hogs="" i key t0 pairs=""
  for i in $(seq 1 "${SWPP_BENCH_LOAD:-0}"); do
    timeout 120 sh -c 'while :; do :; done' & hogs="$hogs $!"
  done
  [ -n "$hogs" ] && sleep 1
  for key in F11 F12; do
    i=0
    while [ "$i" -lt "$ROUNDS" ]; do
      t0=$(date +%s%3N)
      keys -M logo -k "$key" -m logo
      sleep 1.0
      pairs="$pairs$key $t0
"
      kill -USR1 "$p"; sleep 1.0
      i=$((i + 1))
    done
  done
  [ -n "$hogs" ] && kill $hogs 2>/dev/null
  KEYS="$(printf '%s' "$pairs" | awk -v hogs="${SWPP_BENCH_LOAD:-0}" '
    NR == FNR { if ($0 ~ /first frame painted at/) at[++n] = $NF; next }
    { for (j = 1; j <= n; j++) if (at[j] >= $2) { d[$1, ++c[$1]] = at[j] - $2; break } }
    END {
      for (k = 1; k <= 2; k++) {
        key = (k == 1) ? "F11" : "F12"; name = (k == 1) ? "exec client" : "sway event "
        m = c[key]; if (m == 0) continue
        for (i = 1; i <= m; i++) v[i] = d[key, i]
        for (i = 2; i <= m; i++) { x = v[i]; j = i - 1; while (j > 0 && v[j] > x) { v[j + 1] = v[j]; j-- } v[j + 1] = x }
        printf "keys %s: key to first frame p50 %d max %d ms (%d, %d busy loops)\n", name, v[int(m * 0.5) + 1], v[m], m, hogs
      }
    }' "$APP" -)"
}
# The main thread's wakeups: its voluntary context switches.
wakeups() { awk '/^voluntary_ctxt_switches/ { print $2 }' "/proc/$p/task/$p/status" 2>/dev/null || echo 0; }
HIDDEN=""
step_hidden() {
  sleep 2
  local f0 w0 f1 w1
  f0=$(wc -l < "$STATS"); w0=$(wakeups)
  sleep 5
  f1=$(wc -l < "$STATS"); w1=$(wakeups)
  HIDDEN="hidden 5 s: $((f1 - f0)) frames, $((w1 - w0)) main-thread wakeups, PSS $(awk '/^Pss:/ { printf "%d", $2 / 1024 }' "/proc/$p/smaps_rollup") MB"
}
COLD=""
opens() { grep -oE 'helm: open to first frame [0-9]+' "$APP" | awk '{ print $NF }'; }
step_cold() {
  local cg rec n
  cg="/sys/fs/cgroup$(sed -n 's/^0:://p' "/proc/$p/cgroup")"
  if [ ! -w "$cg/memory.reclaim" ]; then
    COLD="cold: $cg/memory.reclaim is not writable (systemd-run --user --scope)"
    return
  fi
  sleep 2
  rec=$(awk '/^(anon|file) / { s += $2 } END { printf "%d", s / 1048576 }' "$cg/memory.stat")
  echo 1G > "$cg/memory.reclaim" 2>/dev/null
  rec=$((rec - $(awk '/^(anon|file) / { s += $2 } END { printf "%d", s / 1048576 }' "$cg/memory.stat")))
  sleep 1
  n=$(opens | wc -l)
  kill -USR1 "$p"; sleep 1.5
  kill -USR1 "$p"; sleep 1
  COLD="cold: $rec MB reclaimed, then helm open to first frame $(opens | sed -n "$((n + 1))p") ms"
}
IFS=',' read -r -a steps <<< "$STEPS"
for s in "${steps[@]}"; do
  from=$(wc -l < "$STATS")
  "step_$s"
  sleep 1
  [ "$s" = hidden ] || [ "$s" = cold ] || [ "$s" = keys ] || SEGMENTS="$SEGMENTS$s $((from + 1)) $(wc -l < "$STATS")
"
done

summary() {
  awk -v gate="$1" -v label="$2" '
  function sort(a, n,   i, j, v) { for (i = 2; i <= n; i++) { v = a[i]; j = i - 1; while (j > 0 && a[j] > v) { a[j + 1] = a[j]; j-- } a[j + 1] = v } }
  {
    split($3, iv, "="); split($4, wk, "="); i = iv[2] + 0; w = wk[2] + 0
    if (i == 0 || i > 150) { f++; first[f] = w; next }
    n++; work[n] = w; if (i > 25) late++
  }
  END {
    if (n == 0) { print label "no frames"; exit (gate ? 1 : 0) }
    sort(work, n); sort(first, f)
    lp = 100 * late / n; p95 = work[int(n * 0.95) + 1]; fmax = first[f]
    printf "%sframes %d  late %d (%.1f%%)  work p50 %.2f p95 %.2f max %.2f ms  first p50 %.1f max %.1f ms (%d)\n", label, n, late, lp, work[int(n * 0.5) + 1], p95, work[n], first[int(f * 0.5) + 1], fmax, f
    if (gate) {
      bad = 0
      if (lp > 15) { print "gate: more than 15 % of frames late"; bad = 1 }
      if (p95 > 8) { print "gate: p95 work per frame over 8 ms"; bad = 1 }
      if (fmax > 400) { print "gate: a first frame over 400 ms"; bad = 1 }
      exit bad
    }
  }'
}

# One line per step, then the whole run, which the gate reads.
# The theme fade is gated on its own line as well: its four fades are a
# few dozen of the run's frames, and the whole run's p95 would hide them.
STEP_BAD=0
while read -r name a b; do
  [ -n "$name" ] || continue
  step_gate=""
  [ "$name" = theme ] && step_gate="$GATE"
  sed -n "${a},${b}p" "$STATS" | summary "$step_gate" "$(printf '%-7s' "$name")" || STEP_BAD=1
done <<< "$SEGMENTS"
[ -n "$HIDDEN" ] && echo "$HIDDEN"
[ -n "$COLD" ] && echo "$COLD"
[ -n "$KEYS" ] && echo "$KEYS"
opens | awk '{ v[++n] = $1 }
  END {
    if (n == 0) exit
    m = 0; for (i = 2; i <= n; i++) { r[++m] = v[i] }
    for (i = 2; i <= m; i++) { x = r[i]; j = i - 1; while (j > 0 && r[j] > x) { r[j + 1] = r[j]; j-- } r[j + 1] = x }
    if (m == 0) { printf "helm open to first frame: first %d ms\n", v[1]; exit }
    printf "helm open to first frame: first %d ms, then p50 %d max %d ms (%d)\n", v[1], r[int(m * 0.5) + 1], r[m], m
  }'
# The gate reads every step, the theme fade among them: it restyles once
# and cross-fades a picture (crates/ui/src/theme/crossfade.rs), where it
# used to restyle every widget on every frame (12-26 ms p95 with the Helm
# open, the Helm spec's §14 risk, measured in B0).
printf '%s' "$SEGMENTS" | while read -r name a b; do
  [ -n "$name" ] && sed -n "${a},${b}p" "$STATS"
done | summary "$GATE" "" || exit 1
exit "$STEP_BAD"
