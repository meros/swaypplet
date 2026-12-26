//! What a query asks for, and where its results come from.
//!
//! The launcher has two kinds of source. **Remote** results come from a
//! worker, after the debounce: the installed apps (`apps.rs`), and
//! elephant over its socket when it runs; which providers it is asked for
//! is [`providers`], from the query's prefix and the Launcher settings.
//! **Local** results are made here, on the main thread, in the frame the key
//! was typed in: the calculator, the command row and the pages of the panel.
//! They cost microseconds and need nothing but the query. The settings
//! rows are local too: a walk over the static index
//! (`posture_settings_kit::search`).

use crate::elephant::SearchResult;
use posture_model::store::Launcher;

use super::{apps, calc};

/// The providers of the rows the launcher makes itself.
pub const CALC: &str = "posture-calc";
pub const RUN: &str = "posture-run";
pub const PAGE: &str = "posture-page";
pub const SETTING: &str = "posture-setting";
pub const ACTION: &str = "posture-action";
/// A way forward when nothing matched (`ways_forward`).
pub const FORWARD: &str = "posture-forward";
pub const FORWARD_WEB: &str = "web";
pub const FORWARD_RUN: &str = "run";
pub const FORWARD_SETTINGS: &str = "settings";
pub const FORWARD_FILES: &str = "files";

/// What was typed, read by its prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Query<'a> {
    Empty,
    /// `=expr`.
    Calc(&'a str),
    /// `>command`.
    Command(&'a str),
    Plain(&'a str),
}

pub fn parse(text: &str) -> Query<'_> {
    let t = text.trim_start();
    if let Some(rest) = t.strip_prefix('=') {
        Query::Calc(rest.trim())
    } else if let Some(rest) = t.strip_prefix('>') {
        Query::Command(rest.trim())
    } else if t.trim().is_empty() {
        Query::Empty
    } else {
        Query::Plain(t.trim_end())
    }
}

impl Query<'_> {
    /// What elephant is asked, with the prefix taken off.
    pub fn text(&self) -> &str {
        match self {
            Query::Empty => "",
            Query::Calc(s) | Query::Command(s) | Query::Plain(s) => s,
        }
    }
}

/// The elephant providers for `q` under the settings `l`. Empty means
/// elephant is not asked at all.
pub fn providers(l: &Launcher, q: Query) -> Vec<&'static str> {
    match q {
        // The empty query lists apps, and those are read here.
        Query::Empty => Vec::new(),
        // Only what the local calculator cannot read goes to elephant.
        Query::Calc(expr) => {
            if l.calculator && !expr.is_empty() && calc::eval(expr).is_none() {
                vec!["calc"]
            } else {
                Vec::new()
            }
        }
        Query::Command(cmd) => {
            if l.commands && !cmd.is_empty() {
                vec!["runner"]
            } else {
                Vec::new()
            }
        }
        Query::Plain(_) => PROVIDERS
            .iter()
            .filter(|(p, _)| *p != apps::PROVIDER)
            .filter_map(|(p, on)| on(l).then_some(*p))
            .collect(),
    }
}

/// Whether `q` lists applications under the settings `l`.
pub fn wants_apps(l: &Launcher, q: Query) -> bool {
    l.apps && matches!(q, Query::Empty | Query::Plain(_))
}

/// The Launcher setting that switches a provider on.
type Switch = fn(&Launcher) -> bool;

/// Every provider of a plain query, in the order asked, and the Launcher
/// setting that switches it. All are elephant's but the apps.
const PROVIDERS: &[(&str, Switch)] = &[
    (apps::PROVIDER, |l| l.apps),
    ("calc", |l| l.calculator),
    ("runner", |l| l.commands),
    ("windows", |l| l.windows),
    ("clipboard", |l| l.clipboard),
    ("menus", |l| l.menus),
    ("websearch", |l| l.web_search),
    ("files", |l| l.files),
    ("bookmarks", |l| l.bookmarks),
    ("symbols", |l| l.symbols),
    ("unicode", |l| l.symbols),
    // Elephant's own list of what it can search; always on, it is how a
    // provider not listed here is found at all.
    ("providerlist", |_| true),
];

/// Whether a remembered row of `provider` may show under `l`: the empty
/// query's frecent rows follow the same switches as the search. A provider
/// no setting names is always allowed.
pub fn allows(l: &Launcher, provider: &str) -> bool {
    PROVIDERS
        .iter()
        .find(|(p, _)| *p == provider)
        .is_none_or(|(_, on)| on(l))
}

/// A page the launcher can open by name: a deck page or a settings tab of
/// the Helm card, and the omnibox prefix that routes to it.
#[derive(Debug, Clone)]
pub struct Page {
    pub title: String,
    pub prefix: String,
    /// Lowercased words a query may start: the title's words and the
    /// prefixes without their colon.
    pub words: Vec<String>,
}

impl Page {
    pub fn new(title: &str, prefixes: &[&str]) -> Page {
        let mut words: Vec<String> = title
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 1)
            .map(str::to_string)
            .collect();
        words.extend(
            prefixes
                .iter()
                .map(|p| p.trim_start_matches(':').to_lowercase()),
        );
        Page {
            title: title.to_string(),
            prefix: prefixes.first().copied().unwrap_or_default().to_string(),
            words,
        }
    }

    /// Every query word starts one of the page's words. Two characters at
    /// least, so a single letter does not list half the panel.
    fn matches(&self, query: &str) -> bool {
        let q = query.to_lowercase();
        if q.chars().count() < 2 {
            return false;
        }
        q.split_whitespace()
            .all(|w| self.words.iter().any(|pw| pw.starts_with(w)))
    }
}

/// At most this many page rows, above elephant's.
const MAX_PAGE_ROWS: usize = 2;

/// Something the host does now, offered by name: a deck switch, a deck
/// action, or a session command. "no sleep" and Enter is the No Sleep
/// tile; "lock" and Enter locks.
#[derive(Debug, Clone)]
pub struct Action {
    /// What the host runs (`Launcher::set_actions`).
    pub id: String,
    pub title: String,
    /// Its state now, or what it does.
    pub subtitle: String,
    /// Its names, the title and the synonyms, each as lowercased words.
    phrases: Vec<Vec<String>>,
    /// Shown only for a query that is one of its names, whole: an action
    /// that ends the session is never a prefix, or a word of its name,
    /// and an Enter away.
    whole: bool,
}

/// Lowercased words of `s`, split on anything not a letter or a digit.
fn words_of(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

impl Action {
    pub fn new(id: &str, title: &str, subtitle: &str, synonyms: &[&str]) -> Action {
        let phrases = std::iter::once(title)
            .chain(synonyms.iter().copied())
            .map(words_of)
            .collect();
        Action {
            id: id.to_string(),
            title: title.to_string(),
            subtitle: subtitle.to_string(),
            phrases,
            whole: false,
        }
    }

    /// Match only a query that is one of its names (restart, shut down,
    /// log out).
    pub fn whole_words(mut self) -> Action {
        self.whole = true;
        self
    }

    /// Every query word starts a word of one of the action's names; or,
    /// for an action that asks for whole words, the query is one of its
    /// names. Two characters at least, as for a page.
    fn matches(&self, query: &str) -> bool {
        if query.trim().chars().count() < 2 {
            return false;
        }
        let q = words_of(query);
        // Punctuation alone (`..`) has no words, and every action would
        // match an empty list.
        if q.is_empty() {
            return false;
        }
        if self.whole {
            return self.phrases.contains(&q);
        }
        q.iter().all(|w| {
            self.phrases
                .iter()
                .flatten()
                .any(|aw| aw.starts_with(w.as_str()))
        })
    }
}

/// What running an action left the host to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ran {
    /// Done: hide, as after a launch.
    Hide,
    /// Done, and the host is already out of the way (a shot hides it at
    /// once, before the capture).
    Away,
    /// Not done yet: stay open and ask the rows again, which now say what
    /// the next Enter does (a restart waiting for its confirmation).
    Stay,
}

/// At most this many action rows, above the page rows.
const MAX_ACTION_ROWS: usize = 4;

fn row(provider: &str, identifier: String, text: String, subtext: String) -> SearchResult {
    SearchResult {
        identifier,
        text,
        subtext,
        icon: String::new(),
        provider: provider.to_string(),
        score: 0,
        actions: Vec::new(),
    }
}

/// The rows made here for `q`, best first.
pub fn local(
    l: &Launcher,
    q: Query,
    actions: &[Action],
    pages: &[Page],
    shell: &str,
) -> Vec<SearchResult> {
    let mut out = Vec::new();
    match q {
        Query::Empty => {}
        Query::Calc(expr) => {
            if let (true, Some(v)) = (l.calculator, calc::eval(expr)) {
                out.push(calc_row(expr, v));
            }
        }
        Query::Command(cmd) => {
            if l.commands && !cmd.is_empty() {
                let name = shell.rsplit('/').next().unwrap_or(shell);
                out.push(row(
                    RUN,
                    cmd.to_string(),
                    format!("Run {cmd}"),
                    format!("In {name}"),
                ));
            }
        }
        Query::Plain(text) => {
            if l.calculator
                && calc::looks_like_arithmetic(text)
                && let Some(v) = calc::eval(text)
            {
                out.push(calc_row(text, v));
            }
            // What the query does now, before the pages it might open.
            out.extend(
                actions
                    .iter()
                    .filter(|a| a.matches(text))
                    .take(MAX_ACTION_ROWS)
                    .map(|a| row(ACTION, a.id.clone(), a.title.clone(), a.subtitle.clone())),
            );
            if l.settings {
                out.extend(
                    pages
                        .iter()
                        .filter(|p| p.matches(text))
                        .take(MAX_PAGE_ROWS)
                        .map(|p| {
                            row(
                                PAGE,
                                p.prefix.clone(),
                                p.title.clone(),
                                format!("Open · {}", p.prefix),
                            )
                        }),
                );
            }
        }
    }
    out
}

/// What one keystroke puts on screen before elephant answers: `local`,
/// then `remote`, then `tail`.
#[derive(Debug, Default)]
pub struct Pass {
    pub local: Vec<SearchResult>,
    pub remote: Vec<SearchResult>,
    pub tail: Vec<SearchResult>,
}

/// Put one keystroke's rows together: the rows made here, the settings rows
/// (`None` when the host has no settings to open), and elephant's rows for
/// the query before, narrowed to those whose name still has every query
/// word in it.
pub fn merge(
    mut local: Vec<SearchResult>,
    settings: Option<(Vec<SearchResult>, Vec<SearchResult>)>,
    mut remote: Vec<SearchResult>,
    q: Query,
) -> Pass {
    let tail = match settings {
        Some((clear, other)) => {
            // A setting the query names goes above the page rows too:
            // "sudo" means the sudo row before the Idle & Lock tab its
            // prefix opens. Only the calculator's answer stays above it.
            let at = local.iter().take_while(|r| r.provider == CALC).count();
            local.splice(at..at, clear);
            other
        }
        None => Vec::new(),
    };
    let words: Vec<String> = q
        .text()
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    remote.retain(|r| match q {
        Query::Plain(_) => {
            let hay = format!("{} {}", r.text, r.subtext).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        }
        // A prefix changes what is asked: nothing of the old answer
        // stands.
        _ => false,
    });
    Pass {
        local,
        remote,
        tail,
    }
}

/// At most this many settings rows above the apps, for a query that names a
/// setting, and below them, for one that only might.
const MAX_CLEAR_SETTINGS: usize = 3;
const MAX_OTHER_SETTINGS: usize = 4;

/// The settings rows for `q`: those that go above elephant's rows, and
/// those that go below them. A query goes above when every word of it is a
/// whole word of a setting's title or keywords ("dark", "blur",
/// "resolution"); the rest ("re", "fir") trail the apps, where a word that
/// happens to start a setting's name costs nothing.
pub fn settings(l: &Launcher, q: Query) -> (Vec<SearchResult>, Vec<SearchResult>) {
    settings_in(posture_settings_kit::search::find, l, q)
}

/// [`settings`] over any index's `find`, so a test can bring its own.
fn settings_in(
    find: impl Fn(&str) -> Vec<posture_settings_kit::search::Hit>,
    l: &Launcher,
    q: Query,
) -> (Vec<SearchResult>, Vec<SearchResult>) {
    let Query::Plain(text) = q else {
        return (Vec::new(), Vec::new());
    };
    if !l.settings {
        return (Vec::new(), Vec::new());
    }
    let (clear, other): (Vec<_>, Vec<_>) = find(text).into_iter().partition(|h| h.clear);
    let to_row = |h: posture_settings_kit::search::Hit| {
        row(SETTING, h.target.id(), h.path, h.subtitle.to_string())
    };
    (
        clear
            .into_iter()
            .take(MAX_CLEAR_SETTINGS)
            .map(to_row)
            .collect(),
        other
            .into_iter()
            .take(MAX_OTHER_SETTINGS)
            .map(to_row)
            .collect(),
    )
}

/// What to try when nothing on the computer matched `text` (R1-18): the
/// web, the shell, settings (only in a host that opens them) and files
/// (only with elephant, which has the index).
pub fn ways_forward(text: &str, settings: bool, files: bool) -> Vec<SearchResult> {
    let mut out = vec![
        row(
            FORWARD,
            FORWARD_WEB.into(),
            "Search the web".into(),
            format!("For \u{201c}{text}\u{201d}"),
        ),
        row(
            FORWARD,
            FORWARD_RUN.into(),
            "Run as a command".into(),
            format!(">{text}"),
        ),
    ];
    if settings {
        out.push(row(
            FORWARD,
            FORWARD_SETTINGS.into(),
            "Look in settings".into(),
            "Search every setting".into(),
        ));
    }
    if files {
        out.push(row(
            FORWARD,
            FORWARD_FILES.into(),
            "Search files".into(),
            "File names on this computer".into(),
        ));
    }
    out
}

/// The address that searches the web for `text`, for a computer without
/// elephant's own web search.
pub fn web_search_url(text: &str) -> String {
    use std::fmt::Write as _;
    let mut url = String::from("https://duckduckgo.com/?q=");
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            url.push(char::from(b));
        } else {
            let _ = write!(url, "%{b:02X}");
        }
    }
    url
}

/// `r` with a subtitle that is words (R1-21). Elephant puts an app's `Exec`
/// line, its keyword list or a file's location there when the app has no
/// comment; none of those says anything a person reads, so it goes: a path
/// (it starts with `/`, or names the nix store), a command line (it passes
/// a `--flag`), and a bare keyword list (`motion,graphics,vfx,`).
pub fn words_only(mut r: SearchResult) -> SearchResult {
    if is_not_words(&r.subtext) {
        r.subtext.clear();
    }
    r
}

fn is_not_words(s: &str) -> bool {
    let s = s.trim();
    let keywords = s.contains(',') && !s.contains(' ');
    s.starts_with('/') || s.contains("/nix/store") || s.contains(" --") || keywords
}

fn calc_row(expr: &str, v: f64) -> SearchResult {
    let value = calc::format(v);
    row(
        CALC,
        value.clone(),
        format!("= {value}"),
        format!("{expr} · Enter copies"),
    )
}

/// Whether elephant's row `r` is the command row this launcher already
/// made for `cmd`: its `runner` echoes the typed line back as "Run: cmd".
pub fn duplicates_run_row(r: &SearchResult, cmd: &str) -> bool {
    let text = r.text.trim();
    let echoed = text
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("run:"))
        .then(|| text[4..].trim());
    r.provider == "runner" && (r.identifier == cmd || echoed == Some(cmd))
}

/// `cmd` as one word of a POSIX shell line: single-quoted, with each
/// single quote closed, escaped and reopened.
pub fn sh_quote(cmd: &str) -> String {
    format!("'{}'", cmd.replace('\'', r"'\''"))
}

/// The sway command that runs `cmd` in `shell`. Sway leaves an `exec`
/// line's quotes alone and hands it to `sh -c`; the command is then the
/// compositor's child, not the panel's, and outlives a panel restart.
///
/// Before that it splits its command list at `;` and `,` and fills in its
/// own `$variables`, and it does not read an escaped quote as a shell does:
/// `'it'\''s; x'` became two commands. A line with any of that in it goes
/// as octal escapes, which `printf` turns back in the shell.
pub fn exec_line(shell: &str, cmd: &str) -> String {
    use std::fmt::Write as _;
    let run = format!("exec {} -c {}", sh_quote(shell), sh_quote(cmd));
    if !cmd.contains(['\'', '"', '\\', '$', '\n']) {
        return run;
    }
    let mut octal = String::with_capacity(run.len() * 5);
    for b in run.bytes() {
        let _ = write!(octal, "\\0{b:03o}");
    }
    format!("exec eval \"$(printf %b '{octal}')\"")
}

#[cfg(test)]
mod tests {

    #[test]
    fn nothing_matched_offers_four_ways_forward() {
        let ids = |settings, files| -> Vec<String> {
            ways_forward("qwzx", settings, files)
                .into_iter()
                .map(|r| r.identifier)
                .collect()
        };
        assert_eq!(
            ids(true, true),
            [FORWARD_WEB, FORWARD_RUN, FORWARD_SETTINGS, FORWARD_FILES]
        );
        // A host that cannot open settings does not offer them.
        assert_eq!(ids(false, true), [FORWARD_WEB, FORWARD_RUN, FORWARD_FILES]);
        // No elephant, no file index.
        assert_eq!(ids(false, false), [FORWARD_WEB, FORWARD_RUN]);
        let run = &ways_forward("qwzx", true, true)[1];
        assert_eq!(
            (run.text.as_str(), run.subtext.as_str()),
            ("Run as a command", ">qwzx")
        );
    }

    #[test]
    fn a_web_search_address_escapes_what_was_typed() {
        assert_eq!(
            web_search_url("a b&c='å'"),
            "https://duckduckgo.com/?q=a%20b%26c%3D%27%C3%A5%27"
        );
    }

    #[test]
    fn a_subtitle_that_is_a_path_goes() {
        let with = |sub: &str| {
            words_only(row(
                "desktopapplications",
                "x".into(),
                "X".into(),
                sub.into(),
            ))
            .subtext
        };
        assert_eq!(with("/nix/store/abc-ghostty/bin/ghostty"), "");
        assert_eq!(with("/usr/bin/firefox"), "");
        assert_eq!(with("  /home/me/notes.txt"), "");
        assert_eq!(with("env FOO=1 /nix/store/abc/bin/x"), "");
        assert_eq!(with("Web Browser"), "Web Browser");
        assert_eq!(with("Slack Client for Linux"), "Slack Client for Linux");
        assert_eq!(with("AC/DC tribute"), "AC/DC tribute");
        assert_eq!(
            with("google-chrome-stable --profile-directory=Default --app-id=abc"),
            ""
        );
        assert_eq!(with("motion,graphics,animation,vfx,"), "");
        assert_eq!(with("Photos, videos and music"), "Photos, videos and music");
        assert_eq!(with(""), "");
    }
    use super::*;

    #[test]
    fn a_prefix_picks_the_kind() {
        assert_eq!(parse(""), Query::Empty);
        assert_eq!(parse("   "), Query::Empty);
        assert_eq!(parse("=2+2"), Query::Calc("2+2"));
        assert_eq!(parse(" = 2 + 2 "), Query::Calc("2 + 2"));
        assert_eq!(parse(">ls -la"), Query::Command("ls -la"));
        assert_eq!(parse("firefox"), Query::Plain("firefox"));
    }

    #[test]
    fn the_switches_choose_the_providers() {
        let all = Launcher::default();
        let p = providers(&all, Query::Plain("x"));
        assert!(p.contains(&"websearch"));
        // The apps are read here, never asked for.
        assert!(!p.contains(&apps::PROVIDER) && wants_apps(&all, Query::Plain("x")));
        assert!(wants_apps(&all, Query::Empty) && !wants_apps(&all, Query::Command("x")));
        assert!(!p.contains(&"files"));
        let only_apps = Launcher {
            calculator: false,
            commands: false,
            windows: false,
            clipboard: false,
            menus: false,
            web_search: false,
            ..all
        };
        assert_eq!(providers(&only_apps, Query::Plain("x")), ["providerlist"]);
        // Arithmetic the local calculator reads never reaches elephant.
        assert!(providers(&all, Query::Calc("2+2")).is_empty());
        assert_eq!(providers(&all, Query::Calc("5 usd in sek")), ["calc"]);
        assert_eq!(providers(&all, Query::Command("ls")), ["runner"]);
        let no_apps = Launcher { apps: false, ..all };
        assert!(!wants_apps(&no_apps, Query::Empty) && !allows(&no_apps, apps::PROVIDER));
    }

    #[test]
    fn a_remembered_row_follows_the_switch_its_search_does() {
        let all = Launcher {
            files: true,
            bookmarks: true,
            symbols: true,
            ..Launcher::default()
        };
        for (provider, _) in PROVIDERS {
            assert!(allows(&all, provider), "{provider}");
        }
        let no_symbols = Launcher {
            symbols: false,
            ..all
        };
        assert!(!allows(&no_symbols, "symbols"));
        assert!(!allows(&no_symbols, "unicode"));
        assert!(allows(&no_symbols, "files"));
        // A provider no setting names cannot be switched off.
        assert!(allows(&no_symbols, "providerlist"));
        assert!(allows(&no_symbols, "something-new"));
    }

    fn named(provider: &str, text: &str) -> SearchResult {
        row(provider, text.to_string(), text.to_string(), String::new())
    }

    fn texts(rows: &[SearchResult]) -> Vec<&str> {
        rows.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn a_setting_the_query_names_goes_under_the_calculator_only() {
        let local = vec![named(CALC, "= 4"), named(PAGE, "Idle & Lock")];
        let settings = (vec![named(SETTING, "sudo")], vec![named(SETTING, "su")]);
        let pass = merge(local, Some(settings), Vec::new(), Query::Plain("su"));
        assert_eq!(texts(&pass.local), ["= 4", "sudo", "Idle & Lock"]);
        assert_eq!(texts(&pass.tail), ["su"]);

        // A host with no settings gets no settings rows and no tail.
        let local = vec![named(PAGE, "Idle & Lock")];
        let pass = merge(local, None, Vec::new(), Query::Plain("su"));
        assert_eq!(texts(&pass.local), ["Idle & Lock"]);
        assert!(pass.tail.is_empty());
    }

    #[test]
    fn the_old_answer_keeps_only_rows_with_every_word() {
        let remote = vec![
            named("desktopapplications", "Firefox Web Browser"),
            named("desktopapplications", "Files"),
            SearchResult {
                subtext: "web browser".into(),
                ..named("desktopapplications", "Chromium")
            },
        ];
        let pass = merge(Vec::new(), None, remote.clone(), Query::Plain("WEB bro"));
        assert_eq!(texts(&pass.remote), ["Firefox Web Browser", "Chromium"]);
        // A prefix asks something else: none of the old answer stands.
        let pass = merge(Vec::new(), None, remote, Query::Command("web"));
        assert!(pass.remote.is_empty());
    }

    #[test]
    fn local_rows_answer_in_the_same_call() {
        let l = Launcher::default();
        let pages = [Page::new("Settings · Glass", &[":glass", ":material"])];
        let r = local(&l, Query::Calc("2*21"), &[], &pages, "zsh");
        assert_eq!(r[0].text, "= 42");
        assert_eq!(r[0].identifier, "42");
        let r = local(&l, Query::Plain("2+2"), &[], &pages, "zsh");
        assert_eq!(r[0].provider, CALC);
        let r = local(&l, Query::Plain("mater"), &[], &pages, "zsh");
        assert_eq!(
            (r[0].provider.as_str(), r[0].identifier.as_str()),
            (PAGE, ":glass")
        );
        assert!(local(&l, Query::Plain("g"), &[], &pages, "zsh").is_empty());
        let r = local(
            &l,
            Query::Command("make -j"),
            &[],
            &pages,
            "/run/current-system/sw/bin/zsh",
        );
        assert_eq!(r[0].text, "Run make -j");
        assert_eq!(r[0].subtext, "In zsh");
        let echo = SearchResult {
            provider: "runner".into(),
            text: "Run: make -j".into(),
            ..r[0].clone()
        };
        assert!(duplicates_run_row(&echo, "make -j"));
        let lower = SearchResult {
            text: "run: make -j".into(),
            ..echo.clone()
        };
        assert!(duplicates_run_row(&lower, "make -j"));
        assert!(!duplicates_run_row(&echo, "make"));
        let off = Launcher {
            settings: false,
            calculator: false,
            ..l
        };
        assert!(local(&off, Query::Plain("glass"), &[], &pages, "zsh").is_empty());
        assert!(local(&off, Query::Calc("1+1"), &[], &pages, "zsh").is_empty());
    }

    #[test]
    fn settings_rows_go_above_the_apps_only_when_the_query_names_one() {
        use posture_settings_kit::search::{Entry, Index, Tab, row};
        const LOOK: &[Entry] = &[row("Appearance", "Mode", "Dark or light", &["dark"])];
        const DISPLAYS: &[Entry] = &[row("Display", "Resolution", "Pixels across", &[])];
        let index = Index::new(&[
            Tab {
                name: "look",
                title: "Appearance",
                entries: LOOK,
            },
            Tab {
                name: "displays",
                title: "Displays",
                entries: DISPLAYS,
            },
        ]);
        let settings = |l: &Launcher, q| settings_in(|t| index.find(t), l, q);
        let l = Launcher::default();
        let (above, below) = settings(&l, Query::Plain("dark"));
        assert_eq!(above[0].text, "Appearance › Mode");
        assert_eq!(above[0].provider, SETTING);
        assert!(below.len() <= MAX_OTHER_SETTINGS);
        let (above, below) = settings(&l, Query::Plain("reso"));
        assert!(above.is_empty());
        assert_eq!(below[0].text, "Displays › Display › Resolution");
        let (above, below) = settings(&l, Query::Plain("firefox"));
        assert!(above.is_empty() && below.is_empty());
        // The Launcher tab's switch for pages and settings covers these.
        let off = Launcher {
            settings: false,
            ..l
        };
        assert!(settings(&off, Query::Plain("dark")).0.is_empty());
        assert!(settings(&l, Query::Command("dark")).0.is_empty());
    }

    #[test]
    fn a_command_reaches_the_shell_as_typed() {
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        assert_eq!(
            exec_line("/bin/zsh", "make; ls"),
            "exec '/bin/zsh' -c 'make; ls'"
        );
        // Nothing the compositor would split at or fill in is left, and the
        // shell it hands the line to runs the command as typed.
        let line = exec_line("sh", "x='a; b, å'; printf '%s|%s' \"$x\" 'it'\\''s'");
        let line = line.strip_prefix("exec ").unwrap();
        assert!(!line.contains([';', ',']) && !line.contains("$x"), "{line}");
        let ran = std::process::Command::new("sh")
            .args(["-c", line])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "a; b, å|it's");
        // What sh makes of the quoted word is the command, byte for byte.
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("printf %s {}", sh_quote("a 'b' $HOME \"c\"")))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "a 'b' $HOME \"c\"");
    }

    #[test]
    fn an_action_answers_its_words_and_a_session_ender_only_whole_ones() {
        let l = Launcher::default();
        let actions = [
            Action::new("tile:No Sleep", "No Sleep", "Off", &["caffeine", "awake"]),
            Action::new("session:lock", "Lock", "Lock the screen now", &[]),
            Action::new(
                "session:poweroff",
                "Shut down",
                "Turn the computer off",
                &["power off"],
            )
            .whole_words(),
        ];
        let ids = |text| -> Vec<String> {
            local(&l, Query::Plain(text), &actions, &[], "zsh")
                .into_iter()
                .filter(|r| r.provider == ACTION)
                .map(|r| r.identifier)
                .collect()
        };
        assert_eq!(ids("no sl"), ["tile:No Sleep"]);
        assert_eq!(ids("caff"), ["tile:No Sleep"]);
        assert_eq!(ids("lo"), ["session:lock"]);
        // A prefix of a session ender offers nothing, nor does one word of
        // its name; the name does.
        assert!(ids("shu").is_empty());
        assert!(ids("sh").is_empty());
        assert!(ids("shut").is_empty());
        assert!(ids("down").is_empty());
        assert_eq!(ids("shut down"), ["session:poweroff"]);
        assert_eq!(ids("power off"), ["session:poweroff"]);
        // One letter lists nothing, nor does punctuation.
        assert!(ids("l").is_empty());
        assert!(ids("..").is_empty());
        assert!(ids("::").is_empty());
    }
}
