//! The names a person gives devices.

use serde::{Deserialize, Serialize};

/// Names the user gave devices, by a key that follows the device rather
/// than the port it is on (`posture_devices::DeviceKey`): `net:<mac>`,
/// `audio:<node.name>`, `display:<make|model|serial>`, `input:<sway
/// identifier>`. No system layer: the names are this person's. A name here
/// overrides the automatic one; removing it restores that. Bluetooth names
/// are not here: they are BlueZ's own `Alias`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Devices {
    #[serde(default)]
    pub names: std::collections::BTreeMap<String, String>,
}

impl Devices {
    /// Trim the names and drop the empty ones, which mean "automatic", and
    /// keys without a `kind:` prefix, which nothing looks up.
    pub(super) fn sanitized(self) -> Devices {
        Devices {
            names: self
                .names
                .into_iter()
                .map(|(key, name)| (key.trim().to_string(), name.trim().to_string()))
                .filter(|(key, name)| {
                    key.split_once(':')
                        .is_some_and(|(k, v)| !k.is_empty() && !v.is_empty())
                        && !name.is_empty()
                })
                .collect(),
        }
    }
}
