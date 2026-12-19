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
//! Everything here is achromatic. Hue belongs to task identity — the dot
//! and the ribbon — and a cursor that also carried hue would put two
//! meanings on one channel (vision: position and numeral first, hue as
//! reinforcement only).
//!
//! Task ribbons (docs/BAR_VISION.md, increment 10) live in the bottom
//! 2 px lane, so selection (a fill step) and task state never collide. The
//! buttons are fused segments, so per-button borders read as one ribbon
//! across a task's four workspaces: off = no session, dim solid = the
//! task is live, task hue = *this* workspace holds a waiting session
//! ([`TaskRibbon`]). The lane tells you which task wants you, the bright
//! segment tells you which key to press.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;

use swaypplet_base_core::sway::workspace::{generic_label, switch_command, task_label};
use swaypplet_base_core::sway::{
    ipc,
    ipc::{OutputInfo, SwayService, SwayState, WorkspaceInfo},
};
use swaypplet_system::task_state::{Activity, TaskSnapshot, TaskStateService, task_of_name};
use swaypplet_ui::ui;

/// Marks the pin glyph inside a segment, so `set_pinned` can find it.
const PIN_MARK_CLASS: &str = "bar-ws-pin-glyph";

pub fn build(sway: &Rc<SwayService>, tasks: &Rc<TaskStateService>) -> gtk4::Box {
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
    let (sway_cb, tasks_cb) = (sway.clone(), tasks.clone());
    let (container, sync) = strip(
        move || sway_cb.snapshot(),
        move || tasks_cb.snapshot(),
        on_screen,
    );
    let sync_cb = sync.clone();
    sway.changes().watch(&container, move |_| sync_cb());
    tasks.changes().watch(&container, move |_| sync());
    container
}

/// The strip, and what brings it up to date: `sway` and `tasks` read the
/// state, and the caller calls the returned function on every change.
fn strip(
    sway: impl Fn() -> SwayState + 'static,
    tasks: impl Fn() -> TaskSnapshot + 'static,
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
        let plans = ribbon_plans(&tasks());

        let mut pills = pills_cb.borrow_mut();
        // Widgets are recreated only when the *shape* changes: workspaces
        // appearing, vanishing or moving screen. Everything else — focus,
        // current, urgent, ribbons — is a class diff on live widgets, so
        // a workspace switch no longer destroys the button under the
        // pointer and the 150 ms tier transitions actually get to play.
        if !matches_layout(&pills, &groups) {
            *pills = raise(&container, &groups, &on_screen);
        }
        apply(&pills, &groups, &plans);
    });
    sync();
    // A name is saved or removed, here or by another process.
    let weak_names = Rc::downgrade(&pills);
    swaypplet_label::watch(&container, move |_| {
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
    swaypplet_jump::jump::pin::watch(&container, move |_| {
        let Some(pills) = weak_pills.upgrade() else {
            return;
        };
        for pill in pills.borrow().iter() {
            for seg in &pill.segments {
                seg.set_pinned(swaypplet_jump::jump::pin::is_pinned(&seg.workspace));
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
    /// Task strip membership, fixed for the workspace's lifetime.
    task: Option<usize>,
    button: gtk4::Button,
    /// Overlaid 2 px pill-capped task ribbon at the foot of the capsule.
    ribbon: gtk4::Box,
    /// The workspace's saved name (`swaypplet-label`), drawn after the mark
    /// while a screen is on it.
    name: gtk4::Label,
    view: Cell<SegView>,
}

impl Segment {
    /// Show the saved name while a screen is on this workspace, and keep it
    /// out of the way of every other segment: the strip stays as narrow as
    /// it was, and only the one you are on says what it is for.
    fn set_name(&self) {
        let text = swaypplet_label::name_of(&self.workspace).unwrap_or_default();
        let on_screen = matches!(self.view.get().state, WsState::Current | WsState::Focused);
        self.name.set_label(&text);
        self.name.set_visible(on_screen && !text.is_empty());
    }

    /// Show or hide the pin glyph after the label.
    fn set_pinned(&self, pinned: bool) {
        if let Some(mark) = self
            .button
            .child()
            .and_then(|c| c.downcast::<gtk4::Overlay>().ok())
            .and_then(|o| o.child())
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
    ribbon: Ribbon,
}

impl SegView {
    /// The state a freshly raised segment claims to be in. No real state
    /// equals it, so the first [`apply`] after a rebuild always writes.
    const UNWRITTEN: Self = Self {
        state: WsState::Unwritten,
        urgent: false,
        ribbon: Ribbon::Off,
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
                    pin_mark.set_visible(swaypplet_jump::jump::pin::is_pinned(&ws.name));
                    content.append(&pin_mark);
                    let ribbon = ui::ribbon();
                    let overlay = gtk4::Overlay::builder().child(&content).build();
                    overlay.add_overlay(&ribbon);
                    let button = gtk4::Button::builder()
                        .css_classes(["bar-ws"])
                        .child(&overlay)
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
                        task: task_label(ws.num).map(|(task, _)| task),
                        button,
                        ribbon,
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
fn apply(pills: &[Pill], groups: &[Group], plans: &[TaskRibbon; 4]) {
    for (pill, group) in pills.iter().zip(groups) {
        if pill.active.replace(group.active) != group.active {
            ui::set_receded(&pill.widget, !group.active);
        }
        for (seg, ws) in pill.segments.iter().zip(&group.workspaces) {
            let view = SegView {
                state: ws_state(ws),
                urgent: ws.urgent,
                ribbon: seg
                    .task
                    .map_or(Ribbon::Off, |task| ribbon_for(&plans[task - 1], &ws.name)),
            };
            if seg.view.replace(view) != view {
                write_seg(&seg.button, &seg.ribbon, seg.task, view);
                seg.set_name();
            }
        }
    }
}

/// Selection tiers are achromatic steps of the fill ladder: hue is spoken
/// for by the dot and the ribbon, which carry task identity, so the cursor
/// cannot also be a hue without the two colliding. Urgent is the one red.
fn write_seg(btn: &gtk4::Button, ribbon: &gtk4::Box, task: Option<usize>, view: SegView) {
    ui::set_selection(
        btn,
        match view.state {
            WsState::Unwritten | WsState::Idle => ui::Selection::Idle,
            WsState::Current => ui::Selection::Current,
            WsState::Focused => ui::Selection::Focused,
        },
    );
    ui::set_danger(btn, view.urgent);
    ui::set_ribbon(
        ribbon,
        match (task, view.ribbon) {
            (None, _) | (_, Ribbon::Off) => ui::Ribbon::Off,
            (Some(_), Ribbon::Working) => ui::Ribbon::Working,
            (Some(task), Ribbon::Waiting) => ui::Ribbon::Category(task),
        },
    );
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

/// One task's ribbon — the coarse cross-room glance; the board carries
/// the detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Ribbon {
    #[default]
    Off,
    Working,
    Waiting,
}

/// One task's ribbon, resolved down to the workspace holding the session
/// (PINPOINT). The old ribbon painted the task hue under all four of a
/// task's workspaces, so it said "task 2 wants you" without saying
/// whether that is `2¹` or `2⁴` — the strip's only verb is "go there",
/// and it was withholding the where. `SessionState.workspace` already
/// carries it, so the hue now lands on the one segment you would press.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct TaskRibbon {
    /// Any session working: the dim lane, unchanged in meaning.
    working: bool,
    /// Workspace names holding a waiting session.
    waiting_on: Vec<String>,
    /// A waiting session sits on a workspace outside its own task strip
    /// (moved by hand, or a generic workspace). No segment can point at
    /// it, so the whole group keeps the old whole-lane hue rather than
    /// losing the signal.
    waiting_unplaced: bool,
}

/// Stopped and stale sessions leave no ribbon: three encodings is the
/// whole vocabulary, and stale must not impersonate a live state (P9) —
/// the board's OFF-flag carries it.
fn ribbon_plans(snap: &TaskSnapshot) -> [TaskRibbon; 4] {
    std::array::from_fn(|i| {
        let task = i as u8 + 1;
        let sessions = &snap.tasks[i].sessions;
        let mut plan = TaskRibbon {
            working: sessions.iter().any(|s| s.activity == Activity::Working),
            ..Default::default()
        };
        // Blocked and waiting both read as the task hue here: a 2 px lane
        // has one thing to say, which is "this workspace wants you". The
        // board bay and the decision slot carry the urgency split.
        for waiting in sessions.iter().filter(|s| s.activity.wants_owner()) {
            match task_of_name(&waiting.workspace) == Some(task) {
                true => plan.waiting_on.push(waiting.workspace.clone()),
                false => plan.waiting_unplaced = true,
            }
        }
        plan
    })
}

/// The ribbon one workspace draws: the task's hue only where the waiting
/// session actually sits, the dim lane across its siblings.
fn ribbon_for(plan: &TaskRibbon, workspace: &str) -> Ribbon {
    if plan.waiting_unplaced || plan.waiting_on.iter().any(|w| w == workspace) {
        Ribbon::Waiting
    } else if plan.working || !plan.waiting_on.is_empty() {
        Ribbon::Working
    } else {
        Ribbon::Off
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
    let Some((task, text)) = task_label(num) else {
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
        swaypplet_ui::gtk_test::run("workspace strip rebuild", || {
            let container = ui::hbox(3);
            let on_screen: Rc<dyn Fn(&str) -> bool> = Rc::new(|_| false);
            let groups = group_by_output(
                &[shown(1, "1", "eDP-1", true), ws(2, "2"), ws(11, "11")],
                &[],
            );
            let before = {
                let pills = raise(&container, &groups, &on_screen);
                apply(&pills, &groups, &ribbon_plans(&TaskSnapshot::default()));
                swaypplet_ui::gtk_test::watch(&pills[0].widget)
            };
            let groups = group_by_output(&[shown(3, "3", "eDP-1", true)], &[]);
            let after = raise(&container, &groups, &on_screen);
            before.assert_gone("segments of the old strip");
            drop(after);
            swaypplet_ui::gtk_test::assert_freed("workspace strip", container);
        });
    }

    /// The strip built from the services, as each bar builds it: dropped,
    /// it takes its subscriptions to them, the names and the pins along.
    #[test]
    fn a_dropped_strip_leaves_the_services_as_it_found_them() {
        swaypplet_ui::gtk_test::run("workspace strip subscriptions", || {
            let sway = SwayService::fixture(SwayState {
                workspaces: vec![shown(1, "1", "eDP-1", true), ws(2, "2")],
                ..SwayState::default()
            });
            let tasks = TaskStateService::fixture(&sway, TaskSnapshot::default());
            let counts = || {
                (
                    sway.changes().len(),
                    tasks.changes().len(),
                    swaypplet_label::slot_count(),
                    swaypplet_jump::jump::pin::slot_count(),
                )
            };
            let before = counts();
            let container = build(&sway, &tasks);
            assert_eq!(
                counts(),
                (before.0 + 1, before.1 + 1, before.2 + 1, before.3 + 1)
            );
            swaypplet_ui::gtk_test::assert_freed("workspace strip", container);
            assert_eq!(counts(), before);
            sway.changes().fire();
        });
    }

    /// The sway and task services outlive a bar unplugged with its output
    /// and keep its update function: that must not keep the strip.
    #[test]
    fn a_dropped_strip_is_freed_while_its_update_lives_on() {
        swaypplet_ui::gtk_test::run("workspace strip freed", || {
            let state = SwayState {
                workspaces: vec![shown(1, "1", "eDP-1", true), ws(2, "2")],
                ..SwayState::default()
            };
            let (container, sync) = strip(
                move || state.clone(),
                TaskSnapshot::default,
                Rc::new(|_| false),
            );
            swaypplet_ui::gtk_test::assert_freed("workspace strip", container);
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

    fn session(activity: Activity, workspace: &str) -> swaypplet_system::task_state::SessionState {
        swaypplet_system::task_state::SessionState {
            pid: 1,
            desc: "d".into(),
            activity,
            progress: None,
            workspace: workspace.into(),
            status_mtime: None,
            acked: false,
        }
    }

    /// Task 2's four workspaces, in strip order.
    const T2: [&str; 4] = ["5:t2a", "6:t2b", "7:t2c", "8:t2d"];

    fn lane(plan: &TaskRibbon) -> Vec<Ribbon> {
        T2.iter().map(|w| ribbon_for(plan, w)).collect()
    }

    #[test]
    fn stopped_and_stale_tasks_draw_no_ribbon() {
        let mut snap = TaskSnapshot::default();
        snap.tasks[1].sessions = vec![
            session(Activity::Stopped, "5:t2a"),
            session(Activity::Stale, "6:t2b"),
        ];
        assert_eq!(lane(&ribbon_plans(&snap)[1]), [Ribbon::Off; 4]);
    }

    #[test]
    fn working_draws_the_dim_lane_across_the_whole_task() {
        let mut snap = TaskSnapshot::default();
        snap.tasks[1].sessions = vec![session(Activity::Working, "7:t2c")];
        assert_eq!(lane(&ribbon_plans(&snap)[1]), [Ribbon::Working; 4]);
    }

    #[test]
    fn waiting_lights_only_the_workspace_holding_it() {
        let mut snap = TaskSnapshot::default();
        snap.tasks[1].sessions = vec![
            session(Activity::Working, "5:t2a"),
            session(Activity::Waiting, "7:t2c"),
        ];
        // The lane says task 2 is live; the hue says press 7:t2c.
        assert_eq!(
            lane(&ribbon_plans(&snap)[1]),
            [
                Ribbon::Working,
                Ribbon::Working,
                Ribbon::Waiting,
                Ribbon::Working
            ]
        );
    }

    #[test]
    fn two_waits_in_one_task_light_both_segments() {
        let mut snap = TaskSnapshot::default();
        snap.tasks[1].sessions = vec![
            session(Activity::Waiting, "5:t2a"),
            session(Activity::Waiting, "8:t2d"),
        ];
        assert_eq!(
            lane(&ribbon_plans(&snap)[1]),
            [
                Ribbon::Waiting,
                Ribbon::Working,
                Ribbon::Working,
                Ribbon::Waiting
            ]
        );
    }

    #[test]
    fn a_wait_parked_outside_its_task_keeps_the_whole_lane_hued() {
        let mut snap = TaskSnapshot::default();
        // Session moved to the browser workspace: no segment can point at
        // it, so the signal degrades to the old group-wide hue.
        snap.tasks[1].sessions = vec![session(Activity::Waiting, "19:wb")];
        assert_eq!(lane(&ribbon_plans(&snap)[1]), [Ribbon::Waiting; 4]);
    }

    #[test]
    fn tasks_do_not_bleed_into_each_other() {
        let mut snap = TaskSnapshot::default();
        snap.tasks[1].sessions = vec![session(Activity::Waiting, "5:t2a")];
        let plans = ribbon_plans(&snap);
        assert_eq!(lane(&plans[0]), [Ribbon::Off; 4]);
        assert_eq!(ribbon_for(&plans[0], "1:t1a"), Ribbon::Off);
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
