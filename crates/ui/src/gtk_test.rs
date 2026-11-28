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
            let ok = gtk4::init().is_ok();
            let _ = ready.send(ok);
            if ok {
                for job in inbox {
                    job();
                }
            }
        });
        up.recv()
            .unwrap_or(false)
            .then(|| Mutex::new(jobs))
    }) else {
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
