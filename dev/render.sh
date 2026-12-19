#!/usr/bin/env bash
# Headless render harness for swaypplet visual validation.
#
# Boots a nested headless sway under its OWN dbus session (so swaypplet's
# GApplication single-instance lock doesn't defer to the live-session copy),
# runs a swaypplet binary inside it, opens the requested surface, and captures
# a PNG with grim. Lets us iterate on CSS/layout with real screenshots without
# a nixos rebuild or touching the live session.
#
# Usage:
#   dev/render.sh [--bin PATH] [--res WxH] [--out FILE] [--mode panel|launcher|polkit|preview:NAME] [--css FILE]
#   SWPP_SEED_CLIPBOARD=1 dev/render.sh --mode preview:clipboard   # rows to draw
#   SWPP_SEED_CLIPBOARD=1 SWAYPPLET_PANEL_QUERY=:clip dev/render.sh # the Helm's Clipboard page
#   dev/render.sh --mode keybinds --res 1600x1000                  # the held-Super sheet
#   dev/render.sh --mode jump --res 1280x800                       # the Super+Tab card, live
#   SWPP_SHOTS=3 dev/render.sh --mode jump --res 1280x800          # a series, and the diff
#   SWPP_PEEK=24 dev/render.sh --mode jump --res 1280x800          # the bar's peek at workspace 24
#   SWPP_PIN=24 dev/render.sh --mode jump --res 1280x800           # workspace 24 pinned, from 1
#   SWPP_PIN=24 SWPP_PINS_OPEN=1 dev/render.sh --mode jump ...     # and the bar's pins popover
#   SWPP_OUTPUTS=2 dev/render.sh --mode keybinds --res 1280x800    # every output, side by side
#   SWPP_OUTPUTS=2 dev/render.sh --mode osd --res 1280x800         # the OSD card, on each output
#   dev/render.sh --mode screenshot --res 1200x800                 # the region selector
#   dev/render.sh --mode notifications --res 700x900                # the popup stack
#   dev/render.sh --mode quiet --res 1200x900                       # held while fullscreen, the panel's DND tile
#   SWPP_QUIET_STAGE=after dev/render.sh --mode quiet --res 1200x900 # the count card once it ends
#   SWPP_QUIET_SHARE=1 dev/render.sh --mode quiet ...               # a shared screen (dev/fake-screencast.sh) instead
#   SWPP_REPORT_TEXT='It flickers' dev/render.sh --mode report      # the report card
#   SWPP_SELECT_RECT=120,90,540,330 dev/render.sh --mode screenshot # with a selection drawn
#   SWPP_THEME=light SWPP_BG=black dev/render.sh --mode panel     # light mode over a black desktop
#   SWPP_BG=~/Pictures/wallpapers/x.jpg dev/render.sh --mode osd   # over a given wallpaper
#   SWPP_KEYS="'shut down' -k Return" dev/render.sh --mode panel  # typed, as a keyboard would
#   SWPP_SCALE=2 dev/render.sh --res 2880x1800 --mode jump          # the laptop's 2x
#   SWPP_TOPLEVELS=1 ...                                            # and every window, grim -T, beside OUT
#
# --mode keybinds copies the live session's bindsym lines into the nested
# config (SWPP_KEYBINDS_FROM overrides the source), because the sheet is
# derived from whatever config sway loaded and an empty one renders empty.
# No `set -e`: this harness polls with `cond && break` loops, which trip the
# set -e + &&-list gotcha (a false test exits the script). Errors are checked
# explicitly with `|| { …; exit 1; }` instead.
set -uo pipefail

# Re-exec under a private dbus session bus so GApplication single-instance
# doesn't hand off to the live-session swaypplet.
if [ -z "${SWPP_DBUS:-}" ]; then
  exec env SWPP_DBUS=1 dbus-run-session -- "$0" "$@"
fi

BIN="${SWAYPPLET_BIN:-swaypplet}"
# See preset-sheet.sh: the PATH sway can be a build whose liquid glass shader
# does not compile headless; SWAY_BIN and GRIM_BIN name working ones.
SWAY_BIN="${SWAY_BIN:-sway}"
GRIM_BIN="${GRIM_BIN:-grim}"
# SWPP_APP_LOG: where the app's log goes; give a run its own when another
# session may be rendering at the same time.
APP_LOG="${SWPP_APP_LOG:-/tmp/swpp-app.log}"
RES="1200x1600"; OUT="/tmp/swaypplet-shot.png"; MODE="panel"; CSS="${SWAYPPLET_CSS:-}"
while [ $# -gt 0 ]; do
  case "$1" in
    --bin) BIN="$2"; shift 2;; --res) RES="$2"; shift 2;;
    --out) OUT="$2"; shift 2;; --mode) MODE="$2"; shift 2;;
    --css) CSS="$2"; shift 2;; *) echo "unknown arg: $1" >&2; exit 2;;
  esac
done
W="${RES%x*}"; H="${RES#*x}"
RUNTIME="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
CFG="$(mktemp /tmp/swpp-sway-XXXX.conf)"
LOG="$(mktemp /tmp/swpp-sway-XXXX.log)"
SOCK="$RUNTIME/sway-render-$$.sock"
{
  printf 'output HEADLESS-1 resolution %sx%s position 0 0 scale %s\n' "$W" "$H" "${SWPP_SCALE:-1}"
  printf 'xwayland disable\n'
  LOOK_FROM="${SWPP_GLASS_FROM:-$HOME/.config/sway/config}"
  # SWPP_LOOK=live: the whole look of the session the harness runs in (gaps,
  # corner radius, shadows, fonts, borders, title bars and the glass blocks),
  # so a shot of a window among windows looks like the desktop it documents.
  # What belongs to the machine stays out: no exec, no input or output block
  # (the headless output above and SWPP_WALLPAPER set those), no bindings
  # unless the mode asks for them below, and no workspace pinned to a
  # connector the nested session does not have.
  if [ "${SWPP_LOOK:-}" = live ] && [ -r "$LOOK_FROM" ]; then
    awk '
      skip && /^[[:space:]]*}[[:space:]]*$/ { skip = 0; next }
      skip { next }
      /^[[:space:]]*(input|output)[[:space:]].*{[[:space:]]*$/ { skip = 1; next }
      /^[[:space:]]*(exec|exec_always|bindsym|bindcode|bindswitch)[[:space:]]/ { next }
      /^[[:space:]]*workspace[[:space:]].*[[:space:]]output[[:space:]]/ { next }
      { print }
    ' "$LOOK_FROM"
  else
    printf 'default_border none\n'
  fi
  # A wallpaper, for a shot that is about one: the glass frosts what is
  # behind it, and `look.tint` takes its hue from whatever sway's `bg` line
  # names (swaypplet crates/ui/src/theme/wallpaper.rs). Without this the desktop is black,
  # which is the best case for contrast and the wrong one for colour.
  #   SWPP_WALLPAPER=~/Pictures/wallpapers/x.jpg dev/render.sh --mode panel
  [ -n "${SWPP_WALLPAPER:-}" ] && printf 'output HEADLESS-1 bg "%s" fill\n' "$SWPP_WALLPAPER"
  # Preview windows are normal toplevels; float them so they render at their
  # natural requested size instead of being tiled to fill the output.
  printf 'for_window [app_id="dev.swaypplet..*"] floating enable\n'
  # Mirror the live session's swayfx frost (users/modules/sway.nix in the
  # nixos repo) so screenshots show the glass the way users see it. On a
  # plain sway binary these lines log config errors and are ignored — the
  # harness still boots, just unfrosted.
  [ "${SWPP_LOOK:-}" = live ] || printf 'blur enable\nblur_passes 1\nblur_radius 5\n'
  # The real material: every liquid-glass `layer_effects` block from the
  # config the live session loaded (generated by glass-config.nix), so a
  # shot shows the glass users see, not a stand-in blur. SWPP_GLASS=blur
  # falls back to plain blur (a sway without the glass patch). SWPP_LOOK=live
  # has copied them already, with the rest of the session's look.
  GLASS_FROM="$LOOK_FROM"
  if [ "${SWPP_LOOK:-}" = live ] && [ -r "$LOOK_FROM" ]; then
    :
  elif [ "${SWPP_GLASS:-real}" = real ] && grep -q 'liquid_glass enable' "$GLASS_FROM" 2>/dev/null; then
    awk '/^[[:space:]]*layer_effects "/{on=1} on{print} on && /^[[:space:]]*}[[:space:]]*$/{on=0}' "$GLASS_FROM"
  else
    # sway's parser wants the block across lines: a one-liner is read as an
    # unmatched '}' and the whole rule is dropped, which renders every
    # surface here unfrosted while looking like it worked.
    for ns in swaypplet swaypplet-launcher swaypplet-osd swaypplet-notification swaypplet-polkit swaypplet-keybinds swaypplet-pin swaypplet-window-picker swaypplet-report; do
      printf 'layer_effects "%s" {\n    blur enable\n    blur_ignore_transparent enable\n}\n' "$ns"
    done
  fi
  # The keybinding sheet reads the config sway loaded, so a nested session
  # with no bindings renders an empty sheet. Borrow the outer session's
  # bindsym lines (harmless here — nothing presses them) so the harness
  # exercises the real IPC path against a realistic config.
  # Same for the jump list: its chord column is looked up from the config
  # sway loaded, so a nested session with no bindings renders a column of
  # dashes and the screenshot misrepresents the feature.
  if [ "$MODE" = "keybinds" ] || [ "$MODE" = "jump" ]; then
    grep '^bindsym' "${SWPP_KEYBINDS_FROM:-$HOME/.config/sway/config}" 2>/dev/null || true
  fi
} > "$CFG"

cleanup() { [ -n "${SWAY_PID:-}" ] && kill "$SWAY_PID" 2>/dev/null || true; rm -f "$CFG" "$LOG"; }
trap cleanup EXIT

export SWAYSOCK="$SOCK"
# The nested socket, not the live session's. `sway::ipc::connect` tries
# I3SOCK before SWAYSOCK (crates/base-core/src/sway/ipc.rs), so a harness client that inherits
# the live session's I3SOCK sends its glass replays and IPC there — to the
# desktop on the user's screen, not to this one.
unset I3SOCK
# -d so the "Running compositor on wayland display 'X'" line (INFO level) is
# logged; we parse the display name from it.
# SWPP_OUTPUTS=n gives the session n outputs, each --res, side by side, and
# the shot covers all of them: for a surface that has to be on every screen.
OUTPUTS="${SWPP_OUTPUTS:-1}"
for n in $(seq 2 "$OUTPUTS"); do
  printf 'output HEADLESS-%s resolution %sx%s position %s 0 scale %s\n' "$n" "$W" "$H" "$(( (n - 1) * W ))" "${SWPP_SCALE:-1}" >> "$CFG"
done
GRIM_OUTPUT=(-o HEADLESS-1)
[ "$OUTPUTS" -gt 1 ] && GRIM_OUTPUT=()
WLR_HEADLESS_OUTPUTS="$OUTPUTS" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 "$SWAY_BIN" -d --config "$CFG" >"$LOG" 2>&1 &
SWAY_PID=$!

for _ in $(seq 1 80); do swaymsg -t get_version >/dev/null 2>&1 && break; sleep 0.1; done
swaymsg -t get_version >/dev/null 2>&1 || { echo "sway IPC never came up"; cat "$LOG"; exit 1; }

WD=""
for _ in $(seq 1 40); do
  WD="$(grep -oE "wayland display '[^']+'" "$LOG" | head -1 | sed "s/.*'\(.*\)'/\1/")"
  [ -n "$WD" ] && break; sleep 0.1
done
[ -n "$WD" ] || { echo "could not determine WAYLAND_DISPLAY"; cat "$LOG"; exit 1; }
export WAYLAND_DISPLAY="$WD"
[ -n "$CSS" ] && export SWAYPPLET_CSS="$CSS"

# SWPP_BEFORE="cmd | cmd | ...": sway commands run before swaypplet starts,
# 1.2 s apart, for windows behind the glass. A README shot of a surface over
# an empty desktop shows the material with nothing to refract.
#   SWPP_BEFORE="exec alacritty -e btop | exec alacritty" dev/render.sh --mode panel
if [ -n "${SWPP_BEFORE:-}" ]; then
  IFS='|' read -ra before_steps <<< "$SWPP_BEFORE"
  for step in "${before_steps[@]}"; do
    swaymsg "$step" >/dev/null 2>&1 || true
    sleep 1.2
  done
fi

rm -f "$RUNTIME/swaypplet.pid"
# Never the real thing: the app below runs as this user, and a restart, shut
# down or log out typed or clicked in it would act on this machine
# (widgets/power.rs, Session::run, logs instead). The same switch keeps it
# off the user manager: `systemctl --user` reaches the real one whatever
# display this is nested in, and picking or replaying a wallpaper stopped
# the desktop's own video (settings/wallpaper.rs, app.rs).
export SWAYPPLET_DRY_SESSION=1
# Every headless output is a screen of the person's own here. Without this
# shell::extra takes each one for an extra screen (a virtual output for a
# TV), and nothing per output is drawn on it: no bar, no OSD, no keybind
# sheet. SWAYPPLET_SCREENS names the outputs that are not.
if [ -z "${SWAYPPLET_SCREENS:-}" ]; then
  SWAYPPLET_SCREENS="$(seq -s, -f 'HEADLESS-%g' 1 "$OUTPUTS")"
  export SWAYPPLET_SCREENS
fi
# The keyboard-focus line SWPP_KEYS waits for, on top of whatever else was
# asked for.
export RUST_LOG="${RUST_LOG:-warn},swaypplet::focus=debug"
# SWPP_THEME=dark|light: the design system's mode (docs/design-system.md
# §2). swaypplet's own startup replay then sends the mode's glass material,
# the same path a mode switch takes in the session.
[ -n "${SWPP_THEME:-}" ] && export SWAYPPLET_MODE="$SWPP_THEME"
# SWPP_SETTINGS=1: a --mode preview:* reads the settings file, so it shows
# the Look inputs there (a tint among them) instead of the defaults. Pair it
# with an XDG_CONFIG_HOME (and XDG_CACHE_HOME) of the run's own.
[ -n "${SWPP_SETTINGS:-}" ] && export SWAYPPLET_PREVIEW_SETTINGS=1

case "$MODE" in
  polkit)    "$BIN" polkit-agent >"$APP_LOG" 2>&1 & ;;
  jump)
    SWAYPPLET_PEEK_OPEN="${SWPP_PEEK:-}" SWAYPPLET_PINS_OPEN="${SWPP_PINS_OPEN:-}" \
      SWAYPPLET_PICK_FIRST="${SWPP_WINDOW_SHOT:-}" \
      SWAYPPLET_LAUNCHER_QUERY="${SWPP_LAUNCH_QUERY:-}" "$BIN" >"$APP_LOG" 2>&1 &
    for _ in $(seq 1 200); do
      [ -e "$RUNTIME/swaypplet.pid" ] && break; sleep 0.1
    done
    sleep 1.5
    # Somewhere to have been, with something on it. A workspace sway leaves
    # empty is destroyed on the way out, so visiting bare workspace numbers
    # leaves a recency stack one entry long — which the jump list correctly
    # refuses to draw anything for (crates/jump/src/jump/gesture.rs). Each stop gets a
    # window so the workspace survives being left, which is also what makes
    # the detail column show something.
    #
    # The windows keep drawing (a coloured line every 50 ms), so the card's
    # pictures of workspaces nobody is looking at have something to show
    # moving: that is the claim a SWPP_SHOTS series checks. Workspace 24 gets
    # two windows, for a split in its picture. SWPP_JUMP_APP overrides the
    # client, for a shot of what a real one looks like.
    ticker='i=0; while :; do i=$((i+1)); printf "\033[4%dm %05d %s \033[0m\n" $((i%6+1)) $i "$(date +%T.%N)"; sleep 0.05; done'
    app="${SWPP_JUMP_APP:-alacritty -e sh -c '$ticker'}"
    for ws in 5 24 24 30 1; do
      swaymsg "workspace number $ws" >/dev/null 2>&1 || true
      swaymsg exec "timeout 120 $app" >/dev/null 2>&1 || true
      sleep 1.2
    done
    sleep 0.8
    # SWPP_PEEK=<workspace> opens the bar's peek at that workspace instead.
    # The session has no pointer, so the app opens it itself on start
    # (SWAYPPLET_PEEK_OPEN, set before launch above).
    if [ -n "${SWPP_PEEK:-}" ]; then
      sleep 1.2
    # SWPP_LAUNCH_QUERY=<text> opens the launcher with that query typed
    # (SWAYPPLET_LAUNCHER_QUERY on the main process), for its rows of
    # windows already open.
    elif [ -n "${SWPP_LAUNCH_QUERY:-}" ]; then
      "$BIN" launcher >>"$APP_LOG" 2>&1 || true
      # Two seconds, and 1.5 more for each further `|` step of the query.
      steps=$(printf '%s' "$SWPP_LAUNCH_QUERY" | tr -cd '|' | wc -c)
      sleep "$(( 2 + (steps * 3 + 1) / 2 ))"
    # SWPP_WINDOW_SHOT=1 opens the screenshot window picker, which takes
    # the first window by itself after 1.5 s (SWAYPPLET_PICK_FIRST, set on
    # the main process above: the picker runs there, not in the client).
    elif [ -n "${SWPP_WINDOW_SHOT:-}" ]; then
      "$BIN" screenshot window >>"$APP_LOG" 2>&1 || true
      sleep 0.8
    # SWPP_PIN_REGION=x,y,w,h pins that rectangle of workspace 24's windows
    # (`swaypplet pin region x,y,w,h`, the selector's result without the
    # drag), then comes back to workspace 1.
    elif [ -n "${SWPP_PIN_REGION:-}" ]; then
      swaymsg "workspace number 24" >/dev/null 2>&1 || true
      sleep 0.6
      "$BIN" pin region "$SWPP_PIN_REGION" >>"$APP_LOG" 2>&1 || true
      sleep 0.8
      swaymsg "workspace number 1" >/dev/null 2>&1 || true
      sleep 1.2
    # SWPP_PIN=<n> pins workspace n the way the binding does (go there, run
    # `swaypplet pin`), then comes back, so the pin shows a hidden workspace.
    elif [ -n "${SWPP_PIN:-}" ]; then
      swaymsg "workspace number $SWPP_PIN" >/dev/null 2>&1 || true
      sleep 0.4
      "$BIN" pin >>"$APP_LOG" 2>&1 || true
      # SWPP_PIN_STAY=1 stays on the pinned workspace, for the shot of what
      # pinning says: the OSD card, and the pin showing itself for a moment.
      if [ -z "${SWPP_PIN_STAY:-}" ]; then
        sleep 0.6
        swaymsg "workspace number 1" >/dev/null 2>&1 || true
        sleep 1.0
      fi
      # SWPP_PIN_VISIT=1 then visits the pinned workspace and comes back,
      # which must leave it pinned.
      if [ -n "${SWPP_PIN_VISIT:-}" ]; then
        swaymsg "workspace number $SWPP_PIN" >/dev/null 2>&1 || true
        sleep 1.0
        swaymsg "workspace number 1" >/dev/null 2>&1 || true
        sleep 1.5
      fi
      # SWPP_AFTER="cmd | cmd | ..." then runs sway commands, 1.2 s apart,
      # for a scenario the flags above do not cover.
      if [ -n "${SWPP_AFTER:-}" ]; then
        IFS='|' read -ra steps <<< "$SWPP_AFTER"
        for step in "${steps[@]}"; do
          swaymsg "$step" >/dev/null 2>&1 || true
          sleep 1.2
        done
      fi
      # SWPP_PIN_FOCUS=<output> then moves focus there (with SWPP_OUTPUTS=2),
      # for the pin following the screen you work on.
      if [ -n "${SWPP_PIN_FOCUS:-}" ]; then
        swaymsg "focus output $SWPP_PIN_FOCUS" >/dev/null 2>&1 || true
        sleep 2.0
        swaymsg -t get_outputs 2>/dev/null | grep -E '"name"|"focused"|"x"|"current_workspace"' > /tmp/swpp-outputs.txt || true
      fi
    else
      "$BIN" jump >>"$APP_LOG" 2>&1 || true
      sleep 0.6
    fi
    ;;
  notifications)
    "$BIN" >"$APP_LOG" 2>&1 &
    for _ in $(seq 1 200); do
      [ -e "$RUNTIME/swaypplet.pid" ] && break; sleep 0.1
    done
    sleep 1.5
    # The stack's own bugs are stacking bugs, so the set has to mix body
    # lengths: a one-line card next to a three-line one is what showed the
    # slot heights being wrong. Oldest first, so the newest ends up on top.
    # "CI" sends three, last: one sender is one card
    # (services/notifications/group.rs), so the top card shows a count of 3,
    # with the critical card under it.
    # -t 60000 on the ones that would otherwise expire: the server's own
    # timeout scales with body length (timeout_for), so the shortest card —
    # the one that shows a slot height being wrong — is also the first to go,
    # and the capture retries below can outlast it.
    notify-send -t 60000 -a "Chat" "Ada Lovelace" "Short one." || true
    sleep 0.4
    notify-send -t 60000 -a "Backup" "Snapshot complete" \
      "Wrote 12 GB to /mnt/backup in 4 m 12 s, verified checksums, pruned three older snapshots to stay under the quota." || true
    sleep 0.4
    notify-send -t 60000 -a "Kalender" "Möte nu — Åsa, Öresund" "Startade 10:45." || true
    sleep 0.4
    notify-send -u critical -a "Disk" "Root filesystem 96% full" \
      "Only 3.1 GB left on /. Clear the nix store or the next rebuild fails." || true
    sleep 0.4
    for n in 1 2 3; do
      notify-send -t 60000 -a "CI" "Pipeline #41$n failed" "test: 2 of 418 failed on main." || true
      sleep 0.3
    done
    sleep 1.2
    ;;
  quiet)
    # Quiet by context (crates/notifyd/src/context.rs): a window
    # fullscreen on the focused output, or with SWPP_QUIET_SHARE=1 a
    # screen-cast stream from dev/fake-screencast.sh, holds the normal
    # notifications sent next; the critical one still pops. Stage `during`
    # (the default) then opens the panel on the DND tile's reason; `after`
    # ends the context and shoots the count card.
    if [ -n "${SWPP_QUIET_SHARE:-}" ]; then
      export SWAYPPLET_PW_DUMP="$(cd "$(dirname "$0")" && pwd)/fake-screencast.sh" SWPP_SHARE_S="${SWPP_SHARE_S:-8}"
    fi
    # Signalled by its own pid, not the pid file: another harness run can
    # rewrite that file between here and the USR1.
    "$BIN" >"$APP_LOG" 2>&1 &
    app_pid=$!
    for _ in $(seq 1 200); do
      [ -e "$RUNTIME/swaypplet.pid" ] && break; sleep 0.1
    done
    sleep 1.5
    if [ -z "${SWPP_QUIET_SHARE:-}" ]; then
      swaymsg -q "exec alacritty --class quiet-test -e sh -c 'sleep 600'" 2>/dev/null
      for _ in $(seq 1 50); do
        swaymsg -t get_tree 2>/dev/null | grep -q '"app_id": *"quiet-test"' && break; sleep 0.1
      done
      swaymsg -q '[app_id="quiet-test"] fullscreen enable' 2>/dev/null
      sleep 0.6
    fi
    notify-send -a "Chat" "Ada Lovelace" "Are the slides up?" || true
    notify-send -a "Chat" "Ada Lovelace" "No rush." || true
    notify-send -a "CI" "Pipeline #412 passed" "418 of 418 on main." || true
    notify-send -a "Kalender" "Möte om 5 min — Åsa" "Öresund, rum 3." || true
    notify-send -u low -a "Music" "Next up" "Low urgency: never pops, never counted." || true
    notify-send -u critical -a "Disk" "Root filesystem 96% full" "Critical: shows through." || true
    sleep 0.8
    # The OSD card is held while shared (it would be in the stream); caps
    # lock is the card that reads a LED and changes nothing.
    [ -n "${SWPP_QUIET_SHARE:-}" ] && { "$BIN" osd --caps-lock >>"$APP_LOG" 2>&1 || true; }
    if [ "${SWPP_QUIET_STAGE:-during}" = during ]; then
      kill -USR1 "$app_pid" 2>/dev/null || true
      sleep 1.5
    else
      if [ -n "${SWPP_QUIET_SHARE:-}" ]; then
        sleep "$SWPP_SHARE_S"
      else
        swaymsg -q '[app_id="quiet-test"] fullscreen disable' 2>/dev/null
      fi
      sleep 1.5
    fi
    ;;
  screenshot)
    "$BIN" >"$APP_LOG" 2>&1 &
    for _ in $(seq 1 200); do
      [ -e "$RUNTIME/swaypplet.pid" ] && break; sleep 0.1
    done
    sleep 1.5
    # Put the panel on screen first: an empty nested desktop makes a dimmed
    # frozen capture indistinguishable from a black rectangle.
    if [ -n "${SWPP_SHOW_PANEL:-}" ]; then
      p="$(cat "$RUNTIME/swaypplet.pid" 2>/dev/null || true)"
      [ -n "$p" ] && kill -USR1 "$p" 2>/dev/null || true
      sleep 1.5
    fi
    "$BIN" screenshot region >/tmp/swpp-client.log 2>&1
    echo "client exit: $?" >> /tmp/swpp-client.log
    # The client returns as soon as the running instance takes the request;
    # the capture is a Wayland round trip after that, and the non-blank test
    # below would otherwise pass on the frame before the selector maps.
    sleep 3
    ;;
  report)
    # The report card over a whole-screen capture (crates/screenshot/src/quality/report.rs):
    # `swaypplet report screen` needs no pointer. SWPP_REPORT_TEXT types a
    # description; SWPP_REPORT_SEND=1 presses Send, which files an issue, so
    # it refuses to without SWAYPPLET_DRY_RUN=1. SWPP_REPORT_AREA=none: the
    # card after Escape, with no picture.
    if [ -n "${SWPP_REPORT_SEND:-}" ] && [ -z "${SWAYPPLET_DRY_RUN:-}" ]; then
      echo "SWPP_REPORT_SEND needs SWAYPPLET_DRY_RUN=1"; exit 2
    fi
    SWAYPPLET_REPORT_TEXT="${SWPP_REPORT_TEXT:-}" SWAYPPLET_REPORT_SEND="${SWPP_REPORT_SEND:-}" \
      "$BIN" >"$APP_LOG" 2>&1 &
    for _ in $(seq 1 200); do
      [ -e "$RUNTIME/swaypplet.pid" ] && break; sleep 0.1
    done
    sleep 1.5
    if [ -n "${SWPP_SHOW_PANEL:-}" ]; then
      p="$(cat "$RUNTIME/swaypplet.pid" 2>/dev/null || true)"
      [ -n "$p" ] && kill -USR1 "$p" 2>/dev/null || true
      sleep 1.5
    fi
    "$BIN" report "${SWPP_REPORT_AREA:-screen}" >>"$APP_LOG" 2>&1 || true
    sleep "${SWPP_REPORT_WAIT:-2.5}"
    ;;
  osd)
    # The caps-lock card: it reads the LED and changes nothing, where a
    # volume or brightness key would move the real machine's level (the
    # audio service talks to the user's own sound server).
    "$BIN" >"$APP_LOG" 2>&1 &
    for _ in $(seq 1 200); do
      [ -e "$RUNTIME/swaypplet.pid" ] && break; sleep 0.1
    done
    sleep 1.5
    "$BIN" osd --caps-lock >>"$APP_LOG" 2>&1 || true
    ;;
  lock)
    # The real locker, through ext-session-lock, rather than preview:lock's
    # copy of its content on a layer surface: what the compositor draws
    # around the lock (the `session-lock` glass, the wallpaper under it) is
    # only there for a real lock. The panel runs first, because it owns the
    # theme the locker follows.
    "$BIN" >"$APP_LOG" 2>&1 &
    for _ in $(seq 1 200); do
      [ -e "$RUNTIME/swaypplet.pid" ] && break; sleep 0.1
    done
    sleep 1.5
    timeout 120 "$BIN" lock >>"$APP_LOG" 2>&1 &
    sleep "${SWPP_LOCK_WAIT:-3}"
    ;;
  keybinds)
    "$BIN" >"$APP_LOG" 2>&1 &
    # The sheet is a surface of the running panel, so it needs the panel up
    # before the show command has anything to talk to.
    for _ in $(seq 1 200); do
      [ -e "$RUNTIME/swaypplet.pid" ] && break; sleep 0.1
    done
    sleep 1.5
    "$BIN" keybinds show >>"$APP_LOG" 2>&1 || true
    ;;
  preview:*)
    # Previews on a layer surface with the real glass behind them, as the
    # session shows them (crates/app/src/preview.rs); SWPP_PREVIEW_LAYER=0 for the old
    # plain toplevel.
    [ "${SWPP_PREVIEW_LAYER:-1}" = 1 ] && export SWAYPPLET_PREVIEW_LAYER=1
    "$BIN" --preview "${MODE#preview:}" >"$APP_LOG" 2>&1 &
    # SWPP_SEED_CLIPBOARD=1 puts three selections on the nested session so
    # the clipboard section has rows to draw. It has to happen *after* the
    # app starts: the data-control watcher only ever sees selections made
    # while it is running, so seeding first shoots an empty list.
    if [ -n "${SWPP_SEED_CLIPBOARD:-}" ]; then
      sleep 2
      for t in "first copied line" "andra raden med åäö" "third one"; do
        printf '%s' "$t" | wl-copy && sleep 0.5
      done
    fi
    ;;
  *)         "$BIN" >"$APP_LOG" 2>&1 & ;;
esac

mapped=""
# A layer surface is never in the tree, so this wait cannot see one and runs
# to its 6 s end. For the jump card that is fatal: its watchdog commits and
# closes it after 3 s, so every shot missed it.
case "$MODE" in jump|osd|quiet|report|lock) mapped=layer ;; esac
for _ in $(seq 1 60); do
  [ -n "$mapped" ] && break
  swaymsg -t get_tree 2>/dev/null | grep -q '"app_id": *"[^"]*swaypplet' && { mapped=1; break; }
  sleep 0.1
done
if [ "$MODE" = "panel" ] || [ "$MODE" = "launcher" ]; then
  # SWPP_SEED_CLIPBOARD=1 here too, for the Helm's Clipboard page
  # (SWAYPPLET_PANEL_QUERY=:clip): the app is up (the bar mapped), so its
  # watcher sees the copies before the Helm opens.
  if [ -n "${SWPP_SEED_CLIPBOARD:-}" ]; then
    for t in "first copied line" "andra raden med åäö" "third one"; do
      printf '%s' "$t" | wl-copy && sleep 0.5
    done
  fi
  p="$(cat "$RUNTIME/swaypplet.pid" 2>/dev/null || true)"
  [ -n "$p" ] && kill -USR1 "$p" 2>/dev/null || true
  for _ in $(seq 1 40); do
    swaymsg -t get_tree 2>/dev/null | grep -q '"app_id": *"[^"]*swaypplet' && { mapped=1; break; }
    sleep 0.1
  done
fi

# Content that arrives after the first paint: a Wi-Fi scan is seconds of
# nmcli, a bluetooth enumeration is a bus round trip, and the loop below stops
# at the first non-blank frame, which is the one with the empty list on it.
#   SWPP_SETTLE=8 dev/render.sh --mode preview:network
[ -n "${SWPP_SETTLE:-}" ] && sleep "$SWPP_SETTLE"

# SWPP_KEYS: keyboard input once the surface is up, through the nested
# compositor's virtual keyboard, so it takes the path a real key takes
# (the surface's own key controllers, focus, Enter) rather than a harness
# hook that skips it. The value is wtype's own arguments, in order: text to
# type, -k Key, -M/-m a modifier down and up, -s milliseconds to wait.
#   SWPP_KEYS="'no sleep' -s 400 -k Return" dev/render.sh --mode panel
#   SWPP_KEYS=":idle -k Return -s 900 -k Down -k Down" dev/render.sh --mode panel
# SWPP_KEYS_DELAY_MS is the wait before the first key (800), SWPP_KEYS_SETTLE
# how long the shot waits after the last one (1 s).
if [ -n "${SWPP_KEYS:-}" ]; then
  # One wtype, which waits before its first key. A headless sway has no
  # keyboard, so no surface has focus until wtype's virtual keyboard
  # appears, and keys sent as it appears go nowhere (one run in three lost
  # them). A second wtype would bring a second keyboard and the same race,
  # so the wait is inside the same one: -s at the front, while the
  # compositor hands the surface the keyboard (the app logs the moment,
  # shell/surface.rs, target swaypplet::focus).
  eval "keys=( $SWPP_KEYS )"
  "${WTYPE_BIN:-wtype}" -s "${SWPP_KEYS_DELAY_MS:-800}" "${keys[@]}" \
    || echo "render.sh: wtype failed" >&2
  grep -q "keyboard focus" "$APP_LOG" 2>/dev/null \
    || echo "render.sh: no surface took the keyboard; the keys were lost" >&2
  sleep "${SWPP_KEYS_SETTLE:-1.0}"
fi

# SWPP_STEPS="step | step | ...": after the surface is up (and after
# SWPP_KEYS), each step SWPP_STEP_S (0.12 s) apart: a sway command, or
# shot:FILE for a frame mid-way. Sway moves the pointer itself, so a drag
# needs no input tool (absolute layout coordinates for `set`, relative for
# `move`):
#   SWPP_STEPS='seat - cursor set 2150 260 | seat - cursor press button1 |
#     seat - cursor move 40 0 | seat - cursor move 40 30 | shot:/tmp/mid.png |
#     seat - cursor release button1'
if [ -n "${SWPP_STEPS:-}" ]; then
  IFS='|' read -ra pointer_steps <<< "$SWPP_STEPS"
  for step in "${pointer_steps[@]}"; do
    step="$(echo "$step" | sed 's/^ *//; s/ *$//')"
    case "$step" in
      shot:*) "$GRIM_BIN" "${step#shot:}" 2>/dev/null || echo "render.sh: $step failed" >&2 ;;
      *) swaymsg "$step" >/dev/null 2>&1 || echo "render.sh: swaymsg '$step' failed" >&2 ;;
    esac
    sleep "${SWPP_STEP_S:-0.12}"
  done
  sleep 0.8
fi

# SWPP_BG: what is behind the glass, set after swaypplet has replayed its
# own wallpaper. A colour (black, white, #808080) or an image path. For
# checking a surface over the backdrops its contrast is specified against.
if [ -n "${SWPP_BG:-}" ]; then
  case "$SWPP_BG" in
    black) bg='#000000 solid_color';; white) bg='#ffffff solid_color';;
    grey|gray) bg='#808080 solid_color';; \#*) bg="$SWPP_BG solid_color";;
    *) bg="\"$SWPP_BG\" fill";;
  esac
  swaymsg -q "output * bg $bg" 2>/dev/null
  sleep 0.5
fi

# Capture once GTK has actually painted. The headless paint can lag the map by
# a variable margin, so re-grim until the PNG is clearly non-blank (a blank
# solid-color frame compresses to a tiny file) rather than guessing one delay.
captured=""
for _ in $(seq 1 10); do
  sleep 0.5
  "$GRIM_BIN" "${GRIM_OUTPUT[@]}" "$OUT" 2>/dev/null || true
  sz=$(stat -c '%s' "$OUT" 2>/dev/null || echo 0)
  if [ "$sz" -gt 6000 ]; then captured=1; break; fi
done
# SWPP_MIDRUN: a shell command run after the first capture and before the
# series below, for a change made while the surface is up. The theme fade:
#   SWPP_MIDRUN="sed -i s/dark/light/ \$XDG_CONFIG_HOME/swaypplet/settings.json" \
#     SWAYPPLET_ANIM_SCALE=8 SWPP_SHOTS=24 SWPP_SHOT_GAP=0.25 dev/render.sh --mode panel
[ -n "${SWPP_MIDRUN:-}" ] && sh -c "$SWPP_MIDRUN"

# A series, for a surface that is meant to move: SWPP_SHOTS more frames,
# SWPP_SHOT_GAP seconds apart, named after OUT (-1, -2, ...), and the number
# of pixels that differ between the first and the last. Zero means nothing
# on screen changed, which for the jump card means its pictures are stills.
if [ "${SWPP_SHOTS:-0}" -gt 0 ]; then
  last="$OUT"
  for n in $(seq 1 "$SWPP_SHOTS"); do
    sleep "${SWPP_SHOT_GAP:-0.4}"
    last="${OUT%.png}-$n.png"
    "$GRIM_BIN" "${GRIM_OUTPUT[@]}" "$last" 2>/dev/null || true
  done
  changed=$(compare -metric AE "$OUT" "$last" null: 2>&1 >/dev/null || true)
  echo "changed pixels, first to last shot: $changed"
fi

[ -z "$mapped" ] && { echo "WARNING: no swaypplet surface in tree"; echo "--- app log ---"; head -30 "$APP_LOG"; }
[ -z "$captured" ] && echo "WARNING: capture stayed blank after retries"
# SWPP_TOPLEVELS=1: every window as the compositor captures it (grim -T,
# ext-image-copy-capture), at its own resolution, as OUT-<id>.png: the
# reference a live picture of it is compared against.
if [ -n "${SWPP_TOPLEVELS:-}" ]; then
  for id in $(swaymsg -t get_tree | jq -r '.. | objects | .foreign_toplevel_identifier? // empty'); do
    "$GRIM_BIN" -T "$id" "${OUT%.png}-$id.png" 2>/dev/null || echo "render.sh: grim -T $id failed" >&2
  done
fi
echo "wrote $OUT (${W}x${H}, mode=$MODE, display=$WD)"
