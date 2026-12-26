#!/bin/sh
# Show or hide the panel, which opens on its search. Same contract as posture-toggle, USR2 instead of
# USR1, and the same reason for accepting the wrapper's name in comm.
PID=$(cat "${XDG_RUNTIME_DIR:-/tmp}/posture.pid" 2>/dev/null)
case "$(cat /proc/"$PID"/comm 2>/dev/null)" in
  posture | .posture*) kill -USR2 "$PID" ;;
  *) posture launcher & ;;
esac
