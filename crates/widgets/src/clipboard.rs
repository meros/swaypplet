//! Clipboard history section.
//!
//! The rows come from [`swaypplet_system::clipboard`], which watches the selection over
//! `ext-data-control-v1` in this process. This used to shell out to
//! `cliphist list` on every open, against a database no daemon was filling —
//! see that module's header for what that cost.

use std::rc::Rc;

use gtk4::prelude::*;

use swaypplet_system::clipboard::{ClipboardService, EntryView};
use swaypplet_ui::ui;
use swaypplet_ui::ui::icons;

// ── ClipboardSection ──────────────────────────────────────────────────────────

struct Widgets {
    section: ui::Section,
    entry_list: gtk4::Box,
    clear_btn: gtk4::Button,
}

pub struct ClipboardSection {
    widgets: Rc<Widgets>,
    /// `None` on a compositor without the protocol; the section says so
    /// rather than showing an empty list that looks like an empty history.
    service: Option<Rc<ClipboardService>>,
}

impl Widgets {
    fn new() -> Rc<Widgets> {
        let section = ui::section(icons::CLIPBOARD, "Clipboard", "");
        ui::glyph::adopt(&section.icon, ui::Text::Title, ui::Tone::Fg);

        let detail_box = ui::vbox(2);
        section.body.append(&detail_box);

        let entry_list = ui::vbox(1);
        detail_box.append(&entry_list);

        // Clearing ends the list, at its trailing edge, not floating in the
        // middle of it.
        let clear_btn = ui::button("Clear history", ui::Kind::Flat);
        clear_btn.set_halign(gtk4::Align::End);
        detail_box.append(&clear_btn);

        Rc::new(Widgets {
            section,
            entry_list,
            clear_btn,
        })
    }
}

impl ClipboardSection {
    pub fn new() -> Self {
        let widgets = Widgets::new();
        let service = swaypplet_system::clipboard::service();

        if let Some(svc) = &service {
            {
                let svc = svc.clone();
                // The observer fires from clear(), so the list redraws
                // itself; nothing to do here but let it.
                widgets.clear_btn.connect_clicked(move |_| svc.clear());
            }
            // Rows follow the ring: a copy made while the panel is open
            // lands in the list without an open/close cycle.
            // Tied to the section's root, holding its widgets weakly: the
            // Helm is dropped while it is closed and built again on open.
            {
                let svc = svc.clone();
                let w = Rc::downgrade(&widgets);
                svc.clone()
                    .changes()
                    .watch(&widgets.section.root, move |_| {
                        if let Some(w) = w.upgrade() {
                            Self::render(&w, Some(&svc.entries()));
                        }
                    });
            }
        } else {
            widgets.clear_btn.set_sensitive(false);
        }

        let clipboard = ClipboardSection { widgets, service };
        clipboard.refresh();
        clipboard
    }

    /// Draw `entries`, or the unavailable notice when there is no service.
    fn render(w: &Rc<Widgets>, entries: Option<&[EntryView]>) {
        ui::clear_children(&w.entry_list);

        let Some(entries) = entries else {
            let notice = ui::text(
                "Clipboard history unavailable",
                ui::Text::Body,
                ui::Tone::Muted,
            );
            notice.add_css_class("section-empty");
            w.entry_list.append(&notice);
            w.section.summary.set_label("Unavailable");
            // As a page there is no header to say it: the notice is the
            // page, so it stays open and readable.
            if !w.section.is_page() {
                w.section.set_open(false);
                w.section.revealer.set_sensitive(false);
            }
            return;
        };

        w.section.revealer.set_sensitive(true);
        w.clear_btn.set_sensitive(!entries.is_empty());

        if entries.is_empty() {
            w.section.summary.set_label("");
            let empty = ui::text("No clipboard history", ui::Text::Body, ui::Tone::Muted);
            empty.add_css_class("section-empty");
            w.entry_list.append(&empty);
            return;
        }

        let count = entries.len();
        w.section.summary.set_label(&format!(
            "{count} item{}",
            if count == 1 { "" } else { "s" }
        ));
        for entry in entries {
            w.entry_list
                .append(&Self::build_entry_row(entry, w.clone()));
        }
    }

    fn build_entry_row(entry: &EntryView, w: Rc<Widgets>) -> gtk4::Button {
        let (btn, _) = ui::row_button(icons::CLIPBOARD, &entry.preview, "");

        // Clicking puts the entry back on the selection and collapses the
        // list; on a page, which has no header to open it again, the rows
        // stay. The set is a Wayland request, not a subprocess, so there is
        // nothing to wait for and nothing to spawn.
        // Weak: the section owns the list this row sits in.
        let id = entry.id;
        let w = Rc::downgrade(&w);
        btn.connect_clicked(move |_| {
            if let Some(svc) = swaypplet_system::clipboard::service() {
                svc.restore(id);
            }
            if let Some(w) = w.upgrade()
                && !w.section.is_page()
            {
                w.section.set_open(false);
            }
        });

        btn
    }

    // ── Public API ────────────────────────────────────────────────────────────

    /// Redraw from the current ring. Cheap now: the state is in this
    /// process, so an open costs a clone of at most ten previews.
    pub fn refresh(&self) {
        let entries = self.service.as_ref().map(|s| s.entries());
        Self::render(&self.widgets, entries.as_deref());
    }

    /// Switch into page mode: reveal detail immediately, hide the summary
    /// toggle row.
    pub fn expand_for_page(&self) {
        self.widgets.section.show_as_page();
    }

    /// The page's default: the newest entry; Enter copies it again.
    pub fn first_entry(&self) -> Option<crate::PageDefault> {
        let first = self
            .widgets
            .entry_list
            .first_child()?
            .downcast::<gtk4::Button>()
            .ok()?;
        let b = first.clone();
        Some((first.upcast(), Some(Rc::new(move || b.emit_clicked()))))
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.widgets.section.root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64) -> EntryView {
        EntryView {
            id,
            preview: format!("copied {id}"),
        }
    }

    /// Every copy redraws the rows: the old ones must go, and the section
    /// with them once it is let go of (a row's click held the section it
    /// sits in).
    #[test]
    fn clipboard_rows_and_section_are_freed() {
        swaypplet_ui::gtk_test::run("clipboard rows freed", || {
            let w = Widgets::new();
            ClipboardSection::render(&w, Some(&[entry(1), entry(2)]));
            let first = swaypplet_ui::gtk_test::watch(&w.entry_list.first_child().expect("a row"));
            ClipboardSection::render(&w, Some(&[entry(3)]));
            first.assert_gone("the row the redraw let go of");
            let root = w.section.root.clone();
            drop(w);
            swaypplet_ui::gtk_test::assert_freed("clipboard section", root);
        });
    }
}
