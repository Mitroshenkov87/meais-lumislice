use crate::print_settings::PrintSettings;
use lumislice_core::ResinProfile;
use serde::{Deserialize, Serialize};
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
        let profile = Self { id, name, settings };
        profile.validate()?;
        Ok(profile)
    }

    pub fn resin(&self) -> Result<ResinProfile, String> {
        self.validate()?;
        Ok(ResinProfile {
            id: self.name.trim().to_owned(),
            machine_count: 1,
            bottom_retract_speed_mm_min: self.settings.bottom_retract_speed_mm_min,
            bottom_exposure_s: self.settings.bottom_exposure_s,
            bottom_lift_height_mm: self.settings.bottom_lift_height_mm,
            bottom_lift_speed_mm_min: self.settings.bottom_lift_speed_mm_min,
            exposure_s: self.settings.exposure_s,
            retract_speed_mm_min: self.settings.retract_speed_mm_min,
            lift_height_mm: self.settings.lift_height_mm,
            lift_speed_mm_min: self.settings.lift_speed_mm_min,
            resin_cost_per_kg: self.settings.resin_cost_per_kg(),
            resin_density_g_ml: self.settings.resin_density_g_ml,
        })
    }

    fn validate(&self) -> Result<(), String> {
        self.settings.validate()?;
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err("The custom resin name must not be empty".into());
        }
        Ok(())
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CustomResinFile {
    #[serde(default)]
    resin: Vec<CustomResinProfile>,
}

pub fn profiles_path() -> Option<PathBuf> {
    crate::recent::config_dir().map(|dir| dir.join("custom-resins.toml"))
}

pub fn load(path: &Path) -> Result<Vec<CustomResinProfile>, String> {
    let input = match std::fs::read_to_string(path) {
        Ok(input) => input,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let file: CustomResinFile = toml::from_str(&input).map_err(|error| error.to_string())?;
    let mut ids = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    for profile in &file.resin {
        profile.resin()?;
        if !ids.insert(profile.id.clone()) || !names.insert(profile.name.trim().to_lowercase()) {
            return Err("Custom resin profile IDs and names must be unique".into());
        }
    }
    Ok(file.resin)
}

pub fn save(path: &Path, profiles: &[CustomResinProfile]) -> Result<(), String> {
    let mut ids = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    for profile in profiles {
        profile.resin()?;
        if !ids.insert(profile.id.clone()) || !names.insert(profile.name.trim().to_lowercase()) {
            return Err("Custom resin profile IDs and names must be unique".into());
        }
    }
    let input = toml::to_string_pretty(&CustomResinFile {
        resin: profiles.to_vec(),
    })
    .map_err(|error| error.to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    lumislice_mdl::util::atomic_write(path, input.as_bytes()).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::{PrinterDatabase, ResinDatabase};

    fn settings() -> PrintSettings {
        let printers = PrinterDatabase::built_in().unwrap();
        let printer = printers.get("elegoo-mars-3-pro").unwrap();
        let resins = ResinDatabase::built_in().unwrap();
        PrintSettings::from_profiles(printer, resins.matching_printer(printer))
    }

    #[test]
    fn custom_resin_preserves_the_complete_print_settings() {
        let mut settings = settings();
        settings.exposure_s = 4.25;
        settings.bottom_lift_height_mm = 8.0;
        settings.bottom_retract_speed_mm_min = 120.0;
        settings.resin_bottle_price = 42.0;
        settings.resin_bottle_volume_ml = 750.0;
        settings.resin_currency = "EUR".into();
        let profile = CustomResinProfile::new(
            "custom-resin-1".into(),
            "Workshop resin".into(),
            settings.clone(),
        )
        .unwrap();
        let resin = profile.resin().unwrap();
        assert_eq!(resin.id, "Workshop resin");
        assert_eq!(resin.exposure_s, 4.25);
        assert_eq!(resin.bottom_lift_height_mm, 8.0);
        assert_eq!(resin.bottom_retract_speed_mm_min, 120.0);
        assert_eq!(resin.resin_cost_per_kg, settings.resin_cost_per_kg());
        assert_eq!(profile.settings, settings);
    }

    #[test]
    fn custom_resins_are_saved_loaded_and_validated() {
        let dir = std::env::temp_dir().join(format!(
            "lumislice-custom-resins-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("resins.toml");
        let profile =
            CustomResinProfile::new("custom-resin-1".into(), "Workshop resin".into(), settings())
                .unwrap();
        save(&path, std::slice::from_ref(&profile)).unwrap();
        save(&path, std::slice::from_ref(&profile)).unwrap();
        assert_eq!(load(&path).unwrap(), vec![profile.clone()]);
        assert!(save(&path, &[profile.clone(), profile.clone()]).is_err());
        let duplicate = toml::to_string(&CustomResinFile {
            resin: vec![profile.clone(), profile],
        })
        .unwrap();
        std::fs::write(&path, duplicate).unwrap();
        assert!(load(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn empty_names_and_invalid_settings_are_rejected() {
        assert!(CustomResinProfile::new("custom-resin-1".into(), " ".into(), settings(),).is_err());
        let mut invalid = settings();
        invalid.exposure_s = f32::NAN;
        assert!(
            CustomResinProfile::new("custom-resin-1".into(), "Resin".into(), invalid,).is_err()
        );
    }
}
