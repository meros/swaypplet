//! Settings: a surface of its own (`window.rs`), a sidebar of panes and the
//! chosen pane at full height beside it.
//!
//! Settings used to be a deck page in the Helm card, reached from a button
//! among 25 others and read through a 420 px scroller under ten tab chips.
//! The Helm is for what is done now; this is for what is configured once,
//! and it gets the room for it. It wears the Helm's glass (the same layer
//! namespace), so the Glass pane still changes the surface it is drawn on,
//! live.
//!
//! Nine panes in two groups. Settings: Appearance, Glass, Idle & Lock,
//! Bar, Input, Alerts, Launcher and Displays edit `posture_model::store::Settings`, one
//! file with one to three sections each (Glass keeps its own file,
//! `glass.rs`; Displays keeps its profiles in the `displays` section,
//! `displays_pane.rs`). This machine: System shows this host's build
//! against origin/main and runs nx (`system_pane.rs`), and Quality shows
//! the reports and crashes on this computer (`quality_pane.rs`); they edit
//! nothing, and say so by where they sit. Every settings pane applies live
//! and saves after the fact, and each has one Reset that puts the defaults
//! back and removes its sections from the file, so there is always a way
//! out of a setting that turned out to be wrong.
//!
//! What is deliberately not here: the bar's position and height (a layout
//! the whole stylesheet is built around), and anything done now rather than
//! configured, which is the Helm's. A setting earns a row when it is a
//! matter of taste that a rebuild is too slow a loop for.

#[cfg(test)]
mod index_tests;
pub mod window;

use std::cell::OnceCell;

use gtk4::prelude::*;

use posture_host::Host;

/// Which sidebar group a pane sits in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    /// Edits a setting.
    Settings,
    /// Shows this host and acts on it; edits nothing.
    Machine,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Group::Settings => "Settings",
            Group::Machine => "This machine",
        }
    }
}

/// A pane: its stack name, its sidebar title and glyph, its group, and the
/// omnibox prefixes that open it.
struct Pane {
    name: &'static str,
    title: &'static str,
    glyph: &'static str,
    group: Group,
    prefixes: &'static [&'static str],
    /// The pane's rows, for the search index (`posture_settings_kit::search::Entry`).
    search: &'static [posture_settings_kit::search::Entry],
}

static PANES: [Pane; 10] = [
    Pane {
        name: "look",
        title: "Appearance",
        glyph: "󰏘",
        group: Group::Settings,
        prefixes: &[
            ":look", ":appear", ":wall", ":bg", ":paper", ":motion", ":theme",
        ],
        search: posture_settings_look::SEARCH,
    },
    Pane {
        name: "glass",
        title: "Glass",
        glyph: "󰂵",
        group: Group::Settings,
        prefixes: &[":glass", ":material"],
        search: posture_settings_glass::SEARCH,
    },
    Pane {
        name: "idle",
        title: "Idle & Lock",
        glyph: "󰌾",
        group: Group::Settings,
        prefixes: &[
            ":idle", ":lock", ":timeout", ":sleep", ":sudo", ":elevate", ":admin",
        ],
        search: posture_settings_idle::SEARCH,
    },
    Pane {
        name: "bar",
        title: "Bar",
        glyph: "󰍜",
        group: Group::Settings,
        prefixes: &[":bar", ":clock", ":osd", ":pins"],
        search: posture_settings_bar::SEARCH,
    },
    Pane {
        name: "input",
        title: "Input",
        glyph: posture_ui::ui::icons::KEYBOARD,
        group: Group::Settings,
        prefixes: &[
            ":input",
            ":keyboard",
            ":layout",
            ":touchpad",
            ":mouse",
            ":keys",
        ],
        search: posture_settings_input::SEARCH,
    },
    Pane {
        name: "alerts",
        title: "Alerts",
        glyph: posture_ui::ui::icons::NOTIFICATION,
        group: Group::Settings,
        prefixes: &[":alerts", ":shot", ":capture"],
        search: posture_settings_alerts::SEARCH,
    },
    Pane {
        name: "launcher",
        title: "Launcher",
        glyph: "󰍉",
        group: Group::Settings,
        prefixes: &[":launch", ":search"],
        search: posture_settings_launcher::SEARCH,
    },
    Pane {
        name: "displays",
        title: "Displays",
        glyph: posture_ui::ui::icons::DISPLAY,
        group: Group::Settings,
        prefixes: &[":monitor", ":output", ":arrange"],
        search: posture_settings_displays::SEARCH,
    },
    Pane {
        name: "system",
        title: "System",
        // [`Pane::glyph`] on a machine that is not NixOS.
        glyph: "󱄅",
        group: Group::Machine,
        prefixes: posture_settings_system::PREFIXES,
        search: posture_settings_system::SEARCH,
    },
    Pane {
        name: "quality",
        title: "Quality",
        glyph: "󰃤",
        group: Group::Machine,
        prefixes: &[":quality", ":report", ":crash"],
        search: posture_settings_quality::SEARCH,
    },
];

/// The part of a pane that depends on the machine: only System's and Bar's
/// do.
impl Pane {
    fn glyph(&self, host: Host) -> &'static str {
        match self.name {
            "system" if !host.nixos => posture_ui::ui::icons::COMPUTER,
            _ => self.glyph,
        }
    }

    fn prefixes(&self, host: Host) -> &'static [&'static str] {
        match self.name {
            "system" => posture_settings_system::prefixes(host),
            _ => self.prefixes,
        }
    }

    fn search(&self, host: Host) -> &'static [posture_settings_kit::search::Entry] {
        match self.name {
            "system" => posture_settings_system::search(host),
            "bar" => posture_settings_bar::search(host),
            _ => self.search,
        }
    }
}

/// Every prefix and the pane it opens, for the omnibox's help page and the
/// launcher's page rows.
pub fn prefixes() -> impl Iterator<Item = (&'static [&'static str], String)> {
    PANES
        .iter()
        .map(|p| (p.prefixes(Host::here()), format!("Settings · {}", p.title)))
}

/// Hand every pane's search table to the index (`posture_settings_kit::search::install`), which
/// the launcher and this window query. The panel process calls it at
/// startup; the window calls it too, so a window on its own searches.
pub fn install_search() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let host = Host::here();
        posture_settings_kit::search::install(
            PANES
                .iter()
                .map(|p| posture_settings_kit::search::Tab {
                    name: p.name,
                    title: p.title,
                    entries: p.search(host),
                })
                .collect(),
        );
    });
}

/// Every pane's prefixes and its stack name: the table the omnibox reads
/// (`posture_launcher::route`). `:set` and `:pref` open settings on
/// whatever pane it was last on and are not in this table.
pub fn pane_prefixes() -> &'static [(&'static [&'static str], &'static str)] {
    static TABLE: std::sync::OnceLock<Vec<(&[&str], &str)>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let host = Host::here();
        PANES.iter().map(|p| (p.prefixes(host), p.name)).collect()
    })
}

/// What to open settings on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Open {
    /// Wherever it was last.
    Last,
    /// A pane, by its stack name.
    Pane(&'static str),
    /// A row of the search index, by its identifier (`posture_settings_kit::search::Target::id`).
    Row(String),
    /// The search, with this typed into it.
    Search(String),
}

type OnPage = std::rc::Rc<std::cell::RefCell<Option<Box<dyn Fn(&str)>>>>;

pub struct SettingsSection {
    root: gtk4::Box,
    search: gtk4::SearchEntry,
    nav: gtk4::ListBox,
    results: gtk4::ListBox,
    /// Each hit's target (`posture_settings_kit::search::Target::id`), by its row's index.
    hits: std::cell::RefCell<Vec<String>>,
    nav_scroller: gtk4::ScrolledWindow,
    results_scroller: gtk4::ScrolledWindow,
    /// The sidebar row of each pane, by stack name.
    rows: Vec<(&'static str, gtk4::ListBoxRow)>,
    stack: gtk4::Stack,
    /// The pane's scroller, one for every pane: back to the top when the
    /// pane changes.
    pane_scroller: gtk4::ScrolledWindow,
    title: gtk4::Label,
    /// What a Helm page among the search hits opens: the Helm, on it.
    on_page: OnPage,
    /// Every row that edits the settings file, with its keys and its name,
    /// marked while the file changes it from the system's
    /// (`mark_changed`).
    marks: std::cell::RefCell<Vec<Mark>>,
    /// Itself, for the handlers a pane gets when it is built.
    me: std::rc::Weak<SettingsSection>,
    // Each pane is built the first time it is shown: all ten at once were
    // about 4 000 widgets, kept for the life of the process, for a surface
    // that is open a few minutes a week and on one pane at a time.
    look: OnceCell<posture_settings_look::LookPane>,
    idle: OnceCell<posture_settings_idle::IdlePane>,
    bar: OnceCell<posture_settings_bar::BarPane>,
    input: OnceCell<posture_settings_input::InputPane>,
    alerts: OnceCell<posture_settings_alerts::AlertsPane>,
    launcher: OnceCell<posture_settings_launcher::LauncherPane>,
    displays: OnceCell<posture_settings_displays::DisplaysPane>,
    glass: OnceCell<posture_settings_glass::GlassPane>,
    system: OnceCell<posture_settings_system::SystemPane>,
    quality: OnceCell<posture_settings_quality::QualityPane>,
}

impl SettingsSection {
    pub fn new() -> std::rc::Rc<Self> {
        install_search();

        let stack = posture_ui::ui::page_stack(
            gtk4::StackTransitionType::Crossfade,
            posture_tokens::motion::EXPAND,
        );
        stack.set_vhomogeneous(false);
        stack.set_hexpand(true);

        // ── The sidebar: search over the panes' rows, then the panes ─────────
        let search = gtk4::SearchEntry::new();
        posture_ui::ui::entry::adopt(&search, posture_ui::ui::FieldSize::Normal);
        search.set_placeholder_text(Some("Search settings"));
        search.add_css_class("settings-search");

        let nav = posture_ui::ui::list();
        nav.set_selection_mode(gtk4::SelectionMode::Single);
        let mut rows = Vec::new();
        let mut group = None;
        for pane in &PANES {
            if group != Some(pane.group) {
                group = Some(pane.group);
                nav.append(&group_header(pane.group));
            }
            let row = nav_row(pane);
            nav.append(&row);
            rows.push((pane.name, row));
        }
        let nav_scroller = sidebar_scroller(&nav);

        let results = posture_ui::ui::list();
        results.set_selection_mode(gtk4::SelectionMode::Browse);
        results.add_css_class("settings-hits");
        let results_scroller = sidebar_scroller(&results);
        results_scroller.set_visible(false);

        let sidebar = posture_ui::ui::vbox(3);
        sidebar.add_css_class("settings-sidebar");
        sidebar.append(&search);
        sidebar.append(&nav_scroller);
        sidebar.append(&results_scroller);

        // ── The pane: its title, and the pane at the surface's full height ──
        let title = posture_ui::ui::text("", posture_ui::ui::Text::Title, posture_ui::ui::Tone::Fg);
        title.set_halign(gtk4::Align::Start);
        title.add_css_class("settings-title");
        title.set_xalign(0.0);
        // Horizontal External keeps a wide row from widening the card; the
        // pane scrolls on its own, whatever the sidebar does.
        let scroller = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .propagate_natural_width(false)
            .hexpand(true)
            .vexpand(true)
            .child(&stack)
            .build();
        keep_gutter(&scroller, &stack);
        let content = posture_ui::ui::vbox(3);
        content.set_hexpand(true);
        content.append(&title);
        content.append(&scroller);

        let root = posture_ui::ui::hbox(0);
        root.add_css_class("settings-pane");
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.append(&sidebar);
        root.append(&posture_ui::ui::separator(gtk4::Orientation::Vertical));
        root.append(&content);

        let this = std::rc::Rc::new_cyclic(|me| SettingsSection {
            root,
            search,
            nav,
            results,
            hits: std::cell::RefCell::default(),
            nav_scroller,
            results_scroller,
            rows,
            stack,
            pane_scroller: scroller,
            title,
            on_page: OnPage::default(),
            marks: std::cell::RefCell::default(),
            me: me.clone(),
            look: OnceCell::new(),
            idle: OnceCell::new(),
            bar: OnceCell::new(),
            input: OnceCell::new(),
            alerts: OnceCell::new(),
            launcher: OnceCell::new(),
            displays: OnceCell::new(),
            glass: OnceCell::new(),
            system: OnceCell::new(),
            quality: OnceCell::new(),
        });
        this.wire();
        this.install_marks();
        this.show("look");
        this
    }

    /// Mark every row the search index gives keys (`posture_settings_kit::search::Entry`) while
    /// the settings file changes it from the system's, and give it a
    /// right-click that puts the system's back, for that row alone. The
    /// pane's Reset does the same for all of it.
    fn install_marks(self: &std::rc::Rc<Self>) {
        // Weak: the section holds the root the slot is tied to.
        let weak = std::rc::Rc::downgrade(self);
        posture_model::store::watch(&self.root, move |_| {
            if let Some(this) = weak.upgrade() {
                this.mark_changed();
            }
        });
    }

    /// [`Self::install_marks`] for the pane `name`, once it is built.
    fn mark_pane(&self, name: &str) {
        let mut marks = Vec::new();
        for posture_settings_kit::search::Tab {
            name: tab, entries, ..
        } in posture_settings_kit::search::tabs()
            .iter()
            .filter(|t| t.name == name)
        {
            let Some(page) = self.stack.child_by_name(tab) else {
                continue;
            };
            for e in entries
                .iter()
                .filter(|e| !e.keys.is_empty() && !e.title.is_empty())
            {
                let Some(row) = find_row_in(&page, e.group, e.title, false) else {
                    log::warn!("settings: no row {} › {} to mark", e.group, e.title);
                    continue;
                };
                let Some(label) = descendants(&row).into_iter().find_map(|w| {
                    w.has_css_class("settings-row-label")
                        .then(|| w.downcast::<gtk4::Label>().ok())
                        .flatten()
                }) else {
                    continue;
                };
                let keys = e.keys;
                let click = gtk4::GestureClick::new();
                click.set_button(gtk4::gdk::BUTTON_SECONDARY);
                let weak = self.me.clone();
                click.connect_released(move |_, _, _, _| {
                    reset_keys(keys);
                    // The panes read the store when told to, not on every
                    // change; this one shows the value just put back.
                    if let Some(this) = weak.upgrade() {
                        this.refresh_pane(tab);
                    }
                });
                row.add_controller(click);
                marks.push(Mark { label, keys });
            }
        }
        self.marks.borrow_mut().extend(marks);
        self.mark_changed();
    }

    /// Build the pane `name` if it is not yet, and say whether there is
    /// such a pane.
    fn ensure_pane(&self, name: &str) -> bool {
        if self.stack.child_by_name(name).is_some() {
            return true;
        }
        let widget: gtk4::Widget = match name {
            "look" => self
                .look
                .get_or_init(posture_settings_look::LookPane::new)
                .widget()
                .clone()
                .upcast(),
            "glass" => self
                .glass
                .get_or_init(posture_settings_glass::GlassPane::new)
                .widget()
                .clone()
                .upcast(),
            "idle" => self
                .idle
                .get_or_init(posture_settings_idle::IdlePane::new)
                .widget()
                .clone()
                .upcast(),
            "bar" => self
                .bar
                .get_or_init(posture_settings_bar::BarPane::new)
                .widget()
                .clone()
                .upcast(),
            "input" => self
                .input
                .get_or_init(posture_settings_input::InputPane::new)
                .widget()
                .clone()
                .upcast(),
            "alerts" => self
                .alerts
                .get_or_init(posture_settings_alerts::AlertsPane::new)
                .widget()
                .clone()
                .upcast(),
            "launcher" => self
                .launcher
                .get_or_init(posture_settings_launcher::LauncherPane::new)
                .widget()
                .clone()
                .upcast(),
            "displays" => self
                .displays
                .get_or_init(posture_settings_displays::DisplaysPane::new)
                .widget()
                .clone()
                .upcast(),
            "system" => self
                .system
                .get_or_init(posture_settings_system::SystemPane::new)
                .widget()
                .clone()
                .upcast(),
            "quality" => self
                .quality
                .get_or_init(posture_settings_quality::QualityPane::new)
                .widget()
                .clone()
                .upcast(),
            _ => return false,
        };
        self.stack.add_named(&widget, Some(name));
        self.mark_pane(name);
        true
    }

    /// Mark each row the settings file changes from the system's: a 6px
    /// accent dot in the gutter before its name, the name in its own ink
    /// and at its own x, and a tooltip saying so and how to put it back.
    /// Not the name in the accent: at body size that is under the text
    /// tokens' contrast floor (§3.2) and reads as a link.
    fn mark_changed(&self) {
        let values = |s: posture_model::store::Settings| serde_json::to_value(s.effective()).ok();
        let (Some(now), Some(system)) = (
            values(posture_model::store::current()),
            values(posture_model::store::Settings::default()),
        ) else {
            return;
        };
        let at = |v: &serde_json::Value, key: &str| {
            key.split_once('.')
                .and_then(|(section, field)| v.get(section)?.get(field).cloned())
        };
        for mark in self.marks.borrow().iter() {
            let changed = mark.keys.iter().any(|k| at(&now, k) != at(&system, k));
            posture_ui::ui::set_changed(&mark.label, changed);
            mark.label.set_tooltip_text(changed.then_some(
                "Changed from the system's default. Right-click the row to put it back.",
            ));
        }
    }

    fn wire(self: &std::rc::Rc<Self>) {
        {
            let weak = std::rc::Rc::downgrade(self);
            self.nav.connect_row_selected(move |_, row| {
                let (Some(this), Some(row)) = (weak.upgrade(), row) else {
                    return;
                };
                if let Some((name, _)) = this.rows.iter().find(|(_, r)| r == row) {
                    this.ensure_pane(name);
                    // A pane opens at its top. The scroller is shared, so
                    // the next pane opened where the last was left, its
                    // first group out of view. A search hit scrolls to
                    // its row after this, once the row is laid out.
                    if this.stack.visible_child_name().as_deref() != Some(*name) {
                        this.pane_scroller.vadjustment().set_value(0.0);
                    }
                    this.stack.set_visible_child_name(name);
                    if let Some(pane) = PANES.iter().find(|p| p.name == *name) {
                        this.title.set_label(pane.title);
                    }
                }
            });
        }
        {
            let weak = std::rc::Rc::downgrade(self);
            self.search.connect_search_changed(move |entry| {
                if let Some(this) = weak.upgrade() {
                    this.search_for(entry.text().trim());
                }
            });
        }
        {
            // Enter takes the first hit; Down walks into the hits.
            let weak = std::rc::Rc::downgrade(self);
            self.search.connect_activate(move |entry| {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                // The entry says `search-changed` a moment after the last
                // key, so an Enter typed straight after the query found the
                // hits of the query before it, or none. Search for what is
                // in the field now, then take the first hit.
                this.search_for(entry.text().trim());
                if let Some(row) = this.results.row_at_index(0) {
                    this.open_hit(&row);
                }
            });
            let keys = gtk4::EventControllerKey::new();
            let weak = std::rc::Rc::downgrade(self);
            keys.connect_key_pressed(move |_, key, _, _| {
                let Some(this) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if key != gtk4::gdk::Key::Down {
                    return glib::Propagation::Proceed;
                }
                let list = if this.results_scroller.is_visible() {
                    &this.results
                } else {
                    &this.nav
                };
                match list.selected_row().or_else(|| first_selectable(list)) {
                    Some(row) => {
                        row.grab_focus();
                        glib::Propagation::Stop
                    }
                    None => glib::Propagation::Proceed,
                }
            });
            self.search.add_controller(keys);
        }
        // Tab leaves a list for the pane, Shift+Tab goes back to the
        // search: the arrows walk the rows. Left to GTK, Tab stepped to the
        // next row and, the row being the selection, to the next pane, so
        // the pane's controls were reached only past every pane in turn.
        for list in [&self.nav, &self.results] {
            let keys = gtk4::EventControllerKey::new();
            keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let weak = std::rc::Rc::downgrade(self);
            keys.connect_key_pressed(move |_, key, _, _| {
                use gtk4::gdk::Key;
                let Some(this) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                match key {
                    Key::Tab => {
                        this.focus_pane();
                        glib::Propagation::Stop
                    }
                    Key::ISO_Left_Tab => {
                        this.search.grab_focus();
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
            list.add_controller(keys);
        }
        {
            let weak = std::rc::Rc::downgrade(self);
            self.results.connect_row_activated(move |_, row| {
                if let Some(this) = weak.upgrade() {
                    this.open_hit(row);
                }
            });
        }
    }

    /// List the index's hits for `query` in place of the panes; the panes
    /// again when it is empty.
    fn search_for(&self, query: &str) {
        posture_ui::ui::clear_children(&self.results);
        self.hits.borrow_mut().clear();
        let searching = !query.is_empty();
        self.nav_scroller.set_visible(!searching);
        self.results_scroller.set_visible(searching);
        if !searching {
            return;
        }
        let hits = posture_settings_kit::search::find(query);
        if hits.is_empty() {
            let none = posture_ui::ui::row(
                "",
                "No setting matches",
                posture_settings_kit::search::no_match_hint(query),
            );
            let row = gtk4::ListBoxRow::new();
            row.set_selectable(false);
            row.set_activatable(false);
            row.set_child(Some(&none.root));
            self.results.append(&row);
            return;
        }
        for hit in hits.iter().take(30) {
            // The pane first, as the sidebar names it; the row's path under
            // it.
            let (pane, rest) = hit
                .path
                .split_once(" › ")
                .unwrap_or((hit.path.as_str(), ""));
            let glyph = PANES
                .iter()
                .find(|p| p.title == pane)
                .map_or("", |p| p.glyph(Host::here()));
            // The setting's name first and its place second (design-system
            // §6.2 rule 5): "Night warmth" over "Appearance › Night light",
            // which a 220 px sidebar shows whole where the path cut it.
            let (place, name) = match hit.path.rsplit_once(" › ") {
                Some((place, name)) if !rest.is_empty() => (place, name),
                _ => ("Settings", pane),
            };
            let r = posture_ui::ui::row(glyph, name, place);
            posture_ui::ui::glyph::adopt(
                &r.icon,
                posture_ui::ui::Text::TitleSm,
                posture_ui::ui::Tone::Muted,
            );
            r.title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            r.root
                .set_tooltip_text(Some(&format!("{}\n{}", hit.path, hit.subtitle)));
            let row = gtk4::ListBoxRow::new();
            row.set_child(Some(&r.root));
            self.results.append(&row);
            self.hits.borrow_mut().push(hit.target.id());
        }
        if let Some(first) = self.results.row_at_index(0) {
            self.results.select_row(Some(&first));
        }
    }

    /// Open a search hit: its row, lit, or the Helm page it names.
    fn open_hit(&self, row: &gtk4::ListBoxRow) {
        let Some(id) = usize::try_from(row.index())
            .ok()
            .and_then(|i| self.hits.borrow().get(i).cloned())
        else {
            return;
        };
        if id.starts_with(':') {
            if let Some(f) = self.on_page.borrow().as_ref() {
                f(&id);
            }
            return;
        }
        self.search.set_text("");
        self.reveal(&id);
    }

    /// What a Helm page among the search hits opens (`:wifi` and the rest).
    pub fn set_on_page(&self, f: impl Fn(&str) + 'static) {
        *self.on_page.borrow_mut() = Some(Box::new(f));
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    /// Type `query` into the search, for the render harness.
    pub fn search_text(&self, query: &str) {
        self.search.set_text(query);
    }

    /// Put the keyboard on the first control of the pane on screen.
    fn focus_pane(&self) {
        if let Some(page) = self.stack.visible_child() {
            page.child_focus(gtk4::DirectionType::TabForward);
        }
    }

    /// Put the keyboard in the search field.
    pub fn focus_search(&self) {
        self.search.grab_focus();
    }

    /// Clear the search, and say whether there was one: Esc clears a search
    /// before it closes settings.
    pub fn clear_search(&self) -> bool {
        let had = !self.search.text().is_empty();
        if had {
            self.search.set_text("");
        }
        had
    }

    /// Open `what`.
    pub fn open(&self, what: &Open) {
        match what {
            Open::Last => {}
            Open::Pane(name) => self.show(name),
            Open::Row(id) => {
                self.reveal(id);
            }
            Open::Search(text) => {
                self.search.set_text(text);
                self.search.grab_focus();
                self.search.set_position(-1);
            }
        }
    }

    /// Switch to a pane by its stack name. Unknown names are ignored.
    pub fn show(&self, name: &str) {
        if let Some((_, row)) = self.rows.iter().find(|(n, _)| *n == name) {
            self.ensure_pane(name);
            // Selecting the row drives the stack through its handler, so the
            // sidebar and the pane cannot disagree.
            self.nav.select_row(Some(row));
        } else {
            log::warn!("settings: no pane named {name}");
        }
    }

    /// Open the pane a search result names, bring its row into view and
    /// light it up for a moment (`search.rs`). False when `id` names no
    /// row of the index.
    pub fn reveal(&self, id: &str) -> bool {
        let Some(posture_settings_kit::search::Target::Row(tab, group, title)) =
            posture_settings_kit::search::Target::from_id(id)
        else {
            return false;
        };
        self.show(tab);
        let Some(page) = self.stack.child_by_name(tab) else {
            return false;
        };
        match find_row(&page, group, title) {
            Some(row) => {
                reveal_when_laid_out(&row);
                true
            }
            None => {
                log::warn!("settings: no row {group} › {title} on the {tab} pane");
                false
            }
        }
    }

    /// The Displays pane's apply, for the render harness.
    pub fn demo_displays(&self) {
        self.ensure_pane("displays");
        if let Some(d) = self.displays.get() {
            d.demo_apply();
        }
    }

    /// Every Displays dropdown choice in turn, for the stall script.
    pub fn demo_displays_cycle(&self) {
        self.ensure_pane("displays");
        if let Some(d) = self.displays.get() {
            d.demo_cycle();
        }
    }

    /// The Input pane's layout picker, open on `query`, for the render
    /// harness.
    pub fn demo_layout_pick(&self, query: &str) {
        self.ensure_pane("input");
        if let Some(i) = self.input.get() {
            i.demo_pick(query);
        }
    }

    /// Re-read one pane from what it edits, by its stack name.
    /// Re-read one pane from what it edits, by its stack name, if it is
    /// built (one that is not reads it when it is).
    fn refresh_pane(&self, name: &str) {
        match name {
            "look" => self.look.get().map(|p| p.refresh()),
            "idle" => self.idle.get().map(|p| p.refresh()),
            "bar" => self.bar.get().map(|p| p.refresh()),
            "input" => self.input.get().map(|p| p.refresh()),
            "alerts" => self.alerts.get().map(|p| p.refresh()),
            "launcher" => self.launcher.get().map(|p| p.refresh()),
            "displays" => self.displays.get().map(|p| p.refresh()),
            "glass" => self.glass.get().map(|p| p.refresh()),
            "system" => self.system.get().map(|p| p.refresh()),
            "quality" => self.quality.get().map(|p| p.refresh()),
            _ => None,
        };
    }

    /// Re-read every built pane from what it edits. Settings refreshes
    /// them when it opens.
    pub fn refresh(&self) {
        for pane in &PANES {
            self.refresh_pane(pane.name);
        }
    }
}

/// A row that edits the settings file: its name, which is marked while the
/// file changes it, and its keys.
struct Mark {
    label: gtk4::Label,
    keys: &'static [&'static str],
}

/// Put the system's value back for `keys`, in the settings file. A
/// section that is then the system's again leaves the file, as the pane's
/// Reset removes it: kept, it would hold the values of today's system
/// against a later change to the system's defaults.
fn reset_keys(keys: &[&str]) {
    let system = posture_model::store::Settings::default();
    posture_model::store::update(|s| {
        for key in keys {
            if let Some(value) = system.get(key)
                && let Err(e) = s.set(key, value)
            {
                log::warn!("settings: reset {key}: {e}");
            }
        }
        *s = without_system_sections(s, &system, keys);
    });
}

/// `user` without the sections of `keys` that say what the system says.
fn without_system_sections(
    user: &posture_model::store::Settings,
    system: &posture_model::store::Settings,
    keys: &[&str],
) -> posture_model::store::Settings {
    let (Ok(mut file), Ok(effective)) = (
        serde_json::to_value(user),
        serde_json::to_value(system.effective()),
    ) else {
        return user.clone();
    };
    for section in keys
        .iter()
        .filter_map(|k| k.split_once('.').map(|(s, _)| s))
    {
        if file
            .get(section)
            .is_some_and(|v| Some(v) == effective.get(section))
            && let Some(slot) = file.get_mut(section)
        {
            *slot = serde_json::Value::Null;
        }
    }
    serde_json::from_value(file).unwrap_or_else(|_| user.clone())
}

/// A group's heading in the sidebar: not selectable, not a stop for the
/// keyboard.
fn group_header(group: Group) -> gtk4::ListBoxRow {
    let row = gtk4::ListBoxRow::new();
    row.set_selectable(false);
    row.set_activatable(false);
    row.set_focusable(false);
    let label = posture_ui::ui::overline(group.title(), posture_ui::ui::Tone::Muted);
    label.set_halign(gtk4::Align::Start);
    label.add_css_class("settings-nav-group");
    row.set_child(Some(&label));
    row
}

/// A pane's row in the sidebar: its glyph and its title.
fn nav_row(pane: &Pane) -> gtk4::ListBoxRow {
    let r = posture_ui::ui::row(pane.glyph(Host::here()), pane.title, "");
    posture_ui::ui::glyph::adopt(
        &r.icon,
        posture_ui::ui::Text::TitleSm,
        posture_ui::ui::Tone::Muted,
    );
    let row = gtk4::ListBoxRow::new();
    row.set_child(Some(&r.root));
    row
}

fn sidebar_scroller(list: &gtk4::ListBox) -> gtk4::ScrolledWindow {
    gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .vexpand(true)
        .child(list)
        .build()
}

/// Keep the scrollbar's width beside a pane that does not scroll, so the
/// right edge of every pane is at one x. The scrollbar is classic, not
/// overlay (`theme::load_css`), so it takes its width from the pane only
/// when there is something to scroll, and a short pane's controls stood
/// further right than a long one's.
fn keep_gutter(scroller: &gtk4::ScrolledWindow, content: &gtk4::Stack) {
    // Both held weakly: the scrollbar holds the adjustment this handler
    // sits on, so a strong one would keep the scrollbar, and the pane
    // with it, alive for good.
    let bar = scroller.vscrollbar().downgrade();
    let content = content.downgrade();
    scroller.vadjustment().connect_changed(move |adj| {
        let (Some(bar), Some(content)) = (bar.upgrade(), content.upgrade()) else {
            return;
        };
        // A scrollbar its scroller has let go of is being torn down
        // (`Surface::teardown`): the adjustment outlives it by a moment,
        // and a disposed scrollbar has no range to measure.
        if bar.parent().is_none() {
            return;
        }
        let scrolls = adj.upper() > adj.page_size() + 0.5;
        let gutter = if scrolls {
            0
        } else {
            bar.measure(gtk4::Orientation::Horizontal, -1).1
        };
        if content.margin_end() != gutter {
            content.set_margin_end(gutter);
        }
    });
}

/// The first row of `list` the keyboard can land on.
fn first_selectable(list: &gtk4::ListBox) -> Option<gtk4::ListBoxRow> {
    let mut i = 0;
    while let Some(row) = list.row_at_index(i) {
        if row.is_selectable() {
            return Some(row);
        }
        i += 1;
    }
    None
}

/// Every widget under `root`, depth first, `root` included.
fn descendants(root: &gtk4::Widget) -> Vec<gtk4::Widget> {
    let mut out = vec![root.clone()];
    let mut i = 0;
    while i < out.len() {
        let mut child = out[i].first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            out.push(c);
        }
        i += 1;
    }
    out
}

/// The row a search entry names on a pane: inside the group whose overline
/// is `group` (anywhere on the page when no group has that name, as on
/// Displays, whose group is named after the selected output), the row
/// whose gutter label is `title`. An empty `title` is the group itself.
fn find_row(page: &gtk4::Widget, group: &str, title: &str) -> Option<gtk4::Widget> {
    find_row_in(page, group, title, true)
}

/// [`find_row`], and whether a row may be looked for on the whole page
/// when no group has that name. The marks may not: two groups of a pane
/// have rows of the same name (Dim after by day and at night), and the
/// page's first would be marked for the other's key.
fn find_row_in(
    page: &gtk4::Widget,
    group: &str,
    title: &str,
    anywhere: bool,
) -> Option<gtk4::Widget> {
    let text_is = |w: &gtk4::Widget, text: &str| {
        w.downcast_ref::<gtk4::Label>()
            .is_some_and(|l| l.text().as_str() == text)
    };
    // An overline is written in capitals (`ui::overline`); the tables name
    // the group as it is written in the pane's code. Compared as written,
    // no group ever matched, and a row whose name two groups share was
    // found in whichever came first on the page.
    let group_box = descendants(page).into_iter().find(|w| {
        w.has_css_class("settings-group")
            && w.first_child().is_some_and(|o| {
                o.downcast_ref::<gtk4::Label>()
                    .is_some_and(|l| l.text().to_uppercase() == group.to_uppercase())
            })
    });
    if title.is_empty() {
        return group_box;
    }
    let scope = match group_box {
        Some(g) => g,
        None if anywhere => page.clone(),
        None => return None,
    };
    // The row is the label's nearest `settings-row` (a row with a
    // subtitle holds its label one box down, `posture_settings_kit::form::subtitle`), else its
    // parent (a list row on Displays).
    descendants(&scope)
        .into_iter()
        .find(|w| w.has_css_class("settings-row-label") && text_is(w, title))
        .and_then(|label| {
            let mut up = label.parent();
            while let Some(w) = up {
                if w.has_css_class("settings-row") {
                    return Some(w);
                }
                up = w.parent();
            }
            label.parent()
        })
}

/// Scroll `row` into the middle of the settings sheet's scroller and light
/// it, once it has a place on screen. The tab and the deck page were only
/// just switched, so the row is laid out a frame or two from now: the tick
/// callback waits for it, for at most a second of frames.
fn reveal_when_laid_out(row: &gtk4::Widget) {
    let frames = std::cell::Cell::new(0u32);
    row.add_tick_callback(move |row, _| {
        frames.set(frames.get() + 1);
        let laid_out = row.is_mapped() && row.height() > 0;
        if !laid_out && frames.get() < 60 {
            return glib::ControlFlow::Continue;
        }
        if laid_out {
            scroll_to(row);
            posture_ui::ui::highlight(row);
            // The keyboard follows the eye: Space or an arrow then works
            // the row that was asked for, not the search field.
            row.child_focus(gtk4::DirectionType::TabForward);
            // Moved by code, so GTK would not ring it; it was asked for
            // from the keyboard (Enter on a hit), so show where it is.
            if let Some(window) = row.root().and_downcast::<gtk4::Window>() {
                window.set_focus_visible(true);
            }
        }
        glib::ControlFlow::Break
    });
}

/// Centre `row` in the nearest scroller above it that scrolls vertically.
fn scroll_to(row: &gtk4::Widget) {
    let mut up = row.parent();
    while let Some(w) = up {
        if let Some(scroller) = w.downcast_ref::<gtk4::ScrolledWindow>()
            && scroller.vscrollbar_policy() != gtk4::PolicyType::Never
        {
            // The adjustment measures in the scrolled content's space, which
            // is the viewport's child when GTK wrapped one in.
            let content = scroller
                .child()
                .map(|c| match c.downcast_ref::<gtk4::Viewport>() {
                    Some(v) => v.child().unwrap_or(c.clone()),
                    None => c,
                });
            let Some(bounds) = content.and_then(|c| row.compute_bounds(&c)) else {
                return;
            };
            let adj = scroller.vadjustment();
            let middle =
                f64::from(bounds.y()) - (adj.page_size() - f64::from(bounds.height())) / 2.0;
            adj.set_value(middle.clamp(
                adj.lower(),
                (adj.upper() - adj.page_size()).max(adj.lower()),
            ));
            return;
        }
        up = w.parent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The gutter's handler sits on the scroller's adjustment, which the
    /// scrollbar holds: it must not hold the scrollbar back.
    #[test]
    fn a_kept_gutter_lets_its_scroller_go() {
        posture_ui::gtk_test::run("gutter freed", || {
            let scroller = {
                let stack = gtk4::Stack::new();
                let scroller = gtk4::ScrolledWindow::builder().child(&stack).build();
                keep_gutter(&scroller, &stack);
                scroller
            };
            posture_ui::gtk_test::assert_freed("kept gutter", scroller);
        });
    }

    /// The search hits are built again on every keystroke: the rows a new
    /// query replaces go.
    #[test]
    fn replaced_search_hits_are_freed() {
        posture_ui::gtk_test::run("search hits freed", || {
            let section = SettingsSection::new();
            section.search_for("scroll");
            let hits = posture_ui::gtk_test::watch_children(&section.results);
            assert!(!hits.is_empty());
            section.search_for("wallpaper");
            hits.assert_gone("replaced search hits");
            let hits = posture_ui::gtk_test::watch_children(&section.results);
            section.search_for("");
            hits.assert_gone("search hits after the query is cleared");
        });
    }

    /// Settings is dropped once it stays closed and built again on the
    /// next open (the app's `surfaces.rs`): each pane, built, goes with it,
    /// and so do the subscriptions it took.
    #[test]
    fn every_pane_is_freed_with_settings() {
        posture_ui::gtk_test::run("settings panes freed", || {
            let slots = posture_model::store::slot_count();
            let mut failures = Vec::new();
            for pane in &PANES {
                let section = SettingsSection::new();
                section.show(pane.name);
                assert!(
                    section.stack.child_by_name(pane.name).is_some(),
                    "{} was not built",
                    pane.name
                );
                // The panes' file scans finish off the thread.
                posture_ui::gtk_test::settle(300);
                let root = section.widget().clone();
                let watched = posture_ui::gtk_test::watch(&root);
                // What the window's teardown does to the tree
                // (`Surface::teardown`).
                posture_ui::teardown::cut(root.upcast_ref());
                drop(section);
                drop(root);
                if let Err(e) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    watched.assert_gone_within(pane.name, 10_000)
                })) {
                    failures.push(
                        e.downcast_ref::<String>()
                            .cloned()
                            .unwrap_or_else(|| pane.name.to_string()),
                    );
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n\n"));
            assert_eq!(
                posture_model::store::slot_count(),
                slots,
                "the settings store's subscriptions"
            );
        });
    }

    /// A pane is built the first time it is shown, not before.
    #[test]
    fn panes_are_built_when_shown() {
        posture_ui::gtk_test::run("panes built on show", || {
            let section = SettingsSection::new();
            let built = |s: &SettingsSection| {
                PANES
                    .iter()
                    .filter(|p| s.stack.child_by_name(p.name).is_some())
                    .count()
            };
            assert_eq!(built(&section), 1, "only the first pane, on open");
            section.show("quality");
            assert_eq!(built(&section), 2);
        });
    }

    #[test]
    fn every_prefix_is_claimed_by_one_pane() {
        let mut seen = std::collections::HashSet::new();
        for pane in &PANES {
            for prefix in pane.prefixes {
                assert!(seen.insert(*prefix), "{prefix} is claimed twice");
            }
        }
        assert_eq!(prefixes().count(), PANES.len());
        let names: Vec<&str> = pane_prefixes().iter().map(|(_, name)| *name).collect();
        let panes: Vec<&str> = PANES.iter().map(|p| p.name).collect();
        assert_eq!(names, panes);
    }

    /// On a machine without nx, NixOS or Fyr no pane says any of them: not
    /// in a prefix, not in what a search finds.
    #[test]
    fn a_bare_host_names_nothing_it_does_not_have() {
        const WORDS: [&str; 5] = ["nx", "nixos", "nixos-config", "fyr", "fyrd"];
        let named = |host| {
            let mut found = Vec::new();
            for pane in &PANES {
                let entries = pane.search(host).iter();
                let texts = entries
                    .flat_map(|e| [&[e.group, e.title, e.subtitle][..], e.keywords].concat())
                    .chain(pane.prefixes(host).iter().copied());
                for text in texts {
                    if text
                        .to_lowercase()
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|w| WORDS.contains(&w))
                    {
                        found.push(format!("{}: {text}", pane.title));
                    }
                }
            }
            found
        };
        assert_eq!(named(Host::BARE), Vec::<String>::new());
        assert!(!named(Host::FULL).is_empty());
        let system = PANES.iter().find(|p| p.name == "system").unwrap();
        assert_ne!(system.glyph(Host::BARE), system.glyph(Host::FULL));
    }

    #[test]
    fn machine_panes_come_last() {
        // Machine panes after settings panes, so the sidebar's groups are
        // each one run.
        let groups: Vec<Group> = PANES.iter().map(|p| p.group).collect();
        assert!(
            groups
                .windows(2)
                .all(|w| !(w[0] == Group::Machine && w[1] == Group::Settings))
        );
    }

    #[test]
    fn a_section_the_system_holds_again_leaves_the_file() {
        let system = posture_model::store::Settings::default();
        let mut user = posture_model::store::Settings::default();
        user.set("idle.lock_after_s", serde_json::json!(4242))
            .unwrap();
        user.set("bar.clock_24h", system.get("bar.clock_24h").unwrap())
            .unwrap();
        // Put back to the system's: the idle section leaves, bar was never
        // different and leaves too; one still different stays.
        let mut back = user.clone();
        back.set(
            "idle.lock_after_s",
            system.get("idle.lock_after_s").unwrap(),
        )
        .unwrap();
        let cleaned =
            without_system_sections(&back, &system, &["idle.lock_after_s", "bar.clock_24h"]);
        assert!(cleaned.is_default(), "{cleaned:?}");
        let kept = without_system_sections(&user, &system, &["idle.lock_after_s"]);
        assert_eq!(kept.get("idle.lock_after_s"), Some(serde_json::json!(4242)));
    }
}
