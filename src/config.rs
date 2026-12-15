//! User configuration, stored at `~/.config/ssct/config.toml`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Make the headset the default output when it powers on.
    pub autoswitch: bool,
    /// Go back to the previous default output when it powers off.
    pub restore_output: bool,
    /// Balance chat apps against everything else with the ChatMix dial.
    pub chatmix: bool,
    /// Flip the direction of the ChatMix dial.
    pub chatmix_invert: bool,
    /// Case-insensitive substrings matched against application name / binary.
    pub chat_apps: Vec<String>,
    /// Substring that identifies the headset's PipeWire/Pulse sink.
    pub sink_match: String,
    /// Sidetone level 0..=128. `None` leaves the headset's own setting alone.
    pub sidetone: Option<u8>,
    /// Minutes of inactivity before the headset powers off (0 = never).
    pub inactive_minutes: Option<u32>,
    /// Active EQ preset index. `None` leaves the headset's own setting alone.
    pub eq_preset: Option<u8>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            autoswitch: true,
            restore_output: true,
            chatmix: true,
            chatmix_invert: false,
            chat_apps: ["discord", "vesktop", "webcord", "teamspeak", "mumble", "zoom", "teams", "telegram", "signal", "skype", "slack", "element"]
                .map(String::from)
                .to_vec(),
            sink_match: "SteelSeries".into(),
            sidetone: None,
            inactive_minutes: None,
            eq_preset: None,
        }
    }
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("ssct").join("config.toml"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::path() else { return Self::default() };
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                tracing::warn!("ignoring invalid {}: {e}", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match toml::to_string_pretty(self) {
            Ok(text) => {
                if let Err(e) = std::fs::write(&path, text) {
                    tracing::warn!("could not save {}: {e}", path.display());
                }
            }
            Err(e) => tracing::warn!("could not serialize config: {e}"),
        }
    }
}

/// The output that was the default before ssct switched to the headset, kept in
/// `~/.local/state/ssct/previous-sink` so it survives a restart or reboot.
pub mod previous_sink {
    use std::path::PathBuf;

    fn path() -> Option<PathBuf> {
        dirs::state_dir().or_else(dirs::cache_dir).map(|d| d.join("ssct").join("previous-sink"))
    }

    pub fn load() -> Option<String> {
        let text = std::fs::read_to_string(path()?).ok()?;
        Some(text.trim().to_string()).filter(|s| !s.is_empty())
    }

    pub fn store(sink: Option<&str>) {
        let Some(path) = path() else { return };
        let result = match sink {
            Some(name) => path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, name)),
            None => match std::fs::remove_file(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                r => r,
            },
        };
        if let Err(e) = result {
            tracing::warn!("could not update {}: {e}", path.display());
        }
    }
}
