//! How many widgets of each type are alive: the leak gauge.
//!
//! A GTK leak in this codebase is almost always a widget a handler keeps
//! alive (a closure that holds its own widget, or one up the tree): heaptrack
//! sees it only as a pile of `g_malloc0`, and RSS sees it hours later. A
//! count per type sees it at once and names it (`GtkEntry +769`).
//!
//! GObject's own per-type counts (`GOBJECT_DEBUG=instance-count`) exist only
//! in a GLib built with its debug option, which nixpkgs' is not, and
//! `notify` takes no emission hooks. So the census wraps GtkWidget's
//! `constructed`: every widget built after [`install`] is counted under its
//! type and carries a mark whose destroy notify takes it off the count
//! when it is finalized. Classes that already exist are patched where they
//! still hold GTK's own `constructed`; classes made later copy the wrapper
//! from their parent, and a class with its own chains up to it.
//!
//! Three things read it: `swaypplet census` (the running panel prints it),
//! the panel's own hourly check ([`Watch`]), and `dev/leak-soak.sh`, which
//! repeats every surface and list in a headless session and fails on any
//! type that grows with the repetitions.

use glib::ffi::{GType, gpointer};
use glib::gobject_ffi;
use glib::prelude::*;
use glib::translate::{FromGlib, IntoGlib};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};

thread_local! {
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
    static LIVE: RefCell<HashMap<GType, u32>> = RefCell::new(HashMap::new());
}

/// The mark on a widget already counted, so a re-parent counts it once.
fn mark() -> glib::ffi::GQuark {
    static MARK: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MARK.get_or_init(|| glib::Quark::from_str("swaypplet-census").into_glib())
}

type Constructed = unsafe extern "C" fn(*mut gobject_ffi::GObject);

/// GTK's own `GtkWidget::constructed`, which the wrapper calls first.
static ORIGINAL: std::sync::OnceLock<Constructed> = std::sync::OnceLock::new();

/// Start counting, on the GTK thread, before the widgets worth counting are
/// built (the panel's `startup`). Widgets built before this are not counted,
/// which only moves the baseline. Calling it again does nothing.
pub fn install() {
    if INSTALLED.replace(true) {
        return;
    }
    let widget = gtk4::Widget::static_type().into_glib();
    // SAFETY: class structs of registered, initialised types, written on the
    // GTK thread before anything constructs a widget concurrently (GTK is
    // single-threaded); the wrapper matches GObjectClass::constructed.
    unsafe {
        let class = gobject_ffi::g_type_class_ref(widget) as *mut gobject_ffi::GObjectClass;
        let Some(original) = (*class).constructed else {
            return;
        };
        let _ = ORIGINAL.set(original);
        patch(widget, original);
        // The class reference is kept: GtkWidget's class lives as long as
        // the process does anyway.
    }
}

/// Point `t`'s `constructed`, and every initialised subclass's that still
/// holds `original`, at the wrapper.
unsafe fn patch(t: GType, original: Constructed) {
    // SAFETY: see `install`.
    unsafe {
        let class = gobject_ffi::g_type_class_peek(t) as *mut gobject_ffi::GObjectClass;
        if !class.is_null() && (*class).constructed.map(|f| f as usize) == Some(original as usize) {
            (*class).constructed = Some(counted);
        }
        let mut len = 0u32;
        let children = gobject_ffi::g_type_children(t, &mut len);
        if !children.is_null() {
            for i in 0..len as usize {
                patch(*children.add(i), original);
            }
            glib::ffi::g_free(children.cast());
        }
    }
}

unsafe extern "C" fn counted(obj: *mut gobject_ffi::GObject) {
    // SAFETY: GObject calls this with the instance being constructed, which
    // GTK's own `constructed` expects next.
    unsafe {
        if let Some(original) = ORIGINAL.get() {
            original(obj);
        }
        if obj.is_null() || !gobject_ffi::g_object_get_qdata(obj, mark()).is_null() {
            return;
        }
        let t = (*(*obj).g_type_instance.g_class).g_type;
        LIVE.with(|l| *l.borrow_mut().entry(t).or_insert(0) += 1);
        // Uncounted when the mark is freed, which is at finalize. Not a
        // weak ref: GObject notifies those at *dispose*, and a surface torn
        // down on close (`swaypplet_ui::teardown`) disposes its tree first,
        // so a widget something still held would have left the count while
        // its memory stayed.
        gobject_ffi::g_object_set_qdata_full(obj, mark(), t as gpointer, Some(on_finalize));
    }
}

unsafe extern "C" fn on_finalize(data: gpointer) {
    let t = data as GType;
    LIVE.with(|l| {
        if let Some(n) = l.borrow_mut().get_mut(&t) {
            *n = n.saturating_sub(1);
        }
    });
}

/// Whether this thread is counting.
pub fn counting() -> bool {
    INSTALLED.get()
}

/// Live widgets of every type with at least one, by type name.
pub fn snapshot() -> BTreeMap<String, u32> {
    LIVE.with(|l| {
        l.borrow()
            .iter()
            .filter(|(_, n)| **n > 0)
            // SAFETY: every key is a GType read off a live instance.
            .map(|(t, n)| (unsafe { glib::Type::from_glib(*t) }.name().to_string(), *n))
            .collect()
    })
}

/// All the live widgets the census has seen.
pub fn widgets(counts: &BTreeMap<String, u32>) -> u64 {
    counts.values().map(|&n| u64::from(n)).sum()
}

/// The types that grew from `before` to `after`, most first.
pub fn growth(before: &BTreeMap<String, u32>, after: &BTreeMap<String, u32>) -> Vec<(String, i64)> {
    let mut grew: Vec<(String, i64)> = after
        .iter()
        .map(|(t, &n)| {
            let was = before.get(t).copied().unwrap_or(0);
            (t.clone(), i64::from(n) - i64::from(was))
        })
        .filter(|(_, d)| *d > 0)
        .collect();
    grew.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    grew
}

/// The census as `swaypplet census` prints it: one `count type` per line,
/// most first.
pub fn render(counts: &BTreeMap<String, u32>) -> String {
    let mut rows: Vec<(&String, &u32)> = counts.iter().collect();
    rows.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let mut s = String::new();
    for (t, n) in rows {
        s.push_str(&format!("{n} {t}\n"));
    }
    s
}

thread_local! {
    /// The settled census the panel's `Watch` took, for `since_start`.
    static BASELINE: std::cell::RefCell<Option<BTreeMap<String, u32>>> =
        const { std::cell::RefCell::new(None) };
}

/// Growth since the panel's settled census, as one line:
/// `grown since start: +N (was -> is): T +d, …` (the top eight), or `None`
/// before the baseline is taken. `swaypplet census` prints it first, and the
/// memcheck's leak report reads the type that grew most from it.
pub fn since_start() -> Option<String> {
    let base = BASELINE.with(|b| b.borrow().clone())?;
    let now = snapshot();
    Some(growth_line(&base, &now))
}

fn growth_line(base: &BTreeMap<String, u32>, now: &BTreeMap<String, u32>) -> String {
    let (was, is) = (widgets(base), widgets(now));
    let top: Vec<String> = growth(base, now)
        .into_iter()
        .take(8)
        .map(|(t, d)| format!("{t} +{d}"))
        .collect();
    format!(
        "grown since start: {:+} ({was} -> {is}): {}",
        is as i64 - was as i64,
        top.join(", ")
    )
}

/// The type that grew most, from a `growth_line`: what makes two leak
/// reports the same leak.
pub fn top_grower(line: &str) -> Option<&str> {
    let (_, list) = line.split_once("): ")?;
    let first = list.split(", ").next()?;
    let (t, _) = first.rsplit_once(" +")?;
    (!t.is_empty()).then_some(t)
}

/// The panel's own check: the census once settled, then every period after.
/// A widget count that has grown by more than `limit` since the baseline is
/// a leak, and is logged at error level with the types that grew, so the
/// journal names the culprit long before memory does.
pub struct Watch {
    baseline: Option<BTreeMap<String, u32>>,
    limit: u64,
    warned_at: u64,
}

impl Watch {
    pub fn new(limit: u64) -> Self {
        Watch {
            baseline: None,
            limit,
            warned_at: 0,
        }
    }

    /// Take a census and judge it; returns the line it logged, if any.
    pub fn tick(&mut self) -> Option<String> {
        if !counting() {
            return None;
        }
        let line = self.judge(snapshot());
        if let Some(line) = &line {
            log::error!("{line}");
        }
        line
    }

    fn judge(&mut self, now: BTreeMap<String, u32>) -> Option<String> {
        let Some(base) = &self.baseline else {
            BASELINE.with(|b| *b.borrow_mut() = Some(now.clone()));
            self.baseline = Some(now);
            return None;
        };
        let (was, is) = (widgets(base), widgets(&now));
        let grown = is.saturating_sub(was);
        // Once per further `limit`, so a slow leak says so again as it
        // grows, and a quiet panel never repeats itself.
        if grown < self.limit || grown < self.warned_at + self.limit {
            return None;
        }
        self.warned_at = grown;
        let top: Vec<String> = growth(base, &now)
            .into_iter()
            .take(8)
            .map(|(t, d)| format!("{t} +{d}"))
            .collect();
        Some(format!(
            "census: {grown} more live widgets than at start ({was} -> {is}); a leak. Grew: {}",
            top.join(", ")
        ))
    }
}

/// Live widgets per toplevel window: `count label visible|hidden` per line,
/// most first, then what no window holds. `label` names a window (the app
/// passes its layer namespace). What a surface keeps while it is closed is
/// the line to read: a hidden window with thousands is a tree that could
/// have been dropped.
pub fn render_by_window(label: impl Fn(&gtk4::Window) -> String) -> String {
    use gtk4::prelude::*;
    fn count(w: &gtk4::Widget) -> u64 {
        let mut n = 1;
        let mut child = w.first_child();
        while let Some(c) = child {
            n += count(&c);
            child = c.next_sibling();
        }
        n
    }
    let mut rows: Vec<(u64, String)> = gtk4::Window::list_toplevels()
        .into_iter()
        .filter_map(|w| w.downcast::<gtk4::Window>().ok())
        .map(|w| {
            let state = if w.is_visible() { "visible" } else { "hidden" };
            (count(w.upcast_ref()), format!("{} {state}", label(&w)))
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    let in_windows: u64 = rows.iter().map(|r| r.0).sum();
    let mut s = String::new();
    for (n, l) in rows {
        s.push_str(&format!("{n} {l}\n"));
    }
    let all = widgets(&snapshot());
    s.push_str(&format!(
        "{} in no window\n",
        all.saturating_sub(in_windows)
    ));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(pairs: &[(&str, u32)]) -> BTreeMap<String, u32> {
        pairs.iter().map(|(t, n)| (t.to_string(), *n)).collect()
    }

    #[test]
    fn the_growth_line_names_the_top_grower() {
        let before = counts(&[("GtkLabel", 10), ("GtkEntry", 1)]);
        let after = counts(&[("GtkLabel", 12), ("GtkEntry", 9)]);
        let line = growth_line(&before, &after);
        assert_eq!(
            line,
            "grown since start: +10 (11 -> 21): GtkEntry +8, GtkLabel +2"
        );
        assert_eq!(top_grower(&line), Some("GtkEntry"));
        assert_eq!(top_grower("grown since start: +0 (5 -> 5): "), None);
    }

    #[test]
    fn growth_lists_only_what_grew_most_first() {
        let before = counts(&[("GtkLabel", 10), ("GtkBox", 5), ("GtkEntry", 1)]);
        let after = counts(&[
            ("GtkLabel", 12),
            ("GtkBox", 4),
            ("GtkEntry", 9),
            ("GtkImage", 1),
        ]);
        assert_eq!(
            growth(&before, &after),
            vec![
                ("GtkEntry".to_string(), 8),
                ("GtkLabel".to_string(), 2),
                ("GtkImage".to_string(), 1)
            ]
        );
    }

    #[test]
    fn render_puts_the_biggest_first() {
        let c = counts(&[("A", 1), ("B", 3)]);
        assert_eq!(render(&c), "3 B\n1 A\n");
    }

    #[test]
    fn the_watch_speaks_once_per_limit_of_growth() {
        let mut w = Watch::new(100);
        assert_eq!(w.judge(counts(&[("GtkLabel", 50)])), None, "the baseline");
        assert_eq!(
            w.judge(counts(&[("GtkLabel", 140)])),
            None,
            "under the limit"
        );
        let line = w
            .judge(counts(&[("GtkLabel", 160), ("GtkEntry", 20)]))
            .expect("past the limit");
        assert!(
            line.contains("130 more") && line.contains("GtkLabel +110"),
            "{line}"
        );
        let again = counts(&[("GtkLabel", 200), ("GtkEntry", 20)]);
        assert_eq!(w.judge(again), None, "said already");
        let further = counts(&[("GtkLabel", 300), ("GtkEntry", 20)]);
        assert!(w.judge(further).is_some(), "a further limit");
    }
}
