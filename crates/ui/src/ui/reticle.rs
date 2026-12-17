//! Focus Reticle: lightweight non-glass overlay painted with `--focus-ring`
//! that glides on a spring (`stiffness = 540, damping = 38`) inside a
//! [`SpatialStage`] to frame the active item without ever adopting `.ui-card`
//! or absorbing pointer events.

use gtk4::prelude::*;

use super::class::{swap, toggle};
use super::spatial::{Pose, SpatialStage};
use crate::anim::Spring;

/// Corner radius of a [`Reticle`], matching the token of the item it frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReticleRadius {
    /// Standard row, tile, or control pod (`--radius-tile`).
    #[default]
    Tile,
    /// Floating glass slab (`--radius-card`).
    Card,
    /// Nested inner thumbnail or badge (`--radius-nested`).
    Nested,
    /// Full pill (`--radius-pill`).
    Pill,
}

const RADIUS_CLASSES: [&str; 3] = ["card", "nested", "pill"];

/// A non-glass focus ring overlay driven by [`SpatialStage`]'s spring engine.
#[derive(Clone, Debug)]
pub struct Reticle {
    root: gtk4::Box,
}

/// Construct a new hidden, click-through [`Reticle`].
pub fn reticle() -> Reticle {
    Reticle::new()
}

impl Reticle {
    pub fn new() -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        root.add_css_class("ui-reticle");
        root.set_can_target(false);
        root.set_can_focus(false);
        root.set_focusable(false);
        Self { root }
    }

    /// The underlying overlay widget (never a `.ui-card`, never takes pointer
    /// input). Mount it last in a [`SpatialStage`] via [`Self::mount`] so it
    /// paints above every glass slab.
    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    /// Mount the reticle on `stage` as its top overlay child, initially hidden.
    pub fn mount(&self, stage: &SpatialStage) {
        stage.add(&self.root, Pose::rect(0.0, 0.0, 0.0, 0.0));
    }

    /// Match the corner radius of the focused item.
    pub fn set_radius(&self, radius: ReticleRadius) {
        let class = match radius {
            ReticleRadius::Tile => None,
            ReticleRadius::Card => Some("card"),
            ReticleRadius::Nested => Some("nested"),
            ReticleRadius::Pill => Some("pill"),
        };
        swap(&self.root, RADIUS_CLASSES, class);
    }

    /// Whether the reticle is currently visible on a target.
    pub fn is_visible(&self) -> bool {
        self.root.has_css_class("visible")
    }

    /// Fade the reticle out. The next [`Self::aim_at`] or [`Self::track`] will
    /// snap straight to the new target instead of flying in from where it hid.
    pub fn hide(&self) {
        toggle(&self.root, "visible", false);
    }

    /// Snap the reticle directly to `pose` and show it (useful on stage resize
    /// so the ring stays locked to its target without trailing behind).
    pub fn snap_to(&self, stage: &SpatialStage, pose: Pose) {
        stage.set_pose(&self.root, pose);
        toggle(&self.root, "visible", true);
    }

    /// Move the reticle to `pose` inside `stage`: snaps immediately when
    /// appearing from hidden, and spring-glides (`540, 38`, reduced-motion
    /// safe) when moving between already-visible targets.
    pub fn aim_at(&self, stage: &SpatialStage, pose: Pose) {
        if !self.is_visible() {
            self.snap_to(stage, pose);
        } else {
            stage.animate_to_with(
                &self.root,
                pose,
                Spring::RETICLE_STIFFNESS,
                Spring::RETICLE_DAMPING,
            );
        }
    }

    /// Aim the reticle at `target`'s visual bounds inside `stage`. Hides the
    /// reticle and returns `false` if `target` has no area in `stage`.
    pub fn track(&self, stage: &SpatialStage, target: &impl IsA<gtk4::Widget>) -> bool {
        let Some(bounds) = target.compute_bounds(stage) else {
            self.hide();
            return false;
        };
        if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            self.hide();
            return false;
        }
        self.aim_at(
            stage,
            Pose::rect(
                f64::from(bounds.x()),
                f64::from(bounds.y()),
                f64::from(bounds.width()),
                f64::from(bounds.height()),
            ),
        );
        true
    }
}

impl Default for Reticle {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reticle_is_non_glass_non_targeting_and_glides_between_targets() {
        crate::gtk_test::run("Reticle tracking and spring glide", || {
            let stage = SpatialStage::new();
            let a = crate::ui::vbox(0);
            let b = crate::ui::vbox(0);
            let ret = reticle();

            assert!(!crate::ui::card::is_card(ret.widget()));
            assert_eq!(crate::ui::card::glass_radius(ret.widget()), None);
            assert!(!ret.widget().can_target());
            assert!(!ret.widget().is_focusable());
            assert!(!ret.is_visible());

            stage.add(&a, Pose::rect(40.0, 60.0, 200.0, 44.0));
            stage.add(&b, Pose::rect(40.0, 120.0, 240.0, 44.0));
            ret.mount(&stage);
            let _ = stage.measure(gtk4::Orientation::Horizontal, -1);
            let _ = stage.measure(gtk4::Orientation::Vertical, 800);
            stage.allocate(800, 600, -1, None);

            // First track from hidden snaps directly onto `a` (no fly-in from 0,0).
            assert!(ret.track(&stage, &a));
            assert!(ret.is_visible());
            assert_eq!(
                stage.pose(ret.widget()),
                Some(Pose::rect(40.0, 60.0, 200.0, 44.0))
            );
            assert!(!stage.is_animating());

            // Tracking `b` while visible starts the spring glide and settles on `b`.
            assert!(ret.track(&stage, &b));
            assert_eq!(
                stage.target_pose(ret.widget()),
                Some(Pose::rect(40.0, 120.0, 240.0, 44.0))
            );
            for _ in 0..120 {
                if stage.advance(1.0 / 60.0, 1.0) {
                    break;
                }
            }
            assert_eq!(
                stage.pose(ret.widget()),
                Some(Pose::rect(40.0, 120.0, 240.0, 44.0))
            );

            // Radius variants swap cleanly.
            ret.set_radius(ReticleRadius::Card);
            assert!(ret.widget().has_css_class("card"));
            ret.set_radius(ReticleRadius::Pill);
            assert!(!ret.widget().has_css_class("card"));
            assert!(ret.widget().has_css_class("pill"));
            ret.set_radius(ReticleRadius::Tile);
            assert!(!ret.widget().has_css_class("pill"));

            // Hiding makes the next aim snap rather than glide from stale pos.
            ret.hide();
            assert!(!ret.is_visible());
            ret.aim_at(&stage, Pose::rect(10.0, 10.0, 100.0, 32.0));
            assert!(ret.is_visible());
            assert_eq!(
                stage.pose(ret.widget()),
                Some(Pose::rect(10.0, 10.0, 100.0, 32.0))
            );
        });
    }
}
