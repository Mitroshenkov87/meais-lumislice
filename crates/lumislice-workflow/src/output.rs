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
        let blocked = database.get("carima-dm400").unwrap();
        let error =
            validate_output_format(&catalog, blocked, &OutputFormat::native(blocked)).unwrap_err();
        assert!(error.contains(".crmaslice export is unavailable"));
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
