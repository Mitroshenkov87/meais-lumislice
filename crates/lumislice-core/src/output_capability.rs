use crate::{Error, Printer, Result};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

const BUILT_IN_OUTPUT_FORMATS: &str = include_str!("../data/output-formats.toml");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputFormatCapability {
    pub native_format: String,
    pub compatible_formats: Vec<String>,
}

impl OutputFormatCapability {
    pub fn declares(&self, suffix: &str) -> bool {
        self.native_format == suffix
            || self
                .compatible_formats
                .iter()
                .any(|format| format == suffix)
    }
}

#[derive(Debug)]
pub struct OutputFormatCatalog {
    entries: Vec<OutputFormatEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OutputFormatFile {
    format: Vec<OutputFormatEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OutputFormatEntry {
    printer_id: String,
    vendor: String,
    model: String,
    formats: Vec<String>,
    default_format: String,
    format_version: Option<u32>,
    encryption_required: Option<bool>,
    format_note: String,
}

impl OutputFormatCatalog {
    pub fn built_in() -> Result<Self> {
        let file: OutputFormatFile = toml::from_str(BUILT_IN_OUTPUT_FORMATS).map_err(|error| {
            Error::Invalid(format!("failed to parse output format data: {error}"))
        })?;
        let catalog = Self {
            entries: file.format,
        };
        catalog.validate_entries()?;
        Ok(catalog)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn capability(&self, printer: &Printer) -> Option<OutputFormatCapability> {
        self.entries
            .iter()
            .find(|entry| {
                entry.printer_id == printer.id
                    && entry.vendor == printer.vendor
                    && entry.model == printer.model
                    && entry.default_format == printer.file_format
                    && entry.format_version == printer.format_version
                    && entry.encryption_required == printer.encryption_required
            })
            .map(|entry| OutputFormatCapability {
                native_format: entry.default_format.clone(),
                compatible_formats: entry
                    .formats
                    .iter()
                    .filter(|format| **format != entry.default_format)
                    .cloned()
                    .collect(),
            })
    }

    pub fn validate_printers(&self, printers: &[Printer]) -> Result<()> {
        if self.entries.len() != printers.len() {
            return Err(Error::Invalid(format!(
                "output format declarations cover {} printers, expected {}",
                self.entries.len(),
                printers.len()
            )));
        }
        let entries: HashMap<_, _> = self
            .entries
            .iter()
            .map(|entry| (entry.printer_id.as_str(), entry))
            .collect();
        for printer in printers {
            let entry = entries.get(printer.id.as_str()).ok_or_else(|| {
                Error::Invalid(format!(
                    "printer {} has no output format declaration",
                    printer.id
                ))
            })?;
            if entry.vendor != printer.vendor || entry.model != printer.model {
                return Err(Error::Invalid(format!(
                    "printer {} output format declaration has a different name",
                    printer.id
                )));
            }
            if entry.default_format != printer.file_format
                || entry.format_version != printer.format_version
                || entry.encryption_required != printer.encryption_required
            {
                return Err(Error::Invalid(format!(
                    "printer {} output format declaration has a different native format",
                    printer.id
                )));
            }
        }
        Ok(())
    }

    fn validate_entries(&self) -> Result<()> {
        let mut ids = HashSet::new();
        for entry in &self.entries {
            if entry.printer_id.is_empty()
                || entry.vendor.trim().is_empty()
                || entry.model.trim().is_empty()
                || entry.format_note.trim().is_empty()
            {
                return Err(Error::Invalid(
                    "output format declaration has an empty required field".into(),
                ));
            }
            if !ids.insert(entry.printer_id.as_str()) {
                return Err(Error::Invalid(format!(
                    "duplicate output format declaration: {}",
                    entry.printer_id
                )));
            }
            if !valid_suffix(&entry.default_format) || entry.formats.is_empty() {
                return Err(Error::Invalid(format!(
                    "printer {} has an invalid native output format",
                    entry.printer_id
                )));
            }
            if matches!(entry.format_version, Some(0)) {
                return Err(Error::Invalid(format!(
                    "printer {} has output format version zero",
                    entry.printer_id
                )));
            }
            let mut formats = HashSet::new();
            for format in &entry.formats {
                if !valid_suffix(format) {
                    return Err(Error::Invalid(format!(
                        "printer {} has invalid output suffix {format:?}",
                        entry.printer_id
                    )));
                }
                if !formats.insert(format.as_str()) {
                    return Err(Error::Invalid(format!(
                        "printer {} declares output suffix {format} more than once",
                        entry.printer_id
                    )));
                }
            }
            if !formats.contains(entry.default_format.as_str()) {
                return Err(Error::Invalid(format!(
                    "printer {} does not declare its native output suffix",
                    entry.printer_id
                )));
            }
        }
        Ok(())
    }
}

fn valid_suffix(suffix: &str) -> bool {
    !suffix.is_empty()
        && suffix
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && suffix
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && suffix
            .bytes()
            .last()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PrinterDatabase;

    #[test]
    fn every_built_in_profile_has_one_validated_output_declaration() {
        let printers = PrinterDatabase::built_in().unwrap();
        let catalog = OutputFormatCatalog::built_in().unwrap();
        assert_eq!(printers.printers().len(), 198);
        assert_eq!(catalog.len(), 198);
        assert!(!catalog.is_empty());
        for printer in printers.printers() {
            let capability = catalog.capability(printer).unwrap();
            assert_eq!(capability.native_format, printer.file_format);
            assert!(capability.declares(&printer.file_format));
            assert!(!capability.compatible_formats.contains(&printer.file_format));
            assert!(capability
                .compatible_formats
                .iter()
                .all(|format| valid_suffix(format)));
        }
    }

    #[test]
    fn profile_validation_rejects_a_changed_native_format() {
        let mut printers = PrinterDatabase::built_in().unwrap().printers().to_vec();
        printers[0].file_format = "different".into();
        let error = OutputFormatCatalog::built_in()
            .unwrap()
            .validate_printers(&printers)
            .unwrap_err()
            .to_string();
        assert!(error.contains("different native format"));
    }

    #[test]
    fn modified_or_custom_profiles_do_not_borrow_a_built_in_declaration() {
        let catalog = OutputFormatCatalog::built_in().unwrap();
        let mut printer = PrinterDatabase::built_in().unwrap().printers()[0].clone();
        printer.file_format = "custom".into();
        assert_eq!(catalog.capability(&printer), None);
    }
}
