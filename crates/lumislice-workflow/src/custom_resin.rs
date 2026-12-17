use crate::print_settings::PrintSettings;
use lumislice_core::{PrinterDatabase, ResinProfile};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CustomResinProfile {
    pub id: String,
    pub name: String,
    pub settings: PrintSettings,
}

impl CustomResinProfile {
    pub fn new(id: String, name: String, settings: PrintSettings) -> Result<Self, String> {
        settings.validate()?;
        if id.trim().is_empty() || name.trim().is_empty() {
            return Err("The custom resin name must not be empty".into());
        }
        Ok(Self { id, name, settings })
    }

    pub fn resin(&self) -> Result<ResinProfile, String> {
        let resin = profile_from_settings(self.name.trim().to_owned(), &self.settings);
        resin.validate().map_err(|error| error.to_string())?;
        Ok(resin)
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CustomResinFile {
    #[serde(default)]
    resin: Vec<CustomResinProfile>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LegacyCustomResinFile {
    #[serde(default)]
    resin: Vec<ResinProfile>,
}

pub fn profiles_path() -> Option<PathBuf> {
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return Some(
                PathBuf::from(appdata)
                    .join("Lumislice")
                    .join("custom-resins.toml"),
            );
        }
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|base| base.join("lumislice").join("custom-resins.toml"))
}

pub fn load(path: &Path) -> Result<Vec<CustomResinProfile>, String> {
    let input = match std::fs::read_to_string(path) {
        Ok(input) => input,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    if let Ok(file) = toml::from_str::<CustomResinFile>(&input) {
        validate_profiles(&file.resin)?;
        return Ok(file.resin);
    }
    let legacy: LegacyCustomResinFile =
        toml::from_str(&input).map_err(|error| error.to_string())?;
    let printers = PrinterDatabase::built_in().map_err(|error| error.to_string())?;
    let printer = printers
        .printers()
        .first()
        .ok_or_else(|| "The built-in printer database is empty".to_owned())?;
    let mut profiles = Vec::with_capacity(legacy.resin.len());
    for (index, resin) in legacy.resin.into_iter().enumerate() {
        resin.validate().map_err(|error| error.to_string())?;
        profiles.push(CustomResinProfile {
            id: format!("custom-resin-{}", index + 1),
            name: resin.id.clone(),
            settings: PrintSettings::from_profiles(printer, Some(&resin)),
        });
    }
    validate_profiles(&profiles)?;
    Ok(profiles)
}

pub fn save(path: &Path, profiles: &[CustomResinProfile]) -> Result<(), String> {
    validate_profiles(profiles)?;
    let input = toml::to_string_pretty(&CustomResinFile {
        resin: profiles.to_vec(),
    })
    .map_err(|error| error.to_string())?;
    lumislice_mdl::util::atomic_write(path, input.as_bytes()).map_err(|error| error.to_string())
}

pub fn profile_from_settings(id: String, settings: &PrintSettings) -> ResinProfile {
    ResinProfile {
        id,
        machine_count: 1,
        bottom_retract_speed_mm_min: settings.bottom_retract_speed_mm_min,
        bottom_exposure_s: settings.bottom_exposure_s,
        bottom_lift_height_mm: settings.bottom_lift_height_mm,
        bottom_lift_speed_mm_min: settings.bottom_lift_speed_mm_min,
        exposure_s: settings.exposure_s,
        retract_speed_mm_min: settings.retract_speed_mm_min,
        lift_height_mm: settings.lift_height_mm,
        lift_speed_mm_min: settings.lift_speed_mm_min,
        resin_cost_per_kg: settings.resin_cost_per_kg(),
        resin_density_g_ml: settings.resin_density_g_ml,
    }
}

pub fn upsert(
    profiles: &mut Vec<CustomResinProfile>,
    profile: CustomResinProfile,
) -> Result<(), String> {
    profile.resin()?;
    if let Some(existing) = profiles
        .iter_mut()
        .find(|existing| existing.name == profile.name)
    {
        *existing = profile;
    } else {
        profiles.push(profile);
    }
    profiles.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(())
}

fn validate_profiles(profiles: &[CustomResinProfile]) -> Result<(), String> {
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    for profile in profiles {
        profile.resin()?;
        if !ids.insert(&profile.id) || !names.insert(profile.name.trim().to_lowercase()) {
            return Err("Custom resin profile IDs and names must be unique".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> PrintSettings {
        let printers = PrinterDatabase::built_in().unwrap();
        let printer = printers.get("elegoo-mars-3-pro").unwrap();
        PrintSettings::from_profiles(printer, None)
    }

    #[test]
    fn custom_resin_round_trip_preserves_complete_print_settings() {
        let mut settings = settings();
        settings.exposure_s = 3.75;
        settings.bottom_exposure_s = 28.0;
        settings.lift_height_mm = 7.5;
        settings.resin_density_g_ml = 1.18;
        settings.resin_bottle_price = 52.0;
        settings.resin_bottle_volume_ml = 750.0;
        settings.resin_currency = "EUR".into();
        settings.light_pwm = 180;
        let profile =
            CustomResinProfile::new("custom-resin-1".into(), "My resin".into(), settings.clone())
                .unwrap();
        let path = std::env::temp_dir().join(format!(
            "lumislice-custom-resins-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        save(&path, std::slice::from_ref(&profile)).unwrap();
        save(&path, std::slice::from_ref(&profile)).unwrap();
        let loaded = load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(loaded, vec![profile]);
        assert_eq!(loaded[0].settings, settings);
    }

    #[test]
    fn legacy_resin_only_profiles_are_loaded() {
        let resin = profile_from_settings("Legacy resin".into(), &settings());
        let path = std::env::temp_dir().join(format!(
            "lumislice-legacy-resin-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let text = toml::to_string(&LegacyCustomResinFile {
            resin: vec![resin.clone()],
        })
        .unwrap();
        std::fs::write(&path, text).unwrap();
        let loaded = load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, resin.id);
        assert_eq!(loaded[0].resin().unwrap(), resin);
    }

    #[test]
    fn upsert_replaces_by_name_and_rejects_invalid_profiles() {
        let mut profiles =
            vec![
                CustomResinProfile::new("custom-resin-1".into(), "Custom".into(), settings())
                    .unwrap(),
            ];
        let mut changed = settings();
        changed.exposure_s = 4.0;
        let replacement =
            CustomResinProfile::new("custom-resin-1".into(), "Custom".into(), changed).unwrap();
        upsert(&mut profiles, replacement).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].settings.exposure_s, 4.0);
        profiles[0].settings.exposure_s = f32::NAN;
        let path = std::env::temp_dir().join("lumislice-invalid-resin.toml");
        assert!(save(&path, &profiles).is_err());
    }
}
