//! Cut a widget tree's handlers: how a surface that is dropped on close
//! frees everything on it (`shell::Surface::teardown`).
//!
//! GTK frees a widget when its last reference goes, and a handler that
//! holds its own widget, an ancestor, or a pane's state that owns the tree
//! is a reference that never goes (docs/LEAKS.md). A surface built once
//! never noticed; one dropped on close and built again on every open would
//! keep a whole tree per open. So the teardown takes away what holds the
//! tree: every signal handler on every widget in it and on the adjustments
//! its ranges and scrollers drive, and every event controller. The closures
//! go with them, and the tree is freed with its last outside handle.
//!
//! Not dispose: GTK 4 widgets are disposed once, at their last unref, and
//! some of them (`GtkScrollbar`) cannot take a second dispose; running it
//! early made the real one crash.

use gtk4::glib::translate::ToGlibPtr;
use gtk4::prelude::*;

/// Every widget under `root`, `root` included, depth first.
pub fn tree(root: &gtk4::Widget) -> Vec<gtk4::Widget> {
    fn walk(w: &gtk4::Widget, out: &mut Vec<gtk4::Widget>) {
        out.push(w.clone());
        let mut child = w.first_child();
        while let Some(c) = child {
            walk(&c, out);
            child = c.next_sibling();
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

/// [`cut`] for a destroyed window: its child is taken off first, so every
/// widget under it leaves the window (unroots) while the handlers GTK put
/// on the window for it are still there to disconnect (a viewport's on
/// the focus); then the window and the tree that was on it are cut.
pub fn cut_window(window: &gtk4::Window) {
    let child = window.child();
    window.set_child(gtk4::Widget::NONE);
    cut(window.upcast_ref());
    if let Some(child) = child {
        cut(&child);
    }
}

/// Take every handler and controller off `root`'s tree (see the module
/// docs). Only for a tree that is going: nothing on it reacts afterwards.
pub fn cut(root: &gtk4::Widget) {
    for w in tree(root) {
        let controllers: Vec<gtk4::EventController> = w
            .observe_controllers()
            .iter::<gtk4::glib::Object>()
            .filter_map(|o| o.ok()?.downcast().ok())
            .collect();
        for c in controllers {
            destroy_handlers(c.upcast_ref());
            w.remove_controller(&c);
        }
        for adjustment in adjustments(&w) {
            destroy_handlers(adjustment.upcast_ref());
        }
        destroy_handlers(w.upcast_ref());
    }
}

/// The adjustments `w` drives, which handlers sit on as often as on the
/// widget itself (a slider's value, a scroller's position).
fn adjustments(w: &gtk4::Widget) -> Vec<gtk4::Adjustment> {
    let mut out = Vec::new();
    if let Some(range) = w.downcast_ref::<gtk4::Range>() {
        out.push(range.adjustment());
    }
    if let Some(scroller) = w.downcast_ref::<gtk4::ScrolledWindow>() {
        out.push(scroller.hadjustment());
        out.push(scroller.vadjustment());
    }
    out
}

fn destroy_handlers(obj: &gtk4::glib::Object) {
    let ptr: *mut gtk4::glib::gobject_ffi::GObject = obj.to_glib_none().0;
    // SAFETY: a live object on the GTK thread. Destroying its handlers is
    // what dispose does first; the object stays valid.
    unsafe { gtk4::glib::gobject_ffi::g_signal_handlers_destroy(ptr.cast()) };
}
