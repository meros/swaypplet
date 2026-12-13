//! Process-wide memory settings, made once at the top of `main`, before any
//! thread starts and before GTK loads a renderer. Every subcommand (panel,
//! lock, greet, idle, polkit-agent, fp-agent…) goes through it.
//! `SWAYPPLET_NO_TUNE=1` turns all of it off, for an A/B or a bad driver.
//!
//! - The Vulkan loader opens every installed driver to ask it for devices,
//!   and keeps the ones that answer. Software lavapipe always answers, and
//!   it links libLLVM (6 MB of PSS in the panel, much more RSS); dzn stays
//!   as well. GTK never renders with either. Disabling them by name only
//!   moved the slot to another driver (asahi stayed loaded instead), so the
//!   loader is told which drivers to pick: the ones for the GPUs the kernel
//!   drives, read from /sys/class/drm.
//! - glibc gives a thread that allocates under contention an arena of its
//!   own, up to eight per core, and returns little of it. The panel runs
//!   some thirty threads, nearly all of them idle pollers. Two arenas.
//! - After a surface unmaps, `trim_soon` hands free heap pages back.
//!
//! Measured 2026-12-13 on example-laptop (Arc 140V, xe), in the nested
//! headless sway of dev/frame-bench.sh, PSS after the open and theme steps
//! and 30 s at rest, two or three runs each:
//!
//! | process | before        | after         |
//! |---------|---------------|---------------|
//! | panel   | 125-128 MB    | 91-106 MB     |
//! |  anon   | 72-76 MB      | 54-55 MB      |
//! | lock    | 62.3 MB       | 53.6-55.1 MB  |
//!
//! Frame times and idle CPU stayed within the run-to-run noise. Tried and
//! not taken: GSK_RENDERER=ngl (panel PSS 177 MB, 46 threads, against
//! Vulkan's 115); MESA_SHADER_CACHE_DISABLE (5 fewer threads, but 5-15 MB
//! more PSS, since the driver pages its shader compiler in on every start,
//! and a slower first theme fade).
//!
//! Done here, not in the package's wrapper, so the arena cap reaches no
//! child: an `xdg-open` that starts a browser must not inherit it. The
//! Vulkan selection does reach children through the environment, which is
//! harmless: it names the same machine's GPUs.

use std::path::Path;

/// glibc's `M_ARENA_MAX` (malloc.h). Not in the libc crate for every target.
const M_ARENA_MAX: libc::c_int = -8;

/// Called first thing in `main`, while the process is still one thread.
pub fn init() {
    // The escape hatch, and the A side of an A/B measurement.
    if std::env::var_os("SWAYPPLET_NO_TUNE").is_some() {
        return;
    }
    TUNED.store(true, std::sync::atomic::Ordering::Relaxed);
    // Two arenas: the main one and one for every other thread to share.
    // SAFETY: mallopt is called before any other thread exists.
    unsafe {
        libc::mallopt(M_ARENA_MAX, 2);
    }
    select_vulkan_drivers(Path::new("/sys/class/drm"));
}

/// Hand the allocator's free pages back to the kernel a few seconds after
/// a surface unmaps (crates/ui/src/anim.rs, `Reveal::hidden`): by then the
/// hook that drops its widgets has run, and a quick reopen has not been
/// trimmed under. Several hides inside the delay make one trim. glibc's
/// malloc_trim releases free pages inside the heap as well as at its top,
/// which plain free() never does for the main arena's middle.
pub fn trim_soon() {
    thread_local! {
        static PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if !TUNED.load(std::sync::atomic::Ordering::Relaxed) || PENDING.with(|p| p.replace(true)) {
        return;
    }
    glib::timeout_add_local_once(std::time::Duration::from_secs(3), || {
        PENDING.with(|p| p.set(false));
        let t = std::time::Instant::now();
        // SAFETY: malloc_trim takes no pointers and is thread-safe.
        unsafe {
            libc::malloc_trim(0);
        }
        log::debug!(target: "swaypplet::metrics", "malloc_trim took {:?}", t.elapsed());
    });
}

/// Whether init ran without the escape hatch.
static TUNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sets `VK_LOADER_DRIVERS_SELECT` to the drivers for the GPUs under
/// `drm` (render nodes only), unless the user chose drivers already. With
/// no GPU, or one this does not know, nothing is set and the loader
/// behaves as before: lavapipe stays the fallback.
fn select_vulkan_drivers(drm: &Path) {
    const CHOSEN: &[&str] = &[
        "VK_LOADER_DRIVERS_SELECT",
        "VK_DRIVER_FILES",
        "VK_ICD_FILENAMES",
        "VK_ADD_DRIVER_FILES",
    ];
    if CHOSEN.iter().any(|v| std::env::var_os(v).is_some()) {
        return;
    }
    let Ok(dir) = std::fs::read_dir(drm) else {
        return;
    };
    let mut kernel_drivers: Vec<String> = dir
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("renderD"))
        .filter_map(|e| std::fs::read_link(e.path().join("device/driver")).ok())
        .filter_map(|l| l.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    kernel_drivers.sort();
    kernel_drivers.dedup();
    if let Some(select) = selection(&kernel_drivers) {
        // SAFETY: still single-threaded (see init).
        unsafe { std::env::set_var("VK_LOADER_DRIVERS_SELECT", select) };
    }
}

/// The loader's glob list (matched against the drivers' manifest file
/// names) for these kernel drivers, or None when any of them is unknown:
/// then every driver stays, rather than losing a GPU's.
fn selection(kernel_drivers: &[String]) -> Option<String> {
    if kernel_drivers.is_empty() {
        return None;
    }
    let mut globs: Vec<&str> = Vec::new();
    for k in kernel_drivers {
        let g: &[&str] = match k.as_str() {
            "i915" | "xe" => &["*intel*"],
            "amdgpu" | "radeon" => &["*radeon*"],
            "nouveau" | "nvidia" => &["*nouveau*", "*nvidia*"],
            "asahi" => &["*asahi*"],
            "msm" => &["*freedreno*"],
            "panfrost" | "panthor" => &["*panfrost*"],
            "v3d" | "vc4" => &["*broadcom*"],
            "virtio_gpu" | "virtio-gpu" => &["*virtio*"],
            "powervr" => &["*powervr*"],
            _ => return None,
        };
        for glob in g {
            if !globs.contains(glob) {
                globs.push(glob);
            }
        }
    }
    Some(globs.join(","))
}

#[cfg(test)]
mod tests {
    use super::selection;

    fn sel(ds: &[&str]) -> Option<String> {
        selection(&ds.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn intel_alone_selects_intel() {
        assert_eq!(sel(&["xe"]).as_deref(), Some("*intel*"));
        assert_eq!(sel(&["i915"]).as_deref(), Some("*intel*"));
    }

    #[test]
    fn hybrid_laptop_keeps_both_gpus() {
        assert_eq!(
            sel(&["amdgpu", "i915"]).as_deref(),
            Some("*radeon*,*intel*")
        );
    }

    #[test]
    fn no_gpu_or_unknown_gpu_changes_nothing() {
        assert_eq!(sel(&[]), None);
        assert_eq!(sel(&["i915", "evdi"]), None);
    }
}
