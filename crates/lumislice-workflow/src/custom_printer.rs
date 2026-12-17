use crate::printer_mask::PrinterMask;
use lumislice_core::{Printer, PrinterDatabase, PrinterDefaults};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn default_output_format() -> String {
    "cbddlp".into()
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CustomPrinterProfile {
    pub id: String,
    pub name: String,
    pub build_volume_mm: [f32; 3],
    pub resolution: [u32; 2],
    pub pixel_size_um: f32,
    #[serde(default = "default_output_format")]
    pub output_format: String,
    #[serde(default)]
    pub mask: PrinterMask,
}

impl Default for CustomPrinterProfile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: "Custom printer".into(),
            build_volume_mm: [96.0, 54.0, 120.0],
            resolution: [1920, 1080],
            pixel_size_um: 50.0,
            output_format: default_output_format(),
            mask: PrinterMask::default(),
        }
    }
}

impl CustomPrinterProfile {
    pub fn printer(&self) -> Result<Printer, String> {
        self.validate()?;
        let printer = Printer {
            id: self.id.clone(),
            vendor: "Custom".into(),
            model: self.name.trim().to_owned(),
            resolution_x: self.resolution[0],
            resolution_y: self.resolution[1],
            display_mm_x: self.build_volume_mm[0],
            display_mm_y: self.build_volume_mm[1],
            build_height_mm: self.build_volume_mm[2],
            mirror: "LCD_mirror".into(),
            file_format: self.output_format.clone(),
            format_version: None,
            encryption_required: None,
            format_note: "User-defined printer profile".into(),
            source: "user".into(),
            source_url: None,
            note: Some(format!("Pixel size: {} µm", self.pixel_size_um)),
            defaults: PrinterDefaults::default(),
        };
        PrinterDatabase::new(vec![printer.clone()]).map_err(|error| error.to_string())?;
        let format = lumislice_fileformats::output::OutputFormat::native(&printer);
        crate::output::validate_printer_output(&printer, &format)?;
        Ok(printer)
    }

    fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("The custom printer name must not be empty".into());
        }
        if self
            .build_volume_mm
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
        {
            return Err("Custom printer dimensions must be finite and greater than zero".into());
        }
        if self.resolution.contains(&0) {
            return Err("Custom printer resolution must be greater than zero".into());
        }
        if !self.pixel_size_um.is_finite() || self.pixel_size_um <= 0.0 {
            return Err("Custom printer pixel size must be finite and greater than zero".into());
        }
        self.mask.validate(self.resolution[0], self.resolution[1])?;
        Ok(())
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CustomPrinterFile {
    #[serde(default)]
    printer: Vec<CustomPrinterProfile>,
}

pub fn database_with_custom() -> Result<PrinterDatabase, String> {
    let database = PrinterDatabase::built_in().map_err(|error| error.to_string())?;
    let mut printers = database.printers().to_vec();
    if let Some(path) = profiles_path() {
        for profile in load(&path)? {
            printers.push(profile.printer()?);
        }
    }
    PrinterDatabase::new(printers).map_err(|error| error.to_string())
}

pub fn profiles_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("lumislice").join("custom-printers.toml"))
}

pub fn load(path: &Path) -> Result<Vec<CustomPrinterProfile>, String> {
    let input = match std::fs::read_to_string(path) {
        Ok(input) => input,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let file: CustomPrinterFile = toml::from_str(&input).map_err(|error| error.to_string())?;
    for profile in &file.printer {
        profile.printer()?;
    }
    Ok(file.printer)
}

pub fn save(path: &Path, profiles: &[CustomPrinterProfile]) -> Result<(), String> {
    for profile in profiles {
        profile.printer()?;
    }
    let input = toml::to_string_pretty(&CustomPrinterFile {
        printer: profiles.to_vec(),
    })
    .map_err(|error| error.to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temporary = path.with_extension("toml.tmp");
    std::fs::write(&temporary, input).map_err(|error| error.to_string())?;
    std::fs::rename(temporary, path).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_profile_round_trip_preserves_machine_geometry() {
        let profile = CustomPrinterProfile {
            id: "custom-test".into(),
            name: "Test printer".into(),
            build_volume_mm: [123.4, 234.5, 345.6],
            resolution: [1234, 2345],
            pixel_size_um: 100.0,
            output_format: "ctb".into(),
            mask: PrinterMask::default(),
        };
        let printer = profile.printer().unwrap();
        let machine = printer.machine_profile();
        assert_eq!(machine.build_volume_mm(), profile.build_volume_mm);
        assert_eq!(machine.resolution, profile.resolution.into());
        assert_eq!(printer.file_format, "ctb");

        let encoded = toml::to_string(&CustomPrinterFile {
            printer: vec![profile.clone()],
        })
        .unwrap();
        let decoded: CustomPrinterFile = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.printer, vec![profile]);
    }

    #[test]
    fn custom_profile_is_saved_and_loaded_from_the_user_file() {
        let profile = CustomPrinterProfile {
            id: "custom-test".into(),
            resolution: [3, 2],
            mask: PrinterMask::new(3, 2).unwrap(),
            ..CustomPrinterProfile::default()
        };
        let path = std::env::temp_dir().join(format!(
            "lumislice-custom-printers-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        save(&path, std::slice::from_ref(&profile)).unwrap();
        assert_eq!(load(&path).unwrap(), vec![profile]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn legacy_profiles_default_to_cbddlp_and_unknown_or_machine_bound_writers_are_rejected() {
        let legacy = r#"
            [[printer]]
            id = "legacy-custom"
            name = "Legacy custom"
            build_volume_mm = [96.0, 54.0, 120.0]
            resolution = [1920, 1080]
            pixel_size_um = 50.0
        "#;
        let decoded: CustomPrinterFile = toml::from_str(legacy).unwrap();
        assert_eq!(decoded.printer[0].output_format, "cbddlp");
        assert!(decoded.printer[0].printer().is_ok());

        let mut invalid = CustomPrinterProfile {
            id: "invalid-output".into(),
            output_format: "cxline".into(),
            ..CustomPrinterProfile::default()
        };
        assert!(invalid.printer().unwrap_err().contains("not implemented"));
        invalid.output_format = "goo".into();
        assert!(invalid
            .printer()
            .unwrap_err()
            .contains("machine-specific built-in printer profile"));
        invalid.output_format = "qdt".into();
        assert!(invalid.printer().unwrap_err().contains("4000x8000"));
    }

    #[test]
    fn custom_profile_rejects_invalid_dimensions_resolution_and_pixel_size() {
        let mut profile = CustomPrinterProfile {
            id: "custom-test".into(),
            ..CustomPrinterProfile::default()
        };
        profile.build_volume_mm[2] = 0.0;
        assert!(profile.printer().is_err());
        profile.build_volume_mm[2] = 120.0;
        profile.resolution[0] = 0;
        assert!(profile.printer().is_err());
        profile.resolution[0] = 1920;
        profile.pixel_size_um = f32::NAN;
        assert!(profile.printer().is_err());
    }
}
