//! Start button — the start glyph (NixOS's snowflake there) at the bar's far left, opening
//! the start-menu panel.
//!
//! Hosted in-process (bar inside the panel app) the caller hands a direct
//! `panel.toggle()` hook. Standalone (`posture bar` during the waybar
//! migration) the panel is another process, so [`toggle_panel_fallback`]
//! replicates the `posture-toggle` wrapper (package.nix): SIGUSR1 at the
//! pid from the panel's pid file, guarded by a /proc comm check so a
//! recycled pid never gets a default-fatal USR1, else launch the panel.

use std::rc::Rc;

use gtk4::prelude::*;

use posture_ui::ui;
use posture_ui::ui::icons;

pub fn build(toggle_panel: Rc<dyn Fn()>) -> gtk4::Button {
    // A segment of its own, the glyph faint: the resting bar carries no
    // hue and little ink, so colour anywhere is itself the message. The
    // glyph comes up to ink under the pointer.
    let glyph = gtk4::Label::new(Some(if posture_host::Host::here().nixos {
        icons::START_NIXOS
    } else {
        icons::START
    }));
    ui::glyph::adopt(&glyph, ui::Text::TitleSm, ui::Tone::Muted);
    let btn = gtk4::Button::builder()
        .child(&glyph)
        .css_classes(["bar-start"])
        .build();
    ui::segment::adopt(&btn, false);
    btn.connect_clicked(move |_| toggle_panel());
    btn
}

/// Cross-process panel toggle for the standalone bar. The two /proc-sized
/// reads run inline on the GTK thread — they are pseudo-files, not disk I/O.
pub fn toggle_panel_fallback() {
    if let Some(pid) = read_panel_pid() {
        // SAFETY: plain kill(2) with a constant signal; no memory involved.
        unsafe { libc::kill(pid, libc::SIGUSR1) };
        return;
    }
    // No live panel — launch one, like posture-toggle does. Same binary,
    // no args: argv routing falls through to app::run.
    let exe = std::env::current_exe().unwrap_or_else(|_| "posture".into());
    if let Err(e) = std::process::Command::new(&exe).spawn() {
        log::warn!("start button: launching panel {exe:?} failed: {e}");
    }
}

/// The panel's pid, only if that pid still belongs to a live posture
/// process (comm check — the pid file can outlive a crashed panel and the
/// pid can be recycled by an unrelated process).
fn read_panel_pid() -> Option<i32> {
    let pid = std::fs::read_to_string(posture_base_core::pid::file_path())
        .ok()?
        .trim()
        .parse::<i32>()
        .ok()?;
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    // The installed binary is wrapped by makeBinaryWrapper, so the running
    // panel's executable is .posture-wrapped and comm, which is the
    // executable filename cut to 15 characters, reads ".posture-wrappe".
    // Requiring the bare name rejected every real panel. Accepting the
    // wrapper prefix as well stays narrow enough that an unrelated process
    // holding a recycled pid still fails the check and is spared the signal.
    let comm = comm.trim();
    (comm == "posture" || comm.starts_with(".posture")).then_some(pid)
}
