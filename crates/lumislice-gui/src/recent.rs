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
            ["stl", "3mf", "obj", "glb", "lmsproj"]
                .iter()
                .any(|supported| extension.eq_ignore_ascii_case(supported))
        })
        || lumislice_fileformats::inspect::is_supported_path(path)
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

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub auto_orient_on_import: bool,
    pub language: crate::i18n::Language,
    pub workspace_tab: crate::tools::WorkspaceTab,
    pub orientation: crate::orient::OrientationSettings,
    pub panels: crate::layout::EditorPanels,
    pub printer_id: Option<String>,
    pub output_format: Option<String>,
    pub resin_id: Option<String>,
    pub print_settings: Option<crate::print_settings::PrintSettings>,
    pub wall_thickness: f32,
    pub drain: bool,
    pub drain_diameter: f32,
    pub support_level: String,
    pub support_parameters: lumislice_supports::SupportProfile,
    pub overhangs_enabled: bool,
    pub overhang_angle_degrees: f32,
    pub slice_active_only: bool,
    pub viewport: crate::viewport::ViewSettings,
    pub shortcuts: crate::shortcuts::ShortcutBindings,
    pub support_presets: crate::support_presets::SupportPresetStore,
    pub agent_ipc_enabled: bool,
    pub agent_read_only: bool,
    pub agent_endpoint: Option<PathBuf>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            auto_orient_on_import: true,
            language: crate::i18n::Language::default(),
            workspace_tab: crate::tools::WorkspaceTab::default(),
            orientation: crate::orient::OrientationSettings::default(),
            panels: crate::layout::EditorPanels::default(),
            printer_id: None,
            output_format: None,
            resin_id: None,
            print_settings: None,
            wall_thickness: 2.0,
            drain: true,
            drain_diameter: 5.0,
            support_level: "medium".into(),
            support_parameters: lumislice_supports::SupportProfile::default(),
            overhangs_enabled: true,
            overhang_angle_degrees: 45.0,
            slice_active_only: false,
            viewport: crate::viewport::ViewSettings::default(),
            shortcuts: crate::shortcuts::ShortcutBindings::default(),
            support_presets: crate::support_presets::SupportPresetStore::default(),
            agent_ipc_enabled: false,
            agent_read_only: false,
            agent_endpoint: None,
        }
    }
}

#[derive(Default, serde::Deserialize)]
struct LegacyUiPreferences {
    auto_orient_on_import: Option<bool>,
    english: Option<bool>,
    right_open: Option<bool>,
    models_open: Option<bool>,
    advanced_open: Option<bool>,
    exact_values_open: Option<bool>,
}

pub fn load_preferences(config_dir: &Path) -> Preferences {
    let mut preferences = std::fs::read_to_string(config_dir.join(PREFERENCES_FILE))
        .ok()
        .map(|text| {
            toml::from_str::<Preferences>(&text).unwrap_or_else(|_| {
                let legacy = toml::from_str::<LegacyUiPreferences>(&text).unwrap_or_default();
                Preferences {
                    auto_orient_on_import: legacy.auto_orient_on_import.unwrap_or(true),
                    language: if legacy.english.unwrap_or(false) {
                        crate::i18n::Language::English
                    } else {
                        crate::i18n::Language::Russian
                    },
                    panels: crate::layout::EditorPanels {
                        right_open: legacy.right_open.unwrap_or(true),
                        models_open: legacy.models_open.unwrap_or(true),
                        advanced_open: legacy.advanced_open.unwrap_or(false),
                        exact_values_open: legacy.exact_values_open.unwrap_or(false),
                        sections: Default::default(),
                    },
                    ..Preferences::default()
                }
            })
        })
        .unwrap_or_default();
    if preferences
        .print_settings
        .as_ref()
        .is_some_and(|settings| settings.validate().is_err())
    {
        preferences.print_settings = None;
    }
    if preferences.support_parameters.validate().is_err() {
        preferences.support_parameters = lumislice_supports::SupportProfile::default();
    }
    preferences.viewport = preferences.viewport.sanitized();
    preferences.shortcuts = preferences.shortcuts.sanitized();
    preferences.support_presets = preferences.support_presets.sanitized();
    preferences
}

pub fn save_preferences(config_dir: &Path, preferences: &Preferences) -> Result<(), String> {
    std::fs::create_dir_all(config_dir).map_err(|error| error.to_string())?;
    let text = toml::to_string_pretty(preferences).map_err(|error| error.to_string())?;
    let path = config_dir.join(PREFERENCES_FILE);
    lumislice_mdl::util::atomic_write(&path, text.as_bytes()).map_err(|error| error.to_string())
}

pub fn load_auto_orient_on_import(config_dir: &Path) -> bool {
    load_preferences(config_dir).auto_orient_on_import
}

pub fn save_auto_orient_on_import(config_dir: &Path, enabled: bool) -> Result<(), String> {
    let mut preferences = load_preferences(config_dir);
    preferences.auto_orient_on_import = enabled;
    save_preferences(config_dir, &preferences)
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
        assert!(load_auto_orient_on_import(&dir));
        save_auto_orient_on_import(&dir, false).unwrap();
        assert!(!load_auto_orient_on_import(&dir));
        save_auto_orient_on_import(&dir, true).unwrap();
        assert!(load_auto_orient_on_import(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_ui_preferences_are_migrated() {
        let dir = std::env::temp_dir().join(format!(
            "lumislice-legacy-prefs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(PREFERENCES_FILE),
            "auto_orient_on_import = false\nenglish = true\nright_open = false\nmodels_open = false\nadvanced_open = true\nexact_values_open = true\n",
        )
        .unwrap();
        let loaded = load_preferences(&dir);
        assert!(!loaded.auto_orient_on_import);
        assert_eq!(loaded.language, crate::i18n::Language::English);
        assert!(!loaded.panels.right_open);
        assert!(!loaded.panels.models_open);
        assert!(loaded.panels.advanced_open);
        assert!(loaded.panels.exact_values_open);
        save_preferences(&dir, &loaded).unwrap();
        assert_eq!(load_preferences(&dir), loaded);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn language_panels_and_print_preferences_round_trip_without_losing_auto_orient() {
        let dir = std::env::temp_dir().join(format!(
            "lumislice-full-prefs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let printer = lumislice_core::PrinterDatabase::built_in()
            .unwrap()
            .get("elegoo-mars")
            .unwrap()
            .clone();
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.exposure_s = 4.25;
        settings
            .variable_layers
            .push(crate::print_settings::VariableLayerHeight {
                from_layer: 5,
                layer_height_mm: 0.1,
            });
        let preferences = Preferences {
            auto_orient_on_import: false,
            language: crate::i18n::Language::English,
            workspace_tab: crate::tools::WorkspaceTab::Preview,
            orientation: crate::orient::OrientationSettings {
                objective: crate::orient::OrientationObjective::MinimumHeight,
                ..crate::orient::OrientationSettings::default()
            },
            panels: crate::layout::EditorPanels {
                right_open: false,
                models_open: false,
                advanced_open: true,
                exact_values_open: true,
                sections: [
                    ("prepare-print-settings-section".to_owned(), true),
                    ("supports-section".to_owned(), false),
                ]
                .into_iter()
                .collect(),
            },
            printer_id: Some(printer.id.clone()),
            output_format: Some("cbddlp".into()),
            resin_id: Some("Custom resin".into()),
            print_settings: Some(settings),
            wall_thickness: 2.4,
            drain: false,
            drain_diameter: 4.5,
            support_level: "light".into(),
            support_parameters: lumislice_supports::SupportProfile::load(
                lumislice_supports::SupportLevel::Light,
            )
            .unwrap(),
            overhangs_enabled: false,
            overhang_angle_degrees: 55.0,
            slice_active_only: true,
            viewport: crate::viewport::ViewSettings {
                background_color: [1, 2, 3],
                platform_color: [4, 5, 6],
                grid_color: [7, 8, 9],
                model_color: [10, 11, 12],
                show_grid: false,
                grid_spacing_mm: 17.5,
                light_direction: [0.2, -0.4, 0.8],
                light_intensity: 1.35,
            },
            shortcuts: crate::shortcuts::ShortcutBindings::default(),
            support_presets: crate::support_presets::SupportPresetStore::default(),
            agent_ipc_enabled: false,
            agent_read_only: false,
            agent_endpoint: None,
        };
        save_preferences(&dir, &preferences).unwrap();
        assert_eq!(load_preferences(&dir), preferences);
        save_auto_orient_on_import(&dir, true).unwrap();
        let restored = load_preferences(&dir);
        assert!(restored.auto_orient_on_import);
        assert_eq!(restored.language, crate::i18n::Language::English);
        assert!(restored.panels.advanced_open);
        assert_eq!(
            restored
                .panels
                .sections
                .get("prepare-print-settings-section"),
            Some(&true)
        );
        assert_eq!(
            restored.panels.sections.get("supports-section"),
            Some(&false)
        );
        assert_eq!(restored.print_settings.unwrap().exposure_s, 4.25);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn viewport_preferences_round_trip_reset_and_sanitize() {
        let dir = tempfile::tempdir().unwrap();
        let defaults = crate::viewport::ViewSettings::default();
        assert_eq!(load_preferences(dir.path()).viewport, defaults);
        let mut preferences = Preferences {
            viewport: crate::viewport::ViewSettings {
                background_color: [9, 8, 7],
                platform_color: [6, 5, 4],
                grid_color: [3, 2, 1],
                model_color: [20, 40, 60],
                show_grid: false,
                grid_spacing_mm: 12.5,
                light_direction: [0.0, 3.0, 4.0],
                light_intensity: 1.4,
            },
            ..Preferences::default()
        };
        save_preferences(dir.path(), &preferences).unwrap();
        assert_eq!(load_preferences(dir.path()).viewport, preferences.viewport);

        preferences.viewport.grid_spacing_mm = f32::NAN;
        preferences.viewport.light_direction = [0.0; 3];
        preferences.viewport.light_intensity = 100.0;
        save_preferences(dir.path(), &preferences).unwrap();
        let restored = load_preferences(dir.path()).viewport;
        assert_eq!(restored.grid_spacing_mm, 10.0);
        assert_eq!(restored.light_direction, defaults.light_direction);
        assert_eq!(restored.light_intensity, 2.0);

        preferences.viewport = defaults.clone();
        save_preferences(dir.path(), &preferences).unwrap();
        assert_eq!(load_preferences(dir.path()).viewport, defaults);
    }

    #[test]
    fn custom_shortcuts_round_trip_in_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let mut preferences = Preferences::default();
        preferences
            .shortcuts
            .rebind(
                crate::tools::Command::Move,
                crate::shortcuts::KeyBinding::from_input(
                    eframe::egui::Key::M,
                    eframe::egui::Modifiers::CTRL,
                )
                .unwrap(),
            )
            .unwrap();
        preferences.agent_ipc_enabled = true;
        preferences.agent_read_only = true;
        preferences.agent_endpoint = Some(dir.path().join("agent.sock"));
        save_preferences(dir.path(), &preferences).unwrap();
        let restored = load_preferences(dir.path());
        assert_eq!(
            restored.shortcuts.shortcut(crate::tools::Command::Move),
            "Ctrl+M"
        );
        assert!(restored.agent_ipc_enabled);
        assert!(restored.agent_read_only);
        assert_eq!(restored.agent_endpoint, preferences.agent_endpoint);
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
    fn recent_extensions_cover_model_project_and_sliced_file_opening() {
        for path in ["model.glb", "project.lmsproj", "job.ctb", "job.pm4u"] {
            assert!(is_supported(Path::new(path)), "{path}");
        }
        assert!(!is_supported(Path::new("notes.txt")));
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
