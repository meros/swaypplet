//! The idle manager as a program of its own. `posture idle` execs it
//! (main.rs): it runs for the whole session and draws nothing, and in the
//! one big binary the loader mapped and relocated GTK for it all the same.
//! tests/no_gtk.rs holds that this file does not link GTK.

fn main() -> ! {
    // As in main.rs: the allocator before any thread, the commit, the
    // logger and the panic note.
    posture_base_core::process_tune::init();
    posture_base_core::build::set_rev(option_env!("POSTURE_REV"));
    posture_base_core::logring::init();
    posture_base_core::panics::install_hook();
    // Files saved as swaypplet, before anything reads them.
    posture_base_core::paths::adopt_former_name();
    posture_idle::run()
}
