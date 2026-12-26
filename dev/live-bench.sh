#!/usr/bin/env bash
# Do live pictures follow their windows, and what does that cost?
#
# Boots a nested headless compositor, plays videos on a workspace nobody is
# on (crates/jump/examples/video.rs), pins it, and counts for a few seconds:
#
#   drawn     pictures each window drew; "held" are those it skipped because
#             the compositor had not answered its frame callback
#   copied    of the window, by the compositor
#   sent      to the panel, once averaged
#   painted   times the pin's window repainted
#   uneven    repaints that came more than half a refresh off the video's pace
#   gpu, cpu  of one engine or core, in percent: compositor + panel
#   wakes     of the capture worker's thread, a second
#
# Under a Poise with poise_window_view_v1 the compositor draws the windows in
# a pin itself: copied, sent and painted must then be 0, and the pictures that
# reached the screen are counted. POSTURE_LIVE=capture measures the capture
# there.
#
# The scenes:
#   rest      a window that draws nothing: everything must be 0
#   30, 60    one video at that rate, in the pin
#   hidden    the 60 one, with the pin tucked away: no copies
#   look      a page without live pictures, at rest: no repaints
#   displays  the Displays page, whose picture of its own screen has itself
#             in it, at rest: it must come to an end
#   switch    the 60 one while Super+Tab is up, which the compositor draws
#             from the real windows: pictures that reached the screen
#   shared    the 60 one in two pins, whole and a piece of it: still one
#             copy per picture, also when the video's workspace is left while
#             a capture of it runs (sway then stops both, see live.rs)
#   off       the 60 one in the pin, with the screen off: no copies
#   10x30, 10x60   ten videos in one pin (--full)
#   locked    as off, with the session locked by $PSTR_LOCKER, a program such
#             as swaylock; it stays locked, so ask for it last
#
# Usage:
#   dev/live-bench.sh [--bin PATH] [--compositor sway|poise] [--scenes a,b]
#                     [--for S] [--full] [--gate]
#
# --gate fails when a picture is lost or work is done for nothing. It gates
# counts, not times; still, a computer too busy to play the videos at their
# pace fails it. Exit 0 good, 1 a
# limit crossed, 2 no GPU or a broken harness.
set -uo pipefail

export PSTR_GPU=1
. "$(dirname "$0")/private-session.sh"
WORK="$PSTR_SESSION"

BIN="${POSTURE_BIN:-target/release/posture}"; VIDEO="${POSTURE_VIDEO:-}"
COMPOSITOR=sway; SCENES=rest,30,60,hidden,off,look,displays,switch,shared; FOR=3; GATE=
SIZE="${PSTR_VIDEO_SIZE:-1920 1080}"
while [ $# -gt 0 ]; do
  case "$1" in
    --bin) BIN="$2"; shift 2;; --video) VIDEO="$2"; shift 2;;
    --compositor) COMPOSITOR="$2"; shift 2;; --scenes) SCENES="$2"; shift 2;;
    --for) FOR="$2"; shift 2;; --full) SCENES="$SCENES,10x30,10x60"; shift;;
    --gate) GATE=1; shift;;
    *) echo "unknown arg: $1" >&2; exit 2;;
  esac
done
[ -n "$VIDEO" ] || VIDEO="$(ls -t target/{release,debug}/examples/video 2>/dev/null | head -1)"
[ -x "$BIN" ] && [ -x "$VIDEO" ] || { echo "build first: posture, and the video example of posture-jump" >&2; exit 2; }
[ -e /dev/dri/renderD128 ] || { echo "no GPU here: nothing to measure" >&2; exit 2; }

cleanup() {
  [ -n "${APP_PID:-}" ] && kill "$APP_PID" 2>/dev/null
  # shellcheck disable=SC2086
  kill ${VIDEOS:-} ${COMP_PID:-} 2>/dev/null
  wait 2>/dev/null
}
trap cleanup EXIT
export SWAYSOCK="$WORK/run/comp.sock"; unset I3SOCK
OUTPUT=HEADLESS-1
if [ "$COMPOSITOR" = poise ]; then
  # A video at the screen's own rate misses a picture whenever its callback
  # comes just after its clock: at 60 one in sight draws two of three here.
  OUTPUT=OFFSCREEN-1; HZ=60; PACE=60
  printf 'default_border none\n' > "$WORK/comp.conf"
  POISE_LOG_FILE=0 POISE_LOG_JOURNAL=0 "${POISE_BIN:-poise}" --offscreen --width 1920 --height 1200 \
    --config "$WORK/comp.conf" --ipc-socket "$SWAYSOCK" --socket wayland-live >"$WORK/comp.log" 2>&1 &
  WD=wayland-live
else
  HZ=120; PACE=90
  printf 'output HEADLESS-1 mode --custom 1920x1200@120Hz position 0 0\ndefault_border none\nxwayland disable\n' > "$WORK/comp.conf"
  WLR_BACKENDS=headless WLR_RENDERER=gles2 WLR_LIBINPUT_NO_DEVICES=1 \
    "${POSTURE_SWAY:-sway}" -d --config "$WORK/comp.conf" >"$WORK/comp.log" 2>&1 &
  WD=
fi
COMP_PID=$!
for _ in $(seq 100); do swaymsg -t get_version >/dev/null 2>&1 && break; sleep 0.1; done
[ -n "$WD" ] || WD="$(grep -oE "wayland display '[^']+'" "$WORK/comp.log" | head -1 | sed "s/.*'\(.*\)'/\1/")"
[ -n "$WD" ] || { echo "the compositor never came up" >&2; tail -20 "$WORK/comp.log" >&2; exit 2; }
export WAYLAND_DISPLAY="$WD"

export POSTURE_DRY_SESSION=1 GTK_A11Y=none NO_AT_BRIDGE=1
# No blinking caret: GTK fades it on every refresh for ten seconds after a
# field got the keyboard, which is no work of a picture's.
mkdir -p "$WORK/conf/gtk-4.0"; export XDG_CONFIG_HOME="$WORK/conf"
printf '[Settings]\ngtk-cursor-blink=false\n' > "$WORK/conf/gtk-4.0/settings.ini"
LOG="$WORK/app.log"; STATS="$WORK/stats"; : > "$STATS"
POSTURE_FRAME_STATS="$STATS" RUST_LOG=warn,posture_jump=info,posture::feed=debug,posture::metrics=debug \
  "$BIN" >"$LOG" 2>&1 &
APP_PID=$!
for _ in $(seq 100); do "$BIN" census 2>/dev/null | grep -q 'live widgets' && break; sleep 0.1; done
kill -0 "$APP_PID" 2>/dev/null || { echo "the panel never came up" >&2; tail -20 "$LOG" >&2; exit 2; }
sleep 1.5

go() { swaymsg "workspace number $1" >/dev/null 2>&1; }
# play COUNT FPS: that many videos on the current workspace.
VIDEOS=
play() {
  rm -f "$WORK"/video.*
  for i in $(seq "$1"); do
    # shellcheck disable=SC2086
    "$VIDEO" "$2" $SIZE >"$WORK/video.$i" 2>>"$WORK/video.err" &
    VIDEOS="$VIDEOS $!"
    sleep 0.15
  done
}
stop() {
  # shellcheck disable=SC2086
  kill $VIDEOS 2>/dev/null; wait $VIDEOS 2>/dev/null; VIDEOS=
}
# "busy total" of the GPU engines a process used (the xe and i915 drivers'
# fdinfo, one entry per client), in cycles or nanoseconds.
gpu() {
  cat /proc/"$1"/fdinfo/* 2>/dev/null | awk '
    /^drm-client-id:/ { c = $2 }
    /^drm-(cycles|engine)-(rcs|ccs|render|compute):/ { b[c, $1] = $2 }
    /^drm-total-cycles-rcs:/ { if ($2 > t) t = $2 }
    END { for (k in b) s += b[k]; printf "%.0f %.0f", s, t }'
}
cpu() { awk '{ print $14 + $15 }' "/proc/$1/stat" 2>/dev/null || echo 0; }
wakes() {
  local t n=0
  for t in /proc/"$APP_PID"/task/*; do
    [ "$(cat "$t/comm" 2>/dev/null)" = jump-live ] &&
      n=$((n + $(awk '/^voluntary/ { print $2 }' "$t/status")))
  done
  echo "$n"
}
lines() { cat "$WORK"/video.* 2>/dev/null | grep -c "^$1"; }
now() { echo "$(wc -l < "$LOG") $(wc -l < "$STATS") $(lines draw) $(lines skip) $(lines shown) $(gpu "$COMP_PID") $(gpu "$APP_PID") $(cpu "$COMP_PID") $(cpu "$APP_PID") $(wakes) $(date +%s%N)"; }

bad=0
printf '%-9s %6s %5s %6s %6s %7s %6s %13s %13s %6s\n' scene drawn held copied sent painted uneven "gpu %" "cpu %" wakes/s
# measure NAME FPS: count for FOR seconds, print the line, and set the
# variables the limits read.
measure() {
  local a b
  read -r -a a <<< "$(now)"; sleep "$FOR"; read -r -a b <<< "$(now)"
  local d=$((b[2] - a[2])) held=$((b[3] - a[3])) seen=$((b[4] - a[4]))
  local log; log="$(sed -n "$((a[0] + 1)),${b[0]}p" "$LOG")"
  copied="$(grep -c 'copy ' <<< "$log")"; sent="$(grep -c ' frame .*x' <<< "$log")"
  read -r painted uneven <<< "$(sed -n "$((a[1] + 1)),${b[1]}p" "$STATS" | awk -v fps="$2" -v hz="$HZ" -v win="${WINDOW:-.}" '
    $2 ~ win { n++; split($3, i, "="); if (fps > 0 && (i[2] < 1000 / fps - 500 / hz || i[2] > 1000 / fps + 500 / hz)) u++ }
    END { print n + 0, u + 0 }')"
  drawn=$d; shown=$seen
  VIEWS=; grep -q 'posture::feed.*join [0-9]* drawn' "$LOG" && VIEWS=1
  local s; s="$(awk -v t="$((b[12] - a[12]))" 'BEGIN { print t / 1e9 }')"
  awk -v n="$1" -v d="$d" -v h="$held" -v c="$copied" -v f="$sent" -v p="$painted" -v u="$uneven" -v s="$s" \
      -v g1="$((b[5] - a[5]))" -v t1="$((b[6] - a[6]))" -v g2="$((b[7] - a[7]))" -v t2="$((b[8] - a[8]))" \
      -v c1="$((b[9] - a[9]))" -v c2="$((b[10] - a[10]))" -v w="$((b[11] - a[11]))" 'BEGIN {
    printf "%-9s %6d %5d %6d %6d %7d %6d %5.1f + %5.1f %5.1f + %5.1f %6.1f\n", n, d, h, c, f, p, u,
      t1 ? 100 * g1 / t1 : 0, t2 ? 100 * g2 / t2 : 0, c1 / s, c2 / s, (w > 0 ? w : 0) / s }'
}
# The windows in a pin, when the compositor draws them itself
# (poise_window_view_v1): nothing is copied, sent or painted for them, and
# every picture reaches the screen.
views() {
  limit "copies, though the compositor draws the window" "$copied" -eq 0
  limit "pictures sent, though the compositor draws the window" "$sent" -eq 0
  limit "repaints, though the compositor draws the window" "$painted" -le 1
  limit "pictures of the video on the screen, of $drawn" "$shown" -ge $((drawn * 95 / 100 - 1))
}
limit() { # WHAT, then a shell test
  local what="$1"; shift
  [ "$@" ] || { echo "  over the limit: $what ($*)"; bad=1; }
}
# On the workspace of the videos: pin it, or let the pin go again.
pin() { "$BIN" pin >/dev/null 2>&1; sleep 0.4; }
# video NAME COUNT FPS: play on a workspace of its own, pinned, and leave it.
WS=20
video() {
  WS=$((WS + 1)); go $WS; play "$2" "$3"; pin; go 1; sleep 1.5
}
end() { go $WS; pin; stop; go 1; sleep 0.3; }

IFS=',' read -r -a scenes <<< "$SCENES"
for scene in "${scenes[@]}"; do
  case "$scene" in
    rest)
      video rest 1 0; sleep 0.5; measure rest 0
      limit "copies of a window at rest" "$copied" -eq 0
      limit "repaints at rest" "$painted" -le 1; end ;;
    30|60|10x30|10x60)
      fps="${scene#*x}"; n=1; [ "$fps" = "$scene" ] || n=10
      video "$scene" "$n" "$fps"; measure "$scene" "$fps"
      if [ -n "$VIEWS" ]; then views; else
        limit "pictures of the video that were shown, of $drawn" "$sent" -ge $((drawn * 95 / 100 - 1))
        limit "copies, of $drawn pictures" "$copied" -le $((drawn + 2 * n))
        limit "repaints, of $drawn pictures" "$painted" -le $((drawn + 3))
      fi
      limit "pictures the window drew" "$drawn" -ge $((n * fps * FOR * PACE / 100)); end ;;
    shared)
      video shared 1 60; go $WS; "$BIN" pin region 200,200,600,400 >/dev/null 2>&1; sleep 0.8
      go 1; sleep 1.5; measure shared 60; [ -z "$VIEWS" ] || views
      limit "copies for two sizes, of $drawn pictures" "$copied" -le $((drawn + 2)); end ;;
    hidden)
      video hidden 1 60; go $WS; sleep 1.5; measure hidden 60
      limit "copies while the pin is hidden" "$copied" -le 2; end ;;
    off)
      video off 1 60; swaymsg "output $OUTPUT power off" >/dev/null 2>&1; sleep 1; measure off 60
      limit "copies while the screen is off" "$copied" -le 2
      swaymsg "output $OUTPUT power on" >/dev/null 2>&1; sleep 1
      if [ -n "$VIEWS" ]; then
        # Nothing is copied: every picture drawn must be on the screen. The
        # rate says little here. At the screen's own rate the video misses
        # every other refresh (HZ above), about 30 a second and 20 on a busy
        # computer; a video that stays stopped draws none.
        was=($(lines draw) $(lines shown)); sleep 1
        drawn=$(($(lines draw) - was[0])); shown=$(($(lines shown) - was[1]))
        limit "pictures on the screen after it came on, of $drawn" "$shown" -ge $((drawn * 95 / 100 - 1))
        limit "pictures drawn in the second after it came on" "$drawn" -ge 15
      else
        before="$(grep -c 'copy ' "$LOG")"; sleep 1
        limit "copies in the second after it came on" "$(($(grep -c 'copy ' "$LOG") - before))" -ge 40
      fi
      end ;;
    locked)
      video locked 1 60
      "${PSTR_LOCKER:?a lock program}" >/dev/null 2>&1 & VIDEOS="$VIDEOS $!"
      sleep 1.5; measure locked 60
      limit "copies while locked" "$copied" -le 2; stop ;;
    look)
      "$BIN" page :look >/dev/null 2>&1; sleep 2.5; measure look 0
      limit "repaints of a page at rest" "$painted" -le 3
      "$BIN" toggle >/dev/null 2>&1; sleep 0.8 ;;
    displays)
      before="$(grep -c 'copy ' "$LOG")"
      "$BIN" page :monitor >/dev/null 2>&1; sleep 2.5
      limit "pictures the page took when it opened" "$(($(grep -c 'copy ' "$LOG") - before))" -ge 1
      measure displays 0
      limit "copies of a screen at rest" "$copied" -le 3
      "$BIN" toggle >/dev/null 2>&1; sleep 0.8 ;;
    switch)
      WS=$((WS + 1)); go $WS; play 1 60; sleep 0.8; go 1; sleep 0.8
      "$BIN" jump >/dev/null 2>&1; sleep 0.8; measure switch 60
      printf '%-9s %6d reached the screen\n' "" "$shown"
      limit "pictures of the video on the screen, of $drawn" "$shown" -ge $((drawn * 95 / 100 - 1))
      limit "pictures the window drew" "$drawn" -ge $((60 * FOR * PACE / 100))
      "$BIN" jump cancel >/dev/null 2>&1; sleep 0.8; stop ;;
    *) echo "unknown scene: $scene" >&2; exit 2 ;;
  esac
done
[ -n "${PSTR_LIVE_APPLOG:-}" ] && cp "$LOG" "$PSTR_LIVE_APPLOG" && cp "$STATS" "$PSTR_LIVE_APPLOG.stats"
kill -0 "$APP_PID" 2>/dev/null || { echo "the panel died" >&2; tail -20 "$LOG" >&2; exit 2; }
[ -z "$GATE" ] || [ "$bad" = 0 ] || exit 1
exit 0
