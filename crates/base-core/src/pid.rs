//! The panel's pid file. The panel writes it (`app`), and the `posture-toggle`
//! wrapper (crates/posture/scripts) signals the pid in it.

/// Pid file lives in the per-user runtime dir (mode 0700), so no other user
/// can forge or clobber it. The /tmp fallback matches the wrapper scripts'
/// `$XDG_RUNTIME_DIR/posture.pid` with the same /tmp fallback.
pub fn file_path() -> std::path::PathBuf {
    crate::paths::runtime_dir()
        .unwrap_or_else(|| "/tmp".into())
        .join("posture.pid")
}
