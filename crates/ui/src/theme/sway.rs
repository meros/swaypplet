//! sway's window borders, from the tokens.
//!
//! The borders are the compositor's, so they are sent over IPC rather than
//! styled: `client.*` commands built from the same scales as the stylesheet,
//! so they follow the mode, the accent, the neutral and the tint. nixos
//! `users/modules/sway.nix` sets the dark gruvbox ones in the config, which
//! is what a session shows before the panel is up.

use swaypplet_base_core::sway::ipc::OrderedQueue;
use swaypplet_tokens as tokens;
use swaypplet_tokens::{Inputs, Rgb};

/// The four `client.*` lines, mapped by meaning:
///
/// - **focused**: `--accent-bg`, with `--on-accent` as its title text: the
///   window that is "on". The line round the window and the split indicator
///   are the accent's text step (`--accent-11`): 2 px next to a wallpaper
///   need the contrast that text needs, and step 9 is a fill. One colour for
///   both, or sway draws one side of the border in another shade.
/// - **focused_inactive**: the raised surface (`--neutral-4`) with the
///   secondary text step (`--neutral-11`) as border and text: focused on
///   another output, present but quiet.
/// - **unfocused**: the raised surface, secondary text, and the ground
///   (`--neutral-3`) as the split indicator.
/// - **urgent**: `--danger-bg` with `--on-status`.
///
/// Order is sway's: border, background, text, indicator, child_border.
pub fn client_colors(inputs: Inputs) -> Vec<String> {
    let s = tokens::scales(inputs);
    let st = tokens::status(inputs);
    let (ground, raised, muted) = (s.neutral[2], s.neutral[3], s.neutral[10]);
    let line = |class: &str, c: [Rgb; 5]| {
        let [a, b, c, d, e] = c.map(Rgb::css);
        format!("client.{class} {a} {b} {c} {d} {e}")
    };
    let (accent, on, ring) = (s.accent_bg, s.on_accent, s.accent[10]);
    let (urgent, on_urgent) = (st.danger_bg, tokens::ON_STATUS);
    vec![
        line("focused", [accent, accent, on, ring, ring]),
        line("focused_inactive", [muted, raised, muted, muted, muted]),
        line("unfocused", [raised, raised, muted, ground, raised]),
        line("urgent", [urgent, urgent, on_urgent, urgent, urgent]),
    ]
}

thread_local! {
    /// In order: of two switches close together, the last one has to win.
    static BORDERS: OrderedQueue = OrderedQueue::new("borders");
}

/// Put the tokens on sway's borders.
pub fn apply_borders(inputs: Inputs) {
    BORDERS.with(|q| q.run_commands(client_colors(inputs)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_border_commands_are_sways_five_fields() {
        let commands = client_colors(Inputs::default());
        assert_eq!(commands.len(), 4);
        for command in &commands {
            let words: Vec<&str> = command.split_whitespace().collect();
            assert_eq!(words.len(), 6, "{command}");
            assert!(words[0].starts_with("client."));
            for hex in &words[1..] {
                assert!(hex.len() == 7 && hex.starts_with('#'), "{command}");
            }
        }
        // Untinted dark gruvbox aqua: focused is gruvbox's aqua, which is
        // what sway.nix sets by hand.
        assert!(commands[0].starts_with("client.focused #689d6a #689d6a"));
    }

    /// The line round the focused window is a step that stands out from the
    /// ground it lies on, brighter than the fill in dark mode and darker in
    /// light mode, and the indicator is the same.
    #[test]
    fn the_focused_ring_is_the_accents_text_step() {
        for mode in [tokens::Mode::Dark, tokens::Mode::Light] {
            let inputs = Inputs {
                mode,
                ..Inputs::default()
            };
            let s = tokens::scales(inputs);
            let focused = client_colors(inputs).remove(0);
            let words: Vec<&str> = focused.split_whitespace().collect();
            assert_eq!(words[4], s.accent[10].css());
            assert_eq!(words[5], words[4]);
            let l = |c: Rgb| tokens::Oklch::from(c).0;
            assert_eq!(
                l(s.accent[10]) > l(s.accent_bg),
                mode == tokens::Mode::Dark,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn the_borders_follow_the_tint() {
        let tinted = client_colors(Inputs {
            tint: tokens::Tint::Accents(tokens::Palette::single(265)),
            ..Inputs::default()
        });
        assert_ne!(tinted[0], client_colors(Inputs::default())[0]);
    }
}
