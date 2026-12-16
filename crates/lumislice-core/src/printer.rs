use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const VENDOR_FILES: &[(&str, &str)] = &[
    ("anycubic", include_str!("../data/printers/anycubic.toml")),
    ("apexmaker", include_str!("../data/printers/apexmaker.toml")),
    ("carima", include_str!("../data/printers/carima.toml")),
    ("creality", include_str!("../data/printers/creality.toml")),
    ("elegoo", include_str!("../data/printers/elegoo.toml")),
    ("emake3d", include_str!("../data/printers/emake3d.toml")),
    ("epax", include_str!("../data/printers/epax.toml")),
    ("evodent", include_str!("../data/printers/evodent.toml")),
    (
        "flashforge",
        include_str!("../data/printers/flashforge.toml"),
    ),
    ("hifun", include_str!("../data/printers/hifun.toml")),
    ("jamg-he", include_str!("../data/printers/jamg-he.toml")),
    ("longer-3d", include_str!("../data/printers/longer-3d.toml")),
    ("lyncase", include_str!("../data/printers/lyncase.toml")),
    (
        "newbie-box",
        include_str!("../data/printers/newbie-box.toml"),
    ),
    ("nova3d", include_str!("../data/printers/nova3d.toml")),
    ("peopoly", include_str!("../data/printers/peopoly.toml")),
    ("phrozen", include_str!("../data/printers/phrozen.toml")),
    ("piocreat", include_str!("../data/printers/piocreat.toml")),
    ("pionext", include_str!("../data/printers/pionext.toml")),
    ("qidi", include_str!("../data/printers/qidi.toml")),
    (
        "sparkmaker",
        include_str!("../data/printers/sparkmaker.toml"),
    ),
    (
        "uniformation",
        include_str!("../data/printers/uniformation.toml"),
    ),
    ("voxelab", include_str!("../data/printers/voxelab.toml")),
    ("wanhao", include_str!("../data/printers/wanhao.toml")),
    ("zortrax", include_str!("../data/printers/zortrax.toml")),
];

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PrinterDefaults {
    pub default_layer_height_mm: Option<f32>,
    pub default_exposure_s: Option<f32>,
    pub default_bottom_exposure_s: Option<f32>,
    pub default_bottom_layers: Option<u32>,
    pub default_lift_height_mm: Option<f32>,
    pub default_lift_speed_mm_min: Option<f32>,
    pub default_retract_speed_mm_min: Option<f32>,
    pub default_light_off_delay_s: Option<f32>,
    pub default_resin_density_g_ml: Option<f32>,
    pub default_resin_cost_per_kg: Option<f32>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Printer {
    pub id: String,
    pub vendor: String,
    pub model: String,
    pub resolution_x: u32,
    pub resolution_y: u32,
    pub display_mm_x: f32,
    pub display_mm_y: f32,
    pub build_height_mm: f32,
    pub mirror: String,
    pub file_format: String,
    pub format_version: Option<u32>,
    pub encryption_required: Option<bool>,
    pub format_note: String,
    pub source: String,
    pub source_url: Option<String>,
    pub note: Option<String>,
    #[serde(flatten)]
    pub defaults: PrinterDefaults,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MachineProfile {
    pub name: String,
    pub resolution: (u32, u32),
    pub display_mm: (f32, f32),
    pub build_height_mm: f32,
    pub mirror: String,
    pub file_format: String,
    pub format_version: Option<u32>,
    pub encryption_required: Option<bool>,
    pub defaults: PrinterDefaults,
}

impl MachineProfile {
    pub fn build_volume_mm(&self) -> [f32; 3] {
        [self.display_mm.0, self.display_mm.1, self.build_height_mm]
    }

    pub fn pixel_size_um(&self) -> [f32; 2] {
        [
            self.display_mm.0 * 1000.0 / self.resolution.0 as f32,
            self.display_mm.1 * 1000.0 / self.resolution.1 as f32,
        ]
    }
}

impl Printer {
    pub fn machine_profile(&self) -> MachineProfile {
        MachineProfile {
            name: self.full_name(),
            resolution: (self.resolution_x, self.resolution_y),
            display_mm: (self.display_mm_x, self.display_mm_y),
            build_height_mm: self.build_height_mm,
            mirror: self.mirror.clone(),
            file_format: self.file_format.clone(),
            format_version: self.format_version,
            encryption_required: self.encryption_required,
            defaults: self.defaults.clone(),
        }
    }

    pub fn full_name(&self) -> String {
        format!("{} {}", self.vendor, self.model)
    }

    fn validate(&self) -> Result<()> {
        if self.id.is_empty()
            || !self
                .id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(Error::Invalid(format!(
                "printer id {:?} must contain lowercase letters, digits, and dashes",
                self.id
            )));
        }
        if self.vendor.trim().is_empty() || self.model.trim().is_empty() {
            return Err(Error::Invalid(format!(
                "printer {} has an empty vendor or model",
                self.id
            )));
        }
        if self.resolution_x == 0 || self.resolution_y == 0 {
            return Err(Error::Invalid(format!(
                "printer {} has a zero resolution",
                self.id
            )));
        }
        for (name, value) in [
            ("display_mm_x", self.display_mm_x),
            ("display_mm_y", self.display_mm_y),
            ("build_height_mm", self.build_height_mm),
        ] {
            if !value.is_finite() || value <= 0.0 {
                return Err(Error::Invalid(format!(
                    "printer {} has invalid {name}",
                    self.id
                )));
            }
        }
        if self.mirror.trim().is_empty()
            || self.file_format.trim().is_empty()
            || self.format_note.trim().is_empty()
            || self.source.trim().is_empty()
        {
            return Err(Error::Invalid(format!(
                "printer {} has an empty format or source field",
                self.id
            )));
        }
        if matches!(self.format_version, Some(0)) {
            return Err(Error::Invalid(format!(
                "printer {} has format version zero",
                self.id
            )));
        }
        if let Some(url) = &self.source_url {
            if !url.starts_with("https://") || url.len() <= "https://".len() {
                return Err(Error::Invalid(format!(
                    "printer {} has a non-HTTPS source_url",
                    self.id
                )));
            }
        } else if self.source == "manufacturer" {
            return Err(Error::Invalid(format!(
                "manufacturer printer {} has no source_url",
                self.id
            )));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct PrinterDatabase {
    printers: Vec<Printer>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrinterFile {
    printer: Vec<Printer>,
}

impl PrinterDatabase {
    pub fn built_in() -> Result<Self> {
        let mut printers = Vec::new();
        for (vendor, input) in VENDOR_FILES {
            let file: PrinterFile = toml::from_str(input).map_err(|error| {
                Error::Invalid(format!(
                    "failed to parse printer data for {vendor}: {error}"
                ))
            })?;
            printers.extend(file.printer);
        }
        let database = Self::new(printers)?;
        crate::OutputFormatCatalog::built_in()?.validate_printers(database.printers())?;
        Ok(database)
    }

    pub fn from_toml(input: &str) -> Result<Self> {
        let file: PrinterFile = toml::from_str(input)
            .map_err(|error| Error::Invalid(format!("failed to parse printer data: {error}")))?;
        Self::new(file.printer)
    }

    pub fn new(printers: Vec<Printer>) -> Result<Self> {
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        for printer in &printers {
            printer.validate()?;
            if !ids.insert(printer.id.clone()) {
                return Err(Error::Invalid(format!(
                    "duplicate printer id: {}",
                    printer.id
                )));
            }
            if !names.insert(normalize(&printer.full_name())) {
                return Err(Error::Invalid(format!(
                    "duplicate printer name: {}",
                    printer.full_name()
                )));
            }
        }
        Ok(Self { printers })
    }

    pub fn printers(&self) -> &[Printer] {
        &self.printers
    }

    pub fn get(&self, id: &str) -> Option<&Printer> {
        self.printers.iter().find(|printer| printer.id == id)
    }

    pub fn lookup(&self, query: &str) -> Result<&Printer> {
        let query = normalize(query);
        if query.is_empty() {
            return Err(Error::Invalid("printer name cannot be empty".into()));
        }
        if let Some(printer) = self.printers.iter().find(|printer| {
            normalize(&printer.id) == query
                || normalize(&printer.full_name()) == query
                || normalize(&printer.model) == query
        }) {
            return Ok(printer);
        }

        let mut closest: Vec<(&Printer, usize)> = self
            .printers
            .iter()
            .map(|printer| {
                let full_name = normalize(&printer.full_name());
                let distance = levenshtein(&query, &full_name)
                    .min(levenshtein(&query, &printer.id).saturating_add(1));
                (printer, distance)
            })
            .collect();
        closest.sort_by(|(left, left_distance), (right, right_distance)| {
            left_distance
                .cmp(right_distance)
                .then_with(|| left.id.cmp(&right.id))
        });
        let suggestions = closest
            .iter()
            .take(3)
            .map(|(printer, _)| format!("{} ({})", printer.id, printer.full_name()))
            .collect::<Vec<_>>()
            .join(", ");
        Err(Error::Invalid(format!(
            "unknown printer; closest matches: {suggestions}"
        )))
    }

    pub fn by_vendor(&self, vendor: &str) -> impl Iterator<Item = &Printer> {
        let vendor = normalize(vendor);
        self.printers
            .iter()
            .filter(move |printer| normalize(&printer.vendor) == vendor)
    }
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_lowercase())
        .collect()
}

fn levenshtein(left: &str, right: &str) -> usize {
    let mut previous: Vec<usize> = (0..=right.chars().count()).collect();
    let mut current = vec![0; previous.len()];
    for (left_index, left_character) in left.chars().enumerate() {
        current[0] = left_index + 1;
        for (right_index, right_character) in right.chars().enumerate() {
            let substitution =
                previous[right_index] + usize::from(left_character != right_character);
            current[right_index + 1] = (previous[right_index + 1] + 1)
                .min(current[right_index] + 1)
                .min(substitution);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.chars().count()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_embedded_entry_is_valid() {
        let database = PrinterDatabase::built_in().unwrap();
        assert_eq!(database.printers().len(), 198);
        assert_eq!(VENDOR_FILES.len(), 25);
        assert!(database
            .printers()
            .iter()
            .filter(|printer| printer.source == "manufacturer")
            .all(|printer| printer.source_url.is_some()));
        assert!(database
            .printers()
            .iter()
            .filter(|printer| printer.file_format == "ctb")
            .all(|printer| printer.format_version == Some(5)
                && printer.encryption_required == Some(true)));
    }

    #[test]
    fn every_derived_data_file_is_valid_toml() {
        fn visit(directory: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    visit(&path, files);
                } else if path
                    .extension()
                    .is_some_and(|extension| extension == "toml")
                {
                    files.push(path);
                }
            }
        }

        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
        let mut files = Vec::new();
        visit(&data, &mut files);
        assert!(files.len() >= 32);
        for file in files {
            let input = std::fs::read_to_string(&file).unwrap();
            input
                .parse::<toml::Value>()
                .unwrap_or_else(|error| panic!("{}: {error}", file.display()));
        }
    }

    #[test]
    fn lookup_accepts_ids_and_flexible_full_names() {
        let database = PrinterDatabase::built_in().unwrap();
        let expected = database.get("elegoo-mars-5-ultra").unwrap();
        assert_eq!(database.lookup("ELEGOO_mars-5-ultra").unwrap(), expected);
        assert_eq!(database.lookup("eLeGoO  Mars 5 Ultra").unwrap(), expected);
        assert_eq!(database.lookup("Mars_5_Ultra").unwrap(), expected);
    }

    #[test]
    fn lookup_and_vendor_filter_work_for_other_formats() {
        let database = PrinterDatabase::built_in().unwrap();
        let printer = database.lookup("anycubic photon mono m5").unwrap();
        assert_eq!(printer.file_format, "pm5");
        assert_eq!(database.by_vendor("AnYcUbIc").count(), 29);
    }

    #[test]
    fn unknown_name_lists_close_matches() {
        let database = PrinterDatabase::built_in().unwrap();
        let error = database.lookup("Elegoo Mars 5 Ultr").unwrap_err();
        assert!(error.to_string().contains("elegoo-mars-5-ultra"));
    }

    #[test]
    fn invalid_data_is_rejected() {
        let duplicate = PrinterDatabase::built_in().unwrap();
        let entries = vec![
            duplicate.printers()[0].clone(),
            duplicate.printers()[0].clone(),
        ];
        assert!(PrinterDatabase::new(entries).is_err());

        let mut invalid = duplicate.printers()[0].clone();
        invalid.source = "manufacturer".into();
        invalid.source_url = Some("http://example.com/printer".into());
        assert!(PrinterDatabase::new(vec![invalid]).is_err());
    }

    #[test]
    fn custom_toml_is_validated() {
        let valid = r#"
            [[printer]]
            id = "demo-printer"
            vendor = "Demo"
            model = "Printer"
            resolution_x = 100
            resolution_y = 200
            display_mm_x = 10.0
            display_mm_y = 20.0
            build_height_mm = 30.0
            mirror = "LCD_mirror"
            file_format = "cbddlp"
            format_note = "Imported profile"
            source = "imported"
        "#;
        let database = PrinterDatabase::from_toml(valid).unwrap();
        assert_eq!(database.lookup("demo_printer").unwrap().resolution_y, 200);
        assert!(PrinterDatabase::from_toml(&valid.replace("100", "0")).is_err());
    }
}
