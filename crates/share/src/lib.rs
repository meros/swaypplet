//! `posture share` — what an app may see, picked from live pictures.
//!
//! xdg-desktop-portal-wlr runs it when an app asks to share a screen or a
//! window (`chooser_type=dmenu`, `chooser_cmd=posture share`): the offers
//! come on stdin, one a line, and the one picked goes to stdout as the very
//! bytes it came in (`offer`). Nothing on stdout is a no, and so is every
//! way out that is not a pick: Escape, a click outside, a lock, a picker
//! that dies.
//!
//! The portal does not say which app is asking, so the card does not either.
//!
//! Three pickers, each when the one before it does not answer:
//! 1. the running panel, over its socket, which is up at once;
//! 2. a picker process of our own;
//! 3. the command given as `--fallback`, on the same stdin.
//!
//! This process stays between them and the portal, and takes only an offered
//! line for an answer, whoever gives it. A locked session is answered no
//! before any of them is asked.

mod choice;
mod chooser;
mod facts;
mod offer;

use std::cell::RefCell;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use gtk4::prelude::*;
use serde::{Deserialize, Serialize};

use offer::{Offer, Source};

/// How long the panel may take to show the picker. It takes its time over
/// the compositor's tree and one frame (`chooser::READ`, `chooser::STILL`),
/// and a panel that takes longer than this hangs.
const PANEL: Duration = Duration::from_millis(2500);
/// How long a picker process may take, from a cold start.
const STANDALONE: Duration = Duration::from_secs(12);
/// How long logind may take to say whether the session is locked.
const LOCKED: Duration = Duration::from_millis(1000);

/// One JSON line to a picker.
#[derive(Serialize, Deserialize)]
struct Request {
    sources: Vec<Source>,
    /// The one picked last time, to open on.
    before: Option<usize>,
}

/// One JSON line back: `Shown` once it is on screen, then the answer.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum Reply {
    Shown,
    /// An index into the request's sources.
    Pick(usize),
    Cancel,
}

fn socket_path() -> PathBuf {
    posture_base_core::paths::per_display_file("posture-share", "sock", "default")
}

/// The command: exit 0 with the picked line on stdout, exit 1 with nothing.
pub fn run(mut args: impl Iterator<Item = String>) {
    let mut fallback = None;
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--fallback", Some(command)) => fallback = Some(command),
            ("--standalone", None) => standalone(),
            _ => {
                eprintln!("usage: posture share [--fallback COMMAND]");
                std::process::exit(2);
            }
        }
    }
    let mut input = Vec::new();
    if let Err(e) = std::io::stdin().lock().read_to_end(&mut input) {
        eprintln!("posture share: stdin: {e}");
        std::process::exit(1);
    }
    let picked = pick(&input, fallback.as_deref());
    let written = picked.as_ref().is_some_and(|line| {
        let mut out = std::io::stdout().lock();
        out.write_all(line)
            .and_then(|()| out.write_all(b"\n"))
            .and_then(|()| out.flush())
            .is_ok()
    });
    std::process::exit(i32::from(!written));
}

/// The line to answer with, or `None` for no.
fn pick(input: &[u8], fallback: Option<&str>) -> Option<Vec<u8>> {
    if posture_base_core::logind::locked_now(LOCKED) == Some(true) {
        eprintln!("posture share: the session is locked; nothing is shared");
        return None;
    }
    let offers = offer::parse(input);
    let last = last_path();
    let sources: Vec<Source> = offers.iter().map(|o| o.source.clone()).collect();
    let request = Request {
        before: recall(&last, &sources),
        sources,
    };
    let picked = ask_panel(&request)
        .or_else(|| {
            eprintln!("posture share: no answer from the panel; opening a picker here");
            ask_standalone(&request)
        })
        .map(|answer| line_of(&offers, answer))
        .unwrap_or_else(|| {
            let command = fallback?;
            eprintln!("posture share: no picker; running the fallback");
            ask_command(command, input, &offers)
        })?;
    if let Some(offer) = offers.iter().find(|o| o.line == picked) {
        remember(&last, &offer.source);
    }
    Some(picked)
}

/// An app may ask twice for one share: Chromium does, once for the picture in
/// its own dialog and once for the share itself. Asked again within this
/// long, the picker opens on what was picked last, so a second Enter is the
/// same answer as the first. It never answers by itself: the portal does not
/// say that it is the same app. This process keeps it, because it is there
/// whichever picker is.
const AGAIN: Duration = Duration::from_secs(120);

fn last_path() -> PathBuf {
    posture_base_core::paths::per_display_file("posture-share", "last", "default")
}

fn remember(path: &std::path::Path, source: &Source) {
    let kept = serde_json::to_vec(source).map_err(std::io::Error::from);
    if let Err(e) = kept.and_then(|json| std::fs::write(path, json)) {
        eprintln!("posture share: the pick is not remembered: {e}");
    }
}

/// The source picked a moment ago, if it is offered again.
fn recall(path: &std::path::Path, sources: &[Source]) -> Option<usize> {
    let age = std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .elapsed()
        .ok()?;
    if age >= AGAIN {
        return None;
    }
    let last: Source = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    sources.iter().position(|s| s.is(&last))
}

fn line_of(offers: &[Offer], answer: Option<usize>) -> Option<Vec<u8>> {
    Some(offers.get(answer?)?.line.clone())
}

/// What a picker answered: `None` when it did not get that far, which is
/// not a no but a reason to ask the next one.
type Answer = Option<Option<usize>>;

/// Read a picker's replies: `Shown` within `patience`, then the answer
/// whenever it comes.
fn answer_from(from: impl Read + Send + 'static, patience: Duration) -> Answer {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            // Whatever else is printed there is not for us.
            if let Ok(reply) = serde_json::from_str::<Reply>(&line)
                && tx.send(reply).is_err()
            {
                return;
            }
        }
    });
    let mut reply = rx.recv_timeout(patience).ok()?;
    if reply == Reply::Shown {
        reply = rx.recv().ok()?;
    }
    match reply {
        Reply::Pick(i) => Some(Some(i)),
        Reply::Cancel => Some(None),
        Reply::Shown => None,
    }
}

fn line(request: &Request) -> Option<Vec<u8>> {
    let mut json = serde_json::to_vec(request).ok()?;
    json.push(b'\n');
    Some(json)
}

fn ask_panel(request: &Request) -> Answer {
    ask_socket(&socket_path(), request, PANEL)
}

fn ask_socket(path: &std::path::Path, request: &Request, patience: Duration) -> Answer {
    let mut stream = UnixStream::connect(path).ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .ok()?;
    stream.write_all(&line(request)?).ok()?;
    let answer = answer_from(stream.try_clone().ok()?, patience);
    // Hung up either way, which takes down a picker that comes too late.
    let _ = stream.shutdown(Shutdown::Both);
    answer
}

/// A child that does not outlive this function's interest in it.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn ask_standalone(request: &Request) -> Answer {
    let child = Command::new(std::env::current_exe().ok()?)
        .args(["share", "--standalone"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(child) => Killed(child),
        Err(e) => {
            eprintln!("posture share: {e}");
            return None;
        }
    };
    // Held until the answer: its end tells the picker nobody is asking.
    let mut to = child.0.stdin.take()?;
    to.write_all(&line(request)?).ok()?;
    to.flush().ok()?;
    answer_from(child.0.stdout.take()?, STANDALONE)
}

/// Any chooser that takes the portal's lines and prints one.
fn ask_command(command: &str, input: &[u8], offers: &[Offer]) -> Option<Vec<u8>> {
    let mut child = Command::new("/bin/sh")
        .args(["-c", command])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| eprintln!("posture share: {command}: {e}"))
        .ok()?;
    let mut to = child.stdin.take()?;
    let input = input.to_vec();
    // On its own: a chooser may print before it has read everything.
    std::thread::spawn(move || {
        let _ = to.write_all(&input);
    });
    let out = child.wait_with_output().ok()?;
    // Dmenu's own no is an exit code, whatever it printed.
    if !out.status.success() {
        return None;
    }
    Some(offer::offered(offers, &out.stdout)?.line.clone())
}

// ── The picker's side ───────────────────────────────────────────────────

/// Where a picker's replies go.
trait Asker {
    fn say(&mut self, reply: &Reply);
}

fn write_reply(to: &mut impl Write, reply: &Reply) {
    if let Ok(json) = serde_json::to_string(reply) {
        let _ = writeln!(to, "{json}");
        let _ = to.flush();
    }
}

struct Client(UnixStream);

impl Asker for Client {
    fn say(&mut self, reply: &Reply) {
        write_reply(&mut self.0, reply);
        if *reply != Reply::Shown {
            let _ = self.0.shutdown(Shutdown::Both);
        }
    }
}

struct Parent;

impl Asker for Parent {
    fn say(&mut self, reply: &Reply) {
        write_reply(&mut std::io::stdout().lock(), reply);
        if *reply != Reply::Shown {
            std::process::exit(0);
        }
    }
}

/// What a connection's thread has for the main thread.
struct Call<A> {
    request: Request,
    asker: A,
    /// Closes when whoever asked is gone.
    gone: async_channel::Receiver<()>,
}

/// Read one request, hand it over, and stay until the asker hangs up.
fn hear<A>(from: impl Read, asker: A, calls: &async_channel::Sender<Call<A>>) {
    let mut from = BufReader::new(from);
    let mut line = String::new();
    if from.read_line(&mut line).is_err() {
        return;
    }
    let Ok(request) = serde_json::from_str::<Request>(&line) else {
        return;
    };
    let (alive, gone) = async_channel::bounded::<()>(1);
    let call = Call {
        request,
        asker,
        gone,
    };
    if calls.send_blocking(call).is_ok() {
        // Nothing more is said on it; this returns at its end.
        let _ = from.read_to_end(&mut Vec::new());
    }
    drop(alive);
}

/// Open a chooser for `call`. It goes away with whoever asked.
fn answer<A: Asker + 'static>(app: &gtk4::Application, call: Call<A>) -> Rc<chooser::Chooser> {
    let asker = Rc::new(RefCell::new(call.asker));
    let shown = asker.clone();
    let chooser = chooser::open(
        app,
        call.request.sources,
        call.request.before,
        move || shown.borrow_mut().say(&Reply::Shown),
        move |picked| {
            asker
                .borrow_mut()
                .say(&picked.map_or(Reply::Cancel, Reply::Pick));
        },
    );
    let weak = Rc::downgrade(&chooser);
    glib::spawn_future_local(async move {
        let _ = call.gone.recv().await;
        if let Some(chooser) = weak.upgrade() {
            chooser.finish(None);
        }
    });
    chooser
}

/// Panel-side: choosers from the warm process. One at a time, and a newer
/// request answers no to the one before it.
pub fn start_server(app: &gtk4::Application) {
    let path = socket_path();
    // Only a panel that crashed leaves one behind: there is one panel per
    // compositor.
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(e) => {
            log::warn!("share: bind {}: {e}", path.display());
            return;
        }
    };
    posture_base_core::locked::follow();
    let (tx, rx) = async_channel::unbounded::<Call<Client>>();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                // Guards against a client that stopped reading.
                let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                if let Ok(from) = stream.try_clone() {
                    hear(from, Client(stream), &tx);
                }
            });
        }
    });
    let app = app.clone();
    glib::spawn_future_local(async move {
        let mut open: Option<Rc<chooser::Chooser>> = None;
        while let Ok(call) = rx.recv().await {
            if let Some(before) = open.take() {
                before.finish(None);
            }
            open = Some(answer(&app, call));
        }
    });
}

/// The picker process [`ask_standalone`] starts. Every end of it but an
/// answer is an exit without one.
fn standalone() -> ! {
    let app = gtk4::Application::builder()
        .application_id("dev.posture.share")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(|app| {
        posture_ui::theme::load_css();
        posture_base_core::locked::follow();
        let (tx, rx) = async_channel::bounded::<Call<Parent>>(1);
        std::thread::spawn(move || hear(std::io::stdin(), Parent, &tx));
        let held = app.hold();
        let app = app.clone();
        glib::spawn_future_local(async move {
            let _held = held;
            if let Ok(call) = rx.recv().await {
                let _open = answer(&app, call);
                // The answer ends the process.
                std::future::pending::<()>().await;
            }
        });
    });
    app.run_with_args(&["posture"]);
    std::process::exit(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: &[u8] = b"Monitor: eDP-1 Panel\nWindow: ~ (p-1)\nWindow: ~ (p-2)\n";

    fn sources() -> Vec<Source> {
        offer::parse(LINES).into_iter().map(|o| o.source).collect()
    }

    fn asking() -> Request {
        Request {
            sources: sources(),
            before: Some(1),
        }
    }

    fn replies(said: &'static str) -> Answer {
        answer_from(said.as_bytes(), Duration::from_secs(5))
    }

    #[test]
    fn an_answer_is_the_line_it_came_in() {
        let offers = offer::parse(LINES);
        assert_eq!(
            line_of(&offers, Some(2)).as_deref(),
            Some(&b"Window: ~ (p-2)"[..])
        );
        assert_eq!(line_of(&offers, None), None);
        assert_eq!(line_of(&offers, Some(9)), None);
    }

    #[test]
    fn a_no_is_not_the_same_as_no_answer() {
        assert_eq!(replies("\"Shown\"\n{\"Pick\":1}\n"), Some(Some(1)));
        assert_eq!(replies("\"Shown\"\n\"Cancel\"\n"), Some(None));
        // Locked: it says no without having been up.
        assert_eq!(replies("\"Cancel\"\n"), Some(None));
        // Died before, or while, it was up: the next one is asked.
        assert_eq!(replies(""), None);
        assert_eq!(replies("\"Shown\"\n"), None);
        assert_eq!(
            replies("Gtk-WARNING\n\"Shown\"\n{\"Pick\":0}\n"),
            Some(Some(0))
        );
    }

    fn temp_socket(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("posture-{name}-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn a_panel_that_is_not_there_or_hangs_is_no_answer() {
        let path = temp_socket("share-hang");
        assert_eq!(ask_socket(&path, &asking(), PANEL), None);
        // Listening, and never a word.
        let _listener = UnixListener::bind(&path).unwrap();
        let answer = ask_socket(&path, &asking(), Duration::from_millis(50));
        let _ = std::fs::remove_file(&path);
        assert_eq!(answer, None);
    }

    #[test]
    fn the_request_arrives_and_the_hang_up_is_noticed() {
        let path = temp_socket("share-call");
        let listener = UnixListener::bind(&path).unwrap();
        let (tx, rx) = async_channel::unbounded();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            hear(stream.try_clone().unwrap(), Client(stream), &tx);
        });
        let picker = std::thread::spawn(move || {
            let mut call = rx.recv_blocking().unwrap();
            assert_eq!(call.request.sources, sources());
            assert_eq!(call.request.before, Some(1));
            call.asker.say(&Reply::Shown);
            call.asker.say(&Reply::Pick(2));
            // The asker leaves, and the channel closes with it.
            assert!(call.gone.recv_blocking().is_err());
        });
        assert_eq!(ask_socket(&path, &asking(), PANEL), Some(Some(2)));
        picker.join().unwrap();
        server.join().unwrap();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_last_pick_is_known_by_what_it_is_and_for_a_while() {
        let path = temp_socket("share-last");
        assert_eq!(recall(&path, &sources()), None);
        remember(&path, &sources()[2]);
        assert_eq!(recall(&path, &sources()), Some(2));
        // Another title and another place in the list, the same window.
        let later = offer::parse(b"Window: new name (p-2)\nWindow: ~ (p-1)\n");
        let later: Vec<Source> = later.into_iter().map(|o| o.source).collect();
        assert_eq!(recall(&path, &later), Some(0));
        assert_eq!(recall(&path, &later[1..]), None);
        let old = std::time::SystemTime::now() - AGAIN;
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(old).unwrap();
        assert_eq!(recall(&path, &sources()), None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_fallback_may_only_answer_with_an_offered_line() {
        let offers = offer::parse(LINES);
        let ask = |command: &str| ask_command(command, LINES, &offers);
        assert_eq!(ask("sed -n 3p").as_deref(), Some(&b"Window: ~ (p-2)"[..]));
        // Typed text, nothing, a no with something printed, no such chooser.
        assert_eq!(ask("cat >/dev/null; echo typed"), None);
        assert_eq!(ask("cat >/dev/null"), None);
        assert_eq!(ask("sed -n 1p; exit 1"), None);
        assert_eq!(ask("/nonexistent/chooser"), None);
    }
}
