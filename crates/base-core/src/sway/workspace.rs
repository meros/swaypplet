//! What a sway workspace is called, and how to go to it: the labels the bar
//! draws, the Super+Tab rows print and the keybinding sheet shows, and the
//! command every surface switches with. Shared domain data, so it lives with
//! sway rather than with any one surface that draws it.

// Label tables, which mirror the workspace names in the sway config: nums 1–16 are the task grid, rendered "1¹".."4⁴" behind a dot in the
// task's categorical tone (`ui::set_category`), nums 17–38 the generic
// keyed workspaces.
//
// The grid is 4 tasks × 2 screens as of 2026-08-10; the superscript table
// still runs to four because the `num` spacing (1,2 / 5,6 / 9,10 / 13,14)
// was kept when screens c and d were retired, and a task that grows a
// third screen should render rather than fall back to its raw name.
const TASK_SUPERSCRIPTS: [&str; 4] = ["¹", "²", "³", "⁴"];
const GENERIC_LABELS: &[(i32, &str)] = &[
    (17, "3"),
    (18, "4"),
    (19, "󰖟 b"),
    (20, "󰃭 c"),
    (21, "󰈙 d"),
    (22, "e"),
    (23, "󰉋 f"),
    (24, "󰊤 g"),
    (25, "h"),
    (26, "i"),
    (27, "j"),
    (28, "k"),
    (29, "l"),
    (30, "󰍡 m"),
    (31, "󱄅 n"),
    (32, "📧 o"),
    (33, "󰓇 p"),
    (34, "󰜎 r"),
    (35, "󰓓 t"),
    (36, "󰑴 u"),
    (37, "󰕧 v"),
    (38, "󰗃 y"),
];

/// Task strip membership: `Some((task 1–4, "1¹".."4⁴"))` for nums 1–16 whose
/// name says so ("6:t2b"). A workspace that is only a number, as in sway's own
/// config, belongs to no task: "2" is 2, not the second screen of task 1.
pub fn task_label(num: i32, name: &str) -> Option<(usize, String)> {
    if !(1..=16).contains(&num) {
        return None;
    }
    let task = ((num - 1) / 4) as usize + 1;
    let screen = ((num - 1) % 4) as usize;
    let letter = ["a", "b", "c", "d"][screen];
    if name != format!("{num}:t{task}{letter}") {
        return None;
    }
    Some((task, format!("{task}{}", TASK_SUPERSCRIPTS[screen])))
}

/// Label for non-task workspaces: the table's for a name of its kind
/// ("19:wb", the key last), else the name.
pub fn generic_label(num: i32, name: &str) -> &str {
    let named = |label: &str| {
        let key = label.chars().last().unwrap_or_default();
        name == format!("{num}:w{key}")
    };
    match GENERIC_LABELS
        .iter()
        .find(|(n, label)| *n == num && named(label))
    {
        Some((_, label)) => label,
        // Waybar's default icon was blank; the name keeps ad-hoc
        // workspaces visible instead of rendering an empty button.
        None => name,
    }
}

/// The label the bar draws for a workspace, as text: a task workspace's
/// "1¹", anything else its generic label. The Super+Tab rows and the bar's
/// pins popover print it, so every surface names a workspace identically.
pub fn label_text(num: i32, name: &str) -> String {
    match task_label(num, name) {
        Some((_, text)) => text,
        None => generic_label(num, name).to_string(),
    }
}

/// [`label_text`] for a workspace known only by name: the number is the
/// leading field of the name ("24:wg"), and a name without one is a named-only
/// workspace. The pins, which remember workspaces by name, label them with it.
pub fn label_for_name(name: &str) -> String {
    let num = name
        .split(':')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(-1);
    label_text(num, name)
}

/// Each name mapped to the label the bar draws for it, as one JSON object. Behind
/// `posture workspace-labels NAME...`, which the laptop-companion agent calls so
/// the phone lists workspaces under the names the bar shows.
pub fn labels_json(names: impl IntoIterator<Item = String>) -> serde_json::Value {
    serde_json::Value::Object(
        names
            .into_iter()
            .map(|name| {
                let label = label_for_name(&name);
                (name, serde_json::Value::String(label))
            })
            .collect(),
    )
}

/// `posture workspace-labels NAME...`: standalone, no GTK.
pub fn labels_cli(args: impl Iterator<Item = String>) {
    println!("{}", labels_json(args));
}

/// Numbered workspaces switch by number, so "5:t2a" and a bare "5" resolve
/// to the same target (matches waybar and the sway keybindings);
/// named-only ones by quoted name. The bar's buttons, the popover session
/// rows' focus path (bar/popover.rs) and the Super+Tab rows all use it.
pub fn switch_command(num: i32, name: &str) -> String {
    if num >= 0 {
        format!("workspace number {num}")
    } else {
        let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
        format!("workspace \"{escaped}\"")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_workspaces_carry_task_index_and_superscript() {
        assert_eq!(task_label(1, "1:t1a"), Some((1, "1¹".into())));
        assert_eq!(task_label(16, "16:t4d"), Some((4, "4⁴".into())));
        // Task boundary: num 5 is task 2, screen 1.
        assert_eq!(task_label(5, "5:t2a"), Some((2, "2¹".into())));
        assert_eq!(task_label(17, "17:w3"), None);
        assert_eq!(task_label(-1, "mail"), None);
    }

    /// Sway's own config numbers its workspaces 1 to 10, and anybody may go
    /// on to 19: a number is shown as that number.
    #[test]
    fn a_plain_number_is_shown_as_it_is() {
        for num in 1..=40 {
            let name = num.to_string();
            assert_eq!(task_label(num, &name), None);
            assert_eq!(label_text(num, &name), name);
        }
        assert_eq!(label_text(2, "2:web"), "2:web");
    }

    #[test]
    fn every_label_of_the_table_has_its_name() {
        for (num, label) in GENERIC_LABELS {
            let key = label.chars().last().unwrap();
            assert_eq!(generic_label(*num, &format!("{num}:w{key}")), *label);
        }
    }

    #[test]
    fn generic_labels_come_from_the_table() {
        assert_eq!(generic_label(19, "19:wb"), "󰖟 b");
        assert_eq!(generic_label(38, "38:wy"), "󰗃 y");
        assert_eq!(generic_label(34, "34:wr"), "󰜎 r");
        assert_eq!(generic_label(29, "29:wl"), "l");
        assert_eq!(generic_label(17, "17:w3"), "3");
    }

    #[test]
    fn unknown_workspaces_fall_back_to_the_name() {
        assert_eq!(generic_label(-1, "mail"), "mail");
        assert_eq!(generic_label(42, "42"), "42");
    }

    #[test]
    fn switch_command_targets_number_or_quoted_name() {
        assert_eq!(switch_command(5, "5:t2a"), "workspace number 5");
        assert_eq!(switch_command(-1, "mail"), "workspace \"mail\"");
        assert_eq!(
            switch_command(-1, "we\"ird\\ws"),
            "workspace \"we\\\"ird\\\\ws\""
        );
    }

    #[test]
    fn labels_json_maps_each_name_to_its_bar_label() {
        let json = labels_json(["2:t1b".to_string(), "24:wg".to_string(), "mail".to_string()]);
        assert_eq!(json["2:t1b"], "1\u{00b2}");
        assert_eq!(json["24:wg"], "󰊤 g");
        assert_eq!(json["mail"], "mail");
    }

    #[test]
    fn label_text_is_the_task_mark_or_the_generic_label() {
        assert_eq!(label_text(2, "2:t1b"), "1\u{00b2}");
        assert_eq!(label_text(29, "29:wl"), "l");
        assert_eq!(label_text(-1, "mail"), "mail");
        assert_eq!(label_for_name("2:t1b"), "1\u{00b2}");
        assert_eq!(label_for_name("29:wl"), "l");
        assert_eq!(label_for_name("mail"), "mail");
    }
}
