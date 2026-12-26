# Choosing what to share

When an app asks to share a screen or a window, `posture share` shows what
there is: the list on one side, a live picture of the selected one on the
other. Typing filters, the arrow keys move, Enter or a double click shares,
Escape or a click outside does not.

It is a chooser for
[xdg-desktop-portal-wlr](https://github.com/emersion/xdg-desktop-portal-wlr)
0.8 or later, on any compositor that portal works with. In
`~/.config/xdg-desktop-portal-wlr/config`:

```ini
[screencast]
chooser_type=dmenu
chooser_cmd=/path/to/posture share --fallback 'fuzzel --dmenu'
```

`dmenu`, not `simple`: only then does the portal say whether the app wants a
screen or a window. A full path, because the portal runs as a service with a
short `PATH`. Restart the portal after a change
(`systemctl --user restart xdg-desktop-portal-wlr`).

- **Nothing is shared by default.** No answer is a no: Escape, a click
  outside, a filter that matches nothing, a selected window that closes, a
  picker that dies. Enter counts only once the card has been up for half a
  second, so a key meant for the page that asked is not an answer.
- **Some apps ask twice.** Chromium asks once for the picture in its own
  dialog and again when its Share is pressed. The second time, within two
  minutes, what was picked last is already selected and Enter shares it. The
  chooser never answers by itself: it cannot know that it is the same app.
- **Not behind the lock.** A locked session is answered no before anything
  opens, and a lock closes a chooser that is up.
- **It works without the panel.** The running panel shows the chooser. If it
  is not there or does not answer within 2.5 s, `posture share` shows one of
  its own, and if that fails too it runs `--fallback`. Whichever it was, only
  a line the portal offered is passed on.
- **Pictures** are taken only of the selected item, only while the chooser is
  up, at 15 frames a second (8 for a screen with more than four windows). A
  compositor that captures no windows gets their icons.
- **The screen the chooser is on** is shown as it was just before it opened,
  with its windows live on top. Its own picture would have the chooser in it.
- **Private windows** stay out. Poise can [keep a window out of screen
  sharing](https://github.com/meros/poise/blob/main/docs/PRIVATE_WINDOWS.md)
  (`poise_private`). Such a window is in the list, greyed and marked, and
  cannot be picked. A picture of a screen has a plain area in its place, as
  the share will.
- **The bar stays in a share** while a window is private: Posture tells Poise
  which of its surfaces never show a picture of a window. Those that may
  (Super+Tab, pins, the bar's own menus, notifications, the Helm) are left out
  once Posture has such a picture. To keep notifications out always, set
  `poise_private_layer posture-notification on` in Poise's config.
- **Which app asks** is not shown: the portal does not tell a chooser.
- **A window with a line break in its title** is left out. The portal reads
  one line for an answer, so no chooser can name such a window.

`dev/render.sh --mode share` draws it; `dev/share-portal.sh` runs the whole
way through a real Chromium and the real portals. The code is `crates/share`.
