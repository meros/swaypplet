//! Curves, tweens and springs; an entrance and a slide on real surfaces.

use std::cell::Cell;
use std::rc::Rc;

use gtk4::{graphene, prelude::*};

use super::reveal::glass_channel;
use super::slide::SlideBin;
use super::spring::Spring;
use super::tween::tween_at;

use super::*;

/// However long the first buffer takes, the first frame on screen is the
/// start of the fade, and the fade then runs to its end. On the second
/// show too, when the window has been up before.
#[test]
fn an_entrance_starts_at_the_first_frame() {
    use crate::gtk_test::{run, wait_until};
    use crate::shell::{Namespace, Surface};
    run("entrance at the first frame", || {
        if !animations_enabled() || scale() <= 0.0 {
            return;
        }
        let app = gtk4::Application::builder()
            .application_id("dev.posture.test.entrance")
            .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let _ = app.register(gtk4::gio::Cancellable::NONE);
        let surface = Surface::builder(&app, Namespace::Label)
            .card(crate::ui::Card::Thin)
            .build();
        surface.card().append(&gtk4::Label::new(Some("fade")));
        let window = surface.window().clone();
        let reveal = surface.reveal().expect("a card has one").clone();
        for show in ["first", "second"] {
            surface.show();
            let seen: Rc<Cell<Option<f64>>> = Rc::default();
            let clock = window.frame_clock().expect("shown, so realized");
            let id = clock.connect_after_paint({
                let (seen, reveal) = (seen.clone(), reveal.clone());
                move |_| {
                    if seen.get().is_none() {
                        seen.set(Some(reveal.material_alpha()));
                    }
                }
            });
            // A slow first buffer.
            std::thread::sleep(std::time::Duration::from_millis(200));
            wait_until("a frame is painted", || seen.get().is_some());
            clock.disconnect(id);
            let first = seen.get().unwrap_or(1.0);
            assert!(first < 0.05, "{show} show: first frame at {first:.2}");
            assert!(
                first > 0.0 || reveal.inner.alpha.borrow().is_none(),
                "{show} show: at zero the compositor may never ask for the next frame"
            );
            wait_until("the fade arrives", || reveal.material_alpha() >= 1.0);
            surface.hide();
            wait_until("it is gone", || !window.is_visible());
        }
    });
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-4
}

#[test]
fn a_bezier_runs_from_zero_to_one_and_clamps_outside() {
    for (x1, y1, x2, y2) in [
        (0.2, 0.0, 0.0, 1.0),
        (0.3, 0.0, 1.0, 1.0),
        (0.0, 0.0, 0.0, 1.0),
    ] {
        assert_eq!(cubic_bezier(x1, y1, x2, y2, 0.0), 0.0);
        assert_eq!(cubic_bezier(x1, y1, x2, y2, 1.0), 1.0);
        assert_eq!(cubic_bezier(x1, y1, x2, y2, -0.5), 0.0);
        assert_eq!(cubic_bezier(x1, y1, x2, y2, 1.5), 1.0);
        // Monotonic for these control points.
        let mut last = 0.0;
        for i in 1..=20 {
            let y = cubic_bezier(x1, y1, x2, y2, f64::from(i) / 20.0);
            assert!(y >= last - 1e-9, "({x1}, {y1}, {x2}, {y2}) at {i}");
            last = y;
        }
    }
}

#[test]
fn a_bezier_matches_known_values() {
    // The straight line is the identity.
    assert!(close(cubic_bezier(0.0, 0.0, 1.0, 1.0, 0.3), 0.3));
    // CSS ease-in-out is symmetric about the middle.
    assert!(close(cubic_bezier(0.42, 0.0, 0.58, 1.0, 0.5), 0.5));
    let a = cubic_bezier(0.42, 0.0, 0.58, 1.0, 0.2);
    let b = cubic_bezier(0.42, 0.0, 0.58, 1.0, 0.8);
    assert!(close(a + b, 1.0));
    // A curve whose x slope is zero at the start, where Newton stalls,
    // still lands on the curve by bisection.
    let y = cubic_bezier(0.0, 0.0, 0.0, 1.0, 0.01);
    assert!(y > 0.0 && y < 1.0);
    // Decelerating arrives early; accelerating leaves late.
    assert!(decelerate(0.5) > 0.5);
    assert!(accelerate(0.5) < 0.5);
}

#[test]
fn glass_steps_across_zero_and_eases_between_frosted_states() {
    // Arriving from nothing: the full tint on the first frame.
    assert_eq!(glass_channel(0.0, 0.8, 0.0), 0.0);
    assert_eq!(glass_channel(0.0, 0.8, 0.01), 0.8);
    // Leaving to nothing: the tint holds until the last frame.
    assert_eq!(glass_channel(0.8, 0.0, 0.99), 0.8);
    assert_eq!(glass_channel(0.8, 0.0, 1.0), 0.0);
    // Between two frosted states: the standard curve.
    assert!(close(
        glass_channel(0.4, 0.8, 0.5),
        0.4 + 0.4 * standard(0.5)
    ));
    assert_eq!(glass_channel(0.4, 0.8, 1.0), 0.8);
}

#[test]
fn a_tween_runs_from_where_it_is_to_the_target() {
    assert_eq!(tween_at(0.2, 0.6, 0.0), 0.2);
    assert_eq!(tween_at(0.2, 0.6, 1.0), 0.6);
    assert!(close(tween_at(1.0, 0.0, 0.5), 1.0 - standard(0.5)));
}

/// A slid child is hit where it is drawn, not where layout put it: a
/// notification slotted down its column took no clicks while the bin
/// only moved the pixels. Needs a display; without one it is skipped
/// (a failure under POSTURE_REQUIRE_DISPLAY).
#[test]
fn a_slid_child_is_picked_where_it_is_drawn() {
    crate::gtk_test::run("SlideBin picking", a_slid_child_is_picked);
}

fn a_slid_child_is_picked() {
    let bin = SlideBin::new();
    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    card.set_size_request(100, 50);
    card.set_valign(gtk4::Align::Start);
    card.set_halign(gtk4::Align::End);
    bin.set_child(&card);
    bin.jump_to(300.0);
    // The bin measures as its child does: the slide is no size.
    assert_eq!(bin.measure(gtk4::Orientation::Horizontal, -1).1, 100);
    assert_eq!(bin.measure(gtk4::Orientation::Vertical, 400).1, 50);
    bin.allocate(400, 700, -1, None);
    // What `pick` does on the way down: the point through the child's
    // transform, then the child's own hit test, which for a plain box is
    // its own rectangle. Not `pick` or `contains`: both answer no for a
    // widget that is not mapped, and mapping wants a window.
    let hit = |x: f32, y: f32| {
        bin.compute_point(&card, &graphene::Point::new(x, y))
            .is_some_and(|p| {
                (0.0..card.width() as f32).contains(&p.x())
                    && (0.0..card.height() as f32).contains(&p.y())
            })
    };
    assert!(hit(350.0, 320.0));
    assert!(!hit(350.0, 20.0));
    let b = card.compute_bounds(&bin).expect("allocated");
    assert_eq!(
        (b.x(), b.y(), b.width(), b.height()),
        (300.0, 300.0, 100.0, 50.0)
    );

    // Collapsed: scaled symmetrically around the horizontal center (x = 200),
    // and picked there too. A 100px card at x=300 scales to x=250, width=50.
    bin.set_scale(0.5);
    bin.allocate(400, 700, -1, None);
    let b = card.compute_bounds(&bin).expect("allocated");
    assert_eq!(
        (b.x(), b.y(), b.width(), b.height()),
        (250.0, 300.0, 50.0, 25.0)
    );
    assert!(hit(275.0, 310.0));
    assert!(!hit(320.0, 310.0));
}

/// A slid card (a notification) is rebuilt with every list update: the
/// bin, a settle in flight and the card in it go with the last handle.
#[test]
fn spring_critically_damped_converges_without_overshoot() {
    let mut s = Spring::morph(0.0);
    s.set_target(200.0);
    assert!(!s.is_settled());
    let mut prev = 0.0;
    let mut settled = false;
    for _ in 0..120 {
        settled = s.step_raw(1.0 / 60.0);
        assert!(
            s.value() >= prev - 1e-9 && s.value() <= 200.0 + 1e-6,
            "monotonic without overshoot: prev={prev} now={}",
            s.value()
        );
        prev = s.value();
        if settled {
            break;
        }
    }
    assert!(settled, "spring should settle within 2s");
    assert_eq!(s.value(), 200.0);
    assert_eq!(s.velocity(), 0.0);
}

#[test]
fn spring_handles_large_dt_and_retargeting() {
    let mut s = Spring::new(540.0, 38.0, 10.0);
    s.set_target(110.0);
    // Step a few frames, then retarget mid-flight: velocity carries across.
    for _ in 0..4 {
        s.step_raw(1.0 / 60.0);
    }
    let mid_v = s.velocity();
    assert!(mid_v > 0.0);
    s.set_target(50.0);
    assert_eq!(s.velocity(), mid_v);
    // Even a huge 0.5s frame stall stays finite and converges cleanly.
    s.step_raw(0.5);
    assert!(s.value().is_finite());
    for _ in 0..120 {
        if s.step_raw(1.0 / 60.0) {
            break;
        }
    }
    assert!(s.is_settled());
    assert_eq!(s.value(), 50.0);
}

#[test]
fn spring_respects_reduced_motion_and_motion_scale() {
    // Reduced motion (scale 0.0) snaps in one tick.
    let mut reduced = Spring::morph(0.0);
    reduced.set_target(300.0);
    assert!(reduced.step_with_scale(1.0 / 60.0, 0.0));
    assert_eq!(reduced.value(), 300.0);
    assert_eq!(reduced.velocity(), 0.0);

    // Half duration (scale 0.5) covers more ground per wall-clock tick than 1.0,
    // and 2x stretched (scale 2.0) covers less.
    let mut fast = Spring::morph(0.0);
    let mut normal = Spring::morph(0.0);
    let mut slow = Spring::morph(0.0);
    fast.set_target(100.0);
    normal.set_target(100.0);
    slow.set_target(100.0);
    fast.step_with_scale(0.05, 0.5);
    normal.step_with_scale(0.05, 1.0);
    slow.step_with_scale(0.05, 2.0);
    assert!(fast.value() > normal.value());
    assert!(normal.value() > slow.value());
}

#[test]
fn a_dropped_slide_bin_is_freed_with_its_child() {
    crate::gtk_test::run("slide bin freed", || {
        let bin = SlideBin::new();
        bin.set_child(&crate::ui::row("x", "Title", "Sub").root);
        bin.slide_to(40.0, 200.0);
        crate::gtk_test::assert_freed("slide bin", bin);
    });
}
