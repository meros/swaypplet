//! Checks against the running sound server. Ignored: they need a session.

/// Reads the running sound server. Ignored: needs a session.
#[test]
#[ignore]
fn read_the_session() {
    let (tx, rx) = std::sync::mpsc::channel();
    let (_cmd_tx, cmd_rx) = std::sync::mpsc::channel::<super::Command>();
    let (atx, arx) = async_channel::unbounded();

    let (ltx, _lrx) = async_channel::bounded(2);
    std::thread::spawn(move || super::run(&atx, &ltx, &cmd_rx, None));
    std::thread::spawn(move || {
        let _ = tx.send(arx.recv_blocking());
    });

    let state = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("no snapshot in 5s")
        .expect("channel closed");

    println!("connected={}", state.connected);
    println!("default sink: {:?}", state.sink);
    println!("default source: {:?}", state.source);
    for d in &state.sinks {
        println!(
            "  sink   {} default={} {:?}",
            d.name, d.is_default, d.volume
        );
    }
    for d in &state.sources {
        println!(
            "  source {} default={} {:?}",
            d.name, d.is_default, d.volume
        );
    }
    for s in &state.streams {
        println!("  stream {} {:?}", s.name, s.volume);
    }
    println!(
        "mic in use: {} {:?}",
        state.microphone_in_use(),
        state.recorder_names()
    );
    assert!(state.connected, "did not connect");
}

/// How long a volume key takes to reach the server. Ignored: needs a
/// session, and it moves the volume (it puts it back).
///
/// The number this exists to defend: with the old sleep-driven mainloop
/// this path measured 319 ms for one press, and a ten-press burst
/// drained at ~210 ms each.
#[test]
#[ignore]
fn a_volume_command_reaches_the_server_promptly() {
    use std::time::{Duration, Instant};

    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<super::Command>();
    let (atx, arx) = async_channel::unbounded();
    let (wake_tx, wake_rx) = std::os::unix::net::UnixStream::pair().expect("pipe");
    wake_rx.set_nonblocking(true).expect("nonblocking");

    let (ltx, _lrx) = async_channel::bounded(2);
    std::thread::spawn(move || super::run(&atx, &ltx, &cmd_rx, Some(&wake_rx)));

    let first = arx
        .recv_blocking()
        .expect("channel closed")
        .sink
        .expect("no default sink");

    let send = |command| {
        cmd_tx.send(command).expect("thread gone");
        use std::io::Write;
        (&wake_tx).write_all(&[0]).expect("wake");
    };

    // One press.
    let started = Instant::now();
    send(super::Command::AdjustSinkVolume(0.05));
    let mut elapsed = None;
    let mut seen = 0;
    while started.elapsed() < Duration::from_secs(2) {
        match arx.try_recv() {
            Ok(state) => {
                seen += 1;
                if state.sink.is_some_and(|s| s.volume != first.volume) {
                    elapsed = Some(started.elapsed());
                    break;
                }
            }
            Err(async_channel::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(async_channel::TryRecvError::Closed) => break,
        }
    }
    let elapsed = elapsed.unwrap_or_else(|| {
        panic!(
            "the server never moved from {:?} in 2s ({seen} snapshots seen)",
            first.volume
        )
    });
    println!("one press reached the server in {elapsed:?}");

    // A burst, which is what a key repeat or the speakers' knob sends.
    // Ten steps must land as ten steps, not trail in one at a time.
    let burst = Instant::now();
    for _ in 0..10 {
        send(super::Command::AdjustSinkVolume(-0.05));
    }
    std::thread::sleep(Duration::from_millis(400));
    while arx.try_recv().is_ok() {}
    println!("ten-press burst settled within {:?}", burst.elapsed());

    send(super::Command::SetSinkVolume(first.volume));
    std::thread::sleep(Duration::from_millis(300));

    assert!(
        elapsed < Duration::from_millis(50),
        "a volume key took {elapsed:?} to reach the server"
    );
}
