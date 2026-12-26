//! The settings as the launcher finds them: every row of every tab, by its
//! title, a one-line subtitle and the words people type for it ("dark mode"
//! for Appearance › Mode, "blur" for Glass › Material › Frost).
//!
//! The index is static. Each pane keeps its own table, `SEARCH`, beside the
//! code that builds its rows, and the settings window installs the tables
//! by tab ([`install`], from `settings::PANES`). Nothing is built or read
//! until a query asks, and then only those tables are walked: no widget, no
//! file, no process. This module knows no pane: an [`Index`] is built from
//! whatever tabs it is given, so its tests use tables of their own.
//!
//! An entry is anchored by what the pane already shows: the group's overline
//! and the row's gutter label. `SettingsSection::reveal` finds the row by
//! those two strings, so a pane needs no ids of its own. What keeps the two
//! from drifting apart is each pane's test ([`anchors::check`]): every
//! entry's group and title must be a string literal in its pane's source,
//! and every row the pane builds must have an entry, so renaming a row
//! without its entry fails `cargo test`.
//!
//! The panel's quick sections that are the natural place for a setting
//! (Wi-Fi, Bluetooth, the audio output) are in [`QUICK`]; they open by their
//! omnibox prefix.

/// Where an inline control reads and writes its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ControlTarget {
    /// A dotted key in `posture_model::store::Settings` (e.g. `"look.mode"`,
    /// `"night_light.night_k"`).
    Store(&'static str),
    /// A numeric field in `~/.config/posture/glass.json` (`glass::Tuning`).
    Glass(posture_ui::glass::TuningField),
}

/// One labelled option of a [`ControlKind::Segmented`] inline control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    /// Short pill label shown in the Grading Rail pod (e.g. `"Dark"`).
    pub label: &'static str,
    /// Serialized JSON string value written to `Settings::set` (e.g. `"dark"`).
    pub value: &'static str,
}

impl Choice {
    pub const fn new(label: &'static str, value: &'static str) -> Self {
        Self { label, value }
    }
}

/// The interactive widget kind and bounds for an [`InlineControl`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ControlKind {
    /// Boolean on/off switch (e.g. `night_light.enabled`, `bar.clock_24h`).
    Toggle,
    /// Bounded continuous/stepped slider (e.g. `night_light.night_k`, `Frost`).
    Slider {
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
        unit: &'static str,
    },
    /// Discrete multi-choice segmented control (e.g. `look.mode`, `look.contrast`).
    Segmented { choices: &'static [Choice] },
}

/// Typed descriptor attaching a live inline control to a settings [`Entry`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InlineControl {
    pub target: ControlTarget,
    pub kind: ControlKind,
    /// Compact label for the Grading Rail pod (falls back to `Entry::title` when empty).
    pub label: &'static str,
}

impl InlineControl {
    pub const fn toggle(key: &'static str) -> Self {
        Self {
            target: ControlTarget::Store(key),
            kind: ControlKind::Toggle,
            label: "",
        }
    }

    pub const fn slider(
        key: &'static str,
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
        unit: &'static str,
    ) -> Self {
        Self {
            target: ControlTarget::Store(key),
            kind: ControlKind::Slider {
                min,
                max,
                step,
                decimals,
                unit,
            },
            label: "",
        }
    }

    pub const fn segmented(key: &'static str, choices: &'static [Choice]) -> Self {
        Self {
            target: ControlTarget::Store(key),
            kind: ControlKind::Segmented { choices },
            label: "",
        }
    }

    pub const fn glass(field: posture_ui::glass::TuningField) -> Self {
        let (min, max, step) = field.range();
        Self {
            target: ControlTarget::Glass(field),
            kind: ControlKind::Slider {
                min,
                max,
                step,
                decimals: field.decimals(),
                unit: field.unit(),
            },
            label: field.label(),
        }
    }

    pub const fn with_label(mut self, label: &'static str) -> Self {
        self.label = label;
        self
    }
}

/// One searchable row of a settings tab.
#[derive(Debug, Clone, Copy)]
pub struct Entry {
    /// The group's overline, as `form::section_box` was given it.
    pub group: &'static str,
    /// The row's gutter label; empty for the group as a whole (a grid, a
    /// canvas: something with no one row).
    pub title: &'static str,
    /// What the row does, in a line. Shown under the result and searched,
    /// at a lower weight than the title.
    pub subtitle: &'static str,
    /// Other words for it. A phrase counts as its words, and as a phrase
    /// when the whole query is that phrase.
    pub keywords: &'static [&'static str],
    /// The settings the row edits, by dotted key (`schema::Settings::get`),
    /// so settings can mark it when the file changes it from the system's
    /// and put the system's back. Empty for a row that edits nothing in the
    /// settings file: glass (its own file), the displays (sway's state), a
    /// grid or a list.
    pub keys: &'static [&'static str],
    /// Optional live inline control for the Helm DaVinci Grading Rail.
    pub control: Option<InlineControl>,
}

/// An entry, in the tables' own shorthand.
pub const fn row(
    group: &'static str,
    title: &'static str,
    subtitle: &'static str,
    keywords: &'static [&'static str],
) -> Entry {
    Entry {
        group,
        title,
        subtitle,
        keywords,
        keys: &[],
        control: None,
    }
}

impl Entry {
    /// The row edits `keys` (see [`Entry::keys`]).
    pub const fn keys(self, keys: &'static [&'static str]) -> Entry {
        Entry { keys, ..self }
    }

    /// Attach a typed [`InlineControl`] for live inline grading.
    pub const fn control(self, control: InlineControl) -> Entry {
        Entry {
            control: Some(control),
            ..self
        }
    }

    /// Shorthand for a boolean store-backed [`ControlKind::Toggle`].
    pub const fn toggle(self, key: &'static str) -> Entry {
        self.control(InlineControl::toggle(key))
    }

    /// Shorthand for a numeric store-backed [`ControlKind::Slider`].
    pub const fn slider(
        self,
        key: &'static str,
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
        unit: &'static str,
    ) -> Entry {
        self.control(InlineControl::slider(key, min, max, step, decimals, unit))
    }

    /// Shorthand for a discrete store-backed [`ControlKind::Segmented`].
    pub const fn segmented(self, key: &'static str, choices: &'static [Choice]) -> Entry {
        self.control(InlineControl::segmented(key, choices))
    }

    /// Shorthand for a `glass.json` [`posture_ui::glass::TuningField`] slider.
    pub const fn glass_slider(self, field: posture_ui::glass::TuningField) -> Entry {
        self.control(InlineControl::glass(field))
    }
}

/// The entries of `entries` that `keep` passes, for a tab whose rows depend
/// on the machine. Kept for the life of the process, as the tables are:
/// call it once per tab.
pub fn only(entries: &'static [Entry], keep: impl Fn(&Entry) -> bool) -> &'static [Entry] {
    entries
        .iter()
        .copied()
        .filter(keep)
        .collect::<Vec<_>>()
        .leak()
}

/// One settings tab as the index sees it.
#[derive(Debug, Clone, Copy)]
pub struct Tab {
    /// The pane's stack name (`settings::PANES`).
    pub name: &'static str,
    /// The pane's title, the first step of a hit's path.
    pub title: &'static str,
    /// The pane's `SEARCH` table.
    pub entries: &'static [Entry],
}

static TABS: std::sync::OnceLock<Vec<Tab>> = std::sync::OnceLock::new();

/// Install the settings tabs the index searches. The settings window does
/// it (`settings::install_search`) before anything queries; until then the
/// index holds the panel's sections only. A second call changes nothing.
pub fn install(tabs: Vec<Tab>) {
    let _ = TABS.set(tabs);
}

/// The installed tabs.
pub fn tabs() -> &'static [Tab] {
    TABS.get().map(Vec::as_slice).unwrap_or(&[])
}

/// A section of the panel a query can land on, by its omnibox prefix
/// (`panel::ROUTES`).
#[derive(Debug, Clone, Copy)]
pub struct Quick {
    pub prefix: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub keywords: &'static [&'static str],
}

pub const QUICK: &[Quick] = &[
    Quick {
        prefix: ":wifi",
        title: "Wi-Fi",
        subtitle: "Networks, VPN and the connection in use",
        keywords: &[
            "wifi",
            "wireless",
            "wlan",
            "network",
            "internet",
            "vpn",
            "wireguard",
            "hotspot",
            "ssid",
        ],
    },
    Quick {
        prefix: ":audio",
        title: "Audio output",
        subtitle: "Speakers, headphones and the microphone",
        keywords: &[
            "audio",
            "sound",
            "speaker",
            "speakers",
            "headphones",
            "output device",
            "sink",
            "microphone",
            "mic",
            "input",
            "volume",
        ],
    },
    Quick {
        prefix: ":bt",
        title: "Bluetooth",
        subtitle: "Pair and connect devices",
        keywords: &[
            "bluetooth",
            "pair",
            "pairing",
            "headphones",
            "earbuds",
            "headset",
            "mouse",
            "keyboard",
            "devices",
        ],
    },
];

/// Where a hit goes when it is activated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A row (or a group) of a settings tab: `(tab, group, title)`.
    Row(&'static str, &'static str, &'static str),
    /// A panel section, by its omnibox prefix.
    Page(&'static str),
}

impl Target {
    /// The launcher row's identifier: a prefix for a page, and the three
    /// strings of a row joined by tabs (none of them holds one).
    pub fn id(&self) -> String {
        match self {
            Target::Page(prefix) => (*prefix).to_string(),
            Target::Row(tab, group, title) => format!("{tab}\t{group}\t{title}"),
        }
    }

    /// The target an identifier names, if it is one of the installed
    /// index's.
    pub fn from_id(id: &str) -> Option<Target> {
        Self::from_id_in(tabs(), id)
    }

    /// The target an identifier names among `tabs` and the panel's sections.
    pub fn from_id_in(tabs: &[Tab], id: &str) -> Option<Target> {
        if id.starts_with(':') {
            return QUICK
                .iter()
                .find(|q| q.prefix == id)
                .map(|q| Target::Page(q.prefix));
        }
        let mut parts = id.split('\t');
        let (tab, group, title) = (parts.next()?, parts.next()?, parts.next()?);
        tabs.iter()
            .filter(|t| t.name == tab)
            .flat_map(|t| t.entries.iter().map(move |e| (t.name, e)))
            .find(|(_, e)| e.group == group && e.title == title)
            .map(|(t, e)| Target::Row(t, e.group, e.title))
    }
}

/// A query's match: where it goes, what the row says, and how well it
/// matched.
#[derive(Debug, Clone)]
pub struct Hit {
    pub target: Target,
    /// "Appearance › Mode".
    pub path: String,
    pub subtitle: &'static str,
    pub score: u32,
    /// Every query word is a whole word of the title or the keywords: the
    /// query names this setting, and the launcher lists it above the apps.
    pub clear: bool,
}

/// Lowercased words of `s`: split on anything not a letter or a digit, so
/// "Wi-Fi" is "wi" and "fi" and "24-hour" is "24" and "hour".
fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// What one entry is searched by, lowercased once.
struct Prepared {
    target: Target,
    path: String,
    subtitle: &'static str,
    title: Vec<String>,
    keywords: Vec<String>,
    /// Whole phrases: the title and each keyword, words joined by a space.
    phrases: Vec<String>,
    /// The tab's and the group's words.
    place: Vec<String>,
    /// The subtitle's words of three letters or more.
    subtitle_words: Vec<String>,
}

fn prepare(tabs: &[Tab]) -> Vec<Prepared> {
    let mut out = Vec::new();
    for tab in tabs {
        let tab_title = tab.title;
        for e in tab.entries {
            let title = if e.title.is_empty() { e.group } else { e.title };
            // A group named after its pane (Appearance › Appearance) is
            // said once: the path is where the row is, not a repetition.
            let mut path = tab_title.to_string();
            if !e.group.eq_ignore_ascii_case(tab_title) {
                path.push_str(" › ");
                path.push_str(e.group);
            }
            if !e.title.is_empty() {
                path.push_str(" › ");
                path.push_str(e.title);
            }
            let mut place = words(tab_title);
            place.extend(words(e.group));
            out.push(Prepared {
                target: Target::Row(tab.name, e.group, e.title),
                path,
                subtitle: e.subtitle,
                title: words(title),
                keywords: e.keywords.iter().flat_map(|k| words(k)).collect(),
                phrases: std::iter::once(title)
                    .chain(e.keywords.iter().copied())
                    .map(|p| words(p).join(" "))
                    .collect(),
                place,
                subtitle_words: words(e.subtitle)
                    .into_iter()
                    .filter(|w| w.chars().count() >= 3)
                    .collect(),
            });
        }
    }
    for q in QUICK {
        out.push(Prepared {
            target: Target::Page(q.prefix),
            path: format!("Panel › {}", q.title),
            subtitle: q.subtitle,
            title: words(q.title),
            keywords: q.keywords.iter().flat_map(|k| words(k)).collect(),
            phrases: std::iter::once(q.title)
                .chain(q.keywords.iter().copied())
                .map(|p| words(p).join(" "))
                .collect(),
            place: vec!["panel".to_string()],
            subtitle_words: words(q.subtitle)
                .into_iter()
                .filter(|w| w.chars().count() >= 3)
                .collect(),
        });
    }
    out
}

/// The searchable form of some tabs and the panel's sections.
pub struct Index {
    prepared: Vec<Prepared>,
}

impl Index {
    pub fn new(tabs: &[Tab]) -> Index {
        Index {
            prepared: prepare(tabs),
        }
    }

    /// The entries `query` finds, best first. Nothing under two characters,
    /// so a single letter does not list half the settings.
    pub fn find(&self, query: &str) -> Vec<Hit> {
        let qwords = words(query);
        let phrase = qwords.join(" ");
        if phrase.chars().count() < 2 {
            return Vec::new();
        }
        let mut hits: Vec<Hit> = self
            .prepared
            .iter()
            .filter_map(|p| {
                let (score, clear) = p.score(&qwords, &phrase)?;
                Some(Hit {
                    target: p.target.clone(),
                    path: p.path.clone(),
                    subtitle: p.subtitle,
                    score,
                    clear: clear && phrase.chars().count() >= 3,
                })
            })
            .collect();
        // Stable: equals keep the tables' order, which is the pane's.
        hits.sort_by_key(|h| std::cmp::Reverse(h.score));
        hits
    }
}

thread_local! {
    /// The installed tabs' index, built on the first query after
    /// [`install`] and kept: a few hundred short strings.
    static INSTALLED: std::cell::RefCell<Option<(usize, std::rc::Rc<Index>)>> =
        const { std::cell::RefCell::new(None) };
}

/// How one query word meets a list of words: the best of an exact word
/// (`exact`) and the start of one (`prefix`), or nothing.
fn meet(q: &str, ws: &[String], exact: u32, prefix: u32) -> u32 {
    ws.iter()
        .map(|w| {
            if w == q {
                exact
            } else if w.starts_with(q) {
                prefix
            } else {
                0
            }
        })
        .max()
        .unwrap_or(0)
}

impl Prepared {
    /// The launcher's local rule, the one pages match by (`sources::Page`):
    /// every query word starts a word of the entry. Each word scores by
    /// where it landed, the title highest and the subtitle lowest.
    fn score(&self, qwords: &[String], phrase: &str) -> Option<(u32, bool)> {
        let mut total = 0;
        let mut clear = true;
        for q in qwords {
            let title = meet(q, &self.title, 8, 5);
            let keyword = meet(q, &self.keywords, 7, 4);
            let place = meet(q, &self.place, 3, 2);
            let subtitle = meet(q, &self.subtitle_words, 2, 1);
            let best = title.max(keyword).max(place).max(subtitle);
            if best == 0 {
                return None;
            }
            clear &= title == 8 || keyword == 7;
            total += best;
        }
        // The whole query is the title or one of the keyword phrases.
        if self.phrases.iter().any(|p| p == phrase) {
            total += 6;
        }
        Some((total, clear))
    }
}

/// What the search says when `query` finds nothing: a pointer for the
/// words that name no one row, or the plain "try another word".
pub fn no_match_hint(query: &str) -> &'static str {
    let q = words(query).join(" ");
    if ["reset", "default", "defaults", "system default", "factory"]
        .iter()
        .any(|w| q.starts_with(w))
    {
        "Every pane has Reset to system at its foot"
    } else {
        "Try another word"
    }
}

/// The entries `query` finds in the installed index, best first.
pub fn find(query: &str) -> Vec<Hit> {
    let tabs = tabs();
    let index = INSTALLED.with(|cell| {
        let mut cell = cell.borrow_mut();
        match &*cell {
            Some((n, index)) if *n == tabs.len() => index.clone(),
            _ => {
                let index = std::rc::Rc::new(Index::new(tabs));
                *cell = Some((tabs.len(), index.clone()));
                index
            }
        }
    });
    index.find(query)
}

/// One resolved pod descriptor for the Grading Rail, pairing an
/// [`InlineControl`] with its display label and settings target id.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedControl {
    pub id: String,
    pub tab: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub subtitle: &'static str,
    pub control: InlineControl,
}

/// Look up the [`Tab`] and [`Entry`] named by a [`Target::id`] string.
pub fn entry_for_id(id: &str) -> Option<(&'static Tab, &'static Entry)> {
    entry_for_id_in(tabs(), id)
}

/// [`entry_for_id`] over an explicit `tabs` slice (for tests).
pub fn entry_for_id_in<'a>(tabs: &'a [Tab], id: &str) -> Option<(&'a Tab, &'a Entry)> {
    if id.starts_with(':') {
        return None;
    }
    let mut parts = id.split('\t');
    let (tab, group, title) = (parts.next()?, parts.next()?, parts.next()?);
    tabs.iter()
        .filter(|t| t.name == tab)
        .flat_map(|t| t.entries.iter().map(move |e| (t, e)))
        .find(|(_, e)| e.group == group && e.title == title)
}

/// Resolve up to `max` domain-coherent live [`InlineControl`] pods for a set
/// of matched setting target IDs (clear matches first, then sibling controls
/// from the primary match's group, then its tab).
///
/// Returns an empty list if none of the matched IDs carries an `InlineControl`
/// (e.g. a wallpaper gallery or monitor arrangement row that belongs in
/// `SettingsWindow` rather than the Grading Rail).
pub fn resolve_grading_controls(matched_ids: &[&str], max: usize) -> Vec<ResolvedControl> {
    resolve_grading_controls_in(tabs(), matched_ids, max)
}

/// [`resolve_grading_controls`] over an explicit `tabs` slice (for tests).
pub fn resolve_grading_controls_in(
    tabs: &[Tab],
    matched_ids: &[&str],
    max: usize,
) -> Vec<ResolvedControl> {
    if max == 0 {
        return Vec::new();
    }
    let mut out: Vec<ResolvedControl> = Vec::new();
    let mut push_entry = |tab: &Tab, e: &Entry| {
        if out.len() >= max {
            return;
        }
        let Some(control) = e.control else { return };
        if out.iter().any(|c| c.control.target == control.target) {
            return;
        }
        let label = if !control.label.is_empty() {
            control.label
        } else if !e.title.is_empty() {
            e.title
        } else {
            e.group
        };
        out.push(ResolvedControl {
            id: Target::Row(tab.name, e.group, e.title).id(),
            tab: tab.name,
            group: e.group,
            label,
            subtitle: e.subtitle,
            control,
        });
    };

    // 1. Primary anchor: highest-scored matched entry that carries an InlineControl.
    let matched_controls: Vec<(&Tab, &Entry)> = matched_ids
        .iter()
        .filter_map(|id| entry_for_id_in(tabs, id))
        .filter(|(_, entry)| entry.control.is_some())
        .collect();
    let Some(&(anchor_tab, anchor_entry)) = matched_controls.first() else {
        return Vec::new();
    };
    push_entry(anchor_tab, anchor_entry);

    // 2. Other matched entries in the same tab & group (keeps multi-word
    //    queries like "night light" coherent with "Night warmth").
    for &(tab, entry) in &matched_controls[1..] {
        if tab.name == anchor_tab.name && entry.group == anchor_entry.group {
            push_entry(tab, entry);
        }
    }

    // 3. Sibling controls in the same group (e.g. Glass › Material: Frost,
    //    Clarity, Refraction, Dispersion; Appearance: Mode, Contrast, Neutral).
    for e in anchor_tab.entries {
        if e.group == anchor_entry.group {
            push_entry(anchor_tab, e);
        }
    }

    // 4. Other matched entries in the same tab.
    for &(tab, entry) in &matched_controls[1..] {
        if tab.name == anchor_tab.name && entry.group != anchor_entry.group {
            push_entry(tab, entry);
        }
    }

    // 5. Remaining sibling controls in the same tab to fill 3–4 coherent pods.
    for e in anchor_tab.entries {
        if e.group != anchor_entry.group {
            push_entry(anchor_tab, e);
        }
    }

    // 6. Cross-tab matched controls only if the tab itself had fewer than `max`.
    for &(tab, entry) in &matched_controls[1..] {
        if tab.name != anchor_tab.name {
            push_entry(tab, entry);
        }
    }

    out
}

/// The check each pane's test runs on its own table and source: every
/// entry names a group and a row the pane builds, and every row the pane
/// builds has an entry. `loose_groups` are groups whose overline is not a
/// literal in the source (Displays titles a group by its output).
pub mod anchors {
    use super::{ControlKind, ControlTarget, Entry};

    /// The source before its `SEARCH` table, so an entry cannot vouch for
    /// itself.
    fn code(src: &str) -> &str {
        match src.find("const SEARCH") {
            Some(i) => &src[..i],
            None => src,
        }
    }

    pub fn check(tab: &str, entries: &[Entry], sources: &[&str], loose_groups: &[&str]) {
        assert!(!entries.is_empty(), "the {tab} tab has no search table");
        let src: String = sources.iter().map(|s| code(s)).collect();
        let src = src.as_str();
        let defaults = posture_model::store::Settings::default();
        for e in entries {
            if !loose_groups.contains(&e.group) {
                assert!(
                    src.contains(&format!("\"{}\"", e.group)),
                    "{tab}: no group \"{}\" in the pane",
                    e.group
                );
            }
            if !e.title.is_empty() {
                assert!(
                    src.contains(&format!("\"{}\"", e.title)),
                    "{tab} › {}: no row \"{}\" in the pane",
                    e.group,
                    e.title
                );
            }
            assert!(!e.subtitle.is_empty(), "{tab} › {}: no subtitle", e.title);
            assert!(
                !e.group.contains('\t') && !e.title.contains('\t'),
                "a tab would break the id"
            );
            if let Some(ctrl) = e.control {
                check_control(tab, e, ctrl, &defaults);
            }
        }
        // The labelled rows: the first string argument of each row helper.
        // Rows built from a table (`timer.label`) are covered by the table's
        // `label: "…"` lines.
        let mut labels = Vec::new();
        for source in sources {
            let src = code(source);
            for needle in [
                "switch_row(\n            \"",
                "switch_row(\"",
                "dropdown_row(\n            \"",
                "dropdown_row(\"",
                "scale_row(\n            \"",
                "kind_row(\"",
                "time_row(\n            \"",
                "label: \"",
            ] {
                let mut rest = src;
                while let Some(i) = rest.find(needle) {
                    rest = &rest[i + needle.len()..];
                    let end = rest.find('"').unwrap();
                    labels.push(&rest[..end]);
                }
            }
        }
        // A page with no settings rows (System) indexes its groups only.
        let groups_only = entries.iter().all(|e| e.title.is_empty());
        assert!(!labels.is_empty() || groups_only, "{tab}: no rows found");
        for label in labels {
            assert!(
                entries.iter().any(|e| e.title == label),
                "{tab}: the row \"{label}\" is not in its SEARCH table"
            );
        }
    }

    fn check_control(
        tab: &str,
        e: &Entry,
        ctrl: super::InlineControl,
        defaults: &posture_model::store::Settings,
    ) {
        let name = format!("{tab} › {} › {}", e.group, e.title);
        match ctrl.kind {
            ControlKind::Toggle => match ctrl.target {
                ControlTarget::Store(key) => {
                    let val = defaults
                        .get(key)
                        .unwrap_or_else(|| panic!("{name}: toggle key `{key}` is not in Settings"));
                    assert!(
                        val.is_boolean(),
                        "{name}: toggle key `{key}` is not a boolean ({val})"
                    );
                    let mut probe = defaults.clone();
                    probe
                        .set(key, serde_json::Value::Bool(!val.as_bool().unwrap()))
                        .unwrap_or_else(|err| panic!("{name}: toggle `{key}` set failed: {err}"));
                }
                ControlTarget::Glass(field) => {
                    panic!("{name}: glass field `{field:?}` cannot be a Toggle");
                }
            },
            ControlKind::Slider { min, max, step, .. } => {
                assert!(
                    min.is_finite()
                        && max.is_finite()
                        && step.is_finite()
                        && min < max
                        && step > 0.0,
                    "{name}: invalid slider range {min}..{max} step {step}"
                );
                if let ControlTarget::Store(key) = ctrl.target {
                    let val = defaults
                        .get(key)
                        .unwrap_or_else(|| panic!("{name}: slider key `{key}` is not in Settings"));
                    assert!(
                        val.is_number(),
                        "{name}: slider key `{key}` is not numeric ({val})"
                    );
                    let mut probe = defaults.clone();
                    let sample = if val.is_u64() || val.is_i64() {
                        serde_json::json!(min.round() as i64)
                    } else {
                        serde_json::json!(min)
                    };
                    probe
                        .set(key, sample)
                        .unwrap_or_else(|err| panic!("{name}: slider `{key}` set failed: {err}"));
                }
            }
            ControlKind::Segmented { choices } => {
                assert!(
                    choices.len() >= 2,
                    "{name}: segmented control needs at least 2 choices"
                );
                match ctrl.target {
                    ControlTarget::Store(key) => {
                        let val = defaults.get(key).unwrap_or_else(|| {
                            panic!("{name}: segmented key `{key}` is not in Settings")
                        });
                        assert!(
                            val.is_string(),
                            "{name}: segmented key `{key}` is not a string enum ({val})"
                        );
                        for ch in choices {
                            assert!(!ch.label.is_empty(), "{name}: empty segmented label");
                            let mut probe = defaults.clone();
                            probe
                                .set(key, serde_json::Value::String(ch.value.to_string()))
                                .unwrap_or_else(|err| {
                                    panic!(
                                        "{name}: choice `{}` (`{}`) rejected for `{key}`: {err}",
                                        ch.label, ch.value
                                    )
                                });
                        }
                    }
                    ControlTarget::Glass(field) => {
                        panic!("{name}: glass field `{field:?}` cannot be Segmented");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &[Tab] = &[Tab {
        name: "look",
        title: "Appearance",
        entries: &[
            row(
                "Appearance",
                "Mode",
                "Dark, light or by the sun",
                &["dark", "theme"],
            ),
            row(
                "Motion",
                "Launch zoom",
                "Windows grow from where they start",
                &[],
            ),
        ],
    }];

    #[test]
    fn an_id_goes_back_to_its_target() {
        let index = Index::new(FIXTURE);
        for hit in index.find("mode").into_iter().chain(index.find("wifi")) {
            assert_eq!(
                Target::from_id_in(FIXTURE, &hit.target.id()),
                Some(hit.target)
            );
        }
        assert_eq!(Target::from_id_in(FIXTURE, "look\tNope\tMode"), None);
        assert_eq!(Target::from_id_in(FIXTURE, ":nothing"), None);
    }

    #[test]
    fn a_group_named_after_its_pane_is_said_once() {
        let index = Index::new(FIXTURE);
        assert_eq!(index.find("dark")[0].path, "Appearance › Mode");
        assert_eq!(
            index.find("zoom")[0].path,
            "Appearance › Motion › Launch zoom"
        );
    }

    #[test]
    fn a_query_needs_two_characters_and_every_word() {
        let index = Index::new(FIXTURE);
        assert!(index.find("x").is_empty());
        assert!(index.find("dark zebra").is_empty());
        assert!(index.find("dark")[0].clear);
        assert!(!index.find("dar")[0].clear);
    }

    /// "reset" and "default" name no row: every pane has one. The empty
    /// search says where it is instead of "try another word".
    #[test]
    fn reset_says_where_it_is() {
        assert_eq!(
            no_match_hint("Reset"),
            "Every pane has Reset to system at its foot"
        );
        assert_eq!(
            no_match_hint("default"),
            "Every pane has Reset to system at its foot"
        );
        assert_eq!(no_match_hint("zzzq"), "Try another word");
    }

    #[test]
    fn grading_controls_resolve_matched_then_group_then_tab_siblings() {
        use posture_ui::glass::TuningField;
        const MODES: &[Choice] = &[Choice::new("Dark", "dark"), Choice::new("Light", "light")];
        const TABS: &[Tab] = &[Tab {
            name: "glass",
            title: "Glass",
            entries: &[
                row("Presets", "", "Presets", &[]),
                row("Material", "Clarity", "Body fill", &[]).glass_slider(TuningField::Clarity),
                row("Material", "Frost", "Blur", &["blur"]).glass_slider(TuningField::Frost),
                row("Material", "Refraction", "Bend", &[]).glass_slider(TuningField::Refraction),
                row("Material", "Bevel", "Edge", &[]).glass_slider(TuningField::Bevel),
                row("Appearance", "Mode", "Dark or light", &["dark"]).segmented("look.mode", MODES),
            ],
        }];

        // Non-control row returns empty (keeps Triptych instead of empty rail).
        assert!(resolve_grading_controls_in(TABS, &["glass\tPresets\t"], 4).is_empty());

        // Matching Frost puts Frost first, then fills with group siblings.
        let pods = resolve_grading_controls_in(TABS, &["glass\tMaterial\tFrost"], 4);
        assert_eq!(pods.len(), 4);
        assert_eq!(pods[0].label, "Frost");
        assert_eq!(pods[1].label, "Clarity");
        assert_eq!(pods[2].label, "Refraction");
        assert_eq!(pods[3].label, "Bevel");
    }
}
