//! Native Desktop Z-Recede via swayfx's `workspace_transform` IPC command.
//!
//! When Helm enters a broad-search phase (`Triptych`, `CinemaScope`,
//! `Monolith`, `LightTable`), the focused workspace gently scales to `0.986×`
//! and dims to `0.94` alpha on the compositor GPU (`~0 ms` client cost, zero
//! screencopy). Returning to `Rest`, `GradingRail`, `QuakeCurtain`,
//! `SpatialPage`, hiding, or dropping Helm immediately restores `1 1 0 0`.

use std::cell::RefCell;
use std::rc::Rc;

use swaypplet_jump::jump::row::Look;

/// Broad-search depth recession transform (spec §2.2).
pub const RECEDE: Look = Look {
    scale: 0.986,
    alpha: 0.94,
    dx: 0.0,
    dy: 0.0,
};

/// Pure state machine tracking desired vs. applied workspace transform so we
/// never emit duplicate IPC commands and always restore the exact workspace we
/// receded.
#[derive(Default, Debug)]
struct RecedeMachine {
    focused_ws: Option<String>,
    desired: bool,
    applied_ws: Option<String>,
}

impl RecedeMachine {
    fn set_focused(&mut self, ws: Option<String>) -> Vec<String> {
        let mut cmds = Vec::new();
        // If another workspace was somehow receded earlier, restore it first.
        if let Some(prev) = self.applied_ws.take() {
            if ws.as_deref() == Some(prev.as_str()) && self.desired {
                self.applied_ws = Some(prev);
                self.focused_ws = ws;
                return cmds;
            }
            cmds.push(Look::FULL.command(&prev));
        }
        self.focused_ws = ws;
        if self.desired
            && let Some(name) = self.focused_ws.clone()
        {
            cmds.push(RECEDE.command(&name));
            self.applied_ws = Some(name);
        }
        cmds
    }

    fn set_receded(&mut self, receded: bool) -> Vec<String> {
        self.desired = receded;
        let mut cmds = Vec::new();
        if receded {
            if self.applied_ws.is_none()
                && let Some(name) = self.focused_ws.clone()
            {
                cmds.push(RECEDE.command(&name));
                self.applied_ws = Some(name);
            }
        } else if let Some(prev) = self.applied_ws.take() {
            cmds.push(Look::FULL.command(&prev));
        }
        cmds
    }

    fn restore(&mut self) -> Vec<String> {
        self.desired = false;
        self.focused_ws = None;
        self.applied_ws
            .take()
            .map(|prev| vec![Look::FULL.command(&prev)])
            .unwrap_or_default()
    }
}

/// Controller for live Desktop Z-Recede on the focused workspace.
///
/// Cloning shares the same underlying state; the last handle's `Drop`
/// guarantees any active recession is restored to `1 1 0 0`.
#[derive(Clone)]
pub struct DesktopRecede {
    inner: Rc<Inner>,
}

struct Inner {
    machine: RefCell<RecedeMachine>,
    /// Generation counter so a stale `get_workspaces` worker from an earlier
    /// open never overwrites a newer open or a closed Helm.
    generation: std::cell::Cell<u64>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let cmds = self.machine.borrow_mut().restore();
        dispatch(cmds);
    }
}

impl DesktopRecede {
    pub fn new() -> Self {
        Self {
            inner: Rc::new(Inner {
                machine: RefCell::new(RecedeMachine::default()),
                generation: std::cell::Cell::new(0),
            }),
        }
    }

    /// Snapshot the currently focused workspace off the main thread when Helm
    /// opens.
    pub fn on_open(&self) {
        let generation = self.inner.generation.get().wrapping_add(1);
        self.inner.generation.set(generation);
        let weak = Rc::downgrade(&self.inner);
        swaypplet_base::spawn::spawn_work(focused_workspace_name, move |ws| {
            let Some(inner) = weak.upgrade() else { return };
            if inner.generation.get() != generation {
                return;
            }
            let cmds = inner.machine.borrow_mut().set_focused(ws);
            dispatch(cmds);
        });
    }

    /// Apply or clear desktop depth recession for the current phase.
    pub fn set_receded(&self, receded: bool) {
        let cmds = self.inner.machine.borrow_mut().set_receded(receded);
        dispatch(cmds);
    }

    /// Immediately restore `1 1 0 0` and invalidate any in-flight open lookup
    /// (called on hide / unmap).
    pub fn restore(&self) {
        let generation = self.inner.generation.get().wrapping_add(1);
        self.inner.generation.set(generation);
        let cmds = self.inner.machine.borrow_mut().restore();
        dispatch(cmds);
    }

    /// Restore `workspace_transform 1 1 0 0` and focus `con_id` (switching to
    /// its workspace first when given) in a single ordered Sway IPC batch.
    pub fn restore_and_focus(&self, con_id: i64, workspace: Option<&str>) {
        let generation = self.inner.generation.get().wrapping_add(1);
        self.inner.generation.set(generation);
        let mut cmds = self.inner.machine.borrow_mut().restore();
        cmds.push(focus_command(con_id, workspace));
        dispatch(cmds);
    }
}

/// Build a safe Sway focus command for `con_id`, switching to `workspace`
/// first when it contains no quote or escape characters (matching
/// `swaypplet_base::sway::tree::focus_command`).
fn focus_command(con_id: i64, workspace: Option<&str>) -> String {
    match workspace {
        Some(ws) if !ws.is_empty() && !ws.contains(['"', '\\']) => {
            format!("workspace \"{ws}\"; [con_id={con_id}] focus")
        }
        _ => format!("[con_id={con_id}] focus"),
    }
}

fn dispatch(cmds: Vec<String>) {
    if !cmds.is_empty() {
        swaypplet_base::sway::ipc::run_commands(cmds);
    }
}

fn focused_workspace_name() -> Option<String> {
    let mut conn = swaypplet_base::sway::ipc::connect().ok()?;
    let workspaces = conn.get_workspaces().ok()?;
    workspaces.into_iter().find(|w| w.focused).map(|w| w.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recede_and_restore_emit_exact_commands_without_duplicates() {
        let mut m = RecedeMachine::default();
        assert!(m.set_focused(Some("3:dev".into())).is_empty());

        // Entering Triptych recedes once.
        assert_eq!(
            m.set_receded(true),
            vec!["workspace_transform \"3:dev\" 0.986 0.94 0 0"]
        );
        // Repeated recede calls are no-ops.
        assert!(m.set_receded(true).is_empty());

        // Returning to Rest or GradingRail restores once.
        assert_eq!(
            m.set_receded(false),
            vec!["workspace_transform \"3:dev\" 1 1 0 0"]
        );
        assert!(m.set_receded(false).is_empty());
    }

    #[test]
    fn recede_requested_before_workspace_arrives_applies_on_arrival() {
        let mut m = RecedeMachine::default();
        assert!(m.set_receded(true).is_empty());
        assert_eq!(
            m.set_focused(Some("1".into())),
            vec!["workspace_transform \"1\" 0.986 0.94 0 0"]
        );
        assert_eq!(m.restore(), vec!["workspace_transform \"1\" 1 1 0 0"]);
    }

    #[test]
    fn restore_before_arrival_prevents_late_recede() {
        let mut m = RecedeMachine::default();
        assert!(m.set_receded(true).is_empty());
        assert!(m.restore().is_empty());
        assert!(m.set_focused(Some("1".into())).is_empty());
    }

    #[test]
    fn focus_command_quotes_safe_workspaces_and_guards_injection() {
        assert_eq!(
            focus_command(42, Some("3:dev")),
            "workspace \"3:dev\"; [con_id=42] focus"
        );
        assert_eq!(focus_command(42, None), "[con_id=42] focus");
        assert_eq!(focus_command(42, Some("")), "[con_id=42] focus");
        assert_eq!(
            focus_command(42, Some("bad\"; exec x")),
            "[con_id=42] focus"
        );
    }
}
