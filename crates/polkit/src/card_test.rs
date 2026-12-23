//! The card driven end to end, with a fake helper and a scripted pam_race.
//!
//! It draws a real card that takes the keyboard, so it never runs by itself:
//!
//! ```text
//! cargo test -p swaypplet-polkit -- --ignored
//! ```
//!
//! inside a nested headless sway, never in a session someone is using.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Instant;

use super::*;

/// What polkit's helper does as far as the agent can see: prompt, check, end
/// the PAM transaction (the test scripts pam_race's side of that), and only
/// then tell polkitd and print the verdict. `told` stands in for polkitd.
/// `mute` as the cookie is a stack that fails without asking anything.
const HELPER: &str = r#"#!/bin/sh
dir=$(dirname "$0")
echo run >> "$dir/runs"
read -r cookie
if [ "$cookie" = mute ]; then echo FAILURE; exit 1; fi
sleep 0.2
echo "PAM_PROMPT_ECHO_OFF Password: "
read -r password
sleep 0.4
if [ "$password" = right ]; then
  echo "$cookie" >> "$dir/told"
  echo SUCCESS
else
  echo FAILURE
fi
sleep 0.1
"#;

fn pump(what: &str, mut until: impl FnMut() -> bool) {
    let context = glib::MainContext::default();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !until() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        while context.iteration(false) {}
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct Run {
    state: Rc<RefCell<PolkitState>>,
    reply: oneshot::Receiver<AuthOutcome>,
}

impl Run {
    fn start(state: &Rc<RefCell<PolkitState>>, cookie: &str) -> Self {
        let (tx, reply) = oneshot::channel();
        let request = AuthRequest {
            action_id: "org.example.test".into(),
            message: "A test".into(),
            icon_name: String::new(),
            details: Default::default(),
            cookie: cookie.into(),
            identities: vec![ResolvedIdentity {
                username: "tester".into(),
                uid: 1000,
            }],
        };
        start_polkit(state, request, tx);
        Run {
            state: state.clone(),
            reply,
        }
    }

    fn waiting(&self) -> bool {
        let s = self.state.borrow();
        s.active.as_ref().is_some_and(|a| a.waiting_password)
    }

    fn fp_live(&self) -> bool {
        let s = self.state.borrow();
        s.active.as_ref().is_some_and(|a| a.methods.fp)
    }

    /// pam_race attaches from inside the helper, with a live reader.
    fn attach(&self, link: &race::Link) {
        let pid = self.state.borrow().active.as_ref().and_then(|a| a.race_pid);
        let begin = race::Begin {
            user: "tester".into(),
            pid: pid.expect("no helper"),
            exe: "helper".into(),
            cmdline: "helper".into(),
            fp: true,
        };
        self.race(link, race::Event::Begin(begin));
        let (channel, live) = (race::Channel::Fp, true);
        self.race(link, race::Event::Channel { channel, live });
        assert!(self.fp_live());
    }

    /// A password typed on the card, then pam_race stepping aside and
    /// `pam_end` closing its socket, both before the helper's verdict.
    fn type_password(&self, link: &race::Link, password: &str) {
        handle_submit(&self.state, password.into());
        let won = race::Won::Password;
        self.race(link, race::Event::End { won });
        self.race(link, race::Event::Hangup);
    }

    fn race(&self, link: &race::Link, event: race::Event) {
        let link = link.clone();
        handle_race(&self.state, race::Message { link, event });
    }

    fn outcome(&mut self) -> AuthOutcome {
        let mut got = None;
        pump("the outcome", || {
            got = self.reply.try_recv().ok();
            got.is_some()
        });
        got.expect("pump returned without an outcome")
    }
}

fn lines(path: &Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |s| s.lines().count())
}

#[test]
#[ignore = "draws a card that takes the keyboard; run in a nested headless sway"]
fn the_helper_decides_a_pkexec_password() {
    let dir = std::env::temp_dir().join(format!("swpp-polkit-card-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let helper = dir.join("helper");
    std::fs::write(&helper, HELPER).unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: the only `--ignored` test here, and nothing has read it yet.
    unsafe { std::env::set_var("SWAYPPLET_POLKIT_HELPER", &helper) };

    let at = dir.clone();
    swaypplet_ui::gtk_test::run("the pkexec card", move || {
        let state = Rc::new(RefCell::new(PolkitState {
            ui: None,
            active: None,
            queue: VecDeque::new(),
            sessions: 0,
        }));
        let (told, runs) = (at.join("told"), at.join("runs"));

        // Right the first time.
        let mut run = Run::start(&state, "right");
        let (link, _peer) = race::Link::scripted(1);
        run.attach(&link);
        pump("the prompt", || run.waiting());
        run.type_password(&link, "right");
        let outcome = run.outcome();
        assert!(matches!(outcome, AuthOutcome::Success), "{outcome:?}");
        assert_eq!(lines(&told), 1, "polkitd was never told");

        // Wrong, then right: the card stays, says so, and asks again.
        let mut run = Run::start(&state, "wrong");
        let (link, _peer) = race::Link::scripted(2);
        run.attach(&link);
        pump("the prompt", || run.waiting());
        run.type_password(&link, "wrong");
        assert!(!run.fp_live(), "the caption offers a reader nobody reads");
        pump("the next prompt", || run.waiting());
        assert_eq!(dialog(&state).caption_text(), "Authentication failed");
        let (link, _peer) = race::Link::scripted(3);
        run.attach(&link);
        run.type_password(&link, "right");
        let outcome = run.outcome();
        assert!(matches!(outcome, AuthOutcome::Success), "{outcome:?}");
        assert_eq!(lines(&told), 2);

        // A stack that never asks ends the card instead of spinning.
        let before = lines(&runs);
        let mut run = Run::start(&state, "mute");
        let outcome = run.outcome();
        assert!(matches!(outcome, AuthOutcome::Error(_)), "{outcome:?}");
        assert_eq!(lines(&runs), before + 1);
    });
    let _ = std::fs::remove_dir_all(&dir);
}
