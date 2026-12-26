# shellcheck shell=bash
# Sourced, not run: a headless sway and a session bus for the rest of this
# shell, so `cargo test` after it builds real widgets (flake.nix
# `checks.tests`). POSTURE_REQUIRE_DISPLAY makes a widget test that cannot
# reach the compositor fail instead of skipping (crates/ui/src/gtk_test.rs).
# `headless_session_stop` ends both.
#
# Everything is software and in $TMPDIR, so it runs in the Nix build
# sandbox: no GPU (pixman in wlroots, cairo in GTK), no seat (the headless
# backend opens no devices), no /run/user.
#
# Wants on PATH: sway, dbus-daemon. Reads HEADLESS_SWAY_CONFIG, and
# HEADLESS_ENV_ONLY to set the environment and start nothing.

_hs_tmp="${TMPDIR:-/tmp}"
export XDG_RUNTIME_DIR="$_hs_tmp/xdg-runtime"
mkdir -p -m 700 "$XDG_RUNTIME_DIR"
# The build user's HOME (/homeless-shelter) is not writable, and GTK and
# fontconfig want a cache.
if ! [ -w "${HOME:-/nonexistent}" ]; then
  export HOME="$_hs_tmp/home"
  mkdir -p "$HOME"
fi
export XDG_CACHE_HOME="$HOME/.cache" XDG_CONFIG_HOME="$HOME/.config"

export WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1
export GDK_BACKEND=wayland GSK_RENDERER=cairo GTK_A11Y=none
# No apps in the launcher: which queries find one must not depend on what
# this computer has installed.
export POSTURE_APP_DIRS=/nonexistent
export GSETTINGS_BACKEND=memory GDK_DEBUG=no-portals
unset DISPLAY WAYLAND_DISPLAY SWAYSOCK I3SOCK
# The environment alone, for a harness that boots its own compositor and
# bus (dev/leak-soak.sh in `checks.soak`).
if [ -n "${HEADLESS_ENV_ONLY:-}" ]; then
  return 0 2>/dev/null || exit 0
fi

# Its own session.conf: the compiled-in path is /etc/dbus-1, which the
# sandbox does not have.
_hs_dbus_conf="$(dirname "$(command -v dbus-daemon)")/../share/dbus-1/session.conf"
dbus-daemon --config-file="$_hs_dbus_conf" --fork --nopidfile \
  --address="unix:path=$XDG_RUNTIME_DIR/bus" --print-pid=3 3>"$_hs_tmp/dbus.pid"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"

sway --config "${HEADLESS_SWAY_CONFIG:?}" >"$_hs_tmp/sway.log" 2>&1 &
_hs_sway=$!
for _ in $(seq 100); do
  for s in "$XDG_RUNTIME_DIR"/wayland-[0-9]; do
    [ -S "$s" ] && export WAYLAND_DISPLAY="${s##*/}"
  done
  [ -n "${WAYLAND_DISPLAY:-}" ] && break
  kill -0 "$_hs_sway" 2>/dev/null || break
  sleep 0.1
done
if [ -z "${WAYLAND_DISPLAY:-}" ]; then
  echo "headless sway never came up:" >&2
  cat "$_hs_tmp/sway.log" >&2
  return 1 2>/dev/null || exit 1
fi
for s in "$XDG_RUNTIME_DIR"/sway-ipc.*.sock; do [ -S "$s" ] && export SWAYSOCK="$s"; done
export POSTURE_REQUIRE_DISPLAY=1
echo "headless sway on $WAYLAND_DISPLAY" >&2

headless_session_stop() {
  kill "$_hs_sway" 2>/dev/null
  kill "$(cat "$_hs_tmp/dbus.pid" 2>/dev/null)" 2>/dev/null
  wait "$_hs_sway" 2>/dev/null
  return 0
}
