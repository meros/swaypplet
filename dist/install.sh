#!/bin/sh
# Installs what belongs beside the `posture` and `posture-idle` programs:
# the systemd user units, the keys for sway and Poise, and the short commands. The Nix package runs it
# too, so this is the one list.
#
#   dist/install.sh PREFIX [DESTDIR]
#
# PREFIX is where the programs run from (/usr, or a store path). DESTDIR is
# put in front of it while a package is built.
set -eu

prefix=${1:?usage: dist/install.sh PREFIX [DESTDIR]}
root=${2:-}$prefix
here=$(cd "$(dirname "$0")" && pwd)

install -d "$root/bin" "$root/lib/systemd/user" "$root/share/posture/sway"
for unit in "$here"/systemd/*.service; do
  sed "s|/usr/bin/|$prefix/bin/|" "$unit" > "$root/lib/systemd/user/$(basename "$unit")"
done

install -m644 "$here/sway/posture.conf" "$root/share/posture/sway/posture.conf"

# A command per verb that a compositor binds or another program calls
# (crates/posture/src/main.rs).
for verb in osd polkit-agent screenshot jump label pin keybinds lock; do
  printf '#!/bin/sh\nexec %s %s "$@"\n' "$prefix/bin/posture" "$verb" > "$root/bin/posture-$verb"
  chmod 755 "$root/bin/posture-$verb"
done
