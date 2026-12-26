//! The plans and their curves, a transition cut off midway, and a real player.

use std::path::PathBuf;
use std::time::Instant;

use posture_model::store::OnBattery;

use super::plan::{Cmd, Curve, FLOOR, Player, SPEED_SPAN, ease, plan, plays_at_base, schedule};
use super::worker::{Go, POLL, Wake, Worker};

use super::*;

fn playing(base: f64) -> Player {
    Player {
        base,
        speed: base,
        paused: false,
        held: false,
        video: true,
    }
}

fn paused_here(base: f64) -> Player {
    Player {
        speed: FLOOR,
        paused: true,
        held: true,
        ..playing(base)
    }
}

fn black_here(base: f64) -> Player {
    Player {
        video: false,
        ..paused_here(base)
    }
}

/// What going black does after the speed, from a playing player.
const DOWN: [Cmd; 6] = [
    Cmd::Covered,
    Cmd::Pause(true),
    Cmd::Video(false),
    Cmd::Frame(false),
    Cmd::Blackout,
    Cmd::Lift,
];

#[test]
fn only_running_on_the_battery_changes_anything() {
    let on = Some(true);
    assert_eq!(wanted(OnBattery::Keep, on), Target::Play);
    assert_eq!(wanted(OnBattery::Pause, on), Target::Pause);
    assert_eq!(wanted(OnBattery::Black, on), Target::Black);
    for setting in OnBattery::ALL {
        assert_eq!(wanted(setting, Some(false)), Target::Play);
        assert_eq!(wanted(setting, None), Target::Play);
    }
}

#[test]
fn the_curves_run_end_to_end_the_right_way() {
    for curve in [Curve::Out, Curve::In] {
        assert_eq!(ease(curve, 0.0), 0.0);
        assert_eq!(ease(curve, 1.0), 1.0);
        let mut last = 0.0;
        for i in 1..=100 {
            let v = ease(curve, f64::from(i) / 100.0);
            assert!(v >= last, "{curve:?} goes back at {i}");
            last = v;
        }
    }
    // Slowing: most of the drop early. Starting: most of the rise late.
    assert!(ease(Curve::Out, 0.5) > 0.8);
    assert!(ease(Curve::In, 0.5) < 0.2);
}

#[test]
fn slowing_down_is_a_write_per_refresh_from_the_base_to_the_floor_then_a_pause() {
    let p = plan(&playing(0.5), false, false, Target::Pause);
    // No curtain to take away, but the mode is let go all the same.
    assert_eq!(p.before, vec![Cmd::FadeOut]);
    assert_eq!(p.after, vec![Cmd::Pause(true)]);
    assert_eq!(p.speed.span, SPEED_SPAN);
    assert_eq!(p.speed.curve, Curve::Out);
    let steps = schedule(&p.speed);
    assert_eq!(steps.len(), 150);
    let speeds: Vec<f64> = steps.iter().map(|s| s.speed).collect();
    assert!(speeds.windows(2).all(|w| w[1] < w[0]), "{speeds:?}");
    assert_eq!(*speeds.last().unwrap(), FLOOR);
    assert_eq!(steps.last().unwrap().at, SPEED_SPAN);
    // The base is the player's, whatever it is.
    let p = plan(&playing(1.25), false, false, Target::Pause);
    assert_eq!(p.speed.from, 1.25);
}

#[test]
fn starting_up_undoes_our_pause_first_then_climbs_slowly() {
    let p = plan(&paused_here(0.5), false, false, Target::Play);
    assert_eq!(p.before, vec![Cmd::Pause(false), Cmd::FadeOut]);
    assert!(p.after.is_empty());
    assert_eq!((p.speed.from, p.speed.to), (FLOOR, 0.5));
    assert_eq!(p.speed.curve, Curve::In);
    assert_eq!(p.speed.span, SPEED_SPAN);
    let steps = schedule(&p.speed);
    let first = steps[0].speed;
    assert!(first - FLOOR < 0.001, "starts slow: {first}");
}

#[test]
fn a_pause_that_is_not_ours_is_left_alone() {
    let theirs = Player {
        held: false,
        ..paused_here(0.5)
    };
    let p = plan(&theirs, false, false, Target::Play);
    assert_eq!(p.before, vec![Cmd::FadeOut], "never resumed");
    // Its speed is still ours to give back.
    assert!(p.speed.moves());
    // Already paused by someone else, going to Pause: no pause to send,
    // so none is held.
    let p = plan(
        &Player {
            paused: true,
            ..playing(0.5)
        },
        false,
        false,
        Target::Pause,
    );
    assert!(p.after.is_empty());
}

#[test]
fn black_is_the_curtain_over_the_playing_video_then_a_stop_under_it() {
    let p = plan(&playing(0.5), false, false, Target::Black);
    assert_eq!(p.before, vec![Cmd::FadeIn]);
    // The video plays on at its speed while the curtain comes down.
    assert!(!p.speed.moves());
    assert!(schedule(&p.speed).is_empty());
    // Everything after waits for the curtain; the background only once
    // mpv draws black, and the curtain lifts off black.
    assert_eq!(p.after, DOWN.to_vec());
}

#[test]
fn back_from_black_the_picture_returns_under_the_curtain_first() {
    let p = plan(&black_here(0.5), true, false, Target::Play);
    assert_eq!(
        p.before,
        vec![
            Cmd::Cover,
            Cmd::Restore,
            Cmd::Video(true),
            Cmd::Frame(true),
            Cmd::Pause(false),
            Cmd::FadeOut,
        ]
    );
    assert!(p.after.is_empty());
    // Back at its base speed at once, not a slow start: that is the
    // pause mode's.
    assert_eq!(p.speed.to, 0.5);
    assert!(p.speed.span.is_zero());
    // A panel that restarted while black does not know the background
    // is black; the video track being off says so.
    let p = plan(&black_here(0.5), false, false, Target::Play);
    assert_eq!(&p.before[..2], &[Cmd::Cover, Cmd::Restore]);
}

#[test]
fn between_pause_and_black_on_battery() {
    // Paused, then black is picked: only the curtain moves.
    let p = plan(&paused_here(0.5), false, false, Target::Black);
    assert_eq!(p.before, vec![Cmd::FadeIn]);
    assert!(!p.speed.moves());
    assert_eq!(
        p.after,
        vec![
            Cmd::Covered,
            Cmd::Video(false),
            Cmd::Frame(false),
            Cmd::Blackout,
            Cmd::Lift,
        ]
    );
    // Black, then pause is picked: the picture comes back, still held.
    let p = plan(&black_here(0.5), true, false, Target::Pause);
    assert_eq!(
        p.before,
        vec![
            Cmd::Cover,
            Cmd::Restore,
            Cmd::Video(true),
            Cmd::Frame(true),
            Cmd::FadeOut,
        ]
    );
    assert!(!p.speed.moves());
    assert!(p.after.is_empty());
}

#[test]
fn a_transition_cut_off_turns_around_where_it_is() {
    // Slowing down, cut off at 0.2 by mains: back up from 0.2, for the
    // share of the span that distance is.
    let midway = Player {
        speed: 0.2,
        ..playing(0.5)
    };
    let p = plan(&midway, false, false, Target::Play);
    assert_eq!(p.before, vec![Cmd::FadeOut]);
    assert!(p.after.is_empty());
    assert_eq!((p.speed.from, p.speed.to), (0.2, 0.5));
    let share = 0.3 / (0.5 - FLOOR);
    let span = SPEED_SPAN.as_secs_f64() * share;
    assert!((p.speed.span.as_secs_f64() - span).abs() < 1e-6);
    assert!(schedule(&p.speed)[0].speed > 0.2);
    // Going black, cut off by mains with the curtain half up: the
    // curtain goes back from where it is (the curtain's own business),
    // nothing to restore, nothing to cover.
    let p = plan(&midway, false, true, Target::Play);
    assert_eq!(p.before, vec![Cmd::FadeOut]);
    // Coming back from black, cut off by unplugging again with the
    // video back and the curtain going: it comes up again from where it
    // got to, and nothing is restored twice.
    let coming_back = Player {
        speed: 0.1,
        ..playing(0.5)
    };
    let p = plan(&coming_back, false, false, Target::Black);
    assert_eq!(p.before, vec![Cmd::FadeIn]);
    assert_eq!(p.after, DOWN.to_vec());
    // Cut off after the video went but before the curtain lifted: it
    // still lifts.
    let p = plan(&black_here(0.5), true, true, Target::Black);
    assert_eq!(p.after, vec![Cmd::Lift]);
}

#[test]
fn a_restarted_player_is_taken_from_where_it_comes_up() {
    // mpvpaper restarted while black: it plays at its own speed, its
    // video on. The background is already black.
    let p = plan(&playing(0.5), true, false, Target::Black);
    assert_eq!(p.before, vec![Cmd::FadeIn]);
    assert!(!p.speed.moves());
    assert_eq!(
        p.after,
        vec![
            Cmd::Covered,
            Cmd::Pause(true),
            Cmd::Video(false),
            Cmd::Frame(false),
            Cmd::Lift,
        ]
    );
    // Restarted while a pause was wanted: slowed again from its speed.
    let p = plan(&playing(0.75), false, false, Target::Pause);
    assert_eq!(p.speed.from, 0.75);
    assert_eq!(p.after, vec![Cmd::Pause(true)]);
}

#[test]
fn settled_is_nothing_to_do() {
    assert!(plan(&playing(0.5), false, false, Target::Play).is_empty());
    assert!(plan(&paused_here(0.5), false, false, Target::Pause).is_empty());
    assert!(plan(&black_here(0.5), true, false, Target::Black).is_empty());
    let p = plan(&playing(0.5), false, false, Target::Play);
    assert!(schedule(&p.speed).is_empty());
}

fn idle_worker() -> (mpsc::Sender<Msg>, Worker) {
    let (tx, rx) = mpsc::channel::<Msg>();
    let w = Worker {
        bg_black: false,
        ..Worker::new(rx, Box::new(|_| {}))
    };
    (tx, w)
}

/// A new speed is the player's at once only while it plays; held
/// slowed or black, it is the base the way back comes to.
#[test]
fn a_new_speed_plays_at_once_only_while_playing() {
    assert!(plays_at_base(Target::Play));
    assert!(!plays_at_base(Target::Pause));
    assert!(!plays_at_base(Target::Black));
    // And the way back from either goes to the base marked on the
    // player, which is where the new speed went.
    let p = plan(&paused_here(2.0), false, false, Target::Play);
    assert_eq!(p.speed.to, 2.0);
    let p = plan(&black_here(0.25), true, false, Target::Play);
    assert_eq!(p.speed.to, 0.25);
}

/// A speed that comes in midway through a transition does not turn it
/// around; it waits, and is given once.
#[test]
fn a_speed_midway_waits_for_the_transition_to_end() {
    let (tx, w) = idle_worker();
    let mut want = Want {
        target: Target::Pause,
        restore: None,
    };
    tx.send(Msg::Speed(1.5)).unwrap();
    assert!(matches!(
        w.wait(&mut want, Instant::now() + POLL, None),
        Wake::Due
    ));
    assert!(w.speed_due.get());
    assert_eq!(w.speed.get(), 1.5);
    // Between transitions it is a note like any other, the want kept.
    let mut pending = None;
    w.note(Msg::Speed(0.5), &mut pending);
    w.note(
        Msg::Want(Want {
            target: Target::Play,
            restore: None,
        }),
        &mut pending,
    );
    assert_eq!(w.speed.get(), 0.5);
    assert!(pending.is_some_and(|p| p.target == Target::Play));
}

#[test]
fn a_curtain_up_before_the_speed_is_down_is_not_waited_for_again() {
    let (tx, mut w) = idle_worker();
    let n = w.tell(wallpaper_curtain::Cmd::In);
    let mut want = Want {
        target: Target::Black,
        restore: None,
    };
    // The curtain lands while the worker waits on the speed's clock.
    tx.send(Msg::Covered(n)).unwrap();
    assert!(matches!(
        w.wait(&mut want, Instant::now() + POLL, None),
        Wake::Due
    ));
    let started = Instant::now();
    assert!(matches!(w.await_cover(&mut want, n), Go::On));
    assert!(started.elapsed() < Duration::from_millis(100));
    // A newer curtain is not taken for up by an older answer.
    let newer = w.tell(wallpaper_curtain::Cmd::Cover);
    assert!(w.covered.get() < newer);
}

/// Drive a real player through a script of targets, without a curtain
/// (one that is up at once), for a check of the worker alone:
/// `WALLPAPER_SOCK=<mpv socket> WALLPAPER_SCRIPT="pause:4,play:1.2"`
/// (each target held for that many seconds; `speed=1.5:1` tells a new
/// `look.video_speed`), with `SWAYSOCK` set for the background. The
/// curtain itself needs the panel: `POSTURE_WALLPAPER_SCRIPT`.
#[test]
#[ignore]
fn drive_a_real_player() {
    let path = PathBuf::from(std::env::var("WALLPAPER_SOCK").expect("WALLPAPER_SOCK"));
    let script = std::env::var("WALLPAPER_SCRIPT").expect("WALLPAPER_SCRIPT");
    let (tx, rx) = mpsc::channel::<Msg>();
    let ack: mpsc::Sender<Msg> = tx.clone();
    let curtain: Box<dyn Fn(ToCurtain) + Send> = Box::new(move |ToCurtain(cmd, n)| {
        eprintln!("curtain: {cmd:?}");
        let _ = ack.send(Msg::Covered(n));
    });
    let worker = std::thread::spawn(move || worker(path, rx, curtain));
    let start = Instant::now();
    for item in script.split(',') {
        let (name, secs) = item.split_once(':').expect("target:seconds");
        if let Some(speed) = name.strip_prefix("speed=") {
            eprintln!("t={:.2}s -> speed {speed}", start.elapsed().as_secs_f64());
            tx.send(Msg::Speed(speed.parse().unwrap())).unwrap();
            std::thread::sleep(Duration::from_secs_f64(secs.parse().unwrap()));
            continue;
        }
        let target = match name {
            "play" => Target::Play,
            "pause" => Target::Pause,
            "black" => Target::Black,
            other => panic!("no target {other}"),
        };
        eprintln!("t={:.2}s -> {target:?}", start.elapsed().as_secs_f64());
        tx.send(Msg::Want(Want {
            target,
            restore: None,
        }))
        .unwrap();
        std::thread::sleep(Duration::from_secs_f64(secs.parse().unwrap()));
    }
    // The curtain's sender keeps the channel open: the worker is left
    // to the end of the process rather than joined.
    drop(worker);
}
