//! Player settings, kept in `settings.json` in the app's data directory and applied at once.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
#[serde(rename_all = "snake_case")]
pub enum UiSize {
    Small,
    #[default]
    Auto,
    Large,
}

impl UiSize {
    /// How much the whole interface is scaled on top of what fits the window.
    #[must_use]
    pub fn factor(self) -> f32 {
        match self {
            Self::Small => 0.85,
            Self::Auto => 1.0,
            Self::Large => 1.2,
        }
    }
}

#[derive(Resource, Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Settings {
    pub ui_size: UiSize,
    /// The minimap starts unfolded.
    pub minimap_open: bool,
    /// While placing a building, tapping the chosen tile again puts it down.
    pub tap_again_to_place: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ui_size: UiSize::Auto,
            minimap_open: false,
            tap_again_to_place: true,
        }
    }
}

fn path() -> std::path::PathBuf {
    crate::api::data_dir().join("settings.json")
}

impl Settings {
    /// The saved settings, or the defaults (a missing or broken file is not an error).
    #[must_use]
    pub fn load() -> Self {
        std::fs::read_to_string(path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path(), text);
        }
    }
}

pub struct SettingsPlugin;

impl Plugin for SettingsPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Settings::load());
    }
}
