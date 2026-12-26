//! What the compositor can do beyond sway, as it says itself.
//!
//! Poise answers `get_version` with `poise_features`, a list of names (its
//! docs/PANELS.md). A name is a promise that never changes its meaning, and
//! a name that is missing from a list is a no. Sway, SwayFX and an older
//! Poise send no list, which says nothing: what Posture did for them before
//! stays right. Versions are never compared.

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::Duration;

/// How long a start may wait for the answer. A compositor answers in less
/// than a millisecond; one that is stuck must not keep the shell away.
const PATIENCE: Duration = Duration::from_millis(500);

/// The answer to one `get_version`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Features(Option<BTreeSet<String>>);

impl Features {
    /// The list promises `name`.
    pub fn has(&self, name: &str) -> bool {
        self.0.as_ref().is_some_and(|names| names.contains(name))
    }

    /// There is a list and `name` is not in it. Without a list nobody knows.
    pub fn denies(&self, name: &str) -> bool {
        self.0.as_ref().is_some_and(|names| !names.contains(name))
    }

    fn from_version(version: &serde_json::Value) -> Features {
        Features(
            version
                .get("poise_features")
                .and_then(serde_json::Value::as_array)
                .map(|names| {
                    let names = names.iter().filter_map(serde_json::Value::as_str);
                    names.map(str::to_string).collect()
                }),
        )
    }
}

/// The last answer in this process. A compositor can be replaced by another
/// build while its clients stay, so whoever hears of a reload asks again.
static KNOWN: Mutex<Option<Features>> = Mutex::new(None);

/// The last answer, or `None` when nobody has asked or nothing answered.
pub fn known() -> Option<Features> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Ask, and wait for the answer. No answer leaves the last one standing.
pub fn ask_now() -> Option<Features> {
    match super::ipc::version_json(PATIENCE) {
        Ok(version) => {
            let features = Features::from_version(&version);
            *KNOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(features);
        }
        Err(e) => log::info!("{e}"),
    }
    known()
}

/// The last answer, or [`ask_now`]'s: for a worker thread.
pub fn known_or_ask() -> Option<Features> {
    known().or_else(ask_now)
}

/// Ask on a worker thread; `then` runs on the GTK thread.
pub fn ask(then: impl FnOnce(Option<Features>) + 'static) {
    crate::spawn::spawn_work(ask_now, then);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_promises_and_denies_and_no_list_does_neither() {
        let poise = Features::from_version(&serde_json::json!({
            "human_readable": "poise 0.9.0",
            "poise_features": ["layer_effects", "liquid_glass", "a name of tomorrow"],
        }));
        assert!(poise.has("liquid_glass") && !poise.denies("liquid_glass"));
        assert!(!poise.has("handoff") && poise.denies("handoff"));

        let sway = Features::from_version(&serde_json::json!({"human_readable": "1.12"}));
        assert!(!sway.has("liquid_glass") && !sway.denies("liquid_glass"));
    }
}
