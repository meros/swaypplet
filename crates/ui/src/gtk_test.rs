//! One thread for every test that builds widgets.
//!
//! GTK belongs to the thread that initialised it, and libtest runs each test
//! on a thread of its own: a second test calling `gtk4::init()` from another
//! thread took the whole test binary down with SIGSEGV. So the widget tests
//! hand their body to [`run`], which runs it on the one thread GTK knows.

use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};

type Job = Box<dyn FnOnce() + Send>;

/// Run `body` on the shared GTK thread and return once it has, passing a
/// panic (a failed assertion) back to the calling test. Without a display
/// the body is skipped, and `what` says which check did not run.
pub fn run(what: &str, body: impl FnOnce() + Send + 'static) {
    static GTK: OnceLock<Option<Mutex<mpsc::Sender<Job>>>> = OnceLock::new();
    let Some(gtk) = GTK.get_or_init(|| {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (ready, up) = mpsc::channel();
        std::thread::spawn(move || {
            // Cairo, as `nix flake check` has it: the tests assert on widgets
            // and geometry, and drawing on the GPU would take locks in its
            // driver that the desktop's own frames then wait for.
            if std::env::var_os("GSK_RENDERER").is_none() {
                // SAFETY: Rust's own readers take std's lock, and a C reader on
                // another test's thread is safe beside glibc's `setenv`, which
                // frees no old environment.
                unsafe { std::env::set_var("GSK_RENDERER", "cairo") };
            }
            // GTK's init sets the process locale from the environment, which
            // would turn every locale-sensitive test in the same binary
            // Swedish on this machine ("sön 2 aug" for "Sun 2 Aug").
            gtk4::disable_setlocale();
            let ok = gtk4::init().is_ok();
            let _ = ready.send(ok);
            if ok {
                for job in inbox {
                    job();
                }
            }
        });
        up.recv().unwrap_or(false).then(|| Mutex::new(jobs))
    }) else {
        // A run that is meant to exercise widgets (a headless sway around
        // `cargo test`) says so, and a missing display is then a failure:
        // skipped, every widget test passes without running, which is how a
        // red test stayed green in `nix flake check`.
        if std::env::var_os("POSTURE_REQUIRE_DISPLAY").is_some() {
            panic!("no display, and POSTURE_REQUIRE_DISPLAY is set: {what} cannot run");
        }
        eprintln!("no display: {what} not exercised");
        return;
    };
    let (done, result) = mpsc::channel();
    let job: Job = Box::new(move || {
        let _ = done.send(std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)));
    });
    gtk.lock()
        .unwrap_or_else(|e| e.into_inner())
        .send(job)
        .expect("the GTK test thread is gone");
    if let Err(panic) = result.recv().expect("the GTK test thread is gone") {
        std::panic::resume_unwind(panic);
    }
}

/// Run the main loop for `ms`: work a widget started off the thread
/// (`spawn_work`) holds what it will update until its completion has run
/// here, which a test that never iterates would report as a leak.
pub fn settle(ms: u64) {
    let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    let ctx = gtk4::glib::MainContext::default();
    while std::time::Instant::now() < until {
        while ctx.iteration(false) {}
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// How long [`wait_until`] waits: far past any delay a loaded machine adds,
/// and only ever spent by a test that is about to fail.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(30);

/// Run the main loop until `cond` holds, and panic with `what` if it does
/// not within [`PATIENCE`]. For everything a test expects to happen: a
/// fixed [`settle`] before an assertion is a guess at how fast the machine
/// is, and fails on a busy one. `settle` stays for what must *not* happen.
#[track_caller]
pub fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let until = std::time::Instant::now() + PATIENCE;
    while !cond() {
        assert!(
            std::time::Instant::now() < until,
            "{what}: not within {PATIENCE:?}"
        );
        settle(5);
    }
}

/// Drop `root` and assert that it, and every widget under it, is freed:
/// the check every widget built again and again (a row a list rebuilds, a
/// card, a page) owes. Run inside [`run`]. Hand over the only handle: a
/// clone kept by the test would keep the tree alive by itself.
///
/// A survivor is almost always a handler holding its own widget or one up
/// its tree (`b.connect_clicked(move |_| b.…)`, or a closure stored on a
/// child holding the row); hold those weakly (`downgrade`) or reach the
/// widget through the handler's own arguments.
pub fn assert_freed(what: &str, root: impl gtk4::prelude::IsA<gtk4::Widget>) {
    let watched = watch(&root);
    drop(root);
    watched.assert_gone(what);
}

/// Every widget in `root`'s tree as it is now, held weakly: for a list that
/// rebuilds, watch it before the update and check after that the rows it
/// let go of went too (`assert_gone`), not only the ones still on screen.
pub fn watch(root: &impl gtk4::prelude::IsA<gtk4::Widget>) -> Watched {
    use gtk4::prelude::*;
    fn collect(w: &gtk4::Widget, out: &mut Vec<(String, gtk4::glib::WeakRef<gtk4::Widget>)>) {
        out.push((w.type_().name().to_string(), w.downgrade()));
        let mut child = w.first_child();
        while let Some(c) = child {
            collect(&c, out);
            child = c.next_sibling();
        }
    }
    let mut all = Vec::new();
    collect(root.upcast_ref(), &mut all);
    Watched(all)
}

/// [`watch`] over what `parent` holds now, not `parent` itself: for a
/// container a pane keeps and fills again (`clear_children`, then new
/// rows), whose old rows must go while it stays.
pub fn watch_children(parent: &impl gtk4::prelude::IsA<gtk4::Widget>) -> Watched {
    use gtk4::prelude::*;
    let mut all = Vec::new();
    let mut child = parent.first_child();
    while let Some(c) = child {
        all.extend(watch(&c).0);
        child = c.next_sibling();
    }
    Watched(all)
}

/// A widget as a survivor list names it: its type, its CSS classes, and
/// its text if it shows any, which is usually enough to find the builder.
fn describe(w: &gtk4::Widget) -> String {
    use gtk4::prelude::*;
    let classes = w.css_classes().join(".");
    let text = w
        .downcast_ref::<gtk4::Label>()
        .map(|l| l.label().to_string())
        .or_else(|| {
            w.downcast_ref::<gtk4::Button>()
                .and_then(|b| b.label().map(|s| s.to_string()))
        })
        .or_else(|| {
            // The first label under it.
            let mut child = w.first_child();
            while let Some(c) = child {
                if let Some(l) = c.downcast_ref::<gtk4::Label>() {
                    return Some(l.label().to_string());
                }
                child = c.next_sibling();
            }
            None
        })
        .map(|t| format!(" {:?}", t.chars().take(40).collect::<String>()))
        .unwrap_or_default();
    format!(
        "{}{}{text}",
        w.type_().name(),
        if classes.is_empty() {
            String::new()
        } else {
            format!(".{classes}")
        }
    )
}

/// Widgets held weakly by [`watch`].
pub struct Watched(Vec<(String, gtk4::glib::WeakRef<gtk4::Widget>)>);

impl Watched {
    /// How many widgets are watched: a check over none proves nothing.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The survivors whose parent did not survive (or that have none):
    /// the top of each tree something still holds, at most twenty.
    pub fn tops(&self) -> Vec<String> {
        use gtk4::prelude::*;
        let alive: Vec<gtk4::Widget> = self.0.iter().filter_map(|(_, w)| w.upgrade()).collect();
        alive
            .iter()
            .filter(|w| w.parent().is_none_or(|p| !alive.contains(&p)))
            .take(20)
            .map(|w| {
                let mut path = vec![describe(w)];
                if let Some(p) = w.parent() {
                    path.push(format!("under {}", describe(&p)));
                }
                format!("  {}", path.join(" "))
            })
            .collect()
    }

    /// [`Self::assert_gone`], once the main loop has run until they went
    /// or `ms` passed: for a tree whose widgets started work off the
    /// thread (`spawn_work`), whose completions hold them until they run,
    /// later on a loaded machine.
    pub fn assert_gone_within(&self, what: &str, ms: u64) {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < until && self.0.iter().any(|(_, w)| w.upgrade().is_some())
        {
            settle(20);
        }
        self.assert_gone(what);
    }

    /// Assert none of the watched widgets is still alive, naming the types
    /// of the ones that are.
    pub fn assert_gone(&self, what: &str) {
        let mut survivors: std::collections::BTreeMap<&str, usize> = Default::default();
        for (t, w) in &self.0 {
            if w.upgrade().is_some() {
                *survivors.entry(t.as_str()).or_default() += 1;
            }
        }
        assert!(
            survivors.is_empty(),
            "{what}: {} of {} widgets outlived their last handle: {survivors:?}\n\
             what holds them is in the handlers of one of these (each the top of a \
             surviving tree):\n{}",
            survivors.values().sum::<usize>(),
            self.0.len(),
            self.tops().join("\n")
        );
    }
}
