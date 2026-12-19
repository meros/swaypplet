//! The idle manager as a program of its own. `swaypplet idle` execs it
//! (main.rs): it runs for the whole session and draws nothing, and in the
//! one big binary the loader mapped and relocated GTK for it all the same.
//! tests/no_gtk.rs holds that this file does not link GTK.

fn main() -> ! {
    // As in main.rs: the allocator before any thread, the commit, the
    // logger and the panic note.
    swaypplet_base_core::process_tune::init();
    swaypplet_base_core::build::set_rev(option_env!("SWAYPPLET_REV"));
    swaypplet_base_core::logring::init();
    swaypplet_base_core::panics::install_hook();
    swaypplet_idle::run()
}
