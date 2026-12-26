# Quality: problem reports and crashes

**A key saves a problem report, a failed service saves a crash report, and
the Quality tab lists both. Everything stays on this computer: nothing in
these paths opens a network connection or starts a program that does.** To
have a report looked at, give its folder's path to an agent on this machine.

```
posture report ─→ card ─→ reports/report-<time>/
OnFailure= ─→ posture crash-report ─→ reports/crash-<signature>/
posture-memcheck ─→ posture crash-report --leak MB ─→ reports/leak-<signature>/
Settings → Quality: open, copy the path, delete
```

| Part | Where |
|---|---|
| The report card | `crates/screenshot/src/quality/report.rs` |
| The text of a report and a crash | `crates/screenshot/src/quality/body.rs` |
| The folders: writing, counting, the limit | `crates/screenshot/src/quality/store.rs` |
| Crash signature, `crash-report` | `crates/screenshot/src/quality/crash.rs` |
| The panic hook | `crates/base-core/src/panics.rs` |
| The log tail a report attaches | `crates/base-core/src/logring.rs` |
| The tab | `crates/settings/src/panes/quality.rs` |

## Why nothing is sent

Until December 2026 a report and a crash were filed as issues on the public
repository, with the picture on a public branch. A screenshot and 80 log
lines hold whatever was on the machine, and a crash filed them with nobody
looking. So the upload is gone from the code, not switched off, and with it
Auto-fix, which worked from those issues. Tests save a report and a crash in
a process with nothing on `PATH` and a network namespace with no way out.

## The folder

`$XDG_STATE_HOME/posture/reports/<id>/` (`~/.local/state/posture/reports`):

| File | What |
|---|---|
| `report.md` | The whole report, to read: what, when, revision, then the description with the mode and every output, or the crash's signature, backtrace and stack |
| `report.json` | What the tab lists: kind, title, revision, first and last time, how many times |
| `screenshot.png` | The picture, when one was attached |
| `log.txt` | The last 80 lines the shell logged at info and above, or the unit's last 80 journal lines |

Folders are 0700 and files 0600. Each file is written whole and
`report.json` last, so a folder without one is a write that never finished
and is not listed. The home directory is written as `~`.

At most 50 reports in at most 200 MB are kept; the ones longest unseen go
first, and the one just written always stays.

## Reports

`posture report [region|window|screen|none]` asks the running panel for a
capture through the screenshot flow (Escape there means no picture), then
opens a card on `Namespace::Report`: a description, "Attach screenshot"
(on when there is one), "Attach recent log", and a line that says it all
stays on this computer. Save hides the card; a worker encodes the PNG and
writes the folder, and a notification says where it is, with an Open button.

## Crashes

- **The panic hook** (every process) writes the message, the location and
  a forced backtrace to `$XDG_STATE_HOME/posture/panics/<unix>-<pid>.txt`
  before the abort, keeping ten.
- **`posture crash-report [--unit U]`** reads the newest panic note of the
  last ten minutes, else `coredumpctl info` for the newest `posture` dump
  (waiting up to 30 s for systemd-coredump), else systemd's "Main process
  exited" line, and the unit's last 80 journal lines.
- **The signature** is the panic's file and line plus its message with the
  numbers taken out, or the signal plus the first three posture frames
  of the crashing thread by name (demangled, hash dropped). Its FNV-1a hash
  names the folder, so the same crash again lands in the same one: the
  evidence is replaced by the newer, and the count goes up.
- **`--leak MB`** is the memcheck about to restart a panel that grew past its
  limit. The report has the panel's census, and is signed by the widget
  type that grew most (docs/LEAKS.md).
- **Symbols.** Release builds keep their symbol table (stdenv strips
  debug sections only, and Cargo's release default does the same), so a
  frame has its function's name; a panic's file and line come from the
  panic itself. The binary gets a build ID (mold writes none by default),
  so systemd-coredump can tie a core to it. The installed binary is 27.7 MB
  (27.0 MB before this work). Line tables were measured and left out: 27.0 MB grows to 70.1 MB with posture's own, 121.4 MB with
  every crate's.
- **Core dumps on this machine are truncated** (`coredumpctl list` says
  so for every posture dump of 2026-09-27), so systemd-coredump unwinds
  one frame and names none. Such a dump is skipped for the signature and
  the journal's exit line is used. Raising `ProcessSizeMax` and
  `ExternalSizeMax` in coredump.conf is what makes a segfault's stack
  readable.

## The tab

Settings → Quality lists the reports, the one seen last first: what it is,
its title, when, how many times, and on which revision. Open shows the
folder in the file manager, Copy path puts it on the clipboard, and Delete
asks once and removes the folder. The folder is read every two seconds
while the tab is on screen.

## Trying it

```sh
XDG_STATE_HOME=$(mktemp -d) posture crash-report
PSTR_REPORT_TEXT='…' dev/render.sh --mode report       # the card, over a capture
XDG_STATE_HOME=dir POSTURE_PANEL_QUERY=:quality POSTURE_PANEL_ACTIVATE=900 \
  dev/render.sh --mode panel                           # the tab, over dir/posture/reports
```
