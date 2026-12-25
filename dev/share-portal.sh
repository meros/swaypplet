#!/usr/bin/env bash
# The whole way a shared screen goes, in a session of its own: a page in a
# real Chromium calls getDisplayMedia, the real xdg-desktop-portal and
# xdg-desktop-portal-wlr run `posture share`, keys pick, and the page sends
# back the frame it got.
#
#   nix shell nixpkgs#{chromium,xdg-desktop-portal,xdg-desktop-portal-wlr,pipewire,wireplumber,wtype,grim} \
#     -c dev/share-portal.sh OUTDIR
#
#   POSTURE_BIN   the build under test (default: posture on PATH)
#   PSTR_COMPOSITOR=poise   Poise, offscreen, instead of a headless sway
#   SHARE_KIND=window|monitor   what the page asks for (default window)
#   SHARE_KEYS    wtype's arguments for the chooser (default: -k Return;
#                 none: no keys)
#   SHARE_MOUSE   or dev/pointer.py's commands, separated by ;
#   SHARE_CHOOSER chooser_cmd (default: $POSTURE_BIN share)
#   SHARE_UP      tenths of a second to wait for a chooser to come up (default
#                 150; less where none is to come)
#   SHARE_NO_PANEL=1   no panel, so the chooser runs on its own
#   SHARE_BEFORE  a shell command run just before the page asks
#   SHARE_DURING  a shell command run while the chooser is up, before the keys
#   SHARE_LOGIND=1  a mock logind (dev/mock-logind.py), locked while
#                 $XDG_RUNTIME_DIR/locked exists
#   SHARE_LOCKED=1  and locked from the start
#
# OUTDIR must be new. It gets chooser.png (the screen with the chooser up),
# frame.png (what the page received), result.json (the track, or the
# refusal), after.png, again.png, shared.png and the logs. Two of the windows have one title and
# different colours, so the frame says which one was shared.
#
# PipeWire is one of its own, without devices: the person's sound and their
# bar's sharing mark never hear of it.
set -uo pipefail
# On the GPU: the live pictures and the portal's stream are dmabufs, and the
# chooser has no others.
export PSTR_GPU=1
. "$(dirname "$0")/private-session.sh"

out="$(realpath -m "${1:?usage: dev/share-portal.sh OUTDIR}")"
mkdir "$out" || { echo "share-portal: $out must be a new folder" >&2; exit 2; }
bin="${POSTURE_BIN:-posture}"
run="$XDG_RUNTIME_DIR"
kind="${SHARE_KIND:-window}"
libexec() { # a libexec program of a package on PATH
  local d dirs
  IFS=: read -ra dirs <<< "$PATH"
  # By name: these packages have no bin folder to go up from.
  for d in "${dirs[@]}"; do [ -x "${d%/bin}/libexec/$1" ] && { realpath "${d%/bin}/libexec/$1"; return; }; done
  echo "share-portal: no $1" >&2; return 1
}
portal="$(libexec xdg-desktop-portal)" || exit 2
portal_wlr="$(libexec xdg-desktop-portal-wlr)" || exit 2
store="$(libexec xdg-permission-store)" || exit 2

pids=()
cleanup() { kill -CONT "${pids[@]}" 2>/dev/null; kill "${pids[@]}" 2>/dev/null; wait 2>/dev/null; }
trap cleanup EXIT
spawn() { local log="$out/$1.log"; shift; "$@" <&0 >"$log" 2>&1 & pids+=($!); }
until_() { for _ in $(seq 1 "$1"); do eval "$2" && return 0; sleep 0.1; done; echo "share-portal: timed out: $2" >&2; return 1; }

# The compositor.
cfg="$PSTR_SESSION/sway.conf"
{
  echo "output * resolution 1440x900 scale 1"
  echo "output * bg ${SHARE_BG:-#2e4a5e solid_color}"
  echo "xwayland disable"
  echo "default_border none"
  echo "gaps inner 8"
  awk '/^[[:space:]]*layer_effects "/{on=1} on{print} on && /^[[:space:]]*}[[:space:]]*$/{on=0}' "$HOME/.config/sway/config" 2>/dev/null
} > "$cfg"
export SWAYSOCK="$run/sway-ipc.share.sock"
unset I3SOCK DISPLAY WAYLAND_DISPLAY
if [ "${PSTR_COMPOSITOR:-sway}" = poise ]; then
  screen=OFFSCREEN-1
  export POISE_LOG_FILE=0 POISE_LOG_JOURNAL=0
  spawn compositor "${POISE_BIN:-poise}" --offscreen --width 1440 --height 900 \
    --config "$cfg" --ipc-socket "$SWAYSOCK" --socket wayland-share
  export WAYLAND_DISPLAY=wayland-share
else
  screen=HEADLESS-1
  export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1
  spawn compositor "${SWAY_BIN:-sway}" -d --config "$cfg"
  until_ 80 '[ -S "$run/wayland-0" ] || [ -S "$run/wayland-1" ]' || exit 1
  if [ -S "$run/wayland-1" ]; then export WAYLAND_DISPLAY=wayland-1; else export WAYLAND_DISPLAY=wayland-0; fi
fi
until_ 80 'swaymsg -t get_version >/dev/null 2>&1' || exit 1

# A mouse: a headless seat has none.
mkfifo "$PSTR_SESSION/mouse"
exec {mouse}<>"$PSTR_SESSION/mouse"
spawn pointer python3 "$(dirname "$0")/pointer.py" 1440 900 <&"$mouse"
point() { echo "$1" >&"$mouse"; }

# Not this machine's system bus: its logind has the person's own lock.
export DBUS_SYSTEM_BUS_ADDRESS="unix:path=/nonexistent"
if [ -n "${SHARE_LOGIND:-}" ]; then
  sed "s,unix:dir=$run,unix:path=$run/system-bus," "$PSTR_SESSION/bus.conf" > "$PSTR_SESSION/system.conf"
  spawn system-bus dbus-daemon --nofork --config-file="$PSTR_SESSION/system.conf"
  export DBUS_SYSTEM_BUS_ADDRESS="unix:path=$run/system-bus"
  until_ 40 '[ -S "$run/system-bus" ]' || exit 1
  [ -n "${SHARE_LOCKED:-}" ] && touch "$run/locked"
  spawn logind "${MOCK_PYTHON:-python3}" "$(dirname "$0")/mock-logind.py" "$run/locked"
  until_ 40 'busctl --address="$DBUS_SYSTEM_BUS_ADDRESS" status org.freedesktop.login1 >/dev/null 2>&1' || exit 1
fi

# PipeWire with a session manager that looks at no hardware.
export XDG_CONFIG_HOME="$PSTR_SESSION/config"
mkdir -p "$XDG_CONFIG_HOME/wireplumber/wireplumber.conf.d" "$XDG_CONFIG_HOME/xdg-desktop-portal"
cat > "$XDG_CONFIG_HOME/wireplumber/wireplumber.conf.d/none.conf" <<'CONF'
wireplumber.profiles = {
  main = {
    hardware.audio = disabled
    hardware.bluetooth = disabled
    hardware.video-capture = disabled
  }
}
CONF
spawn pipewire pipewire
until_ 40 '[ -S "$run/pipewire-0" ]' || exit 1
spawn wireplumber wireplumber

export POSTURE_DRY_SESSION=1 POSTURE_SCREENS="$screen" POSTURE_MODE="${PSTR_THEME:-dark}"
export RUST_LOG="${RUST_LOG:-info}"
if [ -z "${SHARE_NO_PANEL:-}" ]; then
  spawn panel "$bin"
  until_ 150 '[ -S "$run/posture-share-$WAYLAND_DISPLAY.sock" ]' || exit 1
fi

# The portals, as the session's services would be.
export XDG_CURRENT_DESKTOP=sway XDG_SESSION_TYPE=wayland
XDG_DESKTOP_PORTAL_DIR="$(realpath "$(dirname "$portal_wlr")/../share/xdg-desktop-portal/portals")"
export XDG_DESKTOP_PORTAL_DIR
printf '[preferred]\ndefault=wlr\n' > "$XDG_CONFIG_HOME/xdg-desktop-portal/portals.conf"
printf '[screencast]\nchooser_type=dmenu\nchooser_cmd=%s\n' "${SHARE_CHOOSER:-$bin share}" > "$PSTR_SESSION/wlr.ini"
on_bus() { busctl --user --address="$DBUS_SESSION_BUS_ADDRESS" status "$1" >/dev/null 2>&1; }
spawn permission-store "$store"
spawn portal-wlr "$portal_wlr" -l TRACE -c "$PSTR_SESSION/wlr.ini"
echo "${pids[-1]}" > "$PSTR_SESSION/portal-wlr.pid"
until_ 60 'on_bus org.freedesktop.impl.portal.desktop.wlr' || exit 1
spawn portal "$portal" -v
until_ 60 'on_bus org.freedesktop.portal.Desktop' || exit 1

# The page: any key asks to share, and the third frame is sent back.
cat > "$PSTR_SESSION/page.py" <<'PY'
import base64, http.server, os, sys
out, kind = sys.argv[1], sys.argv[2]
PAGE = """<!doctype html><title>Weekly meeting</title><body style="font:28px sans-serif;background:#f4efe6;color:#234;padding:40px">
<h1>Weekly meeting <small id=t></small></h1><p id=s>Press a key to share</p><video id=v autoplay muted style="width:90%%;border:1px solid #999"></video>
<script>
const say = r => fetch('/result', {method:'POST', body: JSON.stringify(r)});
fetch('/ready');
// A still screen sends no new frames.
setInterval(() => t.textContent = new Date().toISOString().slice(17, 22), 200);
let asked = false;
onkeydown = async () => {
  if (asked) return; asked = true;
  try {
    const st = await navigator.mediaDevices.getDisplayMedia({video:{displaySurface:'%s'}, monitorTypeSurfaces:'include'});
    v.srcObject = st; await v.play();
    let n = 0;
    const grab = () => {
      if (++n < 3) return v.requestVideoFrameCallback(grab);
      const c = document.createElement('canvas'); c.width = v.videoWidth; c.height = v.videoHeight;
      c.getContext('2d').drawImage(v, 0, 0);
      fetch('/frame', {method:'POST', body: c.toDataURL('image/png').split(',')[1]});
      const t = st.getVideoTracks()[0];
      say({shared: true, label: t.label, settings: t.getSettings()});
      s.textContent = 'Sharing';
    };
    v.requestVideoFrameCallback(grab);
  } catch (e) { s.textContent = 'Not shared'; say({shared: false, error: String(e)}); }
};
</script>""" % kind
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        if self.path == '/ready': open(out + '/ready', 'w').close()
        self.send_response(200); self.send_header('Content-Type', 'text/html'); self.end_headers()
        self.wfile.write(PAGE.encode() if self.path == '/' else b'')
    def do_POST(self):
        body = self.rfile.read(int(self.headers['Content-Length']))
        name = 'frame.png' if self.path == '/frame' else 'result.json'
        with open(f'{out}/{name}.part', 'wb') as f: f.write(base64.b64decode(body) if name == 'frame.png' else body)
        os.rename(f'{out}/{name}.part', f'{out}/{name}')
        self.send_response(204); self.end_headers()
srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), H)
with open(out + '/port', 'w') as f: f.write(str(srv.server_port))
srv.serve_forever()
PY
spawn page python3 "$PSTR_SESSION/page.py" "$out" "$kind"
until_ 40 '[ -s "$out/port" ]' || exit 1

# Two windows of one title, red and blue, on another workspace; then the
# browser, focused.
swaymsg -q 'workspace number 2'
for colour in 41 44; do
  cat > "$PSTR_SESSION/fill-$colour" <<FILL
while :; do printf '\\033[${colour}m%200s' "\$(date +%T.%N)"; sleep 0.1; done
FILL
  swaymsg -q "exec alacritty --class Alacritty -T 'same title' -o window.dynamic_title=false -e sh $PSTR_SESSION/fill-$colour"
  sleep 0.6
done
swaymsg -q 'workspace number 1'
spawn chromium chromium --user-data-dir="$PSTR_SESSION/chromium" --no-first-run --no-default-browser-check \
  --ozone-platform=wayland --disable-sync --password-store=basic "http://127.0.0.1:$(cat "$out/port")/"
until_ 300 '[ -e "$out/ready" ]' || exit 1
sleep 1.2
swaymsg -t get_tree > "$out/tree.json"

[ -n "${SHARE_BEFORE:-}" ] && bash -c "$SHARE_BEFORE"
# Wait for the Nth chooser to be on screen, whoever shows it, and settle.
up() {
  until_ "${SHARE_UP:-150}" '[ "$(cat "$out"/{panel,portal-wlr}.log 2>/dev/null | grep -c "share: .* offered, up in")" -ge '"$1"' ]' 2>/dev/null
  sleep 1.2
}
for _ in 1 2 3; do
  wtype -s 500 -k space
  until_ 25 'grep -qs "exec chooser called" "$out/portal-wlr.log"' 2>/dev/null && break
done
until_ 10 'grep -qs "exec chooser called" "$out/portal-wlr.log"' || { grim "$out/after.png"; exit 1; }
up 1
[ -n "${SHARE_DURING:-}" ] && { bash -c "$SHARE_DURING"; sleep 1; }
grim "$out/chooser.png"
eval "keys=( ${SHARE_KEYS:--k Return} )"
if [ -n "${SHARE_MOUSE:-}" ]; then
  keys=(none)
  while IFS= read -rd ';' line; do point "$line"; sleep 0.6; done <<< "$SHARE_MOUSE;"
fi
[ "${keys[0]}" = none ] || wtype -s 500 "${keys[@]}"
sleep 2
grim "$out/after.png"
# Chromium's own dialog comes next: its tile, then Share. Then Chromium asks
# the portal once more, and the chooser is up again with the last pick
# selected (again.png). After a no there is nothing to go on with.
asked() { grep -c "exec chooser called" "$out/portal-wlr.log"; }
if grep -q "chooser .* selects" "$out/portal-wlr.log"; then
  middle="$(swaymsg -t get_tree | jq '[.. | objects | select((.app_id? // "") | test("chrom"; "i"))][0].rect | .x + .width / 2 | floor')"
  for _ in 1 2 3; do
    # Slowly: Chromium takes quick presses after each other for accidents.
    point "click $((middle - 181)) 287"; sleep 1.2; point "click $((middle + 240)) 598"
    until_ 15 '[ "$(asked)" -gt 1 ]' 2>/dev/null && break
    # On sway the click does not press it; Enter does.
    wtype -k Return
    until_ 30 '[ "$(asked)" -gt 1 ]' 2>/dev/null && break
  done
  up 2
  grim "$out/again.png"
  [ -e "$out/result.json" ] || wtype -s 500 -k Return
  until_ 40 '[ -e "$out/result.json" ]'
  sleep 1; grim "$out/shared.png"
else
  echo "the chooser said no"
fi
pgrep -P "$(cat "$PSTR_SESSION/portal-wlr.pid")" >/dev/null 2>&1 && echo "the chooser is still up"
grep -o "chooser .* selects .*\|chooser .* selected unknown.*\|chooser .* failed" "$out/portal-wlr.log" | tail -2
cat "$out/result.json" 2>/dev/null; echo
