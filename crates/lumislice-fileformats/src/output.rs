use crate::{anycubic, cbddlp, ctb, ctb_encrypted};
use lumislice_core::{Error, MachineProfile, PrintJob, Printer, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Ctb,
    CtbEncrypted,
    Cbddlp,
    Anycubic(&'static str),
    Unsupported(String),
}

impl OutputFormat {
    pub fn native(printer: &Printer) -> Self {
        Self::for_profile(
            &printer.file_format,
            printer.format_version,
            printer.encryption_required,
        )
    }

    pub fn from_profile(profile: &MachineProfile) -> Self {
        Self::for_profile(
            &profile.file_format,
            profile.format_version,
            profile.encryption_required,
        )
    }

    pub fn parse(name: &str) -> Self {
        match name {
            "ctb" => Self::Ctb,
            "ctb-encrypted" => Self::CtbEncrypted,
            "cbddlp" => Self::Cbddlp,
            "pm4u" => Self::Anycubic("pm4u"),
            "pm7" => Self::Anycubic("pm7"),
            "pm7m" => Self::Anycubic("pm7m"),
            "pwsz" => Self::Anycubic("pwsz"),
            "pp1" => Self::Anycubic("pp1"),
            "pp1m" => Self::Anycubic("pp1m"),
            other => Self::Unsupported(other.to_owned()),
        }
    }

    pub fn for_profile(format: &str, version: Option<u32>, encrypted: Option<bool>) -> Self {
        match format {
            "ctb" if encrypted == Some(true) || version >= Some(5) => Self::CtbEncrypted,
            "ctb" => Self::Ctb,
            other => Self::parse(other),
        }
    }

    pub fn extension(&self) -> &str {
        match self {
            Self::Ctb | Self::CtbEncrypted => "ctb",
            Self::Cbddlp => "cbddlp",
            Self::Anycubic(extension) => extension,
            Self::Unsupported(extension) => extension,
        }
    }

    pub fn is_supported(&self) -> bool {
        !matches!(self, Self::Unsupported(_))
    }

    pub fn ensure_supported(&self) -> Result<()> {
        if let Self::Unsupported(extension) = self {
            return Err(Error::Invalid(format!(
                "Native .{extension} export is unavailable: this printer-file writer is not implemented. Choose a printer with CTB, CBDDLP, PM4U, PM7, PM7M, PWSZ, PP1, or PP1M output."
            )));
        }
        Ok(())
    }
}

pub fn write_native(job: &PrintJob, printer: &Printer) -> Result<Vec<u8>> {
    let format = OutputFormat::native(printer);
    format.ensure_supported()?;
    match format {
        OutputFormat::Ctb => ctb::write(job),
        OutputFormat::CtbEncrypted => ctb_encrypted::write(
            job,
            &ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
        ),
        OutputFormat::Cbddlp => cbddlp::write(job),
        OutputFormat::Anycubic(extension) => anycubic::write(job, extension),
        OutputFormat::Unsupported(_) => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect;
    use lumislice_core::{Layer, LayerImage, LayerParams, PrinterDatabase};

    fn job() -> PrintJob {
        let params = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.5,
            ..LayerParams::default()
        };
        let mut image = LayerImage::new(8, 6);
        for y in 1..5 {
            for x in 2..6 {
                image.pixels[y * 8 + x] = 255;
            }
        }
        PrintJob {
            machine_name: "Format audit".into(),
            resolution: (8, 6),
            display_mm: (8.0, 6.0),
            machine_z_mm: 20.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom: LayerParams {
                exposure_s: 30.0,
                ..params
            },
            normal: params,
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 1,
            layers: vec![Layer {
                image,
                z_mm: 0.05,
                params,
            }],
        }
    }

    #[test]
    fn detected_source_format_remains_available_for_edited_job_export() {
        assert_eq!(
            OutputFormat::for_profile("ctb", Some(4), Some(false)),
            OutputFormat::Ctb
        );
        assert_eq!(
            OutputFormat::for_profile("ctb", Some(5), Some(true)),
            OutputFormat::CtbEncrypted
        );
        assert_eq!(
            OutputFormat::for_profile("pm7", None, Some(false)),
            OutputFormat::Anycubic("pm7")
        );
    }

    #[test]
    fn every_default_profile_has_validated_native_output_or_an_explicit_block() {
        let database = PrinterDatabase::built_in().unwrap();
        assert_eq!(database.printers().len(), 198);
        let mut supported = 0;
        let mut blocked = 0;
        for printer in database.printers() {
            let format = OutputFormat::native(printer);
            if format.is_supported() {
                let bytes = write_native(&job(), printer)
                    .unwrap_or_else(|error| panic!("{}: {error}", printer.id));
                let inspected =
                    inspect::read(&bytes).unwrap_or_else(|error| panic!("{}: {error}", printer.id));
                assert_eq!(inspected.job.resolution, (8, 6), "{}", printer.id);
                assert_eq!(inspected.job.layers.len(), 1, "{}", printer.id);
                assert_eq!(
                    inspected.job.layers[0].image.nonzero(),
                    16,
                    "{}",
                    printer.id
                );
                supported += 1;
            } else {
                let error = format.ensure_supported().unwrap_err().to_string();
                assert!(error.contains(&format!(".{} export is unavailable", printer.file_format)));
                assert!(error.contains("writer is not implemented"));
                blocked += 1;
            }
        }
        assert_eq!(supported, 106);
        assert_eq!(blocked, 92);
    }
}
