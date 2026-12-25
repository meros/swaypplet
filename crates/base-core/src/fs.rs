//! File writes other processes may read while they happen.

use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

/// Write `contents` to `path` whole: into a file next to it, then renamed
/// over it, so a reader (another process, or this one after a crash
/// mid-write) sees the old file or the new one and never half of either.
/// The parent directory is created when missing. On failure the temporary
/// file is removed, so a failed write leaves nothing behind.
pub fn write_atomic(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    replace(path, contents.as_ref(), 0o666)
}

/// [`write_atomic`] for what only this user may read: the file is 0600 from
/// the moment it exists. The directory must be there
/// ([`create_private_dir`]).
pub fn write_atomic_private(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    replace(path, contents.as_ref(), 0o600)
}

/// `dir` with mode 0700, also when it was there with another mode.
pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// `mode` is what the umask is taken from, as for any new file.
fn replace(path: &Path, contents: &[u8], mode: u32) -> io::Result<()> {
    let tmp = temp_path(path);
    // One left by a process with this pid that died mid-write would keep
    // its own mode.
    let _ = std::fs::remove_file(&tmp);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)
        .and_then(|mut f| f.write_all(contents))
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// `<path>.<pid>.tmp`: the whole name kept, so two files that differ only in
/// their extension never share a temporary, and neither do two processes that
/// write the same file.
fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("posture-base-fs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_write_creates_the_directory_and_replaces_the_file() {
        let dir = scratch("replace");
        let path = dir.join("a/b/settings.json");
        write_atomic(&path, "one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
        // Nothing left beside it.
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["settings.json"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_private_write_is_the_users_alone() {
        let dir = scratch("private");
        std::fs::create_dir_all(&dir).unwrap();
        create_private_dir(&dir).unwrap();
        let path = dir.join("log.txt");
        // An older, readable file does not lend its mode.
        std::fs::write(&path, "old").unwrap();
        write_atomic_private(&path, "new").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&dir), mode(&path)), (0o700, 0o600));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_rename_leaves_no_temporary() {
        let dir = scratch("fail");
        // A directory where the file should go: the rename fails.
        let path = dir.join("taken");
        std::fs::create_dir_all(path.join("inside")).unwrap();
        assert!(write_atomic(&path, "x").is_err());
        assert!(!temp_path(&path).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_temporary_keeps_the_whole_name() {
        assert_eq!(
            temp_path(Path::new("/r/theme-wayland-1.json")),
            PathBuf::from(format!(
                "/r/theme-wayland-1.json.{}.tmp",
                std::process::id()
            ))
        );
    }
}
