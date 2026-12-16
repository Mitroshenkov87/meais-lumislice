use lumislice_core::{OutputFormatCatalog, Printer};
use lumislice_fileformats::output::OutputFormat;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputFormatChoice {
    pub suffix: String,
    pub format: OutputFormat,
    pub native: bool,
}

pub fn declared_output_formats(
    catalog: &OutputFormatCatalog,
    printer: &Printer,
) -> Vec<OutputFormatChoice> {
    let Some(capability) = catalog.capability(printer) else {
        if is_custom_printer(printer) {
            let native = OutputFormat::native(printer);
            return custom_output_formats()
                .into_iter()
                .map(|format| {
                    let suffix = if format == native {
                        printer.file_format.clone()
                    } else {
                        output_format_name(&format).to_owned()
                    };
                    OutputFormatChoice {
                        native: format == native,
                        suffix,
                        format,
                    }
                })
                .collect();
        }
        return vec![OutputFormatChoice {
            suffix: printer.file_format.clone(),
            format: OutputFormat::native(printer),
            native: true,
        }];
    };
    let mut choices = Vec::with_capacity(capability.compatible_formats.len() + 1);
    choices.push(OutputFormatChoice {
        suffix: capability.native_format,
        format: OutputFormat::native(printer),
        native: true,
    });
    choices.extend(
        capability
            .compatible_formats
            .into_iter()
            .map(|suffix| OutputFormatChoice {
                format: OutputFormat::parse(&suffix),
                suffix,
                native: false,
            }),
    );
    choices
}

fn is_custom_printer(printer: &Printer) -> bool {
    printer.vendor == "Custom" && printer.source == "user"
}

fn output_format_name(format: &OutputFormat) -> &str {
    match format {
        OutputFormat::CtbEncrypted => "ctb-encrypted",
        _ => format.extension(),
    }
}

pub fn custom_output_formats() -> Vec<OutputFormat> {
    OutputFormat::implemented()
        .into_iter()
        .filter(|format| {
            !matches!(
                format,
                OutputFormat::Cws
                    | OutputFormat::Goo
                    | OutputFormat::Prz
                    | OutputFormat::Zip
                    | OutputFormat::Crmaslice
            )
        })
        .collect()
}

pub fn resolve_output_format(
    catalog: &OutputFormatCatalog,
    printer: &Printer,
    selection: Option<&str>,
) -> Result<OutputFormat, String> {
    let format = match selection {
        None => OutputFormat::native(printer),
        Some(suffix) if suffix == printer.file_format => OutputFormat::native(printer),
        Some(suffix) => OutputFormat::parse(suffix),
    };
    if let Some(selection) = selection {
        if let Some(capability) = catalog.capability(printer) {
            if !capability.declares(format.extension()) {
                return Err(undeclared_format_error(printer, selection, &capability));
            }
        }
    }
    Ok(format)
}

pub fn validate_output_format(
    catalog: &OutputFormatCatalog,
    printer: &Printer,
    format: &OutputFormat,
) -> Result<(), String> {
    format
        .ensure_supported()
        .map_err(|error| error.to_string())?;
    if is_custom_printer(printer) {
        if !custom_output_formats().contains(format) {
            return Err(format!(
                ".{} output requires a machine-specific built-in printer profile",
                output_format_name(format)
            ));
        }
        let required_resolution = match format {
            OutputFormat::Qdx | OutputFormat::Qdt => Some((4000, 8000)),
            OutputFormat::Wow => Some(lumislice_fileformats::wow::RESOLUTION),
            OutputFormat::Fhd => Some(lumislice_fileformats::fhd::RESOLUTION),
            _ => None,
        };
        if let Some(required) = required_resolution {
            let actual = (printer.resolution_x, printer.resolution_y);
            if actual != required {
                return Err(format!(
                    ".{} output requires {}x{} pixels; the custom profile is {}x{}",
                    format.extension(),
                    required.0,
                    required.1,
                    actual.0,
                    actual.1
                ));
            }
        }
    }
    if let Some(capability) = catalog.capability(printer) {
        if !capability.declares(format.extension()) {
            return Err(undeclared_format_error(
                printer,
                format.extension(),
                &capability,
            ));
        }
    }
    Ok(())
}

pub fn validate_output_settings(
    printer: &Printer,
    format: &OutputFormat,
    settings: &crate::print_settings::PrintSettings,
) -> Result<(), String> {
    validate_printer_output(printer, format)?;
    if matches!(format, OutputFormat::Cbddlp)
        && (settings.normal_params().has_extended_motion()
            || settings.bottom_params().has_extended_motion())
    {
        return Err(
            "CBDDLP export does not support rest-time, two-stage motion, or PWM settings; use CTB or an Anycubic archive"
                .into(),
        );
    }
    if matches!(format, OutputFormat::Qdx | OutputFormat::Qdt)
        && settings.anti_alias_level != 1
    {
        return Err(format!(
            ".{} export requires anti-alias level 1",
            format.extension()
        ));
    }
    Ok(())
}

pub fn validate_printer_output(printer: &Printer, format: &OutputFormat) -> Result<(), String> {
    let catalog = OutputFormatCatalog::built_in().map_err(|error| error.to_string())?;
    validate_output_format(&catalog, printer, format)
}

fn undeclared_format_error(
    printer: &Printer,
    suffix: &str,
    capability: &lumislice_core::OutputFormatCapability,
) -> String {
    let mut declared = vec![capability.native_format.as_str()];
    declared.extend(capability.compatible_formats.iter().map(String::as_str));
    format!(
        "Output format .{suffix} is not declared for {}; choose one of: {}",
        printer.full_name(),
        declared.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::headless;
    use lumislice_core::PrinterDatabase;
    use std::ffi::OsString;

    #[test]
    fn all_profile_choices_resolve_identically_for_gui_and_headless() {
        let database = PrinterDatabase::built_in().unwrap();
        let catalog = OutputFormatCatalog::built_in().unwrap();
        assert_eq!(database.printers().len(), 198);
        let mut compatible = 0;
        for printer in database.printers() {
            let choices = declared_output_formats(&catalog, printer);
            assert!(choices[0].native);
            assert_eq!(choices[0].format, OutputFormat::native(printer));
            for choice in choices {
                let gui = resolve_output_format(&catalog, printer, Some(&choice.suffix)).unwrap();
                assert_eq!(gui, choice.format, "{}", printer.id);
                let mut arguments = vec![
                    OsString::from("--open"),
                    OsString::from("cube.stl"),
                    OsString::from("--printer"),
                    OsString::from(&printer.id),
                    OsString::from("--slice"),
                    OsString::from("--export"),
                    OsString::from("out"),
                ];
                if !choice.native {
                    compatible += 1;
                    arguments.push(OsString::from("--format"));
                    arguments.push(OsString::from(&choice.suffix));
                }
                let config = headless::parse_args(arguments).unwrap();
                let headless = config
                    .format
                    .unwrap_or_else(|| OutputFormat::native(printer));
                assert_eq!(headless, gui, "{}", printer.id);
                assert_eq!(
                    validate_output_format(&catalog, printer, &gui).is_ok(),
                    gui.is_supported(),
                    "{} .{}",
                    printer.id,
                    choice.suffix
                );
            }
        }
        assert!(compatible > 0);
    }

    #[test]
    fn supported_alternate_and_native_formats_use_their_declared_suffixes() {
        let database = PrinterDatabase::built_in().unwrap();
        let catalog = OutputFormatCatalog::built_in().unwrap();
        let printer = database.get("elegoo-mars").unwrap();
        let choices = declared_output_formats(&catalog, printer);
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].format, OutputFormat::CtbEncrypted);
        assert_eq!(choices[1].suffix, "cbddlp");
        assert_eq!(choices[1].format, OutputFormat::Cbddlp);
        assert_eq!(
            resolve_output_format(&catalog, printer, Some("ctb-encrypted")).unwrap(),
            OutputFormat::CtbEncrypted
        );

        let photon = database.get("anycubic-photon").unwrap();
        let choices = declared_output_formats(&catalog, photon);
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].format, OutputFormat::Photon);
        assert_eq!(choices[1].suffix, "pws");
        assert_eq!(choices[1].format, OutputFormat::AnycubicBinary("pws"));
        assert_eq!(
            resolve_output_format(&catalog, photon, Some("pws")).unwrap(),
            OutputFormat::AnycubicBinary("pws")
        );
    }

    #[test]
    fn unsupported_and_undeclared_formats_remain_explicitly_blocked() {
        let database = PrinterDatabase::built_in().unwrap();
        let catalog = OutputFormatCatalog::built_in().unwrap();
        let blocked = database.get("pionext-d158").unwrap();
        let error =
            validate_output_format(&catalog, blocked, &OutputFormat::native(blocked)).unwrap_err();
        assert!(error.contains(".cxline export is unavailable"));
        assert!(error.contains("writer is not implemented"));

        let ctb_only = database.get("elegoo-mars-3-pro").unwrap();
        let error = validate_output_format(&catalog, ctb_only, &OutputFormat::Cbddlp).unwrap_err();
        assert!(error.contains("not declared"));
        assert!(error.contains("choose one of: ctb"));

        let upcoming = OutputFormat::parse("future-suffix");
        assert!(!upcoming.is_supported());
        assert!(validate_output_format(&catalog, ctb_only, &upcoming).is_err());
    }

    #[test]
    fn custom_printer_choices_include_generic_native_writers_without_duplicate_ctb_names() {
        let printer = crate::custom_printer::CustomPrinterProfile {
            id: "custom-format".into(),
            output_format: "ctb-encrypted".into(),
            ..crate::custom_printer::CustomPrinterProfile::default()
        }
        .printer()
        .unwrap();
        let catalog = OutputFormatCatalog::built_in().unwrap();
        let choices = declared_output_formats(&catalog, &printer);
        assert!(choices.len() > 40);
        assert_eq!(
            choices.iter().filter(|choice| choice.native).count(),
            1
        );
        assert!(choices.iter().any(|choice| choice.suffix == "ctb"));
        assert!(choices
            .iter()
            .any(|choice| choice.suffix == "ctb-encrypted"));
        assert!(!choices.iter().any(|choice| choice.suffix == "goo"));
        assert_eq!(
            resolve_output_format(&catalog, &printer, Some("ctb")).unwrap(),
            OutputFormat::Ctb
        );
        assert_eq!(
            resolve_output_format(&catalog, &printer, Some("ctb-encrypted")).unwrap(),
            OutputFormat::CtbEncrypted
        );
    }

    #[test]
    fn custom_profiles_retain_native_output_and_explicit_writer_overrides() {
        let mut printer = PrinterDatabase::built_in().unwrap().printers()[0].clone();
        printer.id = "custom-output".into();
        let catalog = OutputFormatCatalog::built_in().unwrap();
        let choices = declared_output_formats(&catalog, &printer);
        assert_eq!(choices.len(), 1);
        assert!(choices[0].native);
        validate_output_format(&catalog, &printer, &OutputFormat::Cbddlp).unwrap();
    }
}
