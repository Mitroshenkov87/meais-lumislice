use lumislice_supports::SupportProfile;
use serde::{Deserialize, Serialize};

pub const SUPPORT_PRESET_FORMAT_VERSION: u32 = 1;
const MAX_USER_PRESETS: usize = 256;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UserSupportPreset {
    pub name: String,
    pub profile: SupportProfile,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct SupportPresetStore {
    presets: Vec<UserSupportPreset>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SupportPresetDocument {
    format_version: u32,
    presets: Vec<UserSupportPreset>,
}

impl SupportPresetStore {
    pub fn sanitized(mut self) -> Self {
        let mut clean = Vec::new();
        for preset in self.presets.drain(..) {
            let duplicate = lumislice_supports::named_presets()
                .iter()
                .any(|built_in| built_in.name.eq_ignore_ascii_case(&preset.name))
                || clean.iter().any(|existing: &UserSupportPreset| {
                    existing.name.eq_ignore_ascii_case(&preset.name)
                });
            if validate_name(&preset.name).is_ok()
                && preset.profile.validate().is_ok()
                && !duplicate
            {
                clean.push(preset);
            }
        }
        self.presets = clean;
        self
    }

    pub fn user_presets(&self) -> &[UserSupportPreset] {
        &self.presets
    }

    pub fn names(&self) -> Vec<String> {
        lumislice_supports::named_presets()
            .iter()
            .map(|preset| preset.name.to_owned())
            .chain(self.presets.iter().map(|preset| preset.name.clone()))
            .collect()
    }

    pub fn profile(&self, name: &str) -> Option<SupportProfile> {
        if let Some(preset) = self
            .presets
            .iter()
            .find(|preset| preset.name.eq_ignore_ascii_case(name))
        {
            return Some(preset.profile);
        }
        SupportProfile::load_named(name).ok()
    }

    pub fn save(&mut self, name: &str, profile: SupportProfile) -> Result<(), String> {
        validate_name(name)?;
        profile.validate().map_err(|error| error.to_string())?;
        self.ensure_unique(name, None)?;
        self.presets.push(UserSupportPreset {
            name: name.trim().to_owned(),
            profile,
        });
        Ok(())
    }

    pub fn rename(&mut self, old_name: &str, new_name: &str) -> Result<(), String> {
        validate_name(new_name)?;
        self.ensure_unique(new_name, Some(old_name))?;
        let preset = self
            .presets
            .iter_mut()
            .find(|preset| preset.name.eq_ignore_ascii_case(old_name))
            .ok_or("Unknown user support preset")?;
        preset.name = new_name.trim().to_owned();
        Ok(())
    }

    pub fn delete(&mut self, name: &str) -> Result<bool, String> {
        if SupportProfile::load_named(name).is_ok() {
            return Err("Built-in support presets cannot be deleted".into());
        }
        let before = self.presets.len();
        self.presets
            .retain(|preset| !preset.name.eq_ignore_ascii_case(name));
        Ok(self.presets.len() != before)
    }

    pub fn export_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(&SupportPresetDocument {
            format_version: SUPPORT_PRESET_FORMAT_VERSION,
            presets: self.presets.clone(),
        })
        .map_err(|error| error.to_string())
    }

    pub fn import_json(&mut self, text: &str) -> Result<usize, String> {
        let document: SupportPresetDocument =
            serde_json::from_str(text).map_err(|error| error.to_string())?;
        if document.format_version != SUPPORT_PRESET_FORMAT_VERSION {
            return Err(format!(
                "Unsupported support preset format version {}; expected {SUPPORT_PRESET_FORMAT_VERSION}",
                document.format_version
            ));
        }
        if document.presets.len() > MAX_USER_PRESETS
            || self.presets.len().saturating_add(document.presets.len()) > MAX_USER_PRESETS
        {
            return Err(format!(
                "At most {MAX_USER_PRESETS} user support presets are allowed"
            ));
        }
        let mut staged = self.clone();
        for preset in document.presets {
            staged.save(&preset.name, preset.profile)?;
        }
        let imported = staged.presets.len() - self.presets.len();
        *self = staged;
        Ok(imported)
    }

    fn ensure_unique(&self, name: &str, except: Option<&str>) -> Result<(), String> {
        let name = name.trim();
        if SupportProfile::load_named(name).is_ok()
            || self.presets.iter().any(|preset| {
                preset.name.eq_ignore_ascii_case(name)
                    && !except.is_some_and(|except| preset.name.eq_ignore_ascii_case(except))
            })
        {
            return Err(format!("A support preset named {name:?} already exists"));
        }
        Ok(())
    }
}

fn validate_name(name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err("Support preset names must contain 1 to 80 characters".into());
    }
    if name.chars().any(|character| character.is_control()) {
        return Err("Support preset names cannot contain control characters".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_rename_delete_and_built_in_lookup_are_validated() {
        let mut store = SupportPresetStore::default();
        let profile = SupportProfile {
            contact_diameter_mm: 1.25,
            ..SupportProfile::default()
        };
        store.save("Flexible resin", profile).unwrap();
        assert_eq!(store.profile("flexible RESIN"), Some(profile));
        assert!(store.save("Light", profile).is_err());
        assert!(store.save("Flexible resin", profile).is_err());
        store.rename("Flexible resin", "Flexible v2").unwrap();
        assert_eq!(store.profile("Flexible v2"), Some(profile));
        assert!(store.profile("Flexible resin").is_none());
        assert!(store.delete("Light").is_err());
        assert!(store.delete("Flexible v2").unwrap());
        assert!(!store.delete("Flexible v2").unwrap());
        assert_eq!(store.profile("Middle"), Some(SupportProfile::default()));
    }

    #[test]
    fn json_import_export_round_trips_and_rejects_partial_or_invalid_imports() {
        let mut store = SupportPresetStore::default();
        store.save("One", SupportProfile::default()).unwrap();
        let encoded = store.export_json().unwrap();
        let mut restored = SupportPresetStore::default();
        assert_eq!(restored.import_json(&encoded).unwrap(), 1);
        assert_eq!(restored, store);
        assert!(restored.import_json(&encoded).is_err());
        assert_eq!(restored.user_presets().len(), 1);

        let invalid = r#"{"format_version":1,"presets":[{"name":"","profile":null}]}"#;
        assert!(restored.import_json(invalid).is_err());
        assert!(restored
            .import_json(r#"{"format_version":99,"presets":[]}"#)
            .is_err());
    }

    #[test]
    fn persisted_store_drops_invalid_and_duplicate_entries() {
        let valid = UserSupportPreset {
            name: "Valid".into(),
            profile: SupportProfile::default(),
        };
        let mut store = SupportPresetStore {
            presets: vec![valid.clone(), valid],
        };
        store = store.sanitized();
        assert_eq!(store.user_presets().len(), 1);
        let encoded = toml::to_string(&store).unwrap();
        assert_eq!(
            toml::from_str::<SupportPresetStore>(&encoded).unwrap(),
            store
        );
    }
}
