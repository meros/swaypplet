//! Rename, for any device row: a small flat button that swaps a widget
//! (the row's title, or a whole pressable row) for an entry in its place. Enter commits the text
//! (empty means "go back to the automatic name"), Escape leaves the name as
//! it was. What committing does is the caller's: a stored name
//! (`swaypplet_devices::rename`) or BlueZ's alias.

use std::rc::Rc;

use gtk4::prelude::*;

use swaypplet_ui::ui;

/// A Rename button that puts an entry in `replaced`'s place while editing;
/// `replaced` must sit in a `gtk4::Box`. Pass a row's title label, or the
/// whole row when the row is itself a button (an entry inside a button
/// would select the row on every click into it). `current` gives the
/// name shown at the moment of the click (the entry starts with it), `auto` the automatic name
/// (the entry's placeholder, which is what an empty name restores). The
/// caller places the button, usually first in the row's end slot.
pub fn button(
    replaced: &impl IsA<gtk4::Widget>,
    current: impl Fn() -> String + 'static,
    auto: &str,
    on_commit: impl Fn(String) + 'static,
) -> gtk4::Button {
    let b = ui::button_with(ui::Face::Label("Rename"), ui::Kind::Flat, ui::Size::Small);
    b.set_tooltip_text(Some(
        "Give this a name; leave it empty for the automatic one",
    ));
    let entry = gtk4::Entry::new();
    entry.set_placeholder_text(Some(auto));
    entry.set_hexpand(true);
    entry.set_visible(false);
    ui::entry::adopt(&entry, ui::FieldSize::Normal);
    let title: gtk4::Widget = replaced.clone().upcast();
    if let Some(parent) = title.parent().and_downcast::<gtk4::Box>() {
        parent.insert_child_after(&entry, Some(&title));
    }
    // Every widget a handler reaches is held weakly, or reached through the
    // handler's own arguments: a handler that holds its own widget (the
    // entry's Escape did) is a cycle GTK never breaks, and the whole row
    // stayed alive after its list let go of it.
    let editing = |on: bool, title: &gtk4::glib::WeakRef<gtk4::Widget>, entry: &gtk4::Entry| {
        if let Some(title) = title.upgrade() {
            title.set_visible(!on);
        }
        entry.set_visible(on);
    };
    {
        let (title, entry) = (title.downgrade(), entry.downgrade());
        b.connect_clicked(move |_| {
            let Some(entry) = entry.upgrade() else {
                return;
            };
            entry.set_text(&current());
            editing(true, &title, &entry);
            entry.grab_focus();
        });
    }
    let on_commit = Rc::new(on_commit);
    {
        let title = title.downgrade();
        entry.connect_activate(move |e| {
            editing(false, &title, e);
            on_commit(e.text().trim().to_string());
        });
    }
    let keys = gtk4::EventControllerKey::new();
    {
        let title = title.downgrade();
        keys.connect_key_pressed(move |keys, key, _, _| {
            if key == gtk4::gdk::Key::Escape {
                if let Some(entry) = keys.widget().and_downcast::<gtk4::Entry>() {
                    editing(false, &title, &entry);
                }
                return gtk4::glib::Propagation::Stop;
            }
            gtk4::glib::Propagation::Proceed
        });
    }
    entry.add_controller(keys);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row rebuilt from scratch (the Bluetooth list does it on every
    /// change of who is nearby) must free the old one: the editor once kept
    /// itself, its title and whatever `on_commit` held alive forever.
    #[test]
    fn a_dropped_row_frees_its_rename_editor() {
        swaypplet_ui::gtk_test::run("rename editor freed", || {
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            let title = gtk4::Label::new(Some("Headphones"));
            row.append(&title);
            let b = button(&title, || "Headphones".into(), "auto", |_| {});
            row.append(&b);
            let entry = title
                .next_sibling()
                .expect("the entry sits after the title");
            assert!(entry.is::<gtk4::Entry>());
            let (row_w, title_w, entry_w, b_w) = (
                row.downgrade(),
                title.downgrade(),
                entry.downgrade(),
                b.downgrade(),
            );
            drop((row, title, entry, b));
            assert!(
                row_w.upgrade().is_none(),
                "the row outlived its last handle"
            );
            assert!(
                b_w.upgrade().is_none(),
                "the Rename button outlived its row"
            );
            assert!(entry_w.upgrade().is_none(), "the entry outlived its row");
            assert!(title_w.upgrade().is_none(), "the title outlived its row");
        });
    }
}
