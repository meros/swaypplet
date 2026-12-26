//! The Helm's displays page: what you do to the displays now. The night
//! light on or off, a saved layout applied, and what is connected. How the
//! displays are arranged, the profiles kept, and how warm the night is are
//! configured once, in settings (Displays, Appearance), which the page's
//! last row opens.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{Box, Label};

use posture_base_core::spawn::spawn_work;
use posture_devices as devices;
use posture_devices::DeviceKey;
use posture_displays as displays;
use posture_model::{
    store,
    store::{NightLight, NightSchedule},
};
use posture_ui::ui;
use posture_ui::ui::icons;

// ── Data types ────────────────────────────────────────────────────────────────

/// One output as the section shows it, from sway's `get_outputs` over the
/// app's own IPC connection (no `swaymsg` process per refresh).
#[derive(Debug, Clone, PartialEq)]
struct OutputInfo {
    name: String,
    active: bool,
    /// Width, height and refresh in mHz; absent for disabled outputs.
    mode: Option<(i32, i32, i32)>,
    scale: Option<f64>,
    /// "Make Model", when sway knows them.
    product: Option<String>,
    /// The automatic name and the key a given one is stored under
    /// (`naming::display`).
    label: String,
    key: String,
}

impl OutputInfo {
    /// The name the person gave this screen, else the automatic one. Main
    /// thread only.
    fn shown_name(&self) -> String {
        devices::display_name(Some(&DeviceKey::Display(self.key.clone())), &self.label)
    }
}

// ── Backend helpers ───────────────────────────────────────────────────────────

/// sway's outputs. Blocking (one IPC round trip); call from a worker.
fn get_outputs() -> Vec<OutputInfo> {
    let outputs = match posture_base_core::sway::ipc::connect().and_then(|mut c| c.get_outputs()) {
        Ok(o) => o,
        Err(e) => {
            log::warn!("display: get_outputs: {e}");
            return Vec::new();
        }
    };
    outputs
        .into_iter()
        .map(|o| OutputInfo {
            label: posture_base_core::naming::display::auto_name(&o.name, &o.make, &o.model),
            key: posture_base_core::naming::display::key(&o.name, &o.make, &o.model, &o.serial),
            product: Some(format!("{} {}", o.make, o.model))
                .filter(|p| !p.trim().is_empty() && !p.contains("Unknown")),
            mode: o.current_mode.map(|m| (m.width, m.height, m.refresh)),
            scale: o.scale,
            active: o.active,
            name: o.name,
        })
        .collect()
}

/// "2880×1800 @ 60 Hz · scale 2" for an active output, "Off" otherwise.
fn describe(o: &OutputInfo) -> String {
    let Some((w, h, mhz)) = o.mode.filter(|m| m.0 > 0 && m.1 > 0) else {
        return "Off".to_string();
    };
    let mut s = format!("{w}×{h}");
    if mhz > 0 {
        s.push_str(&format!(" @ {} Hz", (mhz + 500) / 1000));
    }
    if let Some(scale) = o.scale.filter(|s| (*s - 1.0).abs() > 1e-6) {
        s.push_str(&format!(" · scale {}", trim(scale)));
    }
    s
}

/// A scale without trailing zeros: 2, 1.5, 1.25.
fn trim(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

// ── Outputs ───────────────────────────────────────────────────────────────────

/// One output, read only: what it is and what it runs at. Turning one on or
/// off is arranging them, which settings does with the layout in view.
fn output_row(output: &OutputInfo) -> Box {
    // The connector and the product go under the name, where they stay
    // findable.
    let mut subtitle = vec![output.name.clone()];
    subtitle.extend(output.product.iter().map(|p| p.trim().to_string()));
    subtitle.push(describe(output));
    let name = output.shown_name();
    let r = ui::row(icons::DISPLAY, &name, &subtitle.join(" · "));
    let key = DeviceKey::Display(output.key.clone());
    r.end.append(&crate::rename::button(
        &r.title,
        move || name.clone(),
        &output.label,
        move |name| devices::rename(&key, &name),
    ));
    r.root
}

/// Clear `list` and rebuild it from pre-fetched output data.
fn populate_output_list_with_data(list: &Box, outputs: &[OutputInfo]) {
    ui::clear_children(&list);
    for output in outputs {
        list.append(&output_row(output));
    }
}

// ── Profiles ──────────────────────────────────────────────────────────────────

/// One profile: what it is to the displays now, and what can be done to it.
fn profile_row(name: &str, current: bool, fits: bool, first: bool, icon: bool) -> Box {
    let state = if current {
        "On screen"
    } else if fits {
        "Fits these displays"
    } else {
        "For other displays"
    };
    let r = ui::row(if icon { icons::DISPLAY_PROFILE } else { "" }, name, state);
    if fits && !current {
        let apply = ui::button_with(
            ui::Face::Label("Apply"),
            ui::Kind::Secondary,
            ui::Size::Small,
        );
        let n = name.to_string();
        apply.connect_clicked(move |_| displays::apply(&n));
        r.end.append(&apply);
    }
    if !first {
        let raise = ui::button_with(
            ui::Face::Glyph {
                glyph: icons::RAISE,
                tooltip: "Match before the profile above",
            },
            ui::Kind::Flat,
            ui::Size::Small,
        );
        let n = name.to_string();
        raise.connect_clicked(move |_| displays::raise(&n));
        r.end.append(&raise);
    }
    let delete = ui::button_with(
        ui::Face::Glyph {
            glyph: icons::CLOSE,
            tooltip: "Delete this profile",
        },
        ui::Kind::Flat,
        ui::Size::Small,
    );
    let n = name.to_string();
    // A saved layout cannot be put back: the first press asks.
    ui::arm(&delete, "Delete?", move |_| displays::delete(&n));
    r.end.append(&delete);
    r.root
}

/// The profiles a click can put on screen now: those that fit these
/// displays, with Apply, and the one on screen, marked. Ordering, deleting
/// and saving them is the Displays settings pane's (`fill_profiles`). The
/// group hides when there is nothing to pick, or no output management.
fn populate_picks(group: &Box, list: &Box) {
    ui::clear_children(&list);
    let view = displays::view();
    let mut any = false;
    for (name, fits) in &view.profiles {
        let current = view.current.as_deref() == Some(name.as_str());
        if !(current || *fits) {
            continue;
        }
        any = true;
        let r = ui::row(
            icons::DISPLAY_PROFILE,
            name,
            if current {
                "On screen"
            } else {
                "Fits these displays"
            },
        );
        if !current {
            let apply = ui::button_with(
                ui::Face::Label("Apply"),
                ui::Kind::Secondary,
                ui::Size::Small,
            );
            let n = name.clone();
            apply.connect_clicked(move |_| displays::apply(&n));
            r.end.append(&apply);
        }
        list.append(&r.root);
    }
    group.set_visible(view.available && any);
}

/// Fill `list` with the profiles, one row each with Apply, raise and
/// delete; the Displays settings tab shows the same list. False when the
/// compositor offers no output management, where profiles do nothing.
///
/// `icon`: the glyph at each row's start. The settings pane's rows have
/// none, so they read in its label column.
pub fn fill_profiles(list: &Box, icon: bool) -> bool {
    ui::clear_children(&list);
    let view = displays::view();
    if view.profiles.is_empty() {
        let empty = ui::row(
            if icon { icons::DISPLAY_PROFILE } else { "" },
            "No profiles",
            "Save this layout to restore it when these displays connect",
        );
        list.append(&empty.root);
    }
    for (i, (name, fits)) in view.profiles.iter().enumerate() {
        let current = view.current.as_deref() == Some(name.as_str());
        list.append(&profile_row(name, current, *fits, i == 0, icon));
    }
    view.available
}

/// A name entry and "Save current layout": the layout on screen becomes a
/// profile of that name, at the top of the list.
pub fn save_row(label: &str) -> Box {
    let save = ui::hbox(2);
    let name = gtk4::Entry::new();
    name.set_placeholder_text(Some("Profile name"));
    name.set_hexpand(true);
    ui::entry::adopt(&name, ui::FieldSize::Normal);
    let save_btn = ui::button_with(ui::Face::Label(label), ui::Kind::Secondary, ui::Size::Small);
    // Enter reaches the entry through its argument and the button holds it
    // weakly: the entry's handler holding the entry was a cycle that kept
    // the row alive after its pane.
    fn save_now(name: &gtk4::Entry) {
        let text = name.text();
        if !text.trim().is_empty() {
            displays::save_current(&text);
            name.set_text("");
        }
    }
    {
        let name = name.downgrade();
        save_btn.connect_clicked(move |_| {
            if let Some(name) = name.upgrade() {
                save_now(&name);
            }
        });
    }
    name.connect_activate(save_now);
    save.append(&name);
    save.append(&save_btn);
    save
}

// ── DisplaySection ────────────────────────────────────────────────────────────

/// What "Arrange displays…" runs, once the Helm has said.
type OnArrange = Rc<RefCell<Option<std::boxed::Box<dyn Fn()>>>>;

pub struct DisplaySection {
    section: ui::Section,
    output_list: Box,
    /// What "Arrange displays…" opens: the Displays settings pane, set by
    /// the Helm (`set_on_arrange`).
    on_arrange: OnArrange,
}

impl DisplaySection {
    pub fn new() -> Self {
        let section = ui::section(icons::DISPLAY, "Displays", "");
        ui::glyph::adopt(&section.icon, ui::Text::Title, ui::Tone::Fg);
        let output_list = ui::vbox(1);

        // ── Night light: on or off now; how warm is Appearance's ──────────────
        let current = store::current().night_light();
        let (on_row, on) = ui::switch_row("Night light", night_when(current.schedule));
        on.set_active(current.enabled);
        on.connect_active_notify(|s| {
            let on = s.is_active();
            store::edit::<NightLight>(|n| n.enabled = on);
        });
        {
            // A change from elsewhere (the deck tile, the settings file, the
            // CLI) moves the switch; the handler above then writes back what
            // is already there, which the store drops.
            let (on, when) = (on.clone(), on_row.subtitle.clone());
            store::watch(&section.root, move |_| {
                let n = store::current().night_light();
                if on.is_active() != n.enabled {
                    on.set_active(n.enabled);
                }
                when.set_label(night_when(n.schedule));
            });
        }

        // ── Profiles to apply ─────────────────────────────────────────────────
        let profiles = ui::group(1);
        let profiles_head = ui::heading("Profiles");
        profiles_head.set_halign(gtk4::Align::Start);
        profiles_head.add_css_class("display-group-head");
        profiles.append(&profiles_head);
        let profile_list = ui::vbox(1);
        profiles.append(&profile_list);
        populate_picks(&profiles, &profile_list);

        let outputs = ui::group(1);
        let outputs_head = ui::heading("Connected");
        outputs_head.set_halign(gtk4::Align::Start);
        outputs_head.add_css_class("display-group-head");
        outputs.append(&outputs_head);
        outputs.append(&output_list);

        // ── Arrange displays…: the settings pane ─────────────────────────────
        let on_arrange: OnArrange = Rc::default();
        let arrange = ui::row(
            icons::DISPLAY,
            "Arrange displays…",
            "Layout, scale, profiles and night warmth",
        );
        let open = ui::button_with(
            ui::Face::Label("Open"),
            ui::Kind::Secondary,
            ui::Size::Small,
        );
        {
            let on_arrange = on_arrange.clone();
            open.connect_clicked(move |_| {
                if let Some(f) = on_arrange.borrow().as_ref() {
                    f();
                }
            });
        }
        arrange.end.append(&open);

        let detail_box = ui::vbox(3);
        detail_box.append(&on_row.root);
        detail_box.append(&profiles);
        detail_box.append(&outputs);
        detail_box.append(&arrange.root);
        section.body.append(&detail_box);

        let display = Self {
            section,
            output_list,
            on_arrange,
        };

        // Every observer below holds widgets inside the section, never its
        // root, and is tied to the root.
        {
            // The outputs or the profiles changed: the list, the rows and the
            // summary follow. Only on a change; nothing polls.
            let output_list = display.output_list.clone();
            let summary = display.section.summary.clone();
            displays::watch(&display.section.root, move |_| {
                populate_picks(&profiles, &profile_list);
                refresh_outputs(&output_list, &summary);
            });
        }
        {
            // A screen renamed here or in settings.
            let output_list = display.output_list.clone();
            let summary = display.section.summary.clone();
            devices::watch(&display.section.root, move |_| {
                refresh_outputs(&output_list, &summary)
            });
        }

        display.refresh();
        display
    }

    /// What "Arrange displays…" does: open the Displays settings pane.
    pub fn set_on_arrange(&self, f: impl Fn() + 'static) {
        *self.on_arrange.borrow_mut() = Some(std::boxed::Box::new(f));
    }

    /// Read the outputs again (on a worker) and rebuild the list and the
    /// summary.
    pub fn refresh(&self) {
        refresh_outputs(&self.output_list, &self.section.summary);
    }

    /// Switch into page mode: the body alone, open at once.
    pub fn expand_for_page(&self) {
        self.section.show_as_page();
    }

    /// Return a reference to the root widget for embedding in the panel.
    pub fn widget(&self) -> &Box {
        &self.section.root
    }
}

/// Re-query the outputs off the main thread, then rebuild the list and the
/// summary: the profile on screen, and how many displays.
fn refresh_outputs(output_list: &Box, summary_text: &Label) {
    let (output_list, summary_text) = (output_list.downgrade(), summary_text.downgrade());
    spawn_work(get_outputs, move |outputs| {
        let (Some(output_list), Some(summary_text)) =
            (output_list.upgrade(), summary_text.upgrade())
        else {
            return;
        };
        populate_output_list_with_data(&output_list, &outputs);

        let active_count = outputs.iter().filter(|o| o.active).count();
        let summary = match active_count {
            0 => "No displays".to_string(),
            1 => outputs
                .iter()
                .find(|o| o.active)
                .map(OutputInfo::shown_name)
                .unwrap_or_default(),
            n => format!("{n} displays"),
        };
        let summary = match displays::view().current {
            Some(profile) => format!("{profile} · {summary}"),
            None => summary,
        };
        summary_text.set_label(&summary);
    });
}

/// The night light's schedule, in words.
fn night_when(schedule: NightSchedule) -> &'static str {
    match schedule {
        NightSchedule::Sun => "Warm from dusk to dawn",
        NightSchedule::Always => "Warm all day",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(mode: Option<(i32, i32, i32)>, scale: Option<f64>) -> OutputInfo {
        OutputInfo {
            name: "eDP-1".into(),
            active: mode.is_some(),
            mode,
            scale,
            product: None,
            label: "Built-in display".into(),
            key: "builtin|eDP-1".into(),
        }
    }

    /// The settings pane's "Save as profile" row: the entry's Enter once
    /// held the entry itself, so the row outlived its pane.
    #[test]
    fn the_save_row_is_freed() {
        posture_ui::gtk_test::run("save row freed", || {
            posture_ui::gtk_test::assert_freed("save row", save_row("Save"));
        });
    }

    /// The outputs are rebuilt on every change: a row, its Rename included,
    /// must go when the list lets go of it.
    #[test]
    fn an_output_row_is_freed() {
        posture_ui::gtk_test::run("output row freed", || {
            let list = ui::vbox(1);
            populate_output_list_with_data(&list, &[out(Some((1920, 1080, 60000)), None)]);
            let first = posture_ui::gtk_test::watch(&list.first_child().expect("a row"));
            populate_output_list_with_data(&list, &[out(None, None)]);
            first.assert_gone("the output row the rebuild let go of");
            posture_ui::gtk_test::assert_freed("output list", list);
        });
    }

    #[test]
    fn the_profile_rows_are_freed() {
        posture_ui::gtk_test::run("profile rows freed", || {
            let list = ui::vbox(1);
            fill_profiles(&list, true);
            let first = posture_ui::gtk_test::watch(&list.first_child().expect("a row"));
            fill_profiles(&list, true);
            first.assert_gone("the profile row the rebuild let go of");
            posture_ui::gtk_test::assert_freed("profile list", list);
        });
    }

    #[test]
    fn an_output_is_described_with_its_scale_only_when_scaled() {
        assert_eq!(
            describe(&out(Some((2880, 1800, 60001)), Some(2.0))),
            "2880×1800 @ 60 Hz · scale 2"
        );
        assert_eq!(
            describe(&out(Some((3840, 2160, 60000)), Some(1.5))),
            "3840×2160 @ 60 Hz · scale 1.5"
        );
        assert_eq!(
            describe(&out(Some((1920, 1080, 144000)), Some(1.0))),
            "1920×1080 @ 144 Hz"
        );
        assert_eq!(describe(&out(None, None)), "Off");
        // A headless output reports no refresh: no "@ 0 Hz".
        assert_eq!(describe(&out(Some((1000, 900, 0)), Some(1.0))), "1000×900");
    }
}
