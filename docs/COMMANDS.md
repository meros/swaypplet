# Commands

`posture` with no arguments starts the shell: bar, panel, notifications and the
volume and brightness cards. The NixOS module does that for you
([INSTALL.md](INSTALL.md)). Everything else is a command of its own, for a key
binding or a script:

| Command | What it does |
|---|---|
| `posture launcher` | open the panel on its search |
| `posture jump` | the Super+Tab switcher |
| `posture share` | the chooser for screen sharing, run by xdg-desktop-portal-wlr ([SHARING.md](SHARING.md)) |
| `posture screenshot [region\|window\|screen\|pick\|record]` | take a screenshot or a recording |
| `posture pin` | pin the current workspace as a live picture |
| `posture osd …` | volume and brightness keys, with the on-screen display |
| `posture lock` / `idle` / `greet` | the lock screen, the idle manager, the greeter |
| `posture lock --check` | checks if the `posture-lock` PAM service exists without locking: exit code 0, or 3 and the reason. It does not test your password or PAM setup, and needs no display |
| `posture polkit-agent` | the polkit authentication agent |
| `posture settings get\|set …` | read and change settings from a script or a key binding |
| `posture report [region\|window\|screen]` | a screenshot and a description, saved on this computer ([QUALITY.md](QUALITY.md)) |
| `posture crash-report` | what systemd runs when the service fails: a crash report, saved on this computer |
