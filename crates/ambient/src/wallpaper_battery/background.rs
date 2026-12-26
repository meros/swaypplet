//! The background behind the video: solid black, or the wallpaper put back.

use std::io;
use std::path::PathBuf;

use posture_model::store::Wallpaper;

/// Where a black background this service set is remembered across panel
/// restarts. In the runtime directory, so a new login starts without it, as
/// it starts with swaybg showing the wallpaper.
pub(super) fn black_marker() -> PathBuf {
    runtime_dir().join("posture").join("wallpaper-black")
}

/// The runtime directory, or glib's answer without one (the cache
/// directory), which is where these files have always gone.
pub(super) fn runtime_dir() -> PathBuf {
    posture_base_core::paths::runtime_dir()
        .or_else(posture_base_core::paths::cache_dir)
        .unwrap_or_else(glib::user_runtime_dir)
}

fn remember_black(black: bool) {
    let path = black_marker();
    let result = if black {
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, b""))
    } else {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    };
    if let Err(e) = result {
        log::warn!("wallpaper-battery: {}: {e}", path.display());
    }
}

pub(super) fn restore(pick: Option<&Wallpaper>, speed: f64) {
    let wallpaper = pick
        .cloned()
        .or_else(posture_system::wallpaper::system_default);
    let Some(w) = wallpaper else {
        log::warn!("wallpaper-battery: no wallpaper to put back");
        return;
    };
    match posture_system::wallpaper::apply_blocking(&w, speed) {
        Ok(()) => remember_black(false),
        Err(e) => log::warn!("wallpaper-battery: {e}"),
    }
}

pub(super) fn blackout() -> bool {
    match posture_base_core::sway::ipc::run_command_blocking("output * bg #000000 solid_color") {
        Ok(()) => {
            remember_black(true);
            true
        }
        Err(e) => {
            log::warn!("wallpaper-battery: {e}");
            false
        }
    }
}
