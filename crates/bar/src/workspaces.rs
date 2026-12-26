//! Workspaces module — one button per sway workspace, driven by the
//! [`SwayService`] observer.
//!
//! # The strip's vocabulary
//!
//! Two levels, and every bar draws them identically — the strip states
//! the world, not the bar's own point of view, so both screens agree on
//! what they show.
//!
//! **Groups are screens.** [`group_by_output`] splits the strip into one
//! fused pill per output, ordered the way the monitors stand on the desk.
//! Each pill is a segmented control in the classic sense (Apple HIG:
//! mutually exclusive segments, exactly one selected), and the selected
//! segment is what that screen is showing. The pill for the screen
//! *without* input focus dims as a whole — the container-level cue iTerm2
//! uses for unfocused split panes and VS Code for unfocused editors. It
//! costs no new shape and scales to any number of screens. One screen
//! means one pill, always undimmed: exactly the pre-grouping look.
//!
//! **Buttons are workspaces** ([`WsState`]): idle, `current` (this
//! screen's selected segment), or `focused` (`current`, and its screen
//! holds input). Focus is a step on the `current` mark, never a mark of
//! its own — the inactive-selection convention (VS Code's
//! list.activeSelection vs list.inactiveSelection). It is redundant with
//! the group dimming on purpose: two channels for the single most-read
//! state in the bar.
//!
//! Everything here is achromatic. Hue belongs to task identity (the dot),
//! and a cursor that also carried hue would put two meanings on one channel
//! (docs/BAR.md P3: position and numeral first, hue as reinforcement only).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;

use posture_base_core::sway::workspace::{generic_label, switch_command, task_label};
use posture_base_core::sway::{
    ipc,
    ipc::{OutputInfo, SwayService, SwayState, WorkspaceInfo},
};
use posture_ui::ui;

/// Marks the pin glyph inside a segment, so `set_pinned` can find it.
const PIN_MARK_CLASS: &str = "bar-ws-pin-glyph";

pub fn build(sway: &Rc<SwayService>) -> gtk4::Box {
    // Read at hover time, for the peek: a workspace already on a screen gets
    // none.
    let sway_peek = sway.clone();
    let on_screen: Rc<dyn Fn(&str) -> bool> = Rc::new(move |name| {
        sway_peek
            .snapshot()
            .workspaces
            .iter()
            .any(|w| w.name == name && w.visible)
    });
    let sway_cb = sway.clone();
    let (container, sync) = strip(move || sway_cb.snapshot(), on_screen);
    sway.changes().watch(&container, move |_| sync());
    container
}

/// The strip, and what brings it up to date: `sway` reads the state, and
/// the caller calls the returned function on every change.
fn strip(
    sway: impl Fn() -> SwayState + 'static,
    on_screen: Rc<dyn Fn(&str) -> bool>,
) -> (gtk4::Box, Rc<dyn Fn()>) {
    // Holder for the per-screen group trays; 4 px separates sibling screens
    // while Start ↔ Strip sits at 6 px (Gestalt proximity).
    let container = ui::hbox(2);
    container.add_css_class("bar-ws-groups");

    let pills: Rc<RefCell<Vec<Pill>>> = Rc::new(RefCell::new(Vec::new()));
    // The pills hold every segment, so the container owns them, through a
    // handler of its own, and the update below holds both weakly.
    {
        let pills = pills.clone();
        container.connect_destroy(move |_| pills.borrow_mut().clear());
    }
    let weak = container.downgrade();
    let pills_cb = Rc::downgrade(&pills);
    let sync: Rc<dyn Fn()> = Rc::new(move || {
        // Between the container's dispose and the slot leaving, or after
        // a test drops it.
        let (Some(container), Some(pills_cb)) = (weak.upgrade(), pills_cb.upgrade()) else {
            return;
        };
        let snap = sway();
        let mut workspaces = snap.workspaces;
        sort_workspaces(&mut workspaces);
        let groups = group_by_output(&workspaces, &snap.outputs);

        let mut pills = pills_cb.borrow_mut();
        // Widgets are recreated only when the *shape* changes: workspaces
        // appearing, vanishing or moving screen. Everything else — focus,
        // current, urgent — is a class diff on live widgets, so
        // a workspace switch no longer destroys the button under the
        // pointer and the 150 ms tier transitions actually get to play.
        if !matches_layout(&pills, &groups) {
            *pills = raise(&container, &groups, &on_screen);
        }
        apply(&pills, &groups);
    });
    sync();
    // A name is saved or removed, here or by another process.
    let weak_names = Rc::downgrade(&pills);
    posture_label::watch(&container, move |_| {
        let Some(pills) = weak_names.upgrade() else {
            return;
        };
        for pill in pills.borrow().iter() {
            for seg in &pill.segments {
                seg.set_name();
            }
        }
    });
    // A pin mark appears or goes: the buttons are rebuilt only on a change of
    // shape, so the mark is set here on the live ones.
    let weak_pills = Rc::downgrade(&pills);
    posture_jump::jump::pin::watch(&container, move |_| {
        let Some(pills) = weak_pills.upgrade() else {
            return;
        };
        for pill in pills.borrow().iter() {
            for seg in &pill.segments {
                seg.set_pinned(posture_jump::jump::pin::is_pinned(&seg.workspace));
            }
        }
    });

    (container, sync)
}

/// One screen's pill and its live segment widgets.
struct Pill {
    widget: gtk4::Box,
    active: Cell<bool>,
    segments: Vec<Segment>,
}

/// One workspace button plus the last state written to it, so a snapshot
/// that changes nothing touches no CSS (the PillView cache pattern).
struct Segment {
    workspace: String,
    button: gtk4::Button,
    /// The workspace's saved name (`posture-label`), drawn after the mark
    /// while a screen is on it.
    name: gtk4::Label,
    view: Cell<SegView>,
}

impl Segment {
    /// Show the saved name while a screen is on this workspace, and keep it
    /// out of the way of every other segment: the strip stays as narrow as
    /// it was, and only the one you are on says what it is for.
    fn set_name(&self) {
        let text = posture_label::name_of(&self.workspace).unwrap_or_default();
        let on_screen = matches!(self.view.get().state, WsState::Current | WsState::Focused);
        self.name.set_label(&text);
        self.name.set_visible(on_screen && !text.is_empty());
    }

    /// Show or hide the pin glyph after the label.
    fn set_pinned(&self, pinned: bool) {
        if let Some(mark) = self
            .button
            .child()
            .and_then(|c| c.last_child())
            .filter(|m| m.has_css_class(PIN_MARK_CLASS))
        {
            mark.set_visible(pinned);
        }
    }
}

/// Everything CSS-visible about a segment, in one comparable value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SegView {
    state: WsState,
    urgent: bool,
}

impl SegView {
    /// The state a freshly raised segment claims to be in. No real state
    /// equals it, so the first [`apply`] after a rebuild always writes.
    const UNWRITTEN: Self = Self {
        state: WsState::Unwritten,
        urgent: false,
    };
}

/// True when the built widgets already match the groups' shape: same
/// screens in the same order, each holding the same workspaces.
fn matches_layout(pills: &[Pill], groups: &[Group]) -> bool {
    pills.len() == groups.len()
        && pills.iter().zip(groups).all(|(pill, group)| {
            pill.segments.len() == group.workspaces.len()
                && pill
                    .segments
                    .iter()
                    .zip(&group.workspaces)
                    .all(|(seg, ws)| seg.workspace == ws.name)
        })
}

/// Build the widget tree from scratch. State classes are left to
/// [`apply`]; every fresh segment starts on a view no real state equals,
/// so the first apply always writes.
fn raise(
    container: &gtk4::Box,
    groups: &[Group],
    on_screen: &Rc<dyn Fn(&str) -> bool>,
) -> Vec<Pill> {
    ui::clear_children(&container);
    groups
        .iter()
        .map(|group| {
            let widget = ui::segmented();
            let segments = group
                .workspaces
                .iter()
                .map(|ws| {
                    // The label, and a pin glyph shown while the workspace
                    // is pinned (jump/pin.rs).
                    let content = ui::hbox(2);
                    content.append(&label_widget(ws.num, &ws.name));
                    let name = gtk4::Label::builder()
                        .ellipsize(gtk4::pango::EllipsizeMode::End)
                        .max_width_chars(24)
                        .visible(false)
                        .build();
                    ui::set_text_style(&name, ui::Text::Label, ui::Tone::Muted);
                    ui::set_weight(&name, ui::Weight::Regular);
                    name.add_css_class("bar-ws-name");
                    content.append(&name);
                    let pin_mark = gtk4::Label::new(Some("\u{f0403}"));
                    ui::glyph::adopt(&pin_mark, ui::Text::Caption, ui::Tone::Faint);
                    pin_mark.add_css_class(PIN_MARK_CLASS);
                    pin_mark.set_visible(posture_jump::jump::pin::is_pinned(&ws.name));
                    content.append(&pin_mark);
                    let button = gtk4::Button::builder()
                        .css_classes(["bar-ws"])
                        .child(&content)
                        .build();
                    // Quiet: an idle label sits muted so the selected
                    // segment is the only loud element on the left.
                    ui::segment::adopt(&button, true);
                    let cmd = switch_command(ws.num, &ws.name);
                    button.connect_clicked(move |_| ipc::run_command(&cmd));
                    super::peek::attach(&button, ws.name.clone(), on_screen.clone());
                    super::name_editor::attach(&button, &ws.name, ws.num);
                    widget.append(&button);
                    Segment {
                        workspace: ws.name.clone(),
                        button,
                        name,
                        view: Cell::new(SegView::UNWRITTEN),
                    }
                })
                .collect();
            container.append(&widget);
            Pill {
                widget,
                active: Cell::new(false),
                segments,
            }
        })
        .collect()
}

/// Write current state onto the live widgets. Callers guarantee the
/// shapes match ([`matches_layout`]).
fn apply(pills: &[Pill], groups: &[Group]) {
    for (pill, group) in pills.iter().zip(groups) {
        if pill.active.replace(group.active) != group.active {
            ui::set_receded(&pill.widget, !group.active);
        }
        for (seg, ws) in pill.segments.iter().zip(&group.workspaces) {
            let view = SegView {
                state: ws_state(ws),
                urgent: ws.urgent,
            };
            if seg.view.replace(view) != view {
                write_seg(&seg.button, view);
                seg.set_name();
            }
        }
    }
}

/// Selection tiers are achromatic steps of the fill ladder: hue is spoken
/// for by the dot, which carries task identity, so the cursor cannot also be
/// a hue without the two colliding. Urgent is the one red.
fn write_seg(btn: &gtk4::Button, view: SegView) {
    ui::set_selection(
        btn,
        match view.state {
            WsState::Unwritten | WsState::Idle => ui::Selection::Idle,
            WsState::Current => ui::Selection::Current,
            WsState::Focused => ui::Selection::Focused,
        },
    );
    ui::set_danger(btn, view.urgent);
}

// ── Pure helpers (unit-tested below) ────────────────────────────────────

/// One screen's workspaces, rendered as one fused pill.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Group {
    /// sway output name; kept for ordering and for reading tests.
    output: String,
    /// This screen holds input focus, so its pill stays undimmed. Exactly
    /// one group unless sway reports no focused workspace at all (only
    /// seen mid-restart, before the first real snapshot).
    active: bool,
    workspaces: Vec<WorkspaceInfo>,
}

/// Split the strip into one group per screen, ordered the way the screens
/// stand on the desk: left to right, then top to bottom, by the output's
/// layout origin. Workspaces migrate between outputs in sway (nothing is
/// pinned here), so both the grouping and the order follow whatever the
/// current layout says.
///
/// `workspaces` must already be [`sort_workspaces`]-ordered; grouping is
/// stable, so each group keeps that order. Outputs sway did not report
/// (an unplug racing this snapshot) trail the known ones by name rather
/// than dropping their workspaces off the bar, and no output information
/// at all collapses to the single pill of the one-screen case.
fn group_by_output(workspaces: &[WorkspaceInfo], outputs: &[OutputInfo]) -> Vec<Group> {
    if outputs.is_empty() {
        return vec![Group {
            output: String::new(),
            active: true,
            workspaces: workspaces.to_vec(),
        }];
    }
    let mut placed: Vec<&OutputInfo> = outputs.iter().collect();
    placed.sort_by_key(|o| (o.x, o.y, o.name.clone()));

    let mut groups: Vec<Group> = Vec::new();
    let mut push = |out: &str, ws: &WorkspaceInfo| match groups.iter_mut().find(|g| g.output == out)
    {
        Some(g) => g.workspaces.push(ws.clone()),
        None => groups.push(Group {
            output: out.to_string(),
            active: false,
            workspaces: vec![ws.clone()],
        }),
    };
    for out in &placed {
        for ws in workspaces.iter().filter(|w| w.output == out.name) {
            push(&out.name, ws);
        }
    }
    // Unknown outputs last, grouped by name so the order is at least
    // stable while the layout settles.
    let mut orphans: Vec<&WorkspaceInfo> = workspaces
        .iter()
        .filter(|w| !placed.iter().any(|o| o.name == w.output))
        .collect();
    orphans.sort_by(|a, b| a.output.cmp(&b.output));
    for ws in orphans {
        push(&ws.output.clone(), ws);
    }
    for group in &mut groups {
        group.active = group.workspaces.iter().any(|w| w.focused);
    }
    groups
}

/// What a workspace is, stated globally — the same on every bar, because
/// which screen it belongs to is already said by the group it sits in.
/// Focus is a step on the `Current` mark rather than a mark of its own
/// (the inactive-selection convention: VS Code's list.activeSelection vs
/// list.inactiveSelection), so it reinforces the group dimming instead of
/// competing with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WsState {
    /// Sentinel for a segment whose classes have never been written; see
    /// [`SegView::UNWRITTEN`]. Never produced by [`ws_state`].
    Unwritten,
    /// Not on screen anywhere.
    Idle,
    /// The selected segment of its screen's pill — what that screen shows.
    /// Exactly one per group.
    Current,
    /// `Current`, on the screen holding input. Exactly one overall.
    Focused,
}

fn ws_state(ws: &WorkspaceInfo) -> WsState {
    match (ws.visible, ws.focused) {
        (_, true) => WsState::Focused,
        (true, false) => WsState::Current,
        (false, false) => WsState::Idle,
    }
}

/// Numbered workspaces in numeric order, named-only ones (num -1) last,
/// alphabetically — matches waybar's default sort.
fn sort_workspaces(list: &mut [WorkspaceInfo]) {
    list.sort_by(|a, b| (a.num < 0, a.num, &a.name).cmp(&(b.num < 0, b.num, &b.name)));
}

/// Button content: task workspaces get a precision 6 px geometric dot in
/// the task's categorical tone beside the label, everything else a plain
/// label.
fn label_widget(num: i32, name: &str) -> gtk4::Widget {
    let Some((task, text)) = task_label(num, name) else {
        return gtk4::Label::new(Some(generic_label(num, name))).upcast();
    };
    let row = ui::hbox(2);
    row.append(&ui::dot(task));
    row.append(&gtk4::Label::new(Some(&text)));
    row.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(num: i32, name: &str) -> WorkspaceInfo {
        WorkspaceInfo {
            num,
            name: name.into(),
            output: "eDP-1".into(),
            focused: false,
            urgent: false,
            visible: false,
        }
    }

    fn on(num: i32, name: &str, output: &str) -> WorkspaceInfo {
        WorkspaceInfo {
            output: output.into(),
            ..ws(num, name)
        }
    }

    fn out(name: &str, x: i32, y: i32) -> OutputInfo {
        OutputInfo {
            name: name.into(),
            x,
            y,
        }
    }

    fn shown(num: i32, name: &str, output: &str, focused: bool) -> WorkspaceInfo {
        WorkspaceInfo {
            visible: true,
            focused,
            ..on(num, name, output)
        }
    }

    fn shape(groups: &[Group]) -> Vec<(&str, Vec<i32>)> {
        groups
            .iter()
            .map(|g| {
                (
                    g.output.as_str(),
                    g.workspaces.iter().map(|w| w.num).collect(),
                )
            })
            .collect()
    }

    /// The strip raises its segments again whenever workspaces appear,
    /// vanish or move screen. The ones it let go of, peek and name editor
    /// included, must be freed.
    #[test]
    fn a_rebuilt_strip_frees_the_old_segments() {
        posture_ui::gtk_test::run("workspace strip rebuild", || {
            let container = ui::hbox(3);
            let on_screen: Rc<dyn Fn(&str) -> bool> = Rc::new(|_| false);
            let groups = group_by_output(
                &[shown(1, "1", "eDP-1", true), ws(2, "2"), ws(11, "11")],
                &[],
            );
            let before = {
                let pills = raise(&container, &groups, &on_screen);
                apply(&pills, &groups);
                posture_ui::gtk_test::watch(&pills[0].widget)
            };
            let groups = group_by_output(&[shown(3, "3", "eDP-1", true)], &[]);
            let after = raise(&container, &groups, &on_screen);
            before.assert_gone("segments of the old strip");
            drop(after);
            posture_ui::gtk_test::assert_freed("workspace strip", container);
        });
    }

    /// The strip built from the services, as each bar builds it: dropped,
    /// it takes its subscriptions to them, the names and the pins along.
    #[test]
    fn a_dropped_strip_leaves_the_services_as_it_found_them() {
        posture_ui::gtk_test::run("workspace strip subscriptions", || {
            let sway = SwayService::fixture(SwayState {
                workspaces: vec![shown(1, "1", "eDP-1", true), ws(2, "2")],
                ..SwayState::default()
            });
            let counts = || {
                (
                    sway.changes().len(),
                    posture_label::slot_count(),
                    posture_jump::jump::pin::slot_count(),
                )
            };
            let before = counts();
            let container = build(&sway);
            assert_eq!(counts(), (before.0 + 1, before.1 + 1, before.2 + 1));
            posture_ui::gtk_test::assert_freed("workspace strip", container);
            assert_eq!(counts(), before);
            sway.changes().fire();
        });
    }

    /// The sway service outlives a bar unplugged with its output and keeps
    /// its update function: that must not keep the strip.
    #[test]
    fn a_dropped_strip_is_freed_while_its_update_lives_on() {
        posture_ui::gtk_test::run("workspace strip freed", || {
            let state = SwayState {
                workspaces: vec![shown(1, "1", "eDP-1", true), ws(2, "2")],
                ..SwayState::default()
            };
            let (container, sync) = strip(move || state.clone(), Rc::new(|_| false));
            posture_ui::gtk_test::assert_freed("workspace strip", container);
            sync();
        });
    }

    #[test]
    fn one_screen_is_one_pill() {
        let list = [on(1, "1:t1a", "eDP-1"), on(19, "19:wb", "eDP-1")];
        let groups = group_by_output(&list, &[out("eDP-1", 0, 0)]);
        assert_eq!(shape(&groups), [("eDP-1", vec![1, 19])]);
    }

    #[test]
    fn groups_follow_the_screens_left_to_right_then_top_to_bottom() {
        let list = [
            on(1, "1:t1a", "right"),
            on(5, "5:t2a", "left"),
            on(9, "9:t3a", "below"),
            on(19, "19:wb", "left"),
        ];
        let outputs = [
            // Declared in a deliberately unhelpful order: placement
            // decides, not the order sway happened to report them.
            out("below", 0, 1440),
            out("right", 2560, 0),
            out("left", 0, 0),
        ];
        assert_eq!(
            shape(&group_by_output(&list, &outputs)),
            [
                ("left", vec![5, 19]),
                ("below", vec![9]),
                ("right", vec![1]),
            ]
        );
    }

    #[test]
    fn no_output_info_collapses_to_a_single_pill() {
        let list = [on(1, "1:t1a", "DP-3"), on(5, "5:t2a", "eDP-1")];
        let groups = group_by_output(&list, &[]);
        assert_eq!(groups.len(), 1);
        assert_eq!(shape(&groups), [("", vec![1, 5])]);
    }

    #[test]
    fn workspaces_on_an_unreported_output_trail_instead_of_vanishing() {
        let list = [on(1, "1:t1a", "DP-3"), on(5, "5:t2a", "ghost")];
        assert_eq!(
            shape(&group_by_output(&list, &[out("DP-3", 0, 0)])),
            [("DP-3", vec![1]), ("ghost", vec![5])]
        );
    }

    #[test]
    fn exactly_the_screen_holding_input_stays_undimmed() {
        let list = [
            shown(1, "1:t1a", "left", false),
            on(2, "2:t1b", "left"),
            shown(5, "5:t2a", "right", true),
        ];
        let groups = group_by_output(&list, &[out("left", 0, 0), out("right", 2560, 0)]);
        let active: Vec<(&str, bool)> = groups
            .iter()
            .map(|g| (g.output.as_str(), g.active))
            .collect();
        assert_eq!(active, [("left", false), ("right", true)]);
    }

    #[test]
    fn one_current_segment_per_screen_and_one_focused_overall() {
        let left = shown(1, "1:t1a", "left", false);
        let right = shown(5, "5:t2a", "right", true);
        // Each screen's shown workspace is its selected segment; only the
        // one on the focused screen steps up. Both read the same on every
        // bar — the group says which screen they belong to.
        assert_eq!(ws_state(&left), WsState::Current);
        assert_eq!(ws_state(&right), WsState::Focused);
        assert_eq!(ws_state(&ws(9, "9:t3a")), WsState::Idle);
    }

    #[test]
    fn sort_is_numeric_with_named_last() {
        let mut list = vec![
            ws(10, "10:t3b"),
            ws(-1, "mail"),
            ws(2, "2:t1b"),
            ws(-1, "chat"),
        ];
        sort_workspaces(&mut list);
        let order: Vec<&str> = list.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(order, ["2:t1b", "10:t3b", "chat", "mail"]);
    }
}
