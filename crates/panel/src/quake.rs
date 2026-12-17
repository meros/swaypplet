//! Flush-top QuakeCurtain shell runner controller (Aperture Phase V3, Phase 4).
//!
//! Full-width (`100vw`) flush-top (`top: 0`, `Card::FlushTop` -> `[0, 0, R, R]`
//! per-corner glass radii, `<= 40vh`, desktop `1 1 0 0`) drop-down terminal:
//! - `Ctrl+Enter`: executes the command via [`CommandStream`] (piped stdout &
//!   stderr over `async_channel`), keeping Helm open and streaming live output.
//!   Auto-killed on `Esc`, unmap, hide, `Drop`, `Ctrl+C`, or any query edit.
//! - `Enter`: retains fire-and-forget `swaymsg exec` via
//!   `swaypplet_launcher::exec_in_sway` and dismisses Helm.
//! - `Tab`: accepts ghost completion from history, elephant `"runner"`, or
//!   curated diagnostics.
//! - `Alt+1..5` (and `↑`/`↓` Focus Reticle): selects from the right `28%`
//!   history/runner shard rail.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;

use swaypplet_base::spawn::Timeout;
use swaypplet_launcher::{
    CommandEvent, CommandStream, SearchSnapshot, StreamKind, elephant::SearchResult, sources,
};
use swaypplet_ui::ui::{
    self, QuakeCurtainCard, QuakeShard, QuakeStatus, Reticle, ReticleRadius, SpatialStage,
    Viewfinder,
};

use crate::phase::StageGeometry;

/// Maximum interactive history/runner shards (`Alt+1..5`).
const MAX_SHARDS: usize = 5;

/// Session command history cap (plain Strings only, zero GTK widget refs).
const MAX_HISTORY: usize = 32;

/// Maximum buffered lines kept inside the live `GtkTextBuffer` so fast
/// streaming output stays within the 8 ms frame budget.
const MAX_BUFFER_LINES: i32 = 600;

/// Safe, read-only default runner shards offered when session history and
/// elephant `"runner"` have fewer than [`MAX_SHARDS`] matches.
const PRESET_COMMANDS: &[&str] = &["git status", "cargo check", "df -h", "ip -br a", "uname -a"];

const READY_HINT: &str =
    "Press Ctrl+Enter to stream stdout/stderr live here, or Enter to launch via swaymsg exec.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShardItem {
    pub cmd: String,
    pub meta: &'static str,
}

thread_local! {
    static CMD_HISTORY: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn record_history(cmd: &str) {
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return;
    }
    CMD_HISTORY.with(|cell| {
        let mut h = cell.borrow_mut();
        h.retain(|existing| existing != cmd);
        h.insert(0, cmd.to_string());
        h.truncate(MAX_HISTORY);
    });
}

fn read_history() -> Vec<String> {
    CMD_HISTORY.with(|cell| cell.borrow().clone())
}

#[cfg(test)]
fn clear_history_for_test() {
    CMD_HISTORY.with(|cell| cell.borrow_mut().clear());
}

/// Extract the command body after the leading `>` prefix.
pub fn extract_command(query: &str) -> &str {
    query
        .trim_start()
        .strip_prefix('>')
        .map(str::trim)
        .unwrap_or("")
}

/// Build up to `MAX_SHARDS` deduplicated history/runner shards for `cmd`.
pub fn build_shards(cmd: &str, history: &[String], remote: &[SearchResult]) -> Vec<ShardItem> {
    let needle = cmd.to_lowercase();
    let mut out: Vec<ShardItem> = Vec::with_capacity(MAX_SHARDS);
    let mut push_unique = |candidate: String, meta: &'static str| {
        let trimmed = candidate.trim();
        if trimmed.is_empty() || out.len() >= MAX_SHARDS {
            return;
        }
        if out.iter().any(|s| s.cmd == trimmed) {
            return;
        }
        out.push(ShardItem {
            cmd: trimmed.to_string(),
            meta,
        });
    };

    // 1. Session history: prefix matches first, then substring matches.
    for entry in history {
        if needle.is_empty() || entry.to_lowercase().starts_with(&needle) {
            push_unique(entry.clone(), "recent");
        }
    }
    if !needle.is_empty() {
        for entry in history {
            if entry.to_lowercase().contains(&needle) {
                push_unique(entry.clone(), "recent");
            }
        }
    }

    // 2. Elephant `"runner"` suggestions (excluding echoed duplicate of `cmd`).
    for row in remote {
        if row.provider != "runner" || sources::duplicates_run_row(row, cmd) {
            continue;
        }
        let candidate = if !row.identifier.trim().is_empty() {
            row.identifier.trim().to_string()
        } else {
            row.text
                .trim()
                .strip_prefix("Run:")
                .map(str::trim)
                .unwrap_or(row.text.trim())
                .to_string()
        };
        if needle.is_empty() || candidate.to_lowercase().contains(&needle) {
            push_unique(candidate, "runner");
        }
    }

    // 3. Curated presets as fallback when history + runner have < 5 entries.
    for &preset in PRESET_COMMANDS {
        if needle.is_empty() || preset.to_lowercase().starts_with(&needle) {
            push_unique(preset.to_string(), "quick");
        }
    }
    if !needle.is_empty() {
        for &preset in PRESET_COMMANDS {
            if preset.to_lowercase().contains(&needle) {
                push_unique(preset.to_string(), "quick");
            }
        }
    }

    out
}

/// Find the best `Tab` ghost completion (`(full_command, suffix)`) starting
/// with `cmd` across history, runner shards, and presets.
pub fn find_ghost_completion(cmd: &str, shards: &[ShardItem]) -> Option<(String, String)> {
    if cmd.is_empty() {
        return None;
    }
    let needle_lower = cmd.to_lowercase();
    let needle_chars = cmd.chars().count();

    // Exact-case prefix first, then case-insensitive prefix.
    let best = shards
        .iter()
        .find(|s| s.cmd.starts_with(cmd) && s.cmd.chars().count() > needle_chars)
        .or_else(|| {
            shards.iter().find(|s| {
                s.cmd.to_lowercase().starts_with(&needle_lower)
                    && s.cmd.chars().count() > needle_chars
            })
        })?;

    let suffix: String = best.cmd.chars().skip(needle_chars).collect();
    if suffix.is_empty() {
        None
    } else {
        Some((best.cmd.clone(), suffix))
    }
}

struct QuakeInner {
    card: QuakeCurtainCard,
    stage: glib::WeakRef<SpatialStage>,
    entry: glib::WeakRef<gtk4::SearchEntry>,
    viewfinder: Viewfinder,
    reticle: Reticle,
    on_hide: Rc<dyn Fn()>,
    visible: Cell<bool>,
    current_cmd: RefCell<String>,
    ghost_full: RefCell<Option<String>>,
    shards: RefCell<Vec<ShardItem>>,
    shard_widgets: RefCell<Vec<QuakeShard>>,
    selected_shard: Cell<Option<usize>>,
    stream: RefCell<Option<CommandStream>>,
    stream_gen: Cell<u64>,
    has_output: Cell<bool>,
    reticle_snap: Timeout,
}

/// Controller for `Phase::QuakeCurtain` (flush-top streaming shell runner).
#[derive(Clone)]
pub struct QuakeCurtain {
    inner: Rc<QuakeInner>,
}

impl QuakeCurtain {
    pub fn new(
        stage: &SpatialStage,
        entry: &gtk4::SearchEntry,
        viewfinder: Viewfinder,
        reticle: Reticle,
        on_hide: Rc<dyn Fn()>,
    ) -> Self {
        let card = ui::quake_curtain();
        card.root.set_visible(false);

        let inner = Rc::new(QuakeInner {
            card: card.clone(),
            stage: stage.downgrade(),
            entry: entry.downgrade(),
            viewfinder,
            reticle,
            on_hide,
            visible: Cell::new(false),
            current_cmd: RefCell::new(String::new()),
            ghost_full: RefCell::new(None),
            shards: RefCell::new(Vec::new()),
            shard_widgets: RefCell::new(Vec::new()),
            selected_shard: Cell::new(None),
            stream: RefCell::new(None),
            stream_gen: Cell::new(0),
            has_output: Cell::new(false),
            reticle_snap: Timeout::new(),
        });

        // Keep TextBuffer semantic tag colors synced on map.
        {
            let weak = Rc::downgrade(&inner);
            card.root.connect_map(move |_| {
                if let Some(inner) = weak.upgrade() {
                    ui::refresh_quake_tag_colors(&inner.card);
                }
            });
        }

        let quake = Self { inner };
        quake.show_ready_hint();
        quake.rebuild_shards(&[]);
        quake
    }

    /// Mount the QuakeCurtain slab on `SpatialStage` (BEFORE `#viewfinder` so
    /// the docked viewfinder sits above the curtain's reserved top band and
    /// receives pointer events cleanly).
    pub fn mount(&self, stage: &SpatialStage, initial: StageGeometry) {
        stage.add(&self.inner.card.root, initial.quake_curtain);
    }

    /// Show or hide the flush-top QuakeCurtain slab.
    pub fn set_visible(&self, visible: bool, geom: StageGeometry, animate: bool) {
        let was_visible = self.inner.visible.replace(visible);
        if !visible {
            if !was_visible {
                return;
            }
            self.cancel_stream();
            self.inner.reticle_snap.cancel();
            ui::set_viewfinder_ghost(&self.inner.viewfinder, None);
            self.inner.card.root.set_visible(false);
            return;
        }

        let Some(stage) = self.inner.stage.upgrade() else {
            return;
        };
        self.inner
            .card
            .rail_pane
            .set_size_request(geom.quake_rail_w, -1);
        ui::refresh_quake_tag_colors(&self.inner.card);

        if !was_visible {
            // Recompute shards from current history on enter.
            self.rebuild_shards(&[]);
        }
        self.inner.card.root.set_visible(true);
        if animate {
            stage.animate_to(&self.inner.card.root, geom.quake_curtain);
        } else {
            stage.set_pose(&self.inner.card.root, geom.quake_curtain);
        }
        self.schedule_reticle_snap();
    }

    /// Update QuakeCurtain from a `SearchSnapshot`: auto-kills any running
    /// stream when the command text changes, refreshes history/runner shards,
    /// and updates `Tab` ghost completion.
    pub fn update(&self, snap: &SearchSnapshot) {
        let cmd = extract_command(&snap.query).to_string();
        let changed = *self.inner.current_cmd.borrow() != cmd;
        if changed {
            // New query always auto-kills any active streaming process.
            self.cancel_stream();
            *self.inner.current_cmd.borrow_mut() = cmd.clone();
            self.inner.selected_shard.set(None);
            self.show_ready_hint();
            ui::set_quake_status(&self.inner.card, QuakeStatus::Idle, "Ready");
        }
        self.rebuild_shards(&snap.results);
    }

    /// Execute the current command via [`CommandStream`] (`Ctrl+Enter`),
    /// keeping Helm open and streaming live stdout/stderr over `async_channel`.
    pub fn run_stream(&self) -> bool {
        let cmd = self.resolved_command();
        if cmd.is_empty() {
            return false;
        }
        self.cancel_stream();
        record_history(&cmd);
        self.rebuild_shards(&[]);

        ui::refresh_quake_tag_colors(&self.inner.card);
        self.inner.card.buffer.set_text("");
        self.inner.has_output.set(false);
        ui::set_quake_status(&self.inner.card, QuakeStatus::Running, "Running…");

        let generation = self.inner.stream_gen.get().wrapping_add(1);
        self.inner.stream_gen.set(generation);

        let stream = CommandStream::spawn_in_user_shell(&cmd);
        let rx = stream.receiver();
        *self.inner.stream.borrow_mut() = Some(stream);

        let weak = Rc::downgrade(&self.inner);
        glib::spawn_future_local(async move {
            while let Ok(event) = rx.recv().await {
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                if inner.stream_gen.get() != generation {
                    break;
                }
                let quake = QuakeCurtain { inner };
                match event {
                    CommandEvent::Output { kind, text } => {
                        quake.append_stream_text(kind, &text);
                    }
                    CommandEvent::Truncated => {
                        quake.append_meta("\n[output truncated at 256 KiB]\n");
                        ui::set_quake_status(&quake.inner.card, QuakeStatus::Stopped, "Truncated");
                    }
                    CommandEvent::Exited { code, cancelled } => {
                        *quake.inner.stream.borrow_mut() = None;
                        if cancelled {
                            ui::set_quake_status(
                                &quake.inner.card,
                                QuakeStatus::Stopped,
                                "Stopped",
                            );
                        } else if code == Some(0) {
                            if !quake.inner.has_output.get() {
                                quake.append_meta("(completed with no output)\n");
                            }
                            ui::set_quake_status(&quake.inner.card, QuakeStatus::Success, "Exit 0");
                        } else if let Some(n) = code {
                            ui::set_quake_status(
                                &quake.inner.card,
                                QuakeStatus::Failed,
                                &format!("Exit {n}"),
                            );
                        } else {
                            ui::set_quake_status(
                                &quake.inner.card,
                                QuakeStatus::Stopped,
                                "Signaled",
                            );
                        }
                        break;
                    }
                    CommandEvent::SpawnError(err) => {
                        *quake.inner.stream.borrow_mut() = None;
                        quake.append_stream_text(
                            StreamKind::Stderr,
                            &format!("spawn error: {err}\n"),
                        );
                        ui::set_quake_status(&quake.inner.card, QuakeStatus::Failed, "Error");
                        break;
                    }
                }
            }
        });
        true
    }

    /// Execute the current command via `swaymsg exec` (`Enter`) and dismiss
    /// Helm, retaining classic detached command execution.
    pub fn exec_and_hide(&self) -> bool {
        let cmd = self.resolved_command();
        if cmd.is_empty() {
            return false;
        }
        self.cancel_stream();
        record_history(&cmd);
        swaypplet_launcher::exec_in_sway(&cmd);
        (self.inner.on_hide)();
        true
    }

    /// Stop an actively streaming command in place (`Ctrl+C`) while keeping
    /// its captured output visible. Returns `true` if a stream was running.
    pub fn stop_stream(&self) -> bool {
        if !self.is_streaming() {
            return false;
        }
        self.cancel_stream();
        self.append_meta("\n^C [stopped]\n");
        ui::set_quake_status(&self.inner.card, QuakeStatus::Stopped, "Stopped");
        true
    }

    /// Immediately kill any active [`CommandStream`] and its entire process
    /// group (`Esc`, unmap, hide, `Drop`, new query, phase exit).
    pub fn cancel_stream(&self) {
        self.inner
            .stream_gen
            .set(self.inner.stream_gen.get().wrapping_add(1));
        if let Some(stream) = self.inner.stream.borrow_mut().take() {
            stream.cancel();
            drop(stream);
        }
    }

    /// Whether a `CommandStream` is currently active.
    pub fn is_streaming(&self) -> bool {
        self.inner
            .stream
            .borrow()
            .as_ref()
            .is_some_and(CommandStream::is_running)
    }

    /// Accept the active `Tab` ghost completion (or cycle/fill the selected
    /// history shard when no prefix ghost is active).
    pub fn accept_ghost(&self) -> bool {
        if let Some(full) = self.inner.ghost_full.borrow().clone() {
            self.fill_command(&full);
            return true;
        }
        let target = self
            .inner
            .selected_shard
            .get()
            .or_else(|| (!self.inner.shards.borrow().is_empty()).then_some(0));
        if let Some(idx) = target {
            return self.select_shard_index(idx);
        }
        false
    }

    /// Step selection through the right-hand history/runner shards (`↑`/`↓`).
    pub fn step_shard(&self, delta: i32) {
        let len = self.inner.shards.borrow().len();
        if len == 0 {
            self.inner.selected_shard.set(None);
            self.update_shard_visuals();
            return;
        }
        let next = match self.inner.selected_shard.get() {
            None => {
                if delta >= 0 {
                    Some(0)
                } else {
                    Some(len - 1)
                }
            }
            Some(cur) => {
                if delta < 0 {
                    if cur == 0 { None } else { Some(cur - 1) }
                } else {
                    Some((cur + 1).min(len - 1))
                }
            }
        };
        self.inner.selected_shard.set(next);
        self.update_shard_visuals();
    }

    /// Fill history/runner shard `idx` (`0..MAX_SHARDS`, `Alt+1..5` or click)
    /// into `#viewfinder` as `>{cmd}` and auto-kill any running stream.
    pub fn select_shard_index(&self, idx: usize) -> bool {
        let Some(item) = self.inner.shards.borrow().get(idx).cloned() else {
            return false;
        };
        self.fill_command(&item.cmd);
        true
    }

    /// Illuminate `Alt+1..5` shard keycaps while `Alt` is held.
    pub fn set_alt_hints(&self, held: bool) {
        ui::set_alt_hints(&self.inner.card.root, held);
    }

    /// Cancel any running stream and reset transient UI state on Helm open.
    pub fn reset(&self) {
        self.cancel_stream();
        self.inner.reticle_snap.cancel();
        self.inner.current_cmd.borrow_mut().clear();
        *self.inner.ghost_full.borrow_mut() = None;
        self.inner.selected_shard.set(None);
        ui::set_viewfinder_ghost(&self.inner.viewfinder, None);
        ui::set_quake_prompt(&self.inner.card, "", None);
        ui::set_quake_status(&self.inner.card, QuakeStatus::Idle, "Ready");
        self.show_ready_hint();
        self.set_alt_hints(false);
    }

    fn resolved_command(&self) -> String {
        let cmd = self.inner.current_cmd.borrow().clone();
        if !cmd.is_empty() {
            return cmd;
        }
        if let Some(idx) = self.inner.selected_shard.get()
            && let Some(shard) = self.inner.shards.borrow().get(idx)
        {
            return shard.cmd.clone();
        }
        String::new()
    }

    fn fill_command(&self, cmd: &str) {
        self.cancel_stream();
        let Some(entry) = self.inner.entry.upgrade() else {
            return;
        };
        entry.set_text(&format!(">{cmd}"));
        entry.set_position(-1);
        entry.grab_focus();
    }

    fn show_ready_hint(&self) {
        self.inner.card.buffer.set_text("");
        self.inner.has_output.set(false);
        let mut end = self.inner.card.buffer.end_iter();
        self.inner
            .card
            .buffer
            .insert_with_tags(&mut end, READY_HINT, &[&self.inner.card.meta_tag]);
    }

    fn append_stream_text(&self, kind: StreamKind, text: &str) {
        self.inner.has_output.set(true);
        let buf = &self.inner.card.buffer;
        let mut end = buf.end_iter();
        match kind {
            StreamKind::Stdout => buf.insert(&mut end, text),
            StreamKind::Stderr => {
                buf.insert_with_tags(&mut end, text, &[&self.inner.card.stderr_tag])
            }
        }
        self.trim_and_scroll();
    }

    fn append_meta(&self, text: &str) {
        let buf = &self.inner.card.buffer;
        let mut end = buf.end_iter();
        buf.insert_with_tags(&mut end, text, &[&self.inner.card.meta_tag]);
        self.trim_and_scroll();
    }

    fn trim_and_scroll(&self) {
        let buf = &self.inner.card.buffer;
        let lines = buf.line_count();
        if lines > MAX_BUFFER_LINES {
            let mut start = buf.start_iter();
            if let Some(mut cut) = buf.iter_at_line(lines - MAX_BUFFER_LINES) {
                buf.delete(&mut start, &mut cut);
            }
        }
        let adj = self.inner.card.scroller.vadjustment();
        adj.set_value((adj.upper() - adj.page_size()).max(0.0));
    }

    fn rebuild_shards(&self, remote: &[SearchResult]) {
        let cmd = self.inner.current_cmd.borrow().clone();
        let history = read_history();
        let shards = build_shards(&cmd, &history, remote);
        let ghost = find_ghost_completion(&cmd, &shards);

        *self.inner.ghost_full.borrow_mut() = ghost.as_ref().map(|(full, _)| full.clone());
        ui::set_quake_prompt(
            &self.inner.card,
            if cmd.is_empty() { "…" } else { &cmd },
            ghost.as_ref().map(|(_, suffix)| suffix.as_str()),
        );
        if self.inner.visible.get() {
            let vf_hint = ghost.as_ref().map(|(full, _)| format!("Tab ▸ {full}"));
            ui::set_viewfinder_ghost(&self.inner.viewfinder, vf_hint.as_deref());
        }

        ui::clear_children(&self.inner.card.shards_box);
        let mut widgets = Vec::with_capacity(shards.len());
        for (idx, item) in shards.iter().enumerate() {
            let shard = ui::quake_shard(idx + 1, &item.cmd, item.meta);
            let click = gtk4::GestureClick::new();
            let weak = Rc::downgrade(&self.inner);
            click.connect_released(move |_, _, _, _| {
                if let Some(inner) = weak.upgrade() {
                    QuakeCurtain { inner }.select_shard_index(idx);
                }
            });
            shard.root.add_controller(click);
            self.inner.card.shards_box.append(&shard.root);
            widgets.push(shard);
        }
        *self.inner.shards.borrow_mut() = shards;
        *self.inner.shard_widgets.borrow_mut() = widgets;
        if self
            .inner
            .selected_shard
            .get()
            .is_some_and(|i| i >= self.inner.shards.borrow().len())
        {
            self.inner.selected_shard.set(None);
        }
        self.update_shard_visuals();
    }

    fn update_shard_visuals(&self) {
        let sel = self.inner.selected_shard.get();
        let widgets = self.inner.shard_widgets.borrow();
        for (i, w) in widgets.iter().enumerate() {
            ui::set_quake_shard_active(w, sel == Some(i));
        }
        drop(widgets);
        self.sync_reticle();
    }

    fn sync_reticle(&self) {
        if !self.inner.visible.get() {
            return;
        }
        let Some(stage) = self.inner.stage.upgrade() else {
            return;
        };
        if let Some(idx) = self.inner.selected_shard.get()
            && let Some(shard) = self.inner.shard_widgets.borrow().get(idx)
        {
            self.inner.reticle.set_radius(ReticleRadius::Nested);
            self.inner.reticle.track(&stage, &shard.root);
        } else {
            self.inner.reticle.hide();
        }
    }

    fn schedule_reticle_snap(&self) {
        let weak = Rc::downgrade(&self.inner);
        let wait_ms =
            (swaypplet_ui::anim::ms(swaypplet_tokens::motion::ENTER) as u64).saturating_add(120);
        self.inner
            .reticle_snap
            .arm(Duration::from_millis(wait_ms), move || {
                if let Some(inner) = weak.upgrade() {
                    QuakeCurtain { inner }.sync_reticle();
                }
            });
    }

    #[cfg(test)]
    pub fn buffer_text_for_test(&self) -> String {
        let buf = &self.inner.card.buffer;
        buf.text(&buf.start_iter(), &buf.end_iter(), false)
            .to_string()
    }

    #[cfg(test)]
    pub fn ghost_for_test(&self) -> Option<String> {
        self.inner.ghost_full.borrow().clone()
    }

    #[cfg(test)]
    pub fn stream_pid_for_test(&self) -> Option<u32> {
        self.inner
            .stream
            .borrow()
            .as_ref()
            .and_then(CommandStream::pid)
    }

    #[cfg(test)]
    pub fn glass_radius_for_test(&self) -> Option<[f64; 4]> {
        ui::card::glass_radius(&self.inner.card.root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_command_after_prefix() {
        assert_eq!(extract_command(">git status"), "git status");
        assert_eq!(extract_command(" >  cargo check "), "cargo check");
        assert_eq!(extract_command(">"), "");
        assert_eq!(extract_command("plain"), "");
    }

    #[test]
    fn builds_deduplicated_shards_and_ghost_completion() {
        clear_history_for_test();
        let history = vec!["git status -sb".into(), "cargo test".into()];
        let remote = vec![
            SearchResult {
                identifier: "git diff".into(),
                text: "git diff".into(),
                subtext: String::new(),
                icon: String::new(),
                provider: "runner".into(),
                score: 10,
                actions: Vec::new(),
            },
            SearchResult {
                identifier: "git status -sb".into(),
                text: "git status -sb".into(),
                subtext: String::new(),
                icon: String::new(),
                provider: "runner".into(),
                score: 9,
                actions: Vec::new(),
            },
        ];
        let shards = build_shards("git st", &history, &remote);
        assert_eq!(shards[0].cmd, "git status -sb");
        assert_eq!(shards[0].meta, "recent");
        // No duplicate of "git status -sb" from runner.
        assert_eq!(
            shards.iter().filter(|s| s.cmd == "git status -sb").count(),
            1
        );
        let ghost = find_ghost_completion("git st", &shards).expect("ghost");
        assert_eq!(ghost, ("git status -sb".into(), "atus -sb".into()));
    }

    #[test]
    fn ghost_completion_is_none_when_exact_or_empty() {
        let shards = vec![ShardItem {
            cmd: "git status".into(),
            meta: "quick",
        }];
        assert_eq!(find_ghost_completion("", &shards), None);
        assert_eq!(find_ghost_completion("git status", &shards), None);
        assert_eq!(
            find_ghost_completion("GIT s", &shards),
            Some(("git status".into(), "tatus".into()))
        );
    }
}
