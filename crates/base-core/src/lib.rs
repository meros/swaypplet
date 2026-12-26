//! What every crate may use, with no GTK: spawning work, the observed-state
//! cell, file watches, sway IPC, logind, the logger and the panic hook. GLib
//! and GIO are here (channels land on the main loop), gtk4 and gdk4 are not,
//! so a process that draws nothing (`posture-idle`) does not load them;
//! crates/posture/tests/layering.rs holds that. What needs a widget is in
//! `posture_base_gtk`.

pub mod build;
pub mod clients;
pub mod dbus;
pub mod face;
pub mod fmt;
pub mod fs;
pub mod glib_unix;
pub mod lock_pam;
pub mod lock_proto;
pub mod locked;
pub mod logind;
pub mod logring;
pub mod naming;
pub mod panics;
pub mod paths;
pub mod pid;
pub mod priority;
pub mod process;
pub mod process_tune;
pub mod service;
pub mod spawn;
pub mod sway;
pub mod systemd;
pub mod time;
pub mod user;
pub mod warning;
pub mod watch;
pub mod wayland;
