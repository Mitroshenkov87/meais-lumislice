use crate::{Error, Printer, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const RESIN_DEFAULTS: &str = include_str!("../data/materials/resin-defaults.toml");
const RESIN_VALUE_COUNT: usize = 10;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ResinProfile {
    pub id: String,
    pub machine_count: u32,
    pub bottom_retract_speed_mm_min: f32,
    pub bottom_exposure_s: f32,
    pub bottom_lift_height_mm: f32,
    pub bottom_lift_speed_mm_min: f32,
    pub exposure_s: f32,
    pub retract_speed_mm_min: f32,
    pub lift_height_mm: f32,
    pub lift_speed_mm_min: f32,
    pub resin_cost_per_kg: f32,
    pub resin_density_g_ml: f32,
}

impl ResinProfile {
    fn from_raw(raw: RawResinProfile) -> Result<Self> {
        let [bottom_retract_speed_mm_min, bottom_exposure_s, bottom_lift_height_mm, bottom_lift_speed_mm_min, exposure_s, retract_speed_mm_min, lift_height_mm, lift_speed_mm_min, resin_cost_per_kg, resin_density_g_ml] =
            raw.values;
        let profile = Self {
            id: raw.id,
            machine_count: raw.machine_count,
            bottom_retract_speed_mm_min,
            bottom_exposure_s,
            bottom_lift_height_mm,
            bottom_lift_speed_mm_min,
            exposure_s,
            retract_speed_mm_min,
            lift_height_mm,
            lift_speed_mm_min,
            resin_cost_per_kg,
            resin_density_g_ml,
        };
        profile.validate()?;
        Ok(profile)
    }

    pub fn matches_printer(&self, printer: &Printer) -> bool {
        let defaults = &printer.defaults;
        defaults.default_bottom_exposure_s == Some(self.bottom_exposure_s)
            && defaults.default_exposure_s == Some(self.exposure_s)
            && defaults.default_lift_height_mm == Some(self.lift_height_mm)
            && defaults.default_lift_speed_mm_min == Some(self.lift_speed_mm_min)
            && defaults.default_retract_speed_mm_min == Some(self.retract_speed_mm_min)
            && defaults.default_resin_cost_per_kg == Some(self.resin_cost_per_kg)
            && defaults.default_resin_density_g_ml == Some(self.resin_density_g_ml)
    }

    pub fn validate(&self) -> Result<()> {
        if self.id.is_empty() || self.machine_count == 0 {
            return Err(Error::Invalid(
                "resin profile has an empty id or zero machine count".into(),
            ));
        }
        for (name, value, allow_zero) in [
            (
                "bottom retract speed",
                self.bottom_retract_speed_mm_min,
                true,
            ),
            ("bottom exposure", self.bottom_exposure_s, false),
            ("bottom lift height", self.bottom_lift_height_mm, true),
            ("bottom lift speed", self.bottom_lift_speed_mm_min, true),
            ("exposure", self.exposure_s, false),
            ("retract speed", self.retract_speed_mm_min, true),
            ("lift height", self.lift_height_mm, true),
            ("lift speed", self.lift_speed_mm_min, true),
            ("resin cost", self.resin_cost_per_kg, true),
            ("resin density", self.resin_density_g_ml, false),
        ] {
            if !value.is_finite() || value < 0.0 || (!allow_zero && value == 0.0) {
                return Err(Error::Invalid(format!(
                    "resin profile {} has invalid {name}",
                    self.id
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct ResinDatabase {
    profiles: Vec<ResinProfile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResinFile {
    resin_profile: Vec<RawResinProfile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawResinProfile {
    id: String,
    machine_count: u32,
    values: [f32; RESIN_VALUE_COUNT],
}

impl ResinDatabase {
    pub fn built_in() -> Result<Self> {
        Self::from_toml(RESIN_DEFAULTS)
    }

    pub fn from_toml(input: &str) -> Result<Self> {
        let file: ResinFile = toml::from_str(input)
            .map_err(|error| Error::Invalid(format!("failed to parse resin data: {error}")))?;
        let profiles = file
            .resin_profile
            .into_iter()
            .map(ResinProfile::from_raw)
            .collect::<Result<Vec<_>>>()?;
        let mut ids = HashSet::new();
        for profile in &profiles {
            if !ids.insert(profile.id.clone()) {
                return Err(Error::Invalid(format!(
                    "duplicate resin profile id: {}",
                    profile.id
                )));
            }
        }
        Ok(Self { profiles })
    }

    pub fn profiles(&self) -> &[ResinProfile] {
        &self.profiles
    }

    pub fn get(&self, id: &str) -> Option<&ResinProfile> {
        self.profiles.iter().find(|profile| profile.id == id)
    }

    pub fn matching_printer(&self, printer: &Printer) -> Option<&ResinProfile> {
        self.profiles
            .iter()
            .find(|profile| profile.matches_printer(printer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PrinterDatabase;

    #[test]
    fn built_in_resin_profiles_match_printer_defaults() {
        let printers = PrinterDatabase::built_in().unwrap();
        let resins = ResinDatabase::built_in().unwrap();
        assert!(!resins.profiles().is_empty());
        let printer = printers.get("elegoo-mars-3-pro").unwrap();
        let resin = resins.matching_printer(printer).unwrap();
        assert_eq!(resin.exposure_s, 2.5);
        assert_eq!(resin.bottom_exposure_s, 30.0);
        assert_eq!(resin.lift_height_mm, 5.0);
        assert_eq!(resin.lift_speed_mm_min, 80.0);
        assert_eq!(resin.retract_speed_mm_min, 210.0);
        assert_eq!(resins.get(&resin.id), Some(resin));
    }

    #[test]
    fn invalid_resin_data_is_rejected() {
        let wrong_length = r#"
            [[resin_profile]]
            id = "resin-test"
            machine_count = 1
            values = [60, 30]
        "#;
        assert!(ResinDatabase::from_toml(wrong_length).is_err());

        let duplicate = r#"
            [[resin_profile]]
            id = "resin-test"
            machine_count = 1
            values = [60, 30, 5, 60, 2.5, 150, 5, 60, 30, 1.1]
            [[resin_profile]]
            id = "resin-test"
            machine_count = 1
            values = [60, 30, 5, 60, 2.5, 150, 5, 60, 30, 1.1]
        "#;
        assert!(ResinDatabase::from_toml(duplicate).is_err());
    }
}
