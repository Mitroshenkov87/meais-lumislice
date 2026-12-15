use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX_RECENT_FILES: usize = 10;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct RecentFile {
    #[serde(default)]
    paths: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub struct RecentFiles {
    paths: Vec<PathBuf>,
}

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["stl", "3mf", "obj", "ply", "lmsproj"]
                .iter()
                .any(|supported| extension.eq_ignore_ascii_case(supported))
        })
}

pub fn config_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return Some(PathBuf::from(appdata).join("Lumislice"));
        }
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|base| base.join("lumislice"))
}

const PREFERENCES_FILE: &str = "preferences.toml";

#[derive(Clone, Copy, Debug)]
pub struct UiPreferences {
    pub auto_orient_on_import: bool,
    pub english: bool,
    pub right_open: bool,
    pub advanced_open: bool,
    pub exact_values_open: bool,
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            auto_orient_on_import: true,
            english: false,
            right_open: true,
            advanced_open: false,
            exact_values_open: false,
        }
    }
}

#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
struct Preferences {
    auto_orient_on_import: Option<bool>,
    english: Option<bool>,
    right_open: Option<bool>,
    advanced_open: Option<bool>,
    exact_values_open: Option<bool>,
}

fn load_preferences(config_dir: &Path) -> Preferences {
    std::fs::read_to_string(config_dir.join(PREFERENCES_FILE))
        .ok()
        .and_then(|text| toml::from_str::<Preferences>(&text).ok())
        .unwrap_or_default()
}

pub fn load_ui_preferences(config_dir: &Path) -> UiPreferences {
    let stored = load_preferences(config_dir);
    let defaults = UiPreferences::default();
    UiPreferences {
        auto_orient_on_import: stored.auto_orient_on_import.unwrap_or(true),
        english: stored.english.unwrap_or(defaults.english),
        right_open: stored.right_open.unwrap_or(defaults.right_open),
        advanced_open: stored.advanced_open.unwrap_or(defaults.advanced_open),
        exact_values_open: stored
            .exact_values_open
            .unwrap_or(defaults.exact_values_open),
    }
}

fn write_preferences(config_dir: &Path, preferences: &Preferences) -> Result<(), String> {
    std::fs::create_dir_all(config_dir).map_err(|error| error.to_string())?;
    let text = toml::to_string(preferences).map_err(|error| error.to_string())?;
    let path = config_dir.join(PREFERENCES_FILE);
    lumislice_mdl::util::atomic_write(&path, text.as_bytes()).map_err(|error| error.to_string())
}

pub fn save_ui_preferences(config_dir: &Path, ui: UiPreferences) -> Result<(), String> {
    write_preferences(
        config_dir,
        &Preferences {
            auto_orient_on_import: Some(ui.auto_orient_on_import),
            english: Some(ui.english),
            right_open: Some(ui.right_open),
            advanced_open: Some(ui.advanced_open),
            exact_values_open: Some(ui.exact_values_open),
        },
    )
}

pub fn save_auto_orient_on_import(config_dir: &Path, enabled: bool) -> Result<(), String> {
    let mut preferences = load_preferences(config_dir);
    preferences.auto_orient_on_import = Some(enabled);
    write_preferences(config_dir, &preferences)
}

impl RecentFiles {
    pub fn load(path: &Path) -> Self {
        let Ok(input) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let file: RecentFile = toml::from_str(&input).unwrap_or_default();
        let mut recent = Self::default();
        for path in file.paths {
            if path.is_file() && is_supported(&path) && !recent.paths.contains(&path) {
                recent.paths.push(path);
            }
        }
        recent.paths.truncate(MAX_RECENT_FILES);
        recent
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let file = RecentFile {
            paths: self.paths.clone(),
        };
        let text = toml::to_string(&file).map_err(|error| error.to_string())?;
        std::fs::write(path, text).map_err(|error| error.to_string())
    }

    pub fn record(&mut self, path: &Path) {
        if !path.is_file() || !is_supported(path) {
            return;
        }
        self.paths.retain(|existing| existing != path);
        self.paths.insert(0, path.to_path_buf());
        self.paths.truncate(MAX_RECENT_FILES);
    }

    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub fn clear(&mut self) {
        self.paths.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_orient_preference_defaults_on_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("lumislice-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(load_ui_preferences(&dir).auto_orient_on_import);
        save_auto_orient_on_import(&dir, false).unwrap();
        assert!(!load_ui_preferences(&dir).auto_orient_on_import);
        save_auto_orient_on_import(&dir, true).unwrap();
        assert!(load_ui_preferences(&dir).auto_orient_on_import);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ui_preferences_round_trip_without_losing_auto_orient() {
        let dir = std::env::temp_dir().join(format!(
            "lumislice-ui-prefs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        save_auto_orient_on_import(&dir, false).unwrap();
        save_ui_preferences(
            &dir,
            UiPreferences {
                auto_orient_on_import: false,
                english: true,
                right_open: false,
                advanced_open: true,
                exact_values_open: true,
            },
        )
        .unwrap();
        let loaded = load_ui_preferences(&dir);
        assert!(!loaded.auto_orient_on_import);
        assert!(loaded.english);
        assert!(!loaded.right_open);
        assert!(loaded.advanced_open);
        assert!(loaded.exact_values_open);
        save_auto_orient_on_import(&dir, true).unwrap();
        let loaded = load_ui_preferences(&dir);
        assert!(loaded.auto_orient_on_import);
        assert!(loaded.english);
        assert!(!loaded.right_open);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recent_files_are_deduplicated_limited_and_persisted() {
        let dir = std::env::temp_dir().join(format!("lumislice-recent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("recent.toml");
        let mut recent = RecentFiles::default();
        let mut files = Vec::new();
        for index in 0..12 {
            let file = dir.join(format!("model{index}.stl"));
            std::fs::write(&file, b"x").unwrap();
            recent.record(&file);
            files.push(file);
        }
        assert_eq!(recent.paths().len(), MAX_RECENT_FILES);
        assert_eq!(recent.paths()[0], files[11]);
        recent.record(&files[5]);
        assert_eq!(recent.paths()[0], files[5]);
        recent.save(&store).unwrap();
        let loaded = RecentFiles::load(&store);
        assert_eq!(loaded.paths(), recent.paths());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn broken_store_and_missing_files_are_skipped() {
        let dir = std::env::temp_dir().join(format!("lumislice-recent-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("recent.toml");
        std::fs::write(&store, "not = [valid").unwrap();
        assert!(RecentFiles::load(&store).paths().is_empty());
        let mut recent = RecentFiles::default();
        recent.record(&dir.join("missing.stl"));
        assert!(recent.paths().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
