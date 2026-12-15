use crate::print_settings::PrintSettings;
use lumislice_core::ResinProfile;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CustomResinFile {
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

pub fn load(path: &Path) -> Result<Vec<ResinProfile>, String> {
    let input = match std::fs::read_to_string(path) {
        Ok(input) => input,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let file: CustomResinFile = toml::from_str(&input).map_err(|error| error.to_string())?;
    validate_profiles(&file.resin)?;
    Ok(file.resin)
}

pub fn save(path: &Path, profiles: &[ResinProfile]) -> Result<(), String> {
    validate_profiles(profiles)?;
    let input = toml::to_string_pretty(&CustomResinFile {
        resin: profiles.to_vec(),
    })
    .map_err(|error| error.to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temporary = path.with_extension("toml.tmp");
    std::fs::write(&temporary, input).map_err(|error| error.to_string())?;
    std::fs::rename(temporary, path).map_err(|error| error.to_string())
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

pub fn upsert(profiles: &mut Vec<ResinProfile>, profile: ResinProfile) -> Result<(), String> {
    profile.validate().map_err(|error| error.to_string())?;
    if let Some(existing) = profiles
        .iter_mut()
        .find(|existing| existing.id == profile.id)
    {
        *existing = profile;
    } else {
        profiles.push(profile);
    }
    profiles.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(())
}

fn validate_profiles(profiles: &[ResinProfile]) -> Result<(), String> {
    let mut ids = HashSet::new();
    for profile in profiles {
        profile.validate().map_err(|error| error.to_string())?;
        if !ids.insert(&profile.id) {
            return Err(format!("duplicate custom resin id: {}", profile.id));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::PrinterDatabase;

    #[test]
    fn custom_resin_round_trip_preserves_print_and_material_settings() {
        let printer = PrinterDatabase::built_in()
            .unwrap()
            .get("elegoo-mars-3-pro")
            .unwrap()
            .clone();
        let mut settings = PrintSettings::from_profiles(&printer, None);
        settings.exposure_s = 3.75;
        settings.bottom_exposure_s = 28.0;
        settings.lift_height_mm = 7.5;
        settings.resin_density_g_ml = 1.18;
        settings.resin_bottle_price = 52.0;
        let profile = profile_from_settings("My resin".into(), &settings);
        let path = std::env::temp_dir().join(format!(
            "lumislice-custom-resins-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        save(&path, std::slice::from_ref(&profile)).unwrap();
        let loaded = load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(loaded, vec![profile.clone()]);
        let restored = PrintSettings::from_profiles(&printer, Some(&loaded[0]));
        assert_eq!(restored.exposure_s, 3.75);
        assert_eq!(restored.bottom_exposure_s, 28.0);
        assert_eq!(restored.lift_height_mm, 7.5);
        assert_eq!(restored.resin_density_g_ml, 1.18);
    }

    #[test]
    fn upsert_replaces_by_id_and_rejects_invalid_profiles() {
        let printer = PrinterDatabase::built_in()
            .unwrap()
            .get("elegoo-mars-3-pro")
            .unwrap()
            .clone();
        let settings = PrintSettings::from_profiles(&printer, None);
        let mut profiles = vec![profile_from_settings("Custom".into(), &settings)];
        let mut replacement = profile_from_settings("Custom".into(), &settings);
        replacement.exposure_s = 4.0;
        upsert(&mut profiles, replacement).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].exposure_s, 4.0);
        profiles[0].exposure_s = f32::NAN;
        assert!(save(Path::new("/tmp/lumislice-invalid-resin.toml"), &profiles).is_err());
    }
}
