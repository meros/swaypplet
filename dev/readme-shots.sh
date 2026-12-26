#!/usr/bin/env bash
# The README's pictures, all of them, from dev/render.sh under Poise.
#
#   dev/readme-shots.sh [--bin PATH] [--only REGEX] [--raw DIR]
#
# Writes docs/screenshots/*.webp. Devices, networks and notifications are
# the harness's invented ones. The settings, the launcher's history, the
# wallpaper and the key bindings are made here, so nothing of the machine's
# owner is in a shot except the look of the session's Poise config.
# --raw keeps the full PNGs, for looking at what a crop left out.
#
# POISE_BIN, GRIM_BIN, WTYPE_BIN: the tools, from PATH by default.
# SHOT_LIMIT: seconds for one shot (90); a busy computer needs more.
set -uo pipefail
HERE="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$HERE/target/release/posture" ONLY=. RAW=""
while [ $# -gt 0 ]; do
  case "$1" in
    --bin) BIN="$2"; shift 2;; --only) ONLY="$2"; shift 2;; --raw) RAW="$2"; shift 2;;
    *) echo "unknown arg: $1" >&2; exit 2;;
  esac
done
OUT="$HERE/docs/screenshots"
W="$(mktemp -d /tmp/pstr-readme-XXXX)"
trap 'rm -rf "$W"' EXIT
RAW="${RAW:-$W/raw}"
mkdir -p "$RAW" "$W/config/posture" "$W/state/posture" "$W/cache/posture"

# What the shell reads: the shipped look, a neutral wallpaper, no history.
magick -size 1440x900 xc: -sparse-color shepards \
  '0,900 #17757f  1440,900 #f2a65e  0,0 #3b3a9c  1440,0 #c0547f  700,380 #6d4fa8' \
  -resize 2880x1800 -quality 95 "$W/wall.jpg" || exit 1
# The machine's own settings and state stay out: no backup, presence or update
# mark in the bar, no display profile of its owner's, no NetworkManager.
cat > "$W/settings.json" <<'JSON'
{ "bar": { "backup": false, "presence": false, "fyr": false, "nx_update": false },
  "displays": { "profiles": [ { "name": "Desk", "outputs": [
    { "match": { "make": "Example", "model": "Monitor 27" }, "position": [0, 0] } ] } ] } }
JSON
echo '{}' > "$W/config/posture/settings.json"
export POSTURE_SETTINGS_CONFIG="$W/settings.json"
export POSTURE_HOST=nixos DBUS_SYSTEM_BUS_ADDRESS="unix:path=$W/no-system-bus"
[ -d "$HOME/.config/alacritty" ] && cp -rL "$HOME/.config/alacritty" "$W/config/"
export XDG_CONFIG_HOME="$W/config" XDG_STATE_HOME="$W/state" XDG_CACHE_HOME="$W/cache"

# Two terminals with this repository's own code behind the glass.
page() { printf '#!/bin/sh\nbat --paging=never --color=always --theme=gruvbox-dark --style=numbers -r %s "%s"\nexec sleep 300\n' "$2" "$HERE/$3" > "$W/$1"; chmod +x "$W/$1"; }
page left 40:110 crates/tokens/src/motion.rs
page right 1:70 crates/tokens/src/material.rs
export PSTR_COMPOSITOR=poise PSTR_LOOK=live PSTR_WALLPAPER="$W/wall.jpg" PSTR_SCALE=2
export PSTR_BEFORE="exec alacritty -e $W/left | exec alacritty -e $W/right"
export POSTURE_NET_FIXTURE="${POSTURE_NET_FIXTURE:-wifi}" POSTURE_FAKE_BLUETOOTH=1

# shot NAME MODE THEME [K=V...]: three at a time.
shot() { while [ "$(jobs -rp | wc -l)" -ge 3 ]; do wait -n; done; take "$@" & }
take() {
  local name="$1" mode="$2" theme="$3"; shift 3
  [[ "$name" =~ $ONLY ]] || return 0
  env LC_ALL=en_GB.UTF-8 PSTR_THEME="$theme" PSTR_APP_LOG="$W/$name.log" "$@" timeout "${SHOT_LIMIT:-90}" "$HERE/dev/render.sh" \
    --bin "$BIN" --res 2880x1800 --mode "$mode" --out "$RAW/$name.png" > "$W/$name.out" 2>&1
  [ -s "$RAW/$name.png" ] && echo "shot $name" || { echo "FAIL $name"; tail -5 "$W/$name.out"; }
}
# split NAME: the dark shot over the light one, cut on a diagonal.
split() {
  [ -s "$RAW/$1-dark.png" ] && [ -s "$RAW/$1-light.png" ] || return 0
  [[ "$1" =~ $ONLY ]] || return 0
  magick -size 2880x1800 xc:black -fill white -draw 'polygon 1780,0 2880,0 2880,1800 1100,1800' "$W/mask.png"
  magick "$RAW/$1-dark.png" "$RAW/$1-light.png" "$W/mask.png" -composite \
    -stroke 'rgba(255,255,255,0.85)' -strokewidth 4 -draw 'line 1780,0 1100,1800' \
    -resize 1600x1000 -quality 90 "$OUT/$1.webp" && echo "wrote $1.webp"
}
# crop RAWNAME OUTNAME GEOMETRY WIDTH
crop() {
  [[ "$1" =~ $ONLY ]] && [ -s "$RAW/$1.png" ] || return 0
  magick "$RAW/$1.png" -crop "$3" +repage -resize "$4x" -quality 90 "$OUT/$2.webp" && echo "wrote $2.webp"
}

# wipe: hero-dark to hero-light and back, as an animated picture.
wipe() {
  [[ hero =~ $ONLY ]] && [ -s "$RAW/hero-dark.png" ] && [ -s "$RAW/hero-light.png" ] || return 0
  local d="$W/wipe" i x; mkdir -p "$d"
  for t in dark light; do magick "$RAW/hero-$t.png" -resize 1200x750 "$d/$t.png"; done
  for i in $(seq 1 17); do
    x=$(( 1480 - i * 98 ))
    magick "$d/dark.png" "$d/light.png" \
      \( -size 1200x750 xc:black -fill white -draw "polygon $x,0 1600,0 1600,750 $((x - 280)),750" \) -composite \
      -stroke 'rgba(255,255,255,0.85)' -strokewidth 2 -draw "line $x,0 $((x - 280)),750" "$d/$(printf %02d "$i").png"
  done
  magick -delay 200 "$d/dark.png" -delay 4 "$d"/[0-9]*.png -delay 200 "$d/light.png" \
    -delay 4 $(ls -r "$d"/[0-9]*.png) -loop 0 -quality 82 "$OUT/hero.webp" && echo "wrote hero.webp"
}

# The key sheet's bindings are made here, so that it never shows somebody's own.
cat > "$W/keys" <<'KEYS'
bindsym Mod4+Return exec alacritty
bindsym Mod4+q kill
bindsym Mod4+f fullscreen toggle
bindsym Mod4+Left focus left
bindsym Mod4+Right focus right
bindsym Mod4+Up focus up
bindsym Mod4+Down focus down
bindsym Mod4+1 workspace number 1
bindsym Mod4+2 workspace number 2
bindsym Mod4+3 workspace number 3
bindsym Mod4+space nop posture toggle
bindsym --no-repeat Mod4+Tab exec posture jump step
bindsym Print exec posture screenshot region
KEYS
export PSTR_KEYBINDS_FROM="$W/keys"

for t in dark light; do
  shot "hero-$t" panel $t POSTURE_PANEL_QUERY=:wifi PSTR_SETTLE=2
  shot "panel-$t" panel $t POSTURE_PANEL_QUERY=dark PSTR_SETTLE=1
  # preview:lock is the lock's own content: Poise hands out no picture of a
  # locked screen, which is as it should be.
  shot "lock-$t" preview:lock $t PSTR_BEFORE=
  shot "glass-$t" panel $t POSTURE_PANEL_QUERY=:glass POSTURE_PANEL_ACTIVATE=900 PSTR_SETTLE=2
done
# On the GPU: in software the page has no live picture of the screen.
shot displays panel dark POSTURE_PANEL_QUERY=:monitor POSTURE_PANEL_ACTIVATE=900 PSTR_SETTLE=2 PSTR_GPU=1
# Under SwayFX: an offscreen Poise shows no live pictures of windows.
shot switcher jump dark PSTR_COMPOSITOR=sway PSTR_BEFORE= PSTR_JUMP_APP="alacritty -e $W/left"
shot keybinds keybinds dark
shot notifications notifications dark
shot calc panel dark POSTURE_PANEL_QUERY="=(1920/16)*9"
shot osd osd light
shot audio preview:audio dark
shot bluetooth preview:bluetooth dark
shot power preview:power light POSTURE_PREVIEW_POWER=charging
shot polkit preview:polkit light POSTURE_PREVIEW_POLKIT_STATE=fp,prompt
wait

wipe
for n in panel lock glass; do split $n; done
for n in displays switcher keybinds; do crop $n $n 2880x1800+0+0 1600; done
crop notifications notifications 1200x915+1680+0 800
crop calc calc 1120x840+880+560 700
crop osd osd 1400x746+740+1054 700
crop audio audio 1080x1700+890+80 620
crop bluetooth bluetooth 1040x1040+930+380 620
crop power power 1100x740+890+530 700
crop polkit polkit 1100x870+890+465 700
if [[ bar =~ $ONLY ]] && [ -s "$RAW/hero-light.png" ]; then
  for t in dark light; do magick "$RAW/hero-$t.png" -crop 1000x90+1880+1710 +repage "$W/bar-$t.png"; done
  magick "$W/bar-dark.png" "$W/bar-light.png" -append -quality 90 "$OUT/bar.webp" && echo "wrote bar.webp"
fi
