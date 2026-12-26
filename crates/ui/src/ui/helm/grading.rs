//! DaVinci Grading Rail chrome for Aperture Phase V3:
//! - [`grading_rail`]: bottom `16 px` floating glass rail holding 3–4 live
//!   [`GradingPod`] controls plus the Compare (Before) hold/toggle button and
//!   open-settings shortcut.
//! - [`grading_pod`]: recessed tactile pod with label, tabular live readout,
//!   `Alt+1..4` keycap badge, and control slot (Slider, Toggle, or Segmented).
//! - [`grading_segmented`]: compact horizontal pill selector inside a pod.

use gtk4::prelude::*;

use super::viewfinder::alt_keycap;
use crate::ui::card::{self, Card};
use crate::ui::class::toggle;
use crate::ui::{hbox, separator, vbox};

/// Bottom `16 px` DaVinci Grading Rail (`Card::Floating`) mounted in
/// `SpatialStage`.
#[derive(Clone)]
pub struct GradingRailCard {
    pub root: gtk4::Box,
    pub pods: gtk4::Box,
    pub compare_btn: gtk4::Button,
    pub compare_title: gtk4::Label,
    pub compare_hint: gtk4::Label,
    pub open_btn: gtk4::Button,
}

/// Construct the bottom DaVinci Grading Rail (`Card::Floating`).
pub fn grading_rail() -> GradingRailCard {
    let root = hbox(3);
    root.set_widget_name("grading-rail");
    card::adopt(&root, Card::Floating);
    root.add_css_class("ui-grading-rail");
    root.set_valign(gtk4::Align::Fill);

    let pods = hbox(3);
    pods.add_css_class("ui-grading-pods");
    pods.set_hexpand(true);
    pods.set_homogeneous(true);
    pods.set_valign(gtk4::Align::Fill);

    let divider = separator(gtk4::Orientation::Vertical);

    let actions = hbox(2);
    actions.add_css_class("ui-grading-actions");
    actions.set_valign(gtk4::Align::Center);

    let cmp_inner = vbox(0);
    cmp_inner.set_valign(gtk4::Align::Center);
    cmp_inner.set_halign(gtk4::Align::Center);

    let compare_title = gtk4::Label::new(Some("󰔎 Before"));
    compare_title.add_css_class("ui-grading-compare-title");
    compare_title.set_halign(gtk4::Align::Center);

    let compare_hint = gtk4::Label::new(Some("Hold · Alt+B"));
    compare_hint.add_css_class("ui-grading-compare-hint");
    compare_hint.set_halign(gtk4::Align::Center);

    cmp_inner.append(&compare_title);
    cmp_inner.append(&compare_hint);

    let compare_btn = gtk4::Button::new();
    compare_btn.set_child(Some(&cmp_inner));
    compare_btn.add_css_class("ui-grading-compare");
    compare_btn.set_focusable(false);
    compare_btn.set_cursor_from_name(Some("pointer"));
    compare_btn.set_tooltip_text(Some(
        "Hold or click to compare against the pre-rail snapshot (Alt+B)",
    ));

    let open_btn = gtk4::Button::with_label("↗");
    open_btn.add_css_class("ui-grading-open");
    open_btn.set_focusable(false);
    open_btn.set_valign(gtk4::Align::Center);
    open_btn.set_cursor_from_name(Some("pointer"));
    open_btn.set_tooltip_text(Some("Open full Settings pane (Shift+Enter)"));

    actions.append(&compare_btn);
    actions.append(&open_btn);

    root.append(&pods);
    root.append(&divider);
    root.append(&actions);

    GradingRailCard {
        root,
        pods,
        compare_btn,
        compare_title,
        compare_hint,
        open_btn,
    }
}

/// Toggle the visual Comparing (Before) active state on [`GradingRailCard`].
pub fn set_grading_comparing(rail: &GradingRailCard, comparing: bool) {
    toggle(&rail.compare_btn, "active", comparing);
    if comparing {
        rail.compare_title.set_text("󰔎 Original");
        rail.compare_hint.set_text("Release · Alt+B");
    } else {
        rail.compare_title.set_text("󰔎 Before");
        rail.compare_hint.set_text("Hold · Alt+B");
    }
}

/// One live interactive control pod inside [`GradingRailCard`].
#[derive(Clone)]
pub struct GradingPod {
    pub root: gtk4::Box,
    pub label: gtk4::Label,
    pub value: gtk4::Label,
    pub keycap: gtk4::Label,
    pub body: gtk4::Box,
}

/// Construct one recessed pod (`label` + tabular readout + `Alt+N` keycap +
/// control body slot).
pub fn grading_pod(label_text: &str, slot_number: usize) -> GradingPod {
    let root = vbox(2);
    root.add_css_class("ui-grading-pod");
    root.set_hexpand(true);
    root.set_valign(gtk4::Align::Center);

    let head = hbox(2);
    head.add_css_class("ui-grading-pod-head");
    head.set_valign(gtk4::Align::Center);

    let label = gtk4::Label::new(Some(label_text));
    label.add_css_class("ui-grading-pod-label");
    label.set_xalign(0.0);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    let value = gtk4::Label::new(None);
    value.add_css_class("ui-grading-pod-value");
    value.set_hexpand(true);
    value.set_xalign(1.0);
    value.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    let keycap = alt_keycap(slot_number);

    head.append(&label);
    head.append(&value);
    head.append(&keycap);

    let body = hbox(2);
    body.add_css_class("ui-grading-pod-body");
    body.set_hexpand(true);
    body.set_valign(gtk4::Align::Center);

    root.append(&head);
    root.append(&body);

    GradingPod {
        root,
        label,
        value,
        keycap,
        body,
    }
}

/// Mark a [`GradingPod`] as the keyboard-active pod in the rail.
pub fn set_grading_pod_active(pod: &GradingPod, active: bool) {
    toggle(&pod.root, "active", active);
}

/// State text label inside a Toggle [`GradingPod`] (`"On"` / `"Off"`).
pub fn grading_toggle_state(on: bool) -> gtk4::Label {
    let lbl = gtk4::Label::new(Some(if on { "On" } else { "Off" }));
    lbl.add_css_class("ui-grading-toggle-state");
    lbl.set_hexpand(true);
    lbl.set_xalign(0.0);
    toggle(&lbl, "on", on);
    lbl
}

/// Update a Toggle pod's state label text and accent tone.
pub fn set_grading_toggle_state(lbl: &gtk4::Label, on: bool) {
    lbl.set_text(if on { "On" } else { "Off" });
    toggle(lbl, "on", on);
}

/// Compact horizontal pill group for a Segmented [`GradingPod`].
pub fn grading_segmented(labels: &[&str]) -> (gtk4::Box, Vec<gtk4::Button>) {
    let container = hbox(1);
    container.add_css_class("ui-grading-seg");
    container.set_hexpand(true);
    container.set_homogeneous(true);
    container.set_valign(gtk4::Align::Center);

    let mut buttons = Vec::with_capacity(labels.len());
    for label in labels {
        let btn = gtk4::Button::with_label(label);
        btn.add_css_class("ui-grading-seg-btn");
        btn.set_hexpand(true);
        btn.set_focusable(false);
        btn.set_cursor_from_name(Some("pointer"));
        if let Some(child) = btn.child().and_downcast::<gtk4::Label>() {
            child.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        }
        container.append(&btn);
        buttons.push(btn);
    }

    (container, buttons)
}

/// Highlight the active choice button inside [`grading_segmented`].
pub fn set_grading_segment_active(buttons: &[gtk4::Button], active_idx: usize) {
    for (i, btn) in buttons.iter().enumerate() {
        toggle(btn, "active", i == active_idx);
    }
}
