//! The reports on disk: one folder each under
//! `$XDG_STATE_HOME/posture/reports/`.
//!
//! ```text
//!   report-20261225-101500/   report.json     what the tab lists (Entry)
//!   crash-00000000deadbeef/   report.md       the whole report, to read
//!   leak-0123456789abcdef/    screenshot.png  when one was attached
//!                             log.txt         when there is one
//! ```
//!
//! Folders are 0700 and files 0600. Each file is written whole and
//! `report.json` last, so a folder without it is a write that never
//! finished: it is not listed, and [`save`] clears it out in its turn.
//!
//! A crash's folder is named by its signature, so the same crash again
//! lands in the same folder: its evidence is replaced by the newer and the
//! count goes up.

use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use posture_base_core::fs::{create_private_dir, write_atomic_private};
use serde::{Deserialize, Serialize};

/// How many reports are kept, and how much disk they may take together. The
/// ones longest unseen go first.
const KEEP: usize = 50;
const KEEP_BYTES: u64 = 200 * 1024 * 1024;

/// How long a report's text and its log may each be, in bytes. A log line
/// has no limit of its own.
const TEXT_BYTES: usize = 256 * 1024;

const ENTRY: &str = "report.json";
const TEXT: &str = "report.md";
const PICTURE: &str = "screenshot.png";
const LOG: &str = "log.txt";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Report,
    Crash,
    Leak,
}

impl Kind {
    /// The word a folder's name starts with, and the tab's.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Report => "report",
            Kind::Crash => "crash",
            Kind::Leak => "leak",
        }
    }
}

/// `report.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub kind: Kind,
    pub title: String,
    /// The revision it was last seen on.
    pub rev: String,
    /// Unix times.
    pub first: i64,
    pub last: i64,
    pub seen: u32,
}

/// A report on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub dir: PathBuf,
    pub entry: Entry,
}

/// What [`save`] is given.
pub struct Filing<'a> {
    pub kind: Kind,
    /// What makes two of them the same one; `None` is always a new one.
    pub signature: Option<u64>,
    pub title: String,
    pub rev: String,
    /// Markdown, below the title and the facts this module writes.
    pub text: String,
    pub log: &'a [String],
    pub picture: Option<&'a [u8]>,
}

/// `$XDG_STATE_HOME/posture/reports`.
pub fn root() -> PathBuf {
    posture_base_core::paths::app_state_dir("reports")
}

pub fn save(root: &Path, filing: &Filing) -> io::Result<Saved> {
    save_at(root, filing, unix(SystemTime::now()))
}

fn save_at(root: &Path, f: &Filing, now: i64) -> io::Result<Saved> {
    create_private_dir(root)?;
    let dir = match f.signature {
        Some(hash) => root.join(format!("{}-{hash:016x}", f.kind.word())),
        None => unused(root, &format!("{}-{}", f.kind.word(), stamp(now))),
    };
    let before = read(&dir);
    let entry = Entry {
        kind: f.kind,
        title: f.title.clone(),
        rev: f.rev.clone(),
        first: before.as_ref().map_or(now, |b| b.first),
        last: now,
        seen: before.map_or(0, |b| b.seen).saturating_add(1),
    };
    create_private_dir(&dir)?;
    let optional = |name: &str, contents: Option<&[u8]>| match contents {
        Some(c) => write_atomic_private(&dir.join(name), c),
        // From the time before, and no part of this one.
        None => match std::fs::remove_file(dir.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    };
    optional(PICTURE, f.picture)?;
    let log = f.log.join("\n");
    optional(
        LOG,
        (!log.is_empty()).then(|| last_bytes(&log, TEXT_BYTES).as_bytes()),
    )?;
    write_atomic_private(&dir.join(TEXT), first_bytes(&text(&entry, f), TEXT_BYTES))?;
    write_atomic_private(&dir.join(ENTRY), serde_json::to_vec_pretty(&entry)?)?;
    prune(root, &dir, KEEP, KEEP_BYTES);
    Ok(Saved { dir, entry })
}

/// `report.md`.
fn text(entry: &Entry, f: &Filing) -> String {
    let mut out = format!(
        "# {}: {}\n\n| | |\n|---|---|\n",
        entry.kind.word(),
        entry.title
    );
    if entry.seen > 1 {
        out.push_str(&format!(
            "| seen | {} times, first {} |\n",
            entry.seen,
            when(entry.first)
        ));
    }
    out.push_str(&format!("| when | {} |\n", when(entry.last)));
    out.push_str(&format!("| revision | `{}` |\n", entry.rev));
    if f.picture.is_some() {
        out.push_str(&format!("| picture | [{PICTURE}]({PICTURE}) |\n"));
    }
    if !f.log.is_empty() {
        out.push_str(&format!(
            "| log | the last {} lines, in [{LOG}]({LOG}) |\n",
            f.log.len()
        ));
    }
    out.push('\n');
    out.push_str(&f.text);
    out
}

/// Every report, the one seen last first.
pub fn list(root: &Path) -> Vec<Saved> {
    let mut all: Vec<Saved> = folders(root)
        .into_iter()
        .filter_map(|dir| {
            let entry = read(&dir)?;
            Some(Saved { dir, entry })
        })
        .collect();
    all.sort_by(|a, b| (b.entry.last, &b.dir).cmp(&(a.entry.last, &a.dir)));
    all
}

/// Remove one report, with everything in its folder.
pub fn delete(dir: &Path) -> io::Result<()> {
    std::fs::remove_dir_all(dir)
}

fn read(dir: &Path) -> Option<Entry> {
    serde_json::from_slice(&std::fs::read(dir.join(ENTRY)).ok()?).ok()
}

/// The folders in `root`; not a link to one.
fn folders(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect()
}

/// Drop the reports longest unseen until at most `keep` are left in at most
/// `bytes`. `new`, the one just written, always stays.
fn prune(root: &Path, new: &Path, keep: usize, bytes: u64) {
    let mut old: Vec<(i64, PathBuf)> = folders(root)
        .into_iter()
        .filter(|d| d != new)
        .map(|d| (read(&d).map_or(0, |e| e.last), d))
        .collect();
    old.sort();
    old.reverse();
    let mut used = size(new);
    for (i, (_, dir)) in old.into_iter().enumerate() {
        used += size(&dir);
        if (i + 2 > keep || used > bytes)
            && let Err(e) = delete(&dir)
        {
            log::warn!("reports: could not remove {}: {e}", dir.display());
        }
    }
}

fn size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// `root/name`, or `root/name-2` and on when that is taken.
fn unused(root: &Path, name: &str) -> PathBuf {
    let mut dir = root.join(name);
    let mut n = 2;
    while dir.exists() {
        dir = root.join(format!("{name}-{n}"));
        n += 1;
    }
    dir
}

fn unix(t: SystemTime) -> i64 {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn local(unix: i64, format: &str) -> String {
    glib::DateTime::from_unix_local(unix)
        .and_then(|t| t.format(format))
        .map(|s| s.to_string())
        .unwrap_or_else(|_| unix.to_string())
}

fn stamp(unix: i64) -> String {
    local(unix, "%Y%m%d-%H%M%S")
}

fn when(unix: i64) -> String {
    local(unix, "%Y-%m-%d %H:%M")
}

fn first_bytes(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn last_bytes(s: &str, max: usize) -> &str {
    let mut start = s.len().saturating_sub(max);
    while !s.is_char_boundary(start) {
        start += 1;
    }
    &s[start..]
}

#[cfg(test)]
pub(super) mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// An empty folder of this test's own.
    pub fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("posture-reports-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// True in a child process that runs only the test `name`, with a home
    /// and a state folder of its own, nothing on PATH and, where the kernel
    /// lets a user make one, a network namespace with no way out. In the
    /// parent, runs that child, checks that it passed, and is false.
    pub fn offline(name: &str) -> bool {
        use std::os::unix::process::CommandExt;
        const CHILD: &str = "POSTURE_TEST_OFFLINE";
        if std::env::var_os(CHILD).is_some() {
            return true;
        }
        let home = scratch(name);
        std::fs::create_dir_all(&home).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([name, "--nocapture"])
            .env_clear()
            .envs([(CHILD, "1"), ("PATH", "/var/empty")])
            .env("HOME", &home)
            .env("XDG_STATE_HOME", home.join("state"));
        // SAFETY: unshare is async-signal-safe and touches no memory.
        unsafe {
            child.pre_exec(|| {
                libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET);
                Ok(())
            });
        }
        let out = child.output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        std::fs::remove_dir_all(home).unwrap();
        false
    }

    fn filing(kind: Kind, signature: Option<u64>) -> Filing<'static> {
        Filing {
            kind,
            signature,
            title: "The clock overlaps".into(),
            rev: "abc123".into(),
            text: "At 125 % scale.\n".into(),
            log: &[],
            picture: None,
        }
    }

    #[test]
    fn a_report_is_a_private_folder_with_everything_in_it() {
        let root = scratch("private");
        let log = ["one".to_string(), "two".to_string()];
        let saved = save_at(
            &root,
            &Filing {
                log: &log,
                picture: Some(b"png"),
                ..filing(Kind::Report, None)
            },
            1000,
        )
        .unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&root), mode(&saved.dir)), (0o700, 0o700));
        let mut names: Vec<String> = std::fs::read_dir(&saved.dir)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                assert_eq!(mode(&e.path()), 0o600, "{:?}", e.path());
                e.file_name().into_string().unwrap()
            })
            .collect();
        names.sort();
        assert_eq!(names, [LOG, ENTRY, TEXT, PICTURE]);
        let text = std::fs::read_to_string(saved.dir.join(TEXT)).unwrap();
        assert!(text.starts_with("# report: The clock overlaps\n"), "{text}");
        assert!(text.contains("| revision | `abc123` |"));
        assert!(text.contains("the last 2 lines"));
        assert!(text.ends_with("At 125 % scale.\n"));
        assert_eq!(
            std::fs::read_to_string(saved.dir.join(LOG)).unwrap(),
            "one\ntwo"
        );
        assert_eq!(list(&root), [saved]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_same_crash_is_counted_and_another_is_not() {
        let root = scratch("again");
        let log = ["old".to_string()];
        let first = Filing {
            log: &log,
            ..filing(Kind::Crash, Some(7))
        };
        let a = save_at(&root, &first, 1000).unwrap();
        let again = Filing {
            rev: "def456".into(),
            ..filing(Kind::Crash, Some(7))
        };
        let b = save_at(&root, &again, 2000).unwrap();
        assert_eq!(a.dir, b.dir);
        assert_eq!((b.entry.seen, b.entry.first, b.entry.last), (2, 1000, 2000));
        assert_eq!(b.entry.rev, "def456");
        assert!(!b.dir.join(LOG).exists(), "the older log is not this one's");
        let text = std::fs::read_to_string(b.dir.join(TEXT)).unwrap();
        assert!(text.contains("| seen | 2 times, first "), "{text}");

        save_at(&root, &filing(Kind::Crash, Some(8)), 3000).unwrap();
        // A leak with the same number is not that crash.
        save_at(&root, &filing(Kind::Leak, Some(7)), 4000).unwrap();
        assert_eq!(list(&root).len(), 3);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn two_reports_in_one_second_are_two() {
        let root = scratch("second");
        let a = save_at(&root, &filing(Kind::Report, None), 1000).unwrap();
        let b = save_at(&root, &filing(Kind::Report, None), 1000).unwrap();
        assert_ne!(a.dir, b.dir);
        delete(&a.dir).unwrap();
        assert_eq!(list(&root), [b]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_longest_unseen_go_when_there_are_too_many_or_too_much() {
        let root = scratch("prune");
        let mut last = PathBuf::new();
        for i in 1..=5 {
            last = save_at(&root, &filing(Kind::Crash, Some(i)), i as i64)
                .unwrap()
                .dir;
        }
        // One that never got its report.json, and a stray file, which stays.
        std::fs::create_dir(root.join("crash-half")).unwrap();
        std::fs::write(root.join("notes"), "mine").unwrap();
        prune(&root, &last, 3, u64::MAX);
        let lasts = |root: &Path| list(root).iter().map(|s| s.entry.last).collect::<Vec<_>>();
        assert_eq!(lasts(&root), [5, 4, 3]);
        assert!(!root.join("crash-half").exists());
        assert!(root.join("notes").exists());
        prune(&root, &last, 3, 1);
        assert_eq!(lasts(&root), [5], "the newest stays at any size");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn long_text_is_cut_between_characters() {
        assert_eq!(first_bytes("aåb", 2), "a");
        assert_eq!(last_bytes("aåb", 2), "b");
        assert_eq!(first_bytes("ab", 9), "ab");
        assert_eq!(last_bytes("ab", 9), "ab");
    }
}
