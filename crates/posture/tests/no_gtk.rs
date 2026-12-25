//! `posture-idle` must not link GTK: it is why it is a binary of its own
//! (src/bin/posture-idle.rs). layering.rs checks the manifests; this
//! checks what the linker made of them.

#[test]
fn the_idle_manager_does_not_link_gtk() {
    let has = |bin: &str, lib: &str| {
        // Asked for when it runs, not compiled in (dev/warm.sh).
        let exe = std::env::var_os(format!("CARGO_BIN_EXE_{bin}")).expect("run through cargo");
        let bytes = std::fs::read(exe).expect("the built binary");
        bytes.windows(lib.len()).any(|w| w == lib.as_bytes())
    };
    let gtk = "libgtk-4.so";
    // The panel does link it, so the search itself works.
    assert!(has("posture", gtk));
    for lib in [gtk, "libgtk4-layer-shell.so"] {
        assert!(!has("posture-idle", lib), "{lib}");
    }
}
