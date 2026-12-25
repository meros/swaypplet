//! Crashes: `posture crash-report`, which systemd runs when
//! posture.service fails (`OnFailure=`).
//!
//! A panic inside a GTK callback cannot unwind, so it aborts, and the core
//! dump's stack starts in `abort`: the message and the Rust location are
//! gone by then. The panic hook
//! (crates/base-core/src/panics.rs) writes them to a file first
//! (`$XDG_STATE_HOME/posture/panics/`), and the reporter prefers that
//! file over the dump. A signal with no panic (a segfault in a C library)
//! has only the dump, which `coredumpctl` symbolizes as long as the binary
//! keeps its symbols (Cargo.toml's release profile, and `dontStrip` in the
//! Nix builds).
//!
//! The report is a folder on this computer (`store.rs`). The same crash
//! twice is one folder: it is named by the signature (where it happened, not
//! when or at which address), and the second time is counted.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use posture_base_core::panics;

use super::body::{self, Crash};
use super::store::{self, Filing, Kind};

/// How recent a panic file or a core dump must be to belong to this failure.
const RECENT: Duration = Duration::from_secs(10 * 60);

// ── Signatures ──────────────────────────────────────────────────────────

/// What makes two crashes the same crash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    /// Human-readable, and the thing that is hashed.
    pub key: String,
    /// One line for the title.
    pub summary: String,
}

impl Signature {
    pub fn hash(&self) -> u64 {
        super::fnv64(&self.key)
    }
}

/// From a panic note: the location (file and line, not column: a
/// reformatted line is the same bug) and the message with its numbers
/// taken out (an index or a length differs from run to run).
pub fn from_panic(note: &str) -> Option<Signature> {
    let field = |name: &str| {
        note.lines()
            .find_map(|l| l.strip_prefix(&format!("{name}: ")))
            .map(str::trim)
    };
    let message = field("message")?;
    let location = field("location").unwrap_or("");
    let file_line = location.rsplit_once(':').map_or(location, |(fl, _)| fl);
    Some(Signature {
        key: format!("panic {file_line} {}", without_numbers(message)),
        summary: format!("panicked at {file_line}: {message}"),
    })
}

/// From coredumpctl's `info`: the signal and the first three frames of the
/// crashing thread that are in posture itself (or, when none are, the
/// first three frames), by function name. Addresses and symbol hashes
/// differ between builds and are left out.
pub fn from_coredump(info: &str) -> Option<Signature> {
    let signal = info
        .lines()
        .find_map(|l| l.trim().strip_prefix("Signal: "))
        .map(|s| {
            // "11 (SEGV) si_code: SI_KERNEL" → "SIGSEGV"
            s.split_once('(')
                .and_then(|(_, rest)| rest.split_once(')'))
                .map(|(name, _)| format!("SIG{name}"))
                .unwrap_or_else(|| s.to_string())
        })?;
    let frames = stack_frames(info);
    // A dump systemd-coredump could not unwind (a truncated core, a jump to
    // a wild address) names no function: then it says nothing the journal's
    // exit line does not, and every such crash would share one signature.
    if frames.iter().all(|f| f.function == "?") {
        return None;
    }
    let ours: Vec<&Frame> = frames.iter().filter(|f| f.module == "posture").collect();
    let chosen: Vec<String> = if ours.is_empty() {
        frames.iter().take(3).map(|f| f.function.clone()).collect()
    } else {
        ours.iter().take(3).map(|f| f.function.clone()).collect()
    };
    let top = chosen.first().cloned().unwrap_or_else(|| "?".into());
    Some(Signature {
        key: format!("{signal} {}", chosen.join(" < ")),
        summary: format!("{signal} in {top}"),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub function: String,
    pub module: String,
}

/// The first thread's frames from coredumpctl's stack trace: lines like
/// `#3  0x000055d1c0e8b3a4 _ZN7posture3bar5clock4tick17h0123456789abcdefE (posture + 0x2a93a4)`.
pub fn stack_frames(info: &str) -> Vec<Frame> {
    let mut frames = Vec::new();
    let mut in_stack = false;
    for line in info.lines() {
        let t = line.trim();
        if t.starts_with("Stack trace of thread") {
            if in_stack {
                break; // only the first (crashing) thread
            }
            in_stack = true;
            continue;
        }
        if !in_stack {
            continue;
        }
        let Some(rest) = t.strip_prefix('#') else {
            if t.is_empty() && !frames.is_empty() {
                break;
            }
            continue;
        };
        let mut words = rest.split_whitespace();
        let _index = words.next();
        let _address = words.next();
        let remainder: Vec<&str> = words.collect();
        let remainder = remainder.join(" ");
        let (function, module) = match remainder.rsplit_once(" (") {
            Some((f, m)) => (f.trim(), m.trim_end_matches(')')),
            None => ("", remainder.trim_start_matches('(').trim_end_matches(')')),
        };
        let module = module.split(" + ").next().unwrap_or("").trim();
        let module = module.rsplit('/').next().unwrap_or(module);
        let function = if function.is_empty() || function == "n/a" {
            "?".to_string()
        } else {
            demangle(function)
        };
        frames.push(Frame {
            function,
            module: module.to_string(),
        });
    }
    frames
}

/// A legacy-mangled Rust symbol (`_ZN…17h<hash>E`) as a path, without the
/// hash; a demangled one loses its `::h<hash>` too. Anything else as it is.
pub fn demangle(symbol: &str) -> String {
    let strip_hash = |parts: &mut Vec<String>| {
        if parts.last().is_some_and(|p| {
            p.len() == 17 && p.starts_with('h') && p[1..].chars().all(|c| c.is_ascii_hexdigit())
        }) {
            parts.pop();
        }
    };
    if let Some(body) = symbol.strip_prefix("_ZN").and_then(|s| s.strip_suffix('E')) {
        let mut parts = Vec::new();
        let mut rest = body;
        while !rest.is_empty() {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            let Ok(len) = digits.parse::<usize>() else {
                return symbol.to_string();
            };
            rest = &rest[digits.len()..];
            if rest.len() < len {
                return symbol.to_string();
            }
            parts.push(unescape(&rest[..len]));
            rest = &rest[len..];
        }
        strip_hash(&mut parts);
        return parts.join("::");
    }
    let mut parts: Vec<String> = symbol.split("::").map(str::to_string).collect();
    strip_hash(&mut parts);
    parts.join("::")
}

/// The legacy mangling's escapes for the characters a path segment needs.
fn unescape(segment: &str) -> String {
    let s = segment
        .strip_prefix("_$")
        .map_or(segment.to_string(), |s| format!("${s}"));
    s.replace("$LT$", "<")
        .replace("$GT$", ">")
        .replace("$u20$", " ")
        .replace("$u27$", "'")
        .replace("$u5b$", "[")
        .replace("$u5d$", "]")
        .replace("$u7b$", "{")
        .replace("$u7d$", "}")
        .replace("$RF$", "&")
        .replace("$BP$", "*")
        .replace("$LP$", "(")
        .replace("$RP$", ")")
        .replace("$C$", ",")
        .replace("..", "::")
}

fn without_numbers(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_number = false;
    for c in s.chars() {
        if c.is_ascii_digit() {
            if !in_number {
                out.push('N');
            }
            in_number = true;
        } else {
            in_number = false;
            out.push(c);
        }
    }
    out
}

// ── The reporter ────────────────────────────────────────────────────────

/// `posture crash-report [--unit NAME] [--leak MB]`.
///
/// `--leak MB`: not a crash but the memcheck about to restart a panel that
/// grew past its limit. The report carries the running panel's census, and
/// two leaks are the same leak when the same widget type grew most.
pub fn run(mut args: impl Iterator<Item = String>) {
    let mut unit = "posture.service".to_string();
    let mut leak: Option<String> = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--unit" => unit = args.next().unwrap_or(unit),
            "--leak" => leak = Some(args.next().unwrap_or_default()),
            other => {
                eprintln!("crash-report: unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    let result = match leak {
        Some(mb) => report_leak(&store::root(), &unit, &mb),
        None => report(&store::root(), &unit),
    };
    match result {
        Ok(what) => println!("crash-report: {what}"),
        Err(e) => {
            eprintln!("crash-report: {e}");
            std::process::exit(1);
        }
    }
}

fn report(root: &Path, unit: &str) -> Result<String, String> {
    let home = super::home();
    let panic = newest_panic();
    let dump = coredump(unit);
    let journal = journal_tail(unit, &home);

    let signature = panic
        .as_ref()
        .and_then(|(_, note)| from_panic(note))
        .or_else(|| dump.as_deref().and_then(from_coredump))
        .or_else(|| from_journal(&journal))
        .ok_or("nothing says why it stopped: no panic note, no core dump, no exit status")?;
    let crash = Crash {
        panic: panic.as_ref().map(|(_, n)| super::redact(n, &home)),
        stack: dump
            .as_deref()
            .map(|d| super::redact(&crashing_stack(d), &home)),
        census: None,
    };
    let result = file(root, Kind::Crash, &signature, &crash, &journal)?;
    // Consumed: the next failure must not report this panic again.
    if let Some((path, _)) = panic {
        let _ = std::fs::rename(&path, path.with_extension("reported"));
    }
    Ok(result)
}

/// The memcheck's report: the running panel's census (asked before the
/// restart), signed by the widget type that grew most since start.
fn report_leak(root: &Path, unit: &str, mb: &str) -> Result<String, String> {
    let census = std::env::current_exe()
        .ok()
        .and_then(|exe| std::process::Command::new(exe).arg("census").output().ok())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let signature = leak_signature(&census, mb);
    let census_top: String = census.lines().take(40).collect::<Vec<_>>().join("\n");
    let crash = Crash {
        census: (!census_top.is_empty()).then_some(census_top),
        ..Crash::default()
    };
    let journal = journal_tail(unit, &super::home());
    file(root, Kind::Leak, &signature, &crash, &journal)
}

/// A leak's signature from `posture census` output: keyed by the type
/// that grew most (docs/LEAKS.md), so each leak gets its own report
/// and a leak that comes back is counted.
pub fn leak_signature(census: &str, mb: &str) -> Signature {
    let grown = census.lines().find(|l| l.starts_with("grown since start:"));
    let top = grown.and_then(posture_base_gtk::census::top_grower);
    Signature {
        key: format!("leak {}", top.unwrap_or("unknown")),
        summary: match (top, grown) {
            (Some(t), Some(_)) => format!("leaked to {mb} MB; {t} grew most"),
            _ => format!("leaked to {mb} MB; no census to name what grew"),
        },
    }
}

/// Save `crash` under its signature; what happened, for the journal.
fn file(
    root: &Path,
    kind: Kind,
    signature: &Signature,
    crash: &Crash,
    journal: &[String],
) -> Result<String, String> {
    let saved = store::save(
        root,
        &Filing {
            kind,
            signature: Some(signature.hash()),
            title: body::crash_title(&signature.summary),
            rev: super::rev().to_string(),
            text: body::crash_text(&signature.key, crash),
            log: journal,
            picture: None,
        },
    )
    .map_err(|e| format!("could not save in {}: {e}", root.display()))?;
    let seen = match saved.entry.seen {
        1 => "saved".to_string(),
        n => format!("seen {n} times"),
    };
    Ok(format!(
        "{seen}: {} ({})",
        saved.dir.display(),
        signature.key
    ))
}

/// The newest panic note written in the last ten minutes and not reported.
fn newest_panic() -> Option<(PathBuf, String)> {
    let now = SystemTime::now();
    panics::files(&panics::dir())
        .into_iter()
        .filter(|(_, t)| now.duration_since(*t).is_ok_and(|age| age < RECENT))
        .max_by_key(|(_, t)| *t)
        .and_then(|(p, _)| Some((p.clone(), std::fs::read_to_string(&p).ok()?)))
}

/// `coredumpctl info` for the newest dump of `unit`'s process in the last
/// ten minutes. By unit, not by name: the wrapped binary's comm is
/// `.posture-wrappe`, and a harness build's is `posture`. systemd-coredump
/// writes the entry a moment after the unit fails, so this waits up to 30 s.
fn coredump(unit: &str) -> Option<String> {
    let matching = format!("COREDUMP_USER_UNIT={unit}");
    for _ in 0..15 {
        let out = std::process::Command::new("coredumpctl")
            .args(["info", "--no-pager", "--since=-10min", "-1", &matching])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        if out.status.success() && text.contains("Stack trace of thread") {
            return Some(text);
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    None
}

/// The crashing thread's block of a coredumpctl report.
fn crashing_stack(info: &str) -> String {
    let mut out = Vec::new();
    let mut in_stack = false;
    for line in info.lines() {
        let t = line.trim();
        if t.starts_with("Stack trace of thread") {
            if in_stack {
                break;
            }
            in_stack = true;
        }
        if in_stack {
            if t.is_empty() {
                break;
            }
            out.push(t.to_string());
        }
    }
    // The signal line helps a reader who skipped the title.
    if let Some(sig) = info.lines().find(|l| l.trim().starts_with("Signal: ")) {
        out.insert(0, sig.trim().to_string());
    }
    out.join("\n")
}

/// The unit's last journal lines, the home directory as `~`.
fn journal_tail(unit: &str, home: &str) -> Vec<String> {
    std::process::Command::new("journalctl")
        .args([
            "--user",
            "--unit",
            unit,
            "--lines",
            &super::LOG_LINES.to_string(),
            "--no-pager",
            "--output",
            "short-iso",
        ])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| super::redact(l, home))
                .collect()
        })
        .unwrap_or_default()
}

/// The last resort: systemd's own line about how the process ended, e.g.
/// `Main process exited, code=killed, status=6/ABRT`.
pub fn from_journal(lines: &[String]) -> Option<Signature> {
    let line = lines
        .iter()
        .rev()
        .find(|l| l.contains("Main process exited"))?;
    let status = line.split("status=").nth(1)?.trim().trim_end_matches('.');
    Some(Signature {
        key: format!("exit {status}"),
        summary: format!("exited with status {status}"),
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_leak_is_signed_by_what_grew_most() {
        let census = "grown since start: +9120 (5800 -> 14920): GtkEntry +1530, GtkLabel +6120\n14920 live widgets\n";
        let s = leak_signature(census, "1530");
        assert_eq!(s.key, "leak GtkEntry");
        assert_eq!(s.summary, "leaked to 1530 MB; GtkEntry grew most");
        let none = leak_signature("", "1600");
        assert_eq!(none.key, "leak unknown");
    }

    use super::*;

    const DUMP: &str = "           PID: 4242 (posture)
        Signal: 11 (SEGV)
     Timestamp: Sat 2026-09-27 10:00:00 CEST
  Command Line: /nix/store/abc-posture/bin/posture
       Message: Process 4242 (posture) of user 1000 dumped core.

                Stack trace of thread 4242:
                #0  0x00007f1c2a28e9cc __pthread_kill_implementation (libc.so.6 + 0x8e9cc)
                #1  0x00007f1c2a3a0000 n/a (libgtk-4.so.1 + 0x3a0000)
                #2  0x000055d1c0e8b3a4 _ZN7posture3bar5clock4tick17h0123456789abcdefE (posture + 0x2a93a4)
                #3  0x000055d1c0e8b400 _ZN7posture3bar3run28_$u7b$$u7b$closure$u7d$$u7d$17hfedcba9876543210E (posture + 0x2a9400)
                #4  0x000055d1c0e8b500 posture::app::run::h00112233aabbccdd (posture + 0x2a9500)
                #5  0x000055d1c0e8b600 main (posture + 0x2a9600)

                Stack trace of thread 4243:
                #0  0x00007f1c2a28e9cc poll (libc.so.6 + 0x8e9cc)
";

    #[test]
    fn a_dump_signs_with_the_signal_and_our_top_frames() {
        let sig = from_coredump(DUMP).unwrap();
        assert_eq!(
            sig.key,
            "SIGSEGV posture::bar::clock::tick < posture::bar::run::{{closure}} < posture::app::run"
        );
        assert_eq!(sig.summary, "SIGSEGV in posture::bar::clock::tick");
    }

    #[test]
    fn the_same_crash_from_another_build_signs_the_same() {
        let moved = DUMP
            .replace("0x000055d1c0e8b3a4", "0x000055aaaaaaaaaa")
            .replace("17h0123456789abcdefE", "17h9999999999999999E")
            .replace("PID: 4242", "PID: 7");
        assert_eq!(
            from_coredump(DUMP).unwrap().hash(),
            from_coredump(&moved).unwrap().hash()
        );
    }

    #[test]
    fn a_dump_with_no_function_names_signs_nothing() {
        let wild = "        Signal: 11 (SEGV) si_code: SI_KERNEL
       Message: Process 1276808 (.posture-wrappe) of user 1000 dumped core.

                Module /nix/store/x-posture-0.1.0/bin/.posture-wrapped without build-id.
                Stack trace of thread 1276808:
                #0  0x00007eed0847a214 n/a (n/a + 0x0)
                ELF object binary architecture: AMD x86-64
";
        assert_eq!(from_coredump(wild), None);
        let abrt = DUMP.replace("Signal: 11 (SEGV)", "Signal: 6 (ABRT) si_code: SI_TKILL");
        assert!(from_coredump(&abrt).unwrap().key.starts_with("SIGABRT "));
    }

    #[test]
    fn only_the_crashing_threads_frames_are_read() {
        let frames = stack_frames(DUMP);
        assert_eq!(frames.len(), 6);
        assert_eq!(frames[1].function, "?");
        assert_eq!(frames[1].module, "libgtk-4.so.1");
        assert_eq!(frames[5].function, "main");
        assert!(crashing_stack(DUMP).starts_with("Signal: 11 (SEGV)\nStack trace of thread 4242:"));
        assert!(!crashing_stack(DUMP).contains("4243"));
    }

    #[test]
    fn a_panic_signs_with_file_line_and_a_numberless_message() {
        let note = "message: index out of bounds: the len is 3 but the index is 7\nlocation: crates/bar/src/clock.rs:88:17\nthread: main\n";
        let sig = from_panic(note).unwrap();
        assert_eq!(
            sig.key,
            "panic crates/bar/src/clock.rs:88 index out of bounds: the len is N but the index is N"
        );
        let other = note.replace("is 7", "is 12").replace(":17", ":21");
        assert_eq!(from_panic(&other).unwrap().hash(), sig.hash());
        let elsewhere = note.replace(":88:", ":89:");
        assert_ne!(from_panic(&elsewhere).unwrap().hash(), sig.hash());
        assert!(from_panic("no fields here").is_none());
    }

    #[test]
    fn the_hooks_note_reads_back_as_its_signature() {
        let note = panics::note(
            "called `Option::unwrap()` on a `None` value",
            "crates/jump/src/jump/pin.rs:212:40",
            "main",
            "posture",
            "   0: std::backtrace::Backtrace::force_capture\n",
        );
        let sig = from_panic(&note).unwrap();
        assert_eq!(
            sig.key,
            "panic crates/jump/src/jump/pin.rs:212 called `Option::unwrap()` on a `None` value"
        );
        assert!(note.contains(&format!("rev: {}", crate::quality::rev())));
    }

    #[test]
    fn systemds_exit_line_is_the_last_resort() {
        let lines = vec![
            "x posture[1]: something".to_string(),
            "x systemd[1]: posture.service: Main process exited, code=dumped, status=6/ABRT"
                .to_string(),
        ];
        assert_eq!(from_journal(&lines).unwrap().key, "exit 6/ABRT");
        assert!(from_journal(&lines[..1]).is_none());
    }

    #[test]
    fn demangling_drops_the_hash_and_keeps_the_path() {
        assert_eq!(
            demangle("_ZN4core9panicking5panic17h0123456789abcdefE"),
            "core::panicking::panic"
        );
        assert_eq!(
            demangle("posture::x::y::h0123456789abcdef"),
            "posture::x::y"
        );
        assert_eq!(demangle("g_main_loop_run"), "g_main_loop_run");
        assert_eq!(demangle("_ZN3bad99E"), "_ZN3bad99E");
    }

    /// The whole of `posture crash-report`, twice, in a process with an
    /// empty PATH and no network: a folder, and a count.
    #[test]
    fn a_crash_is_saved_with_no_network_and_no_programs() {
        let name = "a_crash_is_saved_with_no_network_and_no_programs";
        if !super::super::store::tests::offline(name) {
            return;
        }
        let root = store::root();
        for seen in 1..=2 {
            let note = panics::note(
                "index is 7",
                "crates/bar/src/clock.rs:88:17",
                "main",
                "",
                "",
            );
            std::fs::create_dir_all(panics::dir()).unwrap();
            std::fs::write(panics::dir().join(format!("{seen}.txt")), note).unwrap();
            report(&root, "posture-no-such.service").unwrap();
            let all = store::list(&root);
            assert_eq!(all.len(), 1);
            assert_eq!((all[0].entry.kind, all[0].entry.seen), (Kind::Crash, seen));
            assert!(newest_panic().is_none(), "the note is used up");
        }
        let leak = leak_signature("", "1530");
        file(&root, Kind::Leak, &leak, &Crash::default(), &[]).unwrap();
        assert_eq!(store::list(&root).len(), 2);
    }
}
