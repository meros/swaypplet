use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// Spawn `work` on a background thread. When it finishes, call `on_done` on
/// the GTK main thread.
///
/// `on_done` may capture `!Send` GTK objects — it runs only on the main thread.
///
/// The result wakes the main loop as it lands, through an async channel the
/// main context awaits. It used to be polled every 30 ms,
/// which made every job up to 30 ms late on top of its own time: the
/// screenshot selector waited two polls (60 ms) for a 34 ms capture.
pub fn spawn_work<T, W, D>(work: W, on_done: D)
where
    T: Send + 'static,
    W: FnOnce() -> T + Send + 'static,
    D: FnOnce(T) + 'static,
{
    let (tx, rx) = async_channel::bounded::<T>(1);

    std::thread::spawn(move || {
        let result = work();
        let _ = tx.send_blocking(result);
    });

    glib::spawn_future_local(async move {
        // A job that panicked dropped its sender: nothing to answer.
        if let Ok(value) = rx.recv().await {
            on_done(value);
        }
    });
}

/// Spawn a dedicated named thread running `body`: a service's worker, which
/// lives for the process. A failed spawn is logged; `body` is then dropped,
/// so any channels it captured disconnect and their receivers see the
/// worker as gone.
pub fn spawn_thread(name: &str, body: impl FnOnce() + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(body);
    if let Err(e) = spawned {
        log::warn!("{name}: failed to spawn thread: {e}");
    }
}

/// Run `fut` on the process's one tokio runtime: a service's worker (a bus
/// client, a signal follower), which usually lives for the process.
///
/// Each of these used to be a thread of its own with a runtime of its own,
/// a dozen of them in the panel, each with its stack, its malloc arena and
/// its own wakeups. They spend their lives parked on a socket, so they share
/// one current-thread runtime on one thread, named `tokio`, started by the
/// first call. `name` stays with the task: the log says it when the task
/// ends, and a panic inside it is reported as `tokio/<name>`
/// ([`task_name`]).
///
/// The contract that comes with sharing: the future must not block. A
/// blocking read, a `std::thread::sleep` or a subprocess waited on stalls
/// every other service; that work goes to [`spawn_thread`] or
/// [`spawn_work`] instead. A panic ends only its own task, which drops the
/// future and with it its channels, so the receivers see the worker as
/// gone, as they did when the thread died. A runtime that cannot be built
/// is logged and drops the future, as a failed spawn does.
pub fn spawn_tokio(name: &str, fut: impl std::future::Future<Output = ()> + Send + 'static) {
    let Some(runtime) = runtime() else {
        log::error!("{name}: no tokio runtime to run on");
        return;
    };
    let name = name.to_string();
    runtime.spawn(TASK_NAME.scope(name.clone(), async move {
        fut.await;
        log::debug!("{name}: task ended");
    }));
}

tokio::task_local! {
    static TASK_NAME: String;
}

/// The name of the [`spawn_tokio`] task running on this thread right
/// now, if any: what a panic hook reports in place of the shared thread's
/// own name.
pub fn task_name() -> Option<String> {
    TASK_NAME.try_with(Clone::clone).ok()
}

/// The shared runtime, started on its own thread on first use.
fn runtime() -> Option<&'static tokio::runtime::Handle> {
    static RUNTIME: std::sync::OnceLock<Option<tokio::runtime::Handle>> =
        std::sync::OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| log::error!("tokio: failed to build the runtime: {e}"))
                .ok()?;
            let handle = runtime.handle().clone();
            let spawned = std::thread::Builder::new()
                .name("tokio".into())
                .spawn(move || runtime.block_on(std::future::pending::<()>()));
            match spawned {
                Ok(_) => Some(handle),
                Err(e) => {
                    log::error!("tokio: failed to spawn the runtime's thread: {e}");
                    None
                }
            }
        })
        .as_ref()
}

/// Remove a glib source, tolerating one that has already ended itself.
///
/// `glib::SourceId::remove` unwraps the `g_source_remove` result, so removing a
/// source that already returned `ControlFlow::Break` panics. Such removals run
/// inside a glib trampoline, where a panic cannot unwind: glib turns it into
/// "panic in a function that cannot unwind" and the process aborts. A source
/// that ended on its own is a normal race, so look it up first and destroy it
/// only if it is still attached.
pub fn remove_source(id: glib::SourceId) {
    if let Some(source) = glib::MainContext::default().find_source_by_id(&id) {
        source.destroy();
    }
}

/// The one pending timeout of something that may be re-armed or called off
/// before it fires: a debounce, a dwell, a hide-after. Arming replaces what
/// was pending, cancelling forgets it, and dropping the slot cancels it, so
/// no callback outlives the thing it was armed for.
///
/// A source that ended clears the slot before its callback returns, so the
/// callback may arm the slot again, and a later cancel never chases a
/// source that is gone.
#[derive(Default)]
pub struct Timeout(Rc<Cell<Option<glib::SourceId>>>);

impl Timeout {
    pub fn new() -> Self {
        Self::default()
    }

    /// Run `f` once after `after`, in place of whatever was pending.
    pub fn arm(&self, after: Duration, f: impl FnOnce() + 'static) {
        self.cancel();
        let slot = Rc::downgrade(&self.0);
        let id = glib::timeout_add_local_once(after, move || {
            if let Some(slot) = slot.upgrade() {
                slot.take();
            }
            f();
        });
        self.0.set(Some(id));
    }

    /// Run `f` every `interval` until it breaks or the slot is cancelled,
    /// in place of whatever was pending.
    pub fn every(&self, interval: Duration, f: impl FnMut() -> glib::ControlFlow + 'static) {
        self.repeat(f, |g| glib::timeout_add_local(interval, g));
    }

    /// [`every`](Self::every) at second granularity, which glib batches
    /// with other such timers into fewer wakeups.
    pub fn every_seconds(&self, secs: u32, f: impl FnMut() -> glib::ControlFlow + 'static) {
        self.repeat(f, |g| glib::timeout_add_seconds_local(secs, g));
    }

    fn repeat<F: FnMut() -> glib::ControlFlow + 'static>(
        &self,
        mut f: F,
        add: impl FnOnce(Box<dyn FnMut() -> glib::ControlFlow>) -> glib::SourceId,
    ) {
        self.cancel();
        let slot = Rc::downgrade(&self.0);
        let ours = Rc::new(Cell::new(0));
        let id = add(Box::new({
            let ours = ours.clone();
            move || {
                let flow = f();
                if flow.is_break()
                    && let Some(slot) = slot.upgrade()
                {
                    // Only our own entry: `f` may have armed the slot anew.
                    let held = slot.take();
                    if held.as_ref().map(glib::SourceId::as_raw) != Some(ours.get()) {
                        slot.set(held);
                    }
                }
                flow
            }
        }));
        ours.set(id.as_raw());
        self.0.set(Some(id));
    }

    /// Call off what is pending, if anything.
    pub fn cancel(&self) {
        if let Some(id) = self.0.take() {
            remove_source(id);
        }
    }

    /// Whether something is pending.
    pub fn is_armed(&self) -> bool {
        let id = self.0.take();
        let armed = id.is_some();
        self.0.set(id);
        armed
    }
}

impl Drop for Timeout {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_share_one_thread_and_know_their_names() {
        let (tx, rx) = std::sync::mpsc::channel();
        for name in ["one", "two"] {
            let tx = tx.clone();
            spawn_tokio(name, async move {
                // Both wait at once: on one thread, that is only possible
                // when they do not block it.
                tokio::time::sleep(Duration::from_millis(20)).await;
                let thread = std::thread::current().name().map(str::to_string);
                let _ = tx.send((task_name(), thread));
            });
        }
        let mut got: Vec<_> = (0..2)
            .map(|_| rx.recv_timeout(Duration::from_secs(2)).expect("both ran"))
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                (Some("one".into()), Some("tokio".into())),
                (Some("two".into()), Some("tokio".into())),
            ]
        );
        assert_eq!(task_name(), None);
    }

    #[test]
    fn a_panicking_task_leaves_the_others_running() {
        spawn_tokio("doomed", async { panic!("on purpose") });
        let (tx, rx) = std::sync::mpsc::channel();
        spawn_tokio("survivor", async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(2))
            .expect("the runtime lives on");
    }

    /// Turn the default context until `done` or two seconds pass.
    fn run_until(done: impl Fn() -> bool) {
        let ctx = glib::MainContext::default();
        let start = std::time::Instant::now();
        while !done() && start.elapsed() < Duration::from_secs(2) {
            ctx.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn run_for(span: Duration) {
        let start = std::time::Instant::now();
        run_until(|| start.elapsed() >= span);
    }

    // One test, because the slots share the default main context, which one
    // thread at a time may own.
    #[test]
    fn a_timeout_fires_once_and_can_be_replaced_cancelled_or_dropped() {
        let ctx = glib::MainContext::default();
        let _owner = ctx.acquire().expect("the default context is free");
        let hits = Rc::new(Cell::new(0));

        // Fires once, and the slot is empty after.
        let t = Timeout::new();
        let h = hits.clone();
        t.arm(Duration::from_millis(5), move || h.set(h.get() + 1));
        assert!(t.is_armed());
        run_until(|| hits.get() == 1);
        assert_eq!(hits.get(), 1);
        assert!(!t.is_armed());

        // A second arm replaces the first: only the last one runs.
        let h = hits.clone();
        t.arm(Duration::from_millis(5), move || h.set(h.get() + 100));
        let h = hits.clone();
        t.arm(Duration::from_millis(5), move || h.set(h.get() + 10));
        run_until(|| hits.get() > 1);
        run_for(Duration::from_millis(30));
        assert_eq!(hits.get(), 11);

        // Cancelled, and dropped while armed: neither runs.
        let h = hits.clone();
        t.arm(Duration::from_millis(5), move || h.set(h.get() + 1000));
        t.cancel();
        let dropped = Timeout::new();
        let h = hits.clone();
        dropped.arm(Duration::from_millis(5), move || h.set(h.get() + 1000));
        drop(dropped);

        // Repeats until it breaks, then the slot is empty.
        let ticks = Rc::new(Cell::new(0));
        let n = ticks.clone();
        t.every(Duration::from_millis(2), move || {
            n.set(n.get() + 1);
            if n.get() == 3 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        run_until(|| !t.is_armed());
        run_for(Duration::from_millis(30));
        assert_eq!(ticks.get(), 3);
        assert_eq!(hits.get(), 11);
    }
}
