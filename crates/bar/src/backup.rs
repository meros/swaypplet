//! Backup segment — right instrument track, before the mode glyph.
//!
//! Deliberately not a hazard: the hazard lane is zero width when healthy
//! (docs/BAR_VISION.md, increment 7), and this instrument is wanted while
//! things are *fine*, as the one glance that says the nightly restic jobs
//! ran. So it lives with the other instruments, quiet and monochrome at
//! rest, amber when a run failed or the newest success is two nights old.
//!
//! One glyph, no text: the numbers belong in the tooltip, which is where
//! the question the glyph provokes gets answered, and in the Helm's power
//! sheet (`swaypplet_widgets::backup`) for the full readout. State comes from
//! `swaypplet_system::backup`, which watches the status directory, so this segment
//! owns no timer and reads no files.

use std::rc::Rc;

use gtk4::prelude::*;

use swaypplet_system::backup::{BackupStatusService, Tier};
use swaypplet_ui::ui;

/// The glyph's tone per tier. This breaks the battery's rest-is-faint rule
/// on purpose: the glance this instrument exists for is "the nightly jobs
/// ran", so success is the resting state and the segment earns its width
/// by being readable when nothing is wrong. Running is plain ink, a
/// failed or two-night-old run the warning tone. Unknown is faint, because
/// a bar with no status files must claim nothing. The fill, the divider
/// and the ends come from the segment, as for every other instrument.
fn tone(tier: Tier) -> ui::Tone {
    match tier {
        Tier::Ok => ui::Tone::Success,
        Tier::Running => ui::Tone::Fg,
        Tier::Stale | Tier::Failed => ui::Tone::Warning,
        Tier::Unknown => ui::Tone::Faint,
    }
}

pub fn build(service: &Rc<BackupStatusService>) -> gtk4::Box {
    let segment = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .hexpand(false)
        .css_classes(["bar-seg"])
        .build();
    ui::segment::adopt(&segment, false);

    let glyph = gtk4::Label::builder()
        .halign(gtk4::Align::Center)
        .hexpand(true)
        .build();
    segment.append(&glyph);

    // Weak: the service outlives a bar unplugged with its output.
    let render = {
        let service = service.clone();
        let segment = segment.downgrade();
        let glyph = glyph.downgrade();
        move || {
            let (Some(segment), Some(glyph)) = (segment.upgrade(), glyph.upgrade()) else {
                return;
            };
            let snapshot = service.snapshot();
            let tier = snapshot.tier();
            glyph.set_label(tier.icon());
            ui::set_tone(&glyph, tone(tier));
            segment.set_tooltip_text(Some(&snapshot.tooltip()));
        }
    };

    render();
    service.changes().watch(&segment, move |_| render());
    segment
}

#[cfg(test)]
mod tests {
    /// A bar is built again when its output comes back, and the backup
    /// service outlives it: the dropped bar's segment must be freed. The
    /// service is the real one, which only reads and watches a directory.
    #[test]
    fn a_dropped_backup_segment_is_freed() {
        swaypplet_ui::gtk_test::run("backup segment freed", || {
            let service = swaypplet_system::backup::BackupStatusService::start();
            let before = service.changes().len();
            swaypplet_ui::gtk_test::assert_freed("backup segment", super::build(&service));
            assert_eq!(service.changes().len(), before);
        });
    }
}
