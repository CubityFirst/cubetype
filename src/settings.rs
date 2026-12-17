//! CubeType's settings, in `%APPDATA%\CubeType\settings.toml`, changed from
//! the settings window (`settings_ui`). The tray reads the file again
//! whenever it changes, so it can be edited by hand too.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const DEFAULT_HOTKEY: &str = "Alt + Shift + V";

const HEADER: &str = "\
# CubeType's settings, saved by its settings window. Edits here take effect
# when you save the file.
#
# hotkey:    types the clipboard where you're typing, e.g. \"Ctrl + Alt + V\"
# speed:     \"slow\", \"normal\" or \"fast\"; slow suits remote desktops
#            and virtual machines that drop keys
# countdown: seconds a tray click waits for you to click where the text
#            goes, 1 to 10

";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub hotkey: String,
    pub speed: Speed,
    pub countdown: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: DEFAULT_HOTKEY.into(),
            speed: Speed::default(),
            countdown: 3,
        }
    }
}

/// How long to wait after each character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Speed {
    Slow,
    #[default]
    Normal,
    Fast,
}

impl Speed {
    /// Slowest first, as the settings window shows them.
    pub const ALL: [Speed; 3] = [Speed::Slow, Speed::Normal, Speed::Fast];

    pub fn label(self) -> &'static str {
        match self {
            Speed::Fast => "Fast",
            Speed::Normal => "Normal",
            Speed::Slow => "Slow",
        }
    }

    pub fn delay(self) -> std::time::Duration {
        std::time::Duration::from_millis(match self {
            Speed::Fast => 2,
            Speed::Normal => 12,
            Speed::Slow => 35,
        })
    }
}

impl Settings {
    pub fn path() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join("CubeType").join("settings.toml"))
    }

    /// The saved settings, or the defaults if there aren't any yet. An error
    /// says why the file couldn't be read, with the defaults in its place.
    pub fn load() -> (Self, Option<String>) {
        let Some(path) = Self::path() else {
            return (Self::default(), None);
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => return (Self::default(), Some(e.to_string())),
        };
        match toml::from_str::<Self>(&text) {
            Ok(mut settings) => {
                settings.countdown = settings.countdown.clamp(1, 10);
                (settings, None)
            }
            Err(e) => (Self::default(), Some(e.message().to_string())),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or("no APPDATA folder")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let body = toml::to_string(self).map_err(|e| e.to_string())?;
        std::fs::write(&path, format!("{HEADER}{body}")).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_toml() {
        let settings = Settings {
            hotkey: "Ctrl + Alt + V".into(),
            speed: Speed::Slow,
            countdown: 5,
        };
        let text = format!("{HEADER}{}", toml::to_string(&settings).unwrap());
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), settings);
    }

    #[test]
    fn fills_in_what_is_missing() {
        let settings: Settings = toml::from_str("countdown = 5").unwrap();
        assert_eq!(settings.countdown, 5);
        assert_eq!(settings.speed, Speed::Normal);
        assert_eq!(settings.hotkey, DEFAULT_HOTKEY);
    }
}
