//! A sway config as one flat text: what its `include` lines bring, its
//! variables filled in, a `bindsym { … }` block as a line for each key.
//!
//! The compositor answers `get_config` with the main file as it was written.
//! A config that Home Manager wrote is already flat, but one written by hand
//! says `$mod+Return` and keeps half of its keys in other files, and whoever
//! reads the answer (the key sheet, the wallpaper) wants what is in force.
//! This covers what configs do, not all of sway's syntax: no command in
//! backticks, and `*` only in the last part of a path.

use std::path::{Path, PathBuf};

/// An include that includes itself ends here.
const DEPTH: usize = 8;

/// `text`, the main config, flat. `file` is where it was read from, for its
/// relative includes.
pub fn flatten(text: &str, file: &Path) -> String {
    let mut flat = Flat::default();
    flat.read(text, file.parent().unwrap_or(Path::new("/")), 0);
    flat.out
}

/// Whether `text` includes another file, and so needs the main file's place.
pub fn has_include(text: &str) -> bool {
    text.lines()
        .any(|l| l.split_whitespace().next() == Some("include"))
}

#[derive(Default)]
struct Flat {
    /// Longest name first, so `$mod` does not eat the start of `$modifier`.
    vars: Vec<(String, String)>,
    out: String,
}

impl Flat {
    fn read(&mut self, text: &str, dir: &Path, depth: usize) {
        // What the lines of the `bindsym --to-code {` block we are in go after.
        let mut block: Option<String> = None;
        let joined = text.replace("\\\n", " ");
        for raw in joined.lines() {
            let raw = raw.trim();
            if raw.is_empty() || raw.starts_with('#') {
                continue;
            }
            let (word, rest) = raw.split_once(char::is_whitespace).unwrap_or((raw, ""));
            if word == "set" {
                self.set(rest.trim());
                continue;
            }
            let line = self.fill(raw);
            if let Some(prefix) = &block {
                if line == "}" {
                    block = None;
                } else {
                    self.push(&format!("{prefix} {line}"));
                }
                continue;
            }
            match word {
                "include" if depth >= DEPTH => {}
                "include" => {
                    let pattern = self.fill(rest.trim());
                    for path in matching(unquote(&pattern), dir) {
                        if let Ok(text) = std::fs::read_to_string(&path) {
                            self.read(&text, path.parent().unwrap_or(dir), depth + 1);
                        }
                    }
                }
                "bindsym" | "bindcode" if line.ends_with('{') => {
                    block = Some(line.trim_end_matches('{').trim_end().to_string());
                }
                _ => self.push(&line),
            }
        }
    }

    fn push(&mut self, line: &str) {
        self.out.push_str(line);
        self.out.push('\n');
    }

    fn set(&mut self, rest: &str) {
        let Some((name, value)) = rest.split_once(char::is_whitespace) else {
            return;
        };
        let value = self.fill(unquote(value.trim()));
        self.vars.retain(|(n, _)| n != name);
        self.vars.push((name.to_string(), value));
        self.vars.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
    }

    fn fill(&self, line: &str) -> String {
        if !line.contains('$') {
            return line.to_string();
        }
        self.vars
            .iter()
            .fold(line.to_string(), |l, (name, value)| l.replace(name, value))
    }
}

fn unquote(text: &str) -> &str {
    ['"', '\'']
        .iter()
        .find_map(|q| text.strip_prefix(*q)?.strip_suffix(*q))
        .unwrap_or(text)
}

/// The files `pattern` names, in name order, as sway reads them.
fn matching(pattern: &str, dir: &Path) -> Vec<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_default();
    let pattern = match pattern.strip_prefix('~') {
        Some(rest) => format!("{home}{rest}"),
        None => pattern.replace("$HOME", &home),
    };
    let path = dir.join(pattern);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if !name.contains('*') {
        return vec![path];
    }
    let entries = path.parent().and_then(|p| std::fs::read_dir(p).ok());
    let mut found: Vec<PathBuf> = entries
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| fits(&name, &e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

/// Whether `name` is what `pattern` says, `*` being any run of characters.
/// Like the shell, a `*` in front does not find a hidden file.
fn fits(pattern: &str, name: &str) -> bool {
    if name.starts_with('.') && !pattern.starts_with('.') {
        return false;
    }
    let mut parts = pattern.split('*');
    let Some(mut rest) = name.strip_prefix(parts.next().unwrap_or_default()) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let last = parts.pop();
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    last.map_or(rest.is_empty(), |last| rest.ends_with(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(text: &str) -> String {
        flatten(text, Path::new("/nonexistent/config"))
    }

    #[test]
    fn a_flat_config_stays_as_it_is() {
        let text = "bindsym Mod4+Return exec foot\nmode \"resize\" {\nbindsym Left resize shrink width 10px\n}\n";
        assert_eq!(flat(text), text);
    }

    #[test]
    fn variables_are_filled_in_and_the_longer_name_wins() {
        assert_eq!(
            flat(
                "# keys\nset $mod Mod4\nset $modshift $mod+Shift\nset $term \"foot -a x\"\n\
                 bindsym $mod+Return exec $term\nbindsym $modshift+q kill\n"
            ),
            "bindsym Mod4+Return exec foot -a x\nbindsym Mod4+Shift+q kill\n"
        );
    }

    #[test]
    fn a_block_of_keys_is_a_line_for_each() {
        assert_eq!(
            flat(
                "bindsym --to-code {\n  Mod4+a kill\n  Mod4+b \\\n    reload\n}\nbindsym Mod4+c exit\n"
            ),
            "bindsym --to-code Mod4+a kill\nbindsym --to-code Mod4+b      reload\nbindsym Mod4+c exit\n"
        );
    }

    #[test]
    fn includes_come_where_they_stand_in_name_order() {
        let dir = std::env::temp_dir().join(format!("pstr-include-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("config.d")).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        write("config.d/b.conf", "bindsym $mod+b kill\n");
        write("config.d/a.conf", "bindsym $mod+a kill\ninclude ../own\n");
        write("config.d/.hidden.conf", "bindsym $mod+h kill\n");
        write("config.d/note.txt", "bindsym $mod+n kill\n");
        // Itself again: it ends.
        write("own", "bindsym $mod+o kill\n");
        write("loop", "include loop\n");
        let main = "set $mod Mod4\ninclude config.d/*.conf\ninclude loop\ninclude gone\nbindsym $mod+z kill\n";
        assert!(has_include(main));
        let out = flatten(main, &dir.join("config"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            out,
            "bindsym Mod4+a kill\nbindsym Mod4+o kill\nbindsym Mod4+b kill\nbindsym Mod4+z kill\n"
        );
    }

    #[test]
    fn a_star_is_any_run_of_characters() {
        assert!(fits("*", "nixos.conf"));
        assert!(!fits("*", ".swp"));
        assert!(fits("*.conf", "a.conf"));
        assert!(!fits("*.conf", "a.conf.bak"));
        assert!(fits("5*-x*.conf", "50-xyz.conf"));
        assert!(!fits("5*-x*.conf", "50-abc.conf"));
    }
}
