//! The thread that talks to the sound server: its connection, its loop, and the
//! level meter.

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::mpsc;

use libpulse_binding as pulse;
use pulse::context::subscribe::InterestMaskSet;
use pulse::context::{Context, FlagSet as ContextFlagSet, State as ContextState};
use pulse::mainloop::api::Mainloop as MainloopTrait;
use pulse::mainloop::events::io::FlagSet as IoFlagSet;
use pulse::mainloop::standard::{IterateResult, Mainloop};
use pulse::proplist::Proplist;

use posture_base_core::service::reconnect;

use super::apply::{Batch, apply, default_names};
use super::read::read;
use super::{AudioState, Command};

/// The name the meter's record stream carries, which is how it is left out
/// of the recorder list.
pub(super) const METER_NAME: &str = "posture level meter";

/// The write end of the audio thread's wakeup pipe.
///
/// The thread blocks in `poll()` waiting on the server's socket. A queued
/// command is invisible there, so one byte down this pipe joins the poll
/// set and ends the block. The payload is meaningless; arrival is the
/// whole message.
pub(super) type Waker = RefCell<UnixStream>;

/// Connect, serve, reconnect ([`reconnect`]).
pub(super) fn run(
    tx: &async_channel::Sender<AudioState>,
    level: &async_channel::Sender<f32>,
    commands: &mpsc::Receiver<Command>,
    wake: Option<&UnixStream>,
) {
    reconnect(
        "audio",
        || session(tx, level, commands, wake),
        |_| {
            // Say so once, so the panel's banner has a reason behind it.
            let _ = tx.send_blocking(AudioState::default());
            true
        },
    );
}

fn session(
    tx: &async_channel::Sender<AudioState>,
    level: &async_channel::Sender<f32>,
    commands: &mpsc::Receiver<Command>,
    wake: Option<&UnixStream>,
) -> Result<(), String> {
    let mut proplist = Proplist::new().ok_or("could not allocate a proplist")?;
    proplist
        .set_str(pulse::proplist::properties::APPLICATION_NAME, "posture")
        .map_err(|_| "could not set the application name")?;

    let mut mainloop = Mainloop::new().ok_or("could not create a mainloop")?;
    let mut context = Context::new_with_proplist(&mainloop, "posture", &proplist)
        .ok_or("could not create a context")?;
    context
        .connect(None, ContextFlagSet::NOFLAGS, None)
        .map_err(|e| format!("connect: {e}"))?;

    // Wait for the handshake before asking anything.
    loop {
        iterate(&mut mainloop)?;
        match context.get_state() {
            ContextState::Ready => break,
            ContextState::Failed | ContextState::Terminated => {
                return Err("connection failed".into());
            }
            _ => {}
        }
    }

    // Any of these means the picture changed; which one it was does not
    // matter, because a re-read is four cheap queries against a local socket.
    let dirty = Rc::new(std::cell::Cell::new(true));
    {
        let dirty = dirty.clone();
        context.set_subscribe_callback(Some(Box::new(move |_, _, _| dirty.set(true))));
        context.subscribe(
            InterestMaskSet::SINK
                | InterestMaskSet::SOURCE
                | InterestMaskSet::SINK_INPUT
                | InterestMaskSet::SOURCE_OUTPUT
                | InterestMaskSet::CARD
                | InterestMaskSet::SERVER,
            |_| {},
        );
    }

    // The command channel's other half in the poll set.
    //
    // The callback drains the pipe rather than leaving the byte for the
    // loop below, because `poll()` is level triggered and an unread byte
    // would make every nested `wait()` return instantly and spin. Draining
    // spends the signal, though, and the nested `wait()` inside a `read()`
    // is where it is most likely to be spent: the loop would then go back
    // to blocking with a command already queued and nothing left to say so.
    // `woken` is that record, and it is what the loop consults before it
    // decides to block.
    let woken = Rc::new(Cell::new(false));
    let _wake_event = wake
        .and_then(|w| w.try_clone().ok())
        .and_then(|mut reader| {
            let fd = reader.as_raw_fd();
            let woken = woken.clone();
            mainloop.new_io_event(
                fd,
                IoFlagSet::INPUT,
                Box::new(move |_, _, _| {
                    let mut discard = [0u8; 64];
                    while reader.read(&mut discard).is_ok_and(|read| read > 0) {}
                    woken.set(true);
                }),
            )
        });

    let mut last = AudioState::default();
    // The input meter's stream, while it is on.
    let mut meter: Option<Rc<RefCell<pulse::stream::Stream>>> = None;

    loop {
        // Block only with nothing already pending, on either count.
        //
        // `woken` means a command is queued: a sender puts it in the
        // channel before it writes the byte, so a set flag means it is
        // there now. `dirty` means a re-read is owed — and it is owed
        // precisely when the subscription event landed inside the last
        // `read()`, whose result was then taken a moment too early to show
        // the change. Blocking on either would park the thread until some
        // unrelated event happened to arrive, which on a quiet system is
        // not soon. That is what made a volume key intermittently do
        // nothing visible at all.
        if !woken.get() && !dirty.get() {
            iterate(&mut mainloop)?;
        }

        if !matches!(context.get_state(), ContextState::Ready) {
            return Err("connection dropped".into());
        }

        // Cleared before the drain, never after: the callback only runs
        // inside `iterate`, so nothing can set it between these two lines.
        woken.set(false);
        let batch = Batch::collect(commands);
        match batch.meter {
            Some(true) if meter.is_none() => {
                let (_, source) = default_names(&mut mainloop, &context)?;
                if !source.is_empty() {
                    meter = start_meter(&mut context, &source, level.clone());
                }
            }
            Some(false) => {
                if let Some(stream) = meter.take() {
                    let _ = stream.borrow_mut().disconnect();
                }
            }
            _ => {}
        }
        if !batch.is_empty() {
            apply(&mut mainloop, &mut context, &last, &batch);
            dirty.set(true);
        }

        if !dirty.replace(false) {
            continue;
        }

        let snapshot = read(&mut mainloop, &context)?;
        if snapshot != last {
            last = snapshot.clone();
            if tx.send_blocking(snapshot).is_err() {
                return Ok(()); // GTK side hung up
            }
        }
    }
}

/// One turn of the mainloop, blocking until there is something to do.
///
/// `poll()` returns on server traffic, on a queued command (the waker's
/// pipe is in the set), and on the socket hanging up, so a server that
/// dies surfaces as a state change on the next turn rather than a hang.
fn iterate(mainloop: &mut Mainloop) -> Result<(), String> {
    match mainloop.iterate(true) {
        IterateResult::Success(_) => Ok(()),
        IterateResult::Quit(_) => Err("mainloop quit".into()),
        IterateResult::Err(e) => Err(format!("mainloop: {e}")),
    }
}

/// Iterate until an operation finishes or its callback flags the end.
pub(super) fn wait<T: ?Sized>(
    mainloop: &mut Mainloop,
    operation: &pulse::operation::Operation<T>,
    done: &Rc<std::cell::Cell<bool>>,
) -> Result<(), String> {
    use pulse::operation::State;
    for _ in 0..200 {
        if done.get() {
            return Ok(());
        }
        match operation.get_state() {
            State::Done => return Ok(()),
            State::Cancelled => return Err("query cancelled".into()),
            State::Running => iterate(mainloop)?,
        }
    }
    Err("query never finished".into())
}

/// A record stream on `source` that sends its peak level, about 30 times a
/// second, for the input meter. Peak detection happens in the server, so
/// what crosses the socket is one float per fragment.
fn start_meter(
    context: &mut Context,
    source: &str,
    level: async_channel::Sender<f32>,
) -> Option<Rc<RefCell<pulse::stream::Stream>>> {
    use pulse::stream::{FlagSet as StreamFlags, PeekResult, Stream as PaStream};
    let spec = pulse::sample::Spec {
        format: pulse::sample::Format::FLOAT32NE,
        channels: 1,
        rate: 30,
    };
    let stream = Rc::new(RefCell::new(PaStream::new(
        context, METER_NAME, &spec, None,
    )?));
    let weak = Rc::downgrade(&stream);
    stream
        .borrow_mut()
        .set_read_callback(Some(Box::new(move |_| {
            let Some(stream) = weak.upgrade() else { return };
            let Ok(mut stream) = stream.try_borrow_mut() else {
                return;
            };
            let mut peak = 0.0f32;
            loop {
                let more = match stream.peek() {
                    Ok(PeekResult::Data(data)) => {
                        for bytes in data.as_chunks::<4>().0 {
                            let v = f32::from_ne_bytes(*bytes);
                            peak = peak.max(v.abs());
                        }
                        true
                    }
                    Ok(PeekResult::Hole(_)) => true,
                    _ => false,
                };
                if !more || stream.discard().is_err() {
                    break;
                }
            }
            let _ = level.try_send(peak.min(1.0));
        })));
    let attr = pulse::def::BufferAttr {
        maxlength: u32::MAX,
        tlength: u32::MAX,
        prebuf: u32::MAX,
        minreq: u32::MAX,
        fragsize: 4,
    };
    stream
        .borrow_mut()
        .connect_record(
            Some(source),
            Some(&attr),
            StreamFlags::PEAK_DETECT | StreamFlags::ADJUST_LATENCY | StreamFlags::DONT_MOVE,
        )
        .map_err(|e| log::warn!("audio: meter on {source}: {e}"))
        .ok()?;
    Some(stream)
}
