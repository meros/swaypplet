#!/usr/bin/env bash
# Leak soak: does anything the panel builds again and again stay alive?
#
# Boots a nested headless sway in a session of its own
# (dev/private-session.sh), starts the panel in it with a Bluetooth scan that never settles
# (POSTURE_FAKE_BLUETOOTH), and runs each scenario below N times between
# two censuses (`posture census`, crates/base-gtk/src/census.rs: live widgets
# per type), with a third census halfway. A type that grows by N/2 or more
# over N repetitions, in both halves, while the total grows by N/2 or more
# as well, grows with the repetitions: that is a leak, it is named, and the
# run fails. Growth in one half only is a one-time step (a list that filled
# or emptied once), shown but not counted.
#
# The leak this exists for: every Bluetooth row the list rebuilt during a
# scan stayed alive through its own handlers, and the panel grew by hundreds
# of MB an hour. heaptrack showed it as `g_malloc0`; a census shows it as
# `GtkEntry +769`.
#
# Usage:
#   dev/leak-soak.sh [--bin PATH] [--reps N] [--only NAME[,NAME…]] [--split]
#   dev/leak-soak.sh --list
#
# --split runs the scenarios in four groups side by side, each in a session
# and a panel of its own. A scenario is nearly all waiting for a surface to
# open or fade, so the run takes as long as the longest group and not as the
# sum of them. The scenarios and their repetitions are the same.
#
# Exit 0: nothing grew. 1: something leaked (named on stderr). 2: harness.
set -uo pipefail

SCENARIOS=(helm pages search launcher notify notify-low notify-replace osd keybinds
           workspaces windows bluetooth)

if [ "${1:-}" = --list ]; then printf '%s\n' "${SCENARIOS[@]}"; exit 0; fi

# --split: about a minute a group at 10 repetitions. Every scenario must be in one.
SPLIT=(pages search,windows helm,workspaces,launcher,keybinds
         notify,notify-low,notify-replace,osd,bluetooth)
if [[ " $* " == *" --split "* ]]; then
  if [ "$(tr ' ' '\n' <<<"${SPLIT[*]//,/ }" | sort)" != "$(printf '%s\n' "${SCENARIOS[@]}" | sort)" ]; then
    echo "--split: the groups and the scenarios differ" >&2; exit 2
  fi
  args=()
  for a in "$@"; do
    case "$a" in
      --split) ;;
      --only) echo "--split runs every scenario; leave out --only" >&2; exit 2 ;;
      *) args+=("$a") ;;
    esac
  done
  logs="$(mktemp -d "${TMPDIR:-/tmp}/pstr-split-XXXX")"; pids=()
  trap 'kill "${pids[@]}" 2>/dev/null; wait; rm -rf "$logs"' EXIT
  trap 'exit 2' INT TERM HUP
  for i in "${!SPLIT[@]}"; do
    "$0" "${args[@]}" --only "${SPLIT[$i]}" >"$logs/$i" 2>&1 &
    pids+=($!)
  done
  status=0
  for i in "${!pids[@]}"; do
    wait "${pids[$i]}"; s=$?
    cat "$logs/$i" >&2
    # A leak (1) is said before a harness that failed (2).
    case "$s" in
      0) ;;
      1) status=1 ;;
      *) echo "group ${SPLIT[$i]}: exit $s" >&2; [ "$status" = 1 ] || status=2 ;;
    esac
  done
  exit "$status"
fi

# Plain software drawing, as `nix flake check` runs this (nix/headless-session.sh):
# it counts widgets and looks at no picture, and GL in software costs every
# group memory and CPU.
export WLR_RENDERER="${WLR_RENDERER:-pixman}" GSK_RENDERER="${GSK_RENDERER:-cairo}"

# A session of its own: runtime directory, bus, cache and state.
. "$(dirname "$0")/private-session.sh"

BIN="${POSTURE_BIN:-posture}"; REPS=20; ONLY=""
while [ $# -gt 0 ]; do
  case "$1" in
    --bin) BIN="$2"; shift 2;; --reps) REPS="$2"; shift 2;;
    --only) ONLY="$2"; shift 2;;
    *) echo "unknown arg: $1" >&2; exit 2;;
  esac
done

RUNTIME="$XDG_RUNTIME_DIR"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/pstr-soak-XXXX")"
SOCK="$RUNTIME/sway-soak-$$.sock"
printf 'output HEADLESS-1 resolution 1600x1000 position 0 0 scale 1\nxwayland disable\n' > "$WORK/sway.conf"

cleanup() {
  [ -n "${APP_PID:-}" ] && kill "$APP_PID" 2>/dev/null
  [ -n "${SWAY_PID:-}" ] && kill "$SWAY_PID" 2>/dev/null
  wait 2>/dev/null
  rm -rf --one-file-system "$WORK"
}
trap cleanup EXIT

export SWAYSOCK="$SOCK"
unset I3SOCK  # the nested socket only (see dev/render.sh)
WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -d --config "$WORK/sway.conf" >"$WORK/sway.log" 2>&1 &
SWAY_PID=$!
for _ in $(seq 80); do swaymsg -t get_version >/dev/null 2>&1 && break; sleep 0.1; done
WD=""
for _ in $(seq 40); do
  WD="$(grep -oE "wayland display '[^']+'" "$WORK/sway.log" | head -1 | sed "s/.*'\(.*\)'/\1/")"
  [ -n "$WD" ] && break; sleep 0.1
done
[ -n "$WD" ] || { echo "sway never came up" >&2; cat "$WORK/sway.log" >&2; exit 2; }
export WAYLAND_DISPLAY="$WD"

# Never the real thing (see dev/render.sh), and the one output is a screen.
export POSTURE_DRY_SESSION=1 POSTURE_SCREENS=HEADLESS-1
export POSTURE_FAKE_BLUETOOTH=1
# Settings of its own: the user's would decide what the pages show, and the
# pages can write them.
mkdir -p "$WORK/conf"
export XDG_CONFIG_HOME="$WORK/conf"
# The Helm and settings are dropped once they stay closed (crates/app/src/
# surfaces.rs). Here after 300 ms rather than 45 s, so every open in a
# scenario builds them again, and a tree that a close does not free shows
# as growth.
export POSTURE_DROP_AFTER_MS=300
# Never the host's elephant either: what the omnibox shows would depend on
# the host's daemon, its index and its load. Its replies race the next query
# (the local pass narrows the last remote rows), and under load a reply that
# usually loses landed and moved `pages` or `search` by one burst of rows
# (GtkLabel +6, GtkBox +6, or a whole result set) that never grew again.
# Down, it answers at once; the rows still come from frecency, apps,
# settings and actions. A late fill can still come from elsewhere, which is
# what the halves below are for.
export POSTURE_ELEPHANT_SOCKET="$WORK/no-elephant.sock"
# Nor the host's apps, for the same reason: what is installed decides how
# many rows a query draws.
export POSTURE_APP_DIRS=/nonexistent
# No screen reader here, and the a11y bus would only time out.
export GTK_A11Y=none
"$BIN" >"$WORK/app.log" 2>&1 &
APP_PID=$!
for _ in $(seq 100); do "$BIN" census >/dev/null 2>&1 && break; sleep 0.2; done
"$BIN" census >/dev/null 2>&1 || { echo "the panel never answered" >&2; tail -20 "$WORK/app.log" >&2; exit 2; }

# Once the panel has taken its settled baseline (a minute or more in, on a
# loaded host well into the run), `posture census` starts with a
# `grown since start: +N (was -> is): …` line (crates/base-gtk/src/census.rs,
# `since_start`). That line is the panel's own growth since then, not this
# scenario's: read the census without it, so the first line is always the
# total and the rest the types.
counts() { "$BIN" census "$@" | grep -v '^grown since start:'; }
# count FILE: the types into FILE and the total into $total, from one census.
# Asked again while the panel is too busy to answer, and the end of the run
# when it never does: a missing census must not read as an empty one, which
# would show a leak that is not there or hide one that is.
count() {
  local try first
  for try in $(seq 30); do
    counts >"$WORK/census" 2>"$WORK/census.err"
    first="$(head -1 "$WORK/census")"
    case "$first" in
      *" live widgets") total="${first%% *}"; tail -n +2 "$WORK/census" >"$1"; return ;;
    esac
    sleep 0.3
  done
  echo "the panel is not counting widgets: $first $(tail -n 3 "$WORK/census.err")" >&2
  exit 2
}
count /dev/null
quiet() { "$BIN" "$@" >/dev/null 2>&1; }

PAGES=(:wifi :bt :disp :audio :clip :notif :power :media
       :look :glass :idle :bar :input :alerts :launch :monitor :nixos :quality)

# One repetition of each scenario. Every one ends where it began.
step() {
  case "$1" in
    helm) quiet toggle; sleep 0.4; quiet toggle; sleep 0.8 ;;
    # The settings prefixes among them open settings (`posture page`),
    # and the Helm prefix after them puts it away; the last one is
    # settings', which the closing toggle puts away.
    pages) for p in "${PAGES[@]}"; do quiet page "$p"; sleep 0.25; done
           quiet toggle; sleep 0.8 ;;
    # Text that is not a prefix goes into the Helm's omnibox as typed, and
    # the results under it are rebuilt for every query.
    search) for q in fi term set blue vol scr; do quiet page "$q"; sleep 0.3; done
            quiet toggle; sleep 0.8 ;;
    launcher) quiet launcher; sleep 0.4; quiet launcher; sleep 0.4 ;;
    workspaces) swaymsg -q workspace 2; sleep 0.3; swaymsg -q workspace 3; sleep 0.3
                swaymsg -q workspace 1; sleep 0.3 ;;
    windows) swaymsg -q exec "alacritty --class soak -e sleep 30"; sleep 1.2
             swaymsg -q '[app_id="soak"] kill'; sleep 0.8 ;;
    notify) notify-send -t 400 -a "Soak$((RANDOM % 4))" "soak $RANDOM" "body"; sleep 0.6 ;;
    notify-low) notify-send -u low -a Soak "soak low $RANDOM" "body"; sleep 0.3 ;;
    notify-replace) notify-send -r 4242 -t 2000 -a Soak -h "int:value:$((RANDOM % 100))" \
                      "copying" "$RANDOM files"; sleep 0.3 ;;
    osd) quiet osd --caps-lock; sleep 0.3 ;;
    keybinds) quiet keybinds show; sleep 0.4; quiet keybinds hide; sleep 0.4 ;;
    # The fake scan reshuffles every 0.5 s; one step is one reshuffle, with
    # the page on screen and then off it.
    bluetooth) sleep 0.5 ;;
  esac
}

before_scenario() {
  case "$1" in
    bluetooth) quiet page :bt ;;
    # The store keeps the last 50 (notifyd MAX_NOTIFICATIONS): fill it, so
    # history entries the soak adds replace old ones instead of growing a
    # list that is allowed to grow.
    notify*) for i in $(seq 55); do notify-send -u low -a Fill "fill $i" x; done ;;
  esac
  sleep 1
}
after_scenario() { [ "$1" = bluetooth ] && quiet toggle; sleep 1; }

# The verdict lines of one kind, as one comma-separated list.
verdict() { awk -v k="$1" '$1 == k { sub(/^[a-z]+ /, ""); printf "%s%s", n++ ? ", " : "", $0 }'; }

leaked=0
printf '%-15s %8s %8s %5s  %s\n' scenario before after secs grew >&2
for s in "${SCENARIOS[@]}"; do
  if [ -n "$ONLY" ] && ! [[ ",$ONLY," == *",$s,"* ]]; then continue; fi
  t0=$SECONDS
  before_scenario "$s"
  # Warm up first: the first time anything opens it builds what it keeps.
  step "$s"; step "$s"; sleep 1
  count "$WORK/before"; wb=$total
  half=$(( REPS / 2 ))
  for _ in $(seq "$half"); do step "$s"; done
  sleep 2  # let exits finish their fades and be dropped
  count "$WORK/mid"
  for _ in $(seq $(( REPS - half ))); do step "$s"; done
  sleep 2
  count "$WORK/after"; wa=$total
  after_scenario "$s"
  # A leak grows with every repetition, so in each half too, by at least a
  # quarter of what it needs over the whole run. A list that fills or
  # empties once, late (an async answer landing after the warm-up), grows
  # in one half and not the other.
  verdicts="$(awk -v reps="$REPS" '
    FILENAME == ARGV[1] { before[$2] = $1; next }
    FILENAME == ARGV[2] { mid[$2] = $1; next }
    { d = $1 - before[$2]; a = mid[$2] - before[$2]; b = $1 - mid[$2]
      if (d * 2 < reps) next
      if (a * 8 >= reps && b * 8 >= reps) printf "grew %s +%d\n", $2, d
      else printf "step %s +%d (%+d, %+d)\n", $2, d, a, b }
  ' "$WORK/before" "$WORK/mid" "$WORK/after")"
  grew="$(verdict grew <<<"$verdicts")"; step_note="$(verdict step <<<"$verdicts")"
  # A leak raises the total too. A type that grew while the total did not
  # is churn: the fake scan reshuffles which rows exist, and one census can
  # catch more label rows and fewer of something else (GtkLabel +6 with
  # the total flat, at 10 repetitions).
  if [ -n "$grew" ] && [ $(( (wa - wb) * 2 )) -lt "$REPS" ]; then
    grew="${grew%, } (total flat: churn, not counted)"
    printf '%-15s %8s %8s %5s  %s\n' "$s" "$wb" "$wa" "$((SECONDS - t0))" "$grew" >&2
    continue
  fi
  printf '%-15s %8s %8s %5s  %s\n' "$s" "$wb" "$wa" "$((SECONDS - t0))" "${grew%, }" >&2
  [ -n "$step_note" ] &&
    printf '%-15s %8s %8s %5s  %s\n' "" "" "" "" "$step_note (one half only: a step, not counted)" >&2
  [ -n "$grew" ] && leaked=1
done

if [ "$leaked" = 1 ]; then
  echo "LEAK: the types above grew with the repetitions ($REPS each)" >&2
  exit 1
fi
echo "no leak over $REPS repetitions of each scenario" >&2
