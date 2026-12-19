//! The panic hook: a note on disk with the message and the Rust location,
//! which the crash reporter reads (crates/screenshot/src/quality/crash.rs
//! says why the core dump is not enough). It lives here so a process
//! without GTK leaves one too.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::paths;

/// Notes kept, newest first; older ones are removed.
const KEEP: usize = 10;

/// Where the notes go.
pub fn dir() -> PathBuf {
    paths::app_state_dir("panics")
}

/// Install the hook. Every process gets it; only the panel's failures reach
/// the reporter, and a note from any other process ages out.
pub fn install_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_default();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".into());
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        // The services share one runtime thread; the task says which.
        let thread = match crate::spawn::task_name() {
            Some(task) => format!("{thread}/{task}"),
            None => thread,
        };
        let args: Vec<String> = std::env::args().collect();
        let note = note(
            &message,
            &location,
            &thread,
            &args.join(" "),
            &std::backtrace::Backtrace::force_capture().to_string(),
        );
        let dir = dir();
        if std::fs::create_dir_all(&dir).is_ok() {
            let unix = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or_default();
            let _ = std::fs::write(dir.join(format!("{unix}-{}.txt", std::process::id())), note);
            prune(&dir);
        }
        previous(info);
    }));
}

/// What the hook writes, and what `quality::crash::from_panic`
/// (crates/screenshot) reads back.
pub fn note(message: &str, location: &str, thread: &str, args: &str, backtrace: &str) -> String {
    format!(
        "message: {message}\nlocation: {location}\nthread: {thread}\nargs: {args}\nrev: {}\n\nbacktrace:\n{backtrace}",
        crate::build::short_rev()
    )
}

fn prune(dir: &Path) {
    let mut files = files(dir);
    files.sort_by_key(|f| std::cmp::Reverse(f.1));
    for (path, _) in files.into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(path);
    }
}

/// The notes in `dir`, each with when it was written.
pub fn files(dir: &Path) -> Vec<(PathBuf, SystemTime)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "txt"))
        .filter_map(|e| Some((e.path(), e.metadata().ok()?.modified().ok()?)))
        .collect()
}
