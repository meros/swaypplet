# shellcheck shell=bash
# Sourced, not run, as the first thing a harness that boots a nested sway
# does, with the harness's own arguments still in "$@":
#
#   . "$(dirname "$0")/private-session.sh"
#
# It runs the harness again inside a session of its own, removes that
# session when the harness ends, and exits with the harness's status. In
# the second run it only returns. What is the harness's own then:
#
# - XDG_RUNTIME_DIR. The session's has the live panel's pid file, and the
#   sockets of its keyring, portals and pam-race. A private bus alone keeps
#   none of them apart: they are found by path, not by bus.
# - The session bus (so GApplication does not hand off to the live panel),
#   and it starts no services. A keyring started on it once replaced the
#   session's (the user's service file for it runs `--replace`), a dozen
#   times in one soak, and a document portal mounted over the live one.
#   What the panel asks for that is not here, it does without.
# - The panel's cache and state, as copies: it reads what the user has, and
#   its writes stay here. The wallpaper's colours are in that cache, and
#   every posture process reads them. An XDG_CACHE_HOME or XDG_STATE_HOME
#   that is not the default is the caller's own, and is kept.
#
# The settings (XDG_CONFIG_HOME) are the harness's to choose: the renders
# show the user's.
#
# PSTR_LIVE=1 links the session's sound server and elephant into the
# runtime directory, for a picture that needs their rows. What the harness
# does to the sound then happens to the real one.
#
# Everything in it draws in software: the compositor, the panel and the
# windows. The kernel's GPU driver has locks that every program using the
# GPU shares, so a harness drawing on it in the background can stop the
# desktop's own frames for a tenth of a second and more. PSTR_GPU=1 draws on
# the GPU; a harness that measures frames or counts GPU buffers sets it.
#
# In the harness, $PSTR_SESSION is the directory all of this is in.

if [ -z "${PSTR_SESSION:-}" ]; then
  # Short: a Unix socket's path must fit in 108 bytes, and the longest here
  # (sway's, the panel's) want about 45 of them.
  _ps_tmp="${TMPDIR:-/tmp}"
  [ "${#_ps_tmp}" -le 40 ] || _ps_tmp=/tmp
  PSTR_SESSION="$(mktemp -d "$_ps_tmp/pstr-XXXXXX")" || exit 2
  mkdir -m 700 "$PSTR_SESSION/run"
  mkdir "$PSTR_SESSION/cache" "$PSTR_SESSION/state"
  cat > "$PSTR_SESSION/bus.conf" <<XML
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=$PSTR_SESSION/run</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
XML

  _ps_cache="$HOME/.cache" _ps_state="$HOME/.local/state"
  if [ "${XDG_CACHE_HOME:-$_ps_cache}" = "$_ps_cache" ]; then
    cp -r "$_ps_cache/posture" "$PSTR_SESSION/cache/" 2>/dev/null
    # The compiled shaders and the font index stay warm: a cold one is
    # seconds in the first frame, which the frame gate reads.
    for _ps_d in fontconfig gtk-4.0 mesa_shader_cache mesa_shader_cache_db radv_builtin_shaders; do
      [ -d "$_ps_cache/$_ps_d" ] && ln -s "$_ps_cache/$_ps_d" "$PSTR_SESSION/cache/"
    done
    export XDG_CACHE_HOME="$PSTR_SESSION/cache"
  fi
  if [ "${XDG_STATE_HOME:-$_ps_state}" = "$_ps_state" ]; then
    cp -r "$_ps_state/posture" "$PSTR_SESSION/state/" 2>/dev/null
    # Not the user's problem reports: private, and no part of a picture.
    rm -rf "$PSTR_SESSION/state/posture/reports"
    export XDG_STATE_HOME="$PSTR_SESSION/state"
  fi
  if [ -n "${PSTR_LIVE:-}" ]; then
    _ps_live="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
    # libpulse refuses a `pulse` directory that is a link.
    mkdir -m 700 "$PSTR_SESSION/run/pulse"
    for _ps_d in pipewire-0 pulse/native elephant; do
      [ -e "$_ps_live/$_ps_d" ] && ln -s "$_ps_live/$_ps_d" "$PSTR_SESSION/run/$_ps_d"
    done
  fi

  if [ "${PSTR_GPU:-0}" != 1 ]; then
    # Mesa: llvmpipe for every GL context (Poise's, GTK's, the windows').
    export LIBGL_ALWAYS_SOFTWARE=1
    # No Vulkan driver at all, so nothing finds the GPU that way: Poise then
    # draws with GLES.
    export VK_DRIVER_FILES=/nonexistent
    # wlroots opens the GPU itself unless told not to. GLES and not pixman,
    # which has no blur and no glass.
    export WLR_RENDERER_FORCE_SOFTWARE=1 WLR_RENDERER="${WLR_RENDERER:-gles2}"
    # GTK's own choice on a software GL is cairo, which draws some shadows
    # and gradients differently from what the desktop shows.
    export GSK_RENDERER="${GSK_RENDERER:-ngl}"
  fi

  export PSTR_SESSION XDG_RUNTIME_DIR="$PSTR_SESSION/run"
  # The panel tells a nested bus from the session's by the `bus` socket in
  # the runtime directory, which this one does not have. Say it: the apps'
  # dark mode is the session's.
  export POSTURE_APPS="${POSTURE_APPS:-off}"

  # A signal ends the harness, whose own trap cleans up; then this goes on.
  trap : INT TERM HUP
  dbus-run-session --config-file="$PSTR_SESSION/bus.conf" -- "$0" "$@"
  _ps_status=$?
  # Never across a mount, whatever got mounted in there.
  rm -rf --one-file-system "$PSTR_SESSION"
  exit "$_ps_status"
fi
