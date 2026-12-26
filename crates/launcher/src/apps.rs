//! The installed applications, read from their desktop entries: what the
//! launcher lists and starts with no daemon beside it.
//!
//! An entry is named by its desktop file id (`org.gnome.clocks.desktop`),
//! the name elephant gave it too, so what `frecency.rs` remembers from
//! before still counts. The list is read on a worker when the launcher opens
//! ([`refresh`]) and kept for the keystrokes after it.
//!
//! An app is started by the compositor (`exec`), not by the panel: it
//! outlives a panel restart, and gets the session's environment.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::elephant::SearchResult;
use crate::sources::{self, sh_quote};

/// The provider of an application row. Elephant's word for it, which the
/// launch history is keyed by.
pub const PROVIDER: &str = "desktopapplications";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct App {
    pub id: String,
    pub name: String,
    generic: String,
    comment: String,
    keywords: Vec<String>,
    icon: String,
    exec: Vec<String>,
    dir: String,
    terminal: bool,
}

impl App {
    fn row(&self) -> SearchResult {
        let subtext = if self.generic.is_empty() {
            &self.comment
        } else {
            &self.generic
        };
        SearchResult {
            identifier: self.id.clone(),
            text: self.name.clone(),
            subtext: subtext.clone(),
            icon: self.icon.clone(),
            provider: PROVIDER.into(),
            score: 0,
            actions: vec!["start".into()],
        }
    }

    /// The shell line that starts it. `terminal` is the command a program
    /// without a window of its own runs under.
    fn command_line(&self, terminal: &[String]) -> String {
        let wrap: &[String] = if self.terminal { terminal } else { &[] };
        let words: Vec<String> = wrap.iter().chain(&self.exec).map(|a| sh_quote(a)).collect();
        let run = format!("exec {}", words.join(" "));
        if self.dir.is_empty() {
            run
        } else {
            format!("cd {} && {run}", sh_quote(&self.dir))
        }
    }
}

// ── Reading desktop entries ─────────────────────────────────────────────

/// What of the session decides which entries show, and in which language.
struct Session {
    /// The `applications` directories, the most important first.
    dirs: Vec<PathBuf>,
    /// `XDG_CURRENT_DESKTOP`'s names.
    desktops: Vec<String>,
    /// The locale's suffixes, the most exact first: `sv_SE`, `sv`.
    locales: Vec<String>,
    path: Vec<PathBuf>,
}

impl Session {
    fn current() -> Session {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let home = var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| posture_base_core::paths::home().map(|h| h.join(".local/share")));
        // The tests' and the soak's session has the apps it is given, not
        // the ones of the computer it runs on.
        let given = std::env::var_os("POSTURE_APP_DIRS")
            .map(|d| std::env::split_paths(&d).collect::<Vec<_>>());
        let system = var("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        Session {
            dirs: given.unwrap_or_else(|| {
                home.into_iter()
                    .chain(std::env::split_paths(&system))
                    .map(|d| d.join("applications"))
                    .collect()
            }),
            desktops: var("XDG_CURRENT_DESKTOP")
                .map(|d| d.split(':').map(str::to_string).collect())
                .unwrap_or_default(),
            locales: var("LC_ALL")
                .or_else(|| var("LC_MESSAGES"))
                .or_else(|| var("LANG"))
                .map(|l| locale_suffixes(&l))
                .unwrap_or_default(),
            path: search_path(),
        }
    }
}

fn search_path() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default()
}

/// `sv_SE.UTF-8@euro` as the suffixes a desktop entry may use, in the
/// specification's order.
fn locale_suffixes(locale: &str) -> Vec<String> {
    let (rest, modifier) = locale.split_once('@').unwrap_or((locale, ""));
    let base = rest.split('.').next().unwrap_or(rest);
    if base.is_empty() || base == "C" || base == "POSIX" {
        return Vec::new();
    }
    let lang = base.split('_').next().unwrap_or(base);
    let mut out = Vec::new();
    for b in [base, lang] {
        if !modifier.is_empty() {
            out.push(format!("{b}@{modifier}"));
        }
        out.push(b.to_string());
    }
    out.dedup();
    out
}

fn is_program(path: &[PathBuf], name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runs = |p: &Path| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if name.contains('/') {
        runs(Path::new(name))
    } else {
        path.iter().any(|d| runs(&d.join(name)))
    }
}

/// Every application the session shows, by name.
fn scan(session: &Session) -> Vec<App> {
    // An id in an earlier directory hides the same id in a later one, also
    // when the earlier entry is itself hidden: that is how a user removes
    // an app the system has.
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in &session.dirs {
        let mut files = Vec::new();
        entries_under(dir, "", 0, &mut files);
        for (id, file) in files {
            if seen.contains(&id) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            apps.extend(parse(&text, &id, &file, session));
            seen.insert(id);
        }
    }
    apps.sort_by_cached_key(|a| (a.name.to_lowercase(), a.id.clone()));
    apps
}

/// The desktop files under `dir` and their ids: the path below
/// `applications`, its slashes as dashes.
fn entries_under(dir: &Path, prefix: &str, depth: u8, out: &mut Vec<(String, PathBuf)>) {
    // Deeper than any real tree; a link back up ends here.
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        if name.ends_with(".desktop") {
            out.push((format!("{prefix}{name}"), path));
        } else if path.is_dir() {
            entries_under(&path, &format!("{prefix}{name}-"), depth + 1, out);
        }
    }
}

/// One desktop entry, or `None` for one that is not an application this
/// session shows.
fn parse(text: &str, id: &str, file: &Path, session: &Session) -> Option<App> {
    let fields: Vec<(&str, &str)> = text
        .lines()
        .map(str::trim)
        .skip_while(|l| *l != "[Desktop Entry]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect();
    let get = |key: &str| fields.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let plain = |key: &str| get(key).map(unescape).unwrap_or_default();
    let local = |key: &str| {
        session
            .locales
            .iter()
            .find_map(|l| get(&format!("{key}[{l}]")))
            .or_else(|| get(key))
            .unwrap_or_default()
    };
    let on = |key: &str| get(key) == Some("true");
    let list = |v: &str| -> Vec<String> {
        v.split(';')
            .map(|s| unescape(s.trim()))
            .filter(|s| !s.is_empty())
            .collect()
    };
    let here = |key: &str| get(key).map(|v| list(v).iter().any(|d| session.desktops.contains(d)));

    if get("Type") != Some("Application") || on("Hidden") || on("NoDisplay") {
        return None;
    }
    if here("OnlyShowIn") == Some(false) || here("NotShowIn") == Some(true) {
        return None;
    }
    let try_exec = plain("TryExec");
    if !try_exec.is_empty() && !is_program(&session.path, &try_exec) {
        return None;
    }
    let name = unescape(local("Name"));
    let icon = plain("Icon");
    let exec = exec_words(&plain("Exec"), &name, &icon, file);
    if name.is_empty() || exec.is_empty() {
        return None;
    }
    let mut keywords = list(local("Keywords"));
    // Its untranslated name finds it too.
    let original = plain("Name");
    if original != name {
        keywords.push(original);
    }
    Some(App {
        id: id.to_string(),
        name,
        generic: unescape(local("GenericName")),
        comment: unescape(local("Comment")),
        keywords,
        icon,
        exec,
        dir: plain("Path"),
        terminal: on("Terminal"),
    })
}

/// A desktop entry string's escapes: `\s \n \t \r \\`. Any other backslash
/// stays, for `Exec`'s own quoting.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

/// An `Exec` line as the words to run, its field codes filled in. There is
/// no file or address to pass, so those codes go.
fn exec_words(exec: &str, name: &str, icon: &str, file: &Path) -> Vec<String> {
    let mut words = Vec::new();
    let mut chars = exec.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if chars.peek().is_none() {
            return words;
        }
        let mut word = String::new();
        // `""` is an empty argument; a lone `%U` is none at all.
        let mut quoted = false;
        let mut in_quotes = false;
        while let Some(c) = chars.next_if(|c| in_quotes || !c.is_whitespace()) {
            match c {
                '"' => {
                    quoted = true;
                    in_quotes = !in_quotes;
                }
                '\\' if in_quotes => word.extend(chars.next()),
                '%' => match chars.next() {
                    Some('%') => word.push('%'),
                    Some('c') => word.push_str(name),
                    Some('k') => word.push_str(&file.to_string_lossy()),
                    Some('i') if !icon.is_empty() => {
                        words.push("--icon".into());
                        word.push_str(icon);
                    }
                    _ => {}
                },
                c => word.push(c),
            }
        }
        if quoted || !word.is_empty() {
            words.push(word);
        }
    }
}

// ── Finding one ─────────────────────────────────────────────────────────

/// From here a word fits the app's name.
const NAMED: u32 = 55;
/// From here it fits what the app calls itself otherwise: its kind, its
/// keywords, its program. Under it, only its description.
const KIND: u32 = 40;

/// What a query found: the apps it names, and those it only describes.
#[derive(Debug, Default)]
pub struct Found {
    pub named: Vec<SearchResult>,
    pub described: Vec<SearchResult>,
}

fn words_of(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
}

/// How well one lowercased query word fits `app`; `None` when it does not.
fn word_score(app: &App, word: &str) -> Option<u32> {
    let name = app.name.to_lowercase();
    let starts = |s: &str| {
        let s = s.to_lowercase();
        s.starts_with(word) || words_of(&s).any(|w| w.starts_with(word))
    };
    let program = app
        .exec
        .first()
        .map(|p| p.rsplit('/').next().unwrap_or(p))
        .unwrap_or_default();
    if name.starts_with(word) {
        Some(90)
    } else if starts(&name) {
        Some(80)
    } else if name.contains(word) {
        Some(60)
    } else if starts(&app.generic) || app.keywords.iter().any(|k| starts(k)) {
        Some(50)
    } else if starts(app.id.trim_end_matches(".desktop")) || starts(program) {
        Some(45)
    } else if starts(&app.comment) {
        Some(20)
    } else if initials(&name).starts_with(word) && word.chars().count() >= 2 {
        Some(55)
    } else {
        None
    }
}

/// The first letter of each word: "vsc" for Visual Studio Code. No looser
/// than that: letters in order anywhere in the name made "blur" find
/// Bluetooth Manager, and a setting's query that also finds an app does not
/// open its controls (`Phase::GradingRail`).
fn initials(name: &str) -> String {
    words_of(name).filter_map(|w| w.chars().next()).collect()
}

/// The apps that have every word of `query`, best first. All of them, as
/// named, for an empty query, by name.
fn find(apps: &[App], query: &str) -> Found {
    let query = query.trim().to_lowercase();
    let mut hits: Vec<(u32, &App)> = apps
        .iter()
        .filter_map(|a| {
            let worst = query
                .split_whitespace()
                .map(|w| word_score(a, w))
                .try_fold(100, |worst, s| Some(worst.min(s?)))?;
            // The whole name typed out comes before one that goes on.
            let exact = !query.is_empty() && a.name.to_lowercase() == query;
            Some((if exact { 101 } else { worst }, a))
        })
        .collect();
    // Stable, so equals stay in name order.
    hits.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    // A word of a description counts only when no app fits better.
    if hits.first().is_some_and(|(s, _)| *s >= KIND) {
        hits.retain(|(s, _)| *s >= KIND);
    }
    let (named, described): (Vec<_>, Vec<_>) = hits.into_iter().partition(|(s, _)| *s >= NAMED);
    let rows = |hits: Vec<(u32, &App)>| hits.into_iter().map(|(_, a)| a.row()).collect();
    Found {
        named: rows(named),
        described: rows(described),
    }
}

/// This many apps before the first of elephant's rows, so a short query
/// that many apps match still shows the other kinds.
const APPS_FIRST: usize = 7;

/// The apps' rows and elephant's as one list, best first. `rank` moves up
/// what is used most, and only within its own part: an app the query names
/// stays above one it describes ("cl" is Claude before Slack, "Slack Client
/// for Linux", however often Slack is started).
pub fn with_others(
    found: Found,
    others: Vec<SearchResult>,
    rank: impl Fn(Vec<SearchResult>) -> Vec<SearchResult>,
) -> Vec<SearchResult> {
    let mut out = rank(found.named);
    let more_named = out.split_off(out.len().min(APPS_FIRST));
    let mut described = found.described;
    let more_described = described.split_off(described.len().min(APPS_FIRST - out.len()));
    described.extend(others);
    out.extend(rank(described));
    out.extend(more_named);
    out.extend(more_described);
    out
}

// ── The process's list ──────────────────────────────────────────────────

static APPS: Mutex<Option<Arc<Vec<App>>>> = Mutex::new(None);

fn cached() -> Option<Arc<Vec<App>>> {
    APPS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Read the desktop entries again. Blocking: a file per app.
fn refresh() -> Arc<Vec<App>> {
    let apps = Arc::new(scan(&Session::current()));
    *APPS.lock().unwrap_or_else(|e| e.into_inner()) = Some(apps.clone());
    apps
}

/// The apps for `query`, from a worker. The empty query is the launcher
/// opening, so it reads what is installed now.
pub fn search(query: &str) -> Found {
    let apps = match cached() {
        Some(apps) if !query.trim().is_empty() => apps,
        _ => refresh(),
    };
    find(&apps, query)
}

/// The installed app a window with `app_id` is of, as its row. From a
/// worker, after [`search`].
pub(crate) fn of_window(app_id: &str) -> Option<SearchResult> {
    let apps = cached()?;
    // Its own name first: a tail (`Code`) can be another app's too.
    let exact = |a: &&App| {
        a.id.trim_end_matches(".desktop")
            .eq_ignore_ascii_case(app_id)
    };
    let row = |a: &App| a.row();
    apps.iter().find(exact).map(row).or_else(|| {
        apps.iter()
            .map(row)
            .find(|r| crate::windows::is_app_of(r, app_id))
    })
}

/// Whether the app `id` is known to be gone. False until the list is read.
pub fn is_gone(id: &str) -> bool {
    cached().is_some_and(|apps| !apps.iter().any(|a| a.id == id))
}

/// Terminals to run a terminal program in when the session names none, with
/// what each takes before the command.
const TERMINALS: &[(&str, &[&str])] = &[
    ("alacritty", &["-e"]),
    ("ghostty", &["-e"]),
    ("kitty", &[]),
    ("foot", &[]),
    ("wezterm", &["start", "--"]),
    ("gnome-terminal", &["--"]),
    ("konsole", &["-e"]),
    ("xterm", &["-e"]),
];

/// The command a terminal program runs under: `xdg-terminal-exec`, then
/// `$TERMINAL`, then the first installed of [`TERMINALS`].
fn terminal(path: &[PathBuf], preferred: Option<&str>) -> Vec<String> {
    let with = |program: &str, args: &[&str]| {
        std::iter::once(program)
            .chain(args.iter().copied())
            .map(str::to_string)
            .collect()
    };
    if is_program(path, "xdg-terminal-exec") {
        return with("xdg-terminal-exec", &[]);
    }
    if let Some(t) = preferred.filter(|t| is_program(path, t)) {
        let base = t.rsplit('/').next().unwrap_or(t);
        let args = TERMINALS.iter().find(|(n, _)| *n == base);
        return with(t, args.map_or(&["-e"], |(_, a)| a));
    }
    TERMINALS
        .iter()
        .find(|(n, _)| is_program(path, n))
        .map(|(n, a)| with(n, a))
        .unwrap_or_default()
}

/// Start the app `id`. Blocking, for a worker.
pub fn launch(id: &str) -> Result<(), String> {
    let of = |apps: &[App]| apps.iter().find(|a| a.id == id).cloned();
    let app = cached()
        .and_then(|apps| of(&apps))
        .or_else(|| of(&refresh()))
        .ok_or_else(|| format!("no application {id}"))?;
    let preferred = std::env::var("TERMINAL").ok();
    let terminal = terminal(&search_path(), preferred.as_deref());
    if app.terminal && terminal.is_empty() {
        return Err(format!("{id} needs a terminal, and none was found"));
    }
    posture_base_core::sway::ipc::run_command_blocking(&sources::exec_line(
        "sh",
        &app.command_line(&terminal),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session {
            dirs: Vec::new(),
            desktops: vec!["sway".into()],
            locales: locale_suffixes("sv_SE.UTF-8"),
            path: Vec::new(),
        }
    }

    fn read(body: &str) -> Option<App> {
        let text = format!("# a comment\n[Desktop Entry]\nType=Application\n{body}");
        parse(&text, "x.desktop", Path::new("/a/x.desktop"), &session())
    }

    fn app(id: &str, name: &str, generic: &str, keywords: &[&str]) -> App {
        App {
            id: format!("{id}.desktop"),
            name: name.into(),
            generic: generic.into(),
            keywords: keywords.iter().map(|k| k.to_string()).collect(),
            exec: vec![id.into()],
            ..App::default()
        }
    }

    #[test]
    fn an_entry_reads_its_own_group_in_the_sessions_language() {
        let a = read(
            "Name=Files\nName[sv]=Filer\nGenericName=File Manager\nIcon=files\n\
             Keywords=folder;disk;\nExec=files --new-window %U\n\
             [Desktop Action new]\nName=New Window\nExec=other\n",
        )
        .unwrap();
        assert_eq!(a.name, "Filer");
        assert_eq!(a.exec, ["files", "--new-window"]);
        assert_eq!(a.keywords, ["folder", "disk", "Files"]);
        let row = a.row();
        assert_eq!(
            (row.provider.as_str(), row.identifier.as_str()),
            (PROVIDER, "x.desktop")
        );
        assert_eq!(row.subtext, "File Manager");
    }

    #[test]
    fn what_the_session_does_not_show_is_left_out() {
        assert!(read("Name=A\nExec=a\n").is_some());
        for hides in [
            "NoDisplay=true",
            "Hidden=true",
            "OnlyShowIn=GNOME;KDE;",
            "NotShowIn=sway;",
            "TryExec=/nonexistent/a",
        ] {
            assert!(
                read(&format!("Name=A\nExec=a\n{hides}\n")).is_none(),
                "{hides}"
            );
        }
        assert!(read("Name=A\nExec=a\nOnlyShowIn=GNOME;sway;\n").is_some());
        assert!(read("Name=A\n").is_none(), "nothing to run");
    }

    #[test]
    fn exec_follows_the_specifications_quoting() {
        let words = |s: &str| exec_words(&unescape(s), "My App", "ico", Path::new("/a/x.desktop"));
        assert_eq!(words("app %U"), ["app"]);
        assert_eq!(
            words(r#""/opt/My App/run" --x=%u"#),
            ["/opt/My App/run", "--x="]
        );
        assert_eq!(
            words("app %i -t %c 100%%"),
            ["app", "--icon", "ico", "-t", "My App", "100%"]
        );
        // `\\$` in the file is `\$` in the string, which is `$` in quotes.
        assert_eq!(words(r#"sh -c "echo \\$HOME""#), ["sh", "-c", "echo $HOME"]);
        assert_eq!(words(r#"app """#), ["app", ""]);
        assert_eq!(words("app %k"), ["app", "/a/x.desktop"]);
    }

    #[test]
    fn the_command_line_is_quoted_and_wrapped() {
        let mut a = app("top", "Top", "", &[]);
        a.exec = vec!["top".into(), "it's; $HOME".into()];
        let term = ["foot".to_string()];
        assert_eq!(a.command_line(&term), r"exec 'top' 'it'\''s; $HOME'");
        a.terminal = true;
        a.dir = "/my dir".into();
        assert_eq!(
            a.command_line(&term),
            r"cd '/my dir' && exec 'foot' 'top' 'it'\''s; $HOME'"
        );
    }

    #[test]
    fn a_user_entry_hides_the_systems() {
        let root = std::env::temp_dir().join(format!("posture-apps-{}", std::process::id()));
        let (user, system) = (root.join("user"), root.join("system"));
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(system.join("kde")).unwrap();
        let write = |p: PathBuf, body: &str| {
            std::fs::write(p, format!("[Desktop Entry]\nType=Application\n{body}")).unwrap();
        };
        write(user.join("a.desktop"), "Name=Mine\nExec=a\n");
        write(user.join("b.desktop"), "Name=B\nExec=b\nHidden=true\n");
        write(system.join("a.desktop"), "Name=Theirs\nExec=a\n");
        write(system.join("b.desktop"), "Name=B\nExec=b\n");
        write(system.join("kde/c.desktop"), "Name=C\nExec=c\n");
        let apps = scan(&Session {
            dirs: vec![user, system, root.join("missing")],
            ..session()
        });
        std::fs::remove_dir_all(&root).unwrap();
        let got: Vec<_> = apps
            .iter()
            .map(|a| (a.id.as_str(), a.name.as_str()))
            .collect();
        assert_eq!(got, [("kde-c.desktop", "C"), ("a.desktop", "Mine")]);
    }

    #[test]
    fn the_better_match_comes_first() {
        let apps = [
            app("blueman-manager", "Bluetooth Manager", "", &[]),
            app("campfire", "Campfire", "Chat", &[]),
            app("firefox", "Firefox", "Web Browser", &["internet"]),
            app("firewall", "Firewall", "", &[]),
            app("org.gnome.clocks", "Clocks", "", &["timer"]),
            App {
                comment: "Slack Client for Linux".into(),
                ..app("slack", "Slack", "", &[])
            },
        ];
        let named = |q: &str| texts(find(&apps, q).named);
        let described = |q: &str| texts(find(&apps, q).described);
        assert_eq!(named("fire"), ["Firefox", "Firewall", "Campfire"]);
        assert_eq!(named("bm"), ["Bluetooth Manager"]);
        assert_eq!(described("browser"), ["Firefox"]);
        assert_eq!(described("web fire"), ["Firefox"]);
        assert_eq!(described("TIMER"), ["Clocks"]);
        // By its description, only when nothing fits better.
        assert_eq!(described("linux"), ["Slack"]);
        assert!(described("cl").is_empty());
        for none in ["blur", "5 usd in sek"] {
            assert!(
                named(none).is_empty() && described(none).is_empty(),
                "{none}"
            );
        }
        assert_eq!(named("").len(), 6);
    }

    fn texts(rows: Vec<SearchResult>) -> Vec<String> {
        rows.into_iter().map(|r| r.text).collect()
    }

    #[test]
    fn use_moves_an_app_only_among_its_equals() {
        let row = |t: &str| app(t, t, "", &[]).row();
        let found = Found {
            named: vec![row("claude"), row("clocks")],
            described: vec![row("altair"), row("slack")],
        };
        // The last of each part is the one used most.
        let all = with_others(found, Vec::new(), |mut v| {
            v.reverse();
            v
        });
        assert_eq!(texts(all), ["clocks", "claude", "slack", "altair"]);
    }

    #[test]
    fn other_kinds_are_not_pushed_out_by_many_apps() {
        let row = |t: &str| app(t, t, "", &[]).row();
        let found = Found {
            named: (0..9).map(|i| row(&format!("s{i}"))).collect(),
            described: vec![row("kind")],
        };
        let all = texts(with_others(found, vec![row("other")], |v| v));
        assert_eq!(all[6..], ["s6", "other", "s7", "s8", "kind"]);
    }

    #[test]
    fn locales_go_from_exact_to_general() {
        assert_eq!(locale_suffixes("sv_SE.UTF-8"), ["sv_SE", "sv"]);
        assert_eq!(
            locale_suffixes("sr_RS@latin"),
            ["sr_RS@latin", "sr_RS", "sr@latin", "sr"]
        );
        assert_eq!(locale_suffixes("sv"), ["sv"]);
        assert!(locale_suffixes("C.UTF-8").is_empty());
    }
}
