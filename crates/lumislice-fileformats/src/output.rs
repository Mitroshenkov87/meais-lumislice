use crate::{
    anycubic, anycubic_binary, cbddlp, ctb, ctb_encrypted, cws, cxdlp, cxdlpv4, fdg, fhd, goo, lgs,
    photon, photons, phz, prz, qdt, qdx, slc, svgx, wow,
};
use lumislice_core::{Error, MachineProfile, PrintJob, Printer, Result};

pub const IMPLEMENTED_FORMATS: &[&str] = &[
    "ctb",
    "ctb-encrypted",
    "cbddlp",
    "pm4u",
    "pm7",
    "pm7m",
    "pwsz",
    "pp1",
    "pp1m",
    "dl2p",
    "pm3m",
    "pwmb",
    "pm3r",
    "pm3",
    "pm3n",
    "pm4n",
    "pwma",
    "pm5",
    "m5sp",
    "pm5s",
    "pwms",
    "pwmx",
    "pmx2",
    "px6s",
    "pwmo",
    "pwx",
    "pw0",
    "dlp",
    "pws",
    "pmsq",
    "pwc",
    "photon",
    "photons",
    "phz",
    "cxdlp",
    "cxdlpv4",
    "cws",
    "goo",
    "prz",
    "fdg",
    "lgs",
    "lgs30",
    "lgs4k",
    "zip",
    "svgx",
    "wow",
    "fhd",
    "qdx",
    "qdt",
    "slc",
    "crmaslice",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Ctb,
    CtbEncrypted,
    Cbddlp,
    Anycubic(&'static str),
    AnycubicBinary(&'static str),
    Photon,
    Photons,
    Phz,
    Cxdlp,
    CxdlpV4,
    Cws,
    Goo,
    Prz,
    Fdg,
    Lgs(&'static str),
    Zip,
    Crmaslice,
    Slc,
    Svgx,
    Wow,
    Fhd,
    Qdx,
    Qdt,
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
            "ctb" => return Self::Ctb,
            "ctb-encrypted" => return Self::CtbEncrypted,
            "cbddlp" => return Self::Cbddlp,
            "photon" => return Self::Photon,
            "photons" => return Self::Photons,
            "phz" => return Self::Phz,
            "cxdlp" => return Self::Cxdlp,
            "cxdlpv4" => return Self::CxdlpV4,
            "cws" => return Self::Cws,
            "goo" => return Self::Goo,
            "prz" => return Self::Prz,
            "fdg" => return Self::Fdg,
            "zip" => return Self::Zip,
            "crmaslice" => return Self::Crmaslice,
            "slc" => return Self::Slc,
            "svgx" => return Self::Svgx,
            "wow" => return Self::Wow,
            "fhd" => return Self::Fhd,
            "qdx" => return Self::Qdx,
            "qdt" => return Self::Qdt,
            _ => {}
        }
        if let Some(suffix) = declared_suffix(anycubic::ARCHIVE_FORMATS, name) {
            return Self::Anycubic(suffix);
        }
        if let Some(suffix) = declared_suffix(anycubic_binary::BINARY_FORMATS, name) {
            return Self::AnycubicBinary(suffix);
        }
        if let Some(suffix) = declared_suffix(lgs::FORMATS, name) {
            return Self::Lgs(suffix);
        }
        Self::Unsupported(name.to_owned())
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
            Self::Anycubic(extension) | Self::AnycubicBinary(extension) | Self::Lgs(extension) => {
                extension
            }
            Self::Photon => "photon",
            Self::Photons => "photons",
            Self::Phz => "phz",
            Self::Cxdlp => "cxdlp",
            Self::CxdlpV4 => "cxdlpv4",
            Self::Cws => "cws",
            Self::Goo => "goo",
            Self::Prz => "prz",
            Self::Fdg => "fdg",
            Self::Zip => "zip",
            Self::Crmaslice => "crmaslice",
            Self::Slc => "slc",
            Self::Svgx => "svgx",
            Self::Wow => "wow",
            Self::Fhd => "fhd",
            Self::Qdx => "qdx",
            Self::Qdt => "qdt",
            Self::Unsupported(extension) => extension,
        }
    }

    pub fn is_supported(&self) -> bool {
        !matches!(self, Self::Unsupported(_))
    }

    pub fn ensure_supported(&self) -> Result<()> {
        if let Self::Unsupported(extension) = self {
            return Err(Error::Invalid(format!(
                "Native .{extension} export is unavailable: this printer-file writer is not implemented."
            )));
        }
        Ok(())
    }

    pub fn implemented() -> Vec<Self> {
        IMPLEMENTED_FORMATS
            .iter()
            .map(|format| Self::parse(format))
            .collect()
    }
}

fn declared_suffix(formats: &'static [&'static str], name: &str) -> Option<&'static str> {
    formats.iter().copied().find(|format| *format == name)
}

pub fn write_native(job: &PrintJob, printer: &Printer) -> Result<Vec<u8>> {
    write(job, printer, &OutputFormat::native(printer))
}

pub fn write(job: &PrintJob, printer: &Printer, format: &OutputFormat) -> Result<Vec<u8>> {
    write_with_options(job, printer, format, None)
}

pub fn write_with_options(
    job: &PrintJob,
    printer: &Printer,
    format: &OutputFormat,
    encryption_material: Option<&ctb_encrypted::EncryptionMaterial>,
) -> Result<Vec<u8>> {
    format.ensure_supported()?;
    if encryption_material.is_some() && !matches!(format, OutputFormat::CtbEncrypted) {
        return Err(Error::Invalid(
            "Encryption material is only valid for encrypted CTB output".into(),
        ));
    }
    let machine_name = printer.full_name();
    match format {
        OutputFormat::Ctb => ctb::write(job),
        OutputFormat::CtbEncrypted => {
            let default_material;
            let material = match encryption_material {
                Some(material) => material,
                None => {
                    default_material = ctb_encrypted::EncryptionMaterial::uvtools_compatible();
                    &default_material
                }
            };
            ctb_encrypted::write(job, material)
        }
        OutputFormat::Cbddlp => {
            if job
                .layers
                .iter()
                .any(|layer| layer.params.has_extended_motion())
            {
                return Err(Error::Invalid(
                    "CBDDLP export does not support rest-time, two-stage motion, or PWM settings; use CTB or an Anycubic archive".into(),
                ));
            }
            cbddlp::write(job)
        }
        OutputFormat::Anycubic(extension) => anycubic::write(job, extension),
        OutputFormat::AnycubicBinary(extension) => anycubic_binary::write(job, extension),
        OutputFormat::Photon => photon::write(job),
        OutputFormat::Photons => photons::write(job),
        OutputFormat::Phz => phz::write(job),
        OutputFormat::Cxdlp => cxdlp::write(job),
        OutputFormat::CxdlpV4 => cxdlpv4::write_for_machine(job, &machine_name),
        OutputFormat::Cws => {
            let machine = cws::CwsMachine::from_printer_id(&printer.id).ok_or_else(|| {
                Error::Invalid(format!(
                    "CWS output requires a supported Carima LM1, Nova3D Bene6, or Nova3D Whale2 printer profile; got {}",
                    printer.id
                ))
            })?;
            cws::write(job, machine)
        }
        OutputFormat::Goo => {
            let profile = goo::profile_for_machine(&machine_name)?;
            goo::write_with_profile_and_machine(job, profile, &machine_name)
        }
        OutputFormat::Prz => {
            let profile = prz::profile_for_machine(&machine_name)?;
            prz::write_with_profile_and_machine(job, profile, &machine_name)
        }
        OutputFormat::Fdg => fdg::write(job),
        OutputFormat::Lgs(extension) => lgs::write(job, extension),
        OutputFormat::Zip | OutputFormat::Crmaslice => {
            let machine = crate::chitubox_zip::ZipMachine::from_printer_id(&printer.id)
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "{} output requires a declared printer ZIP profile; got {}",
                        format.extension(),
                        printer.id
                    ))
                })?;
            crate::chitubox_zip::write(job, machine)
        }
        OutputFormat::Slc => slc::write(job),
        OutputFormat::Svgx => svgx::write(job),
        OutputFormat::Wow => wow::write(job),
        OutputFormat::Fhd => fhd::write(job),
        OutputFormat::Qdx => qdx::write(job),
        OutputFormat::Qdt => qdt::write(job),
        OutputFormat::Unsupported(_) => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect;
    use lumislice_core::{Layer, LayerImage, LayerParams, PrinterDatabase};
    use std::collections::BTreeSet;

    fn job(printer: &Printer) -> PrintJob {
        let params = LayerParams {
            exposure_s: printer.defaults.default_exposure_s.unwrap_or(2.5),
            lift_height_mm: printer.defaults.default_lift_height_mm.unwrap_or(6.0),
            lift_speed_mm_min: printer.defaults.default_lift_speed_mm_min.unwrap_or(60.0),
            retract_speed_mm_min: printer
                .defaults
                .default_retract_speed_mm_min
                .unwrap_or(150.0),
            light_off_delay_s: printer.defaults.default_light_off_delay_s.unwrap_or(0.5),
            ..LayerParams::default()
        };
        let native_resolution = matches!(
            printer.file_format.as_str(),
            "cws" | "zip" | "crmaslice" | "qdx" | "svgx" | "wow" | "fhd"
        );
        let resolution = if native_resolution {
            (printer.resolution_x, printer.resolution_y)
        } else {
            (8, 6)
        };
        let mut image = LayerImage::new(resolution.0, resolution.1);
        for y in 1..5 {
            for x in 2..6 {
                image.pixels[(y * resolution.0 + x) as usize] = 255;
            }
        }
        let bottom = LayerParams {
            exposure_s: printer.defaults.default_bottom_exposure_s.unwrap_or(30.0),
            ..params
        };
        let packed = matches!(printer.file_format.as_str(), "wow" | "fhd");
        let layer_height_mm = printer.defaults.default_layer_height_mm.unwrap_or(0.05);
        let mut layers = vec![Layer {
            image,
            z_mm: layer_height_mm,
            params: bottom,
        }];
        if packed {
            layers.push(Layer {
                image: layers[0].image.clone(),
                z_mm: layer_height_mm * 2.0,
                params,
            });
        }
        PrintJob {
            machine_name: printer.full_name(),
            resolution,
            display_mm: (printer.display_mm_x, printer.display_mm_y),
            machine_z_mm: printer.build_height_mm,
            layer_height_mm,
            bottom_layers: if packed {
                1
            } else {
                printer.defaults.default_bottom_layers.unwrap_or(1)
            },
            bottom,
            normal: params,
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 1,
            layers,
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
        assert_eq!(
            OutputFormat::parse("pws"),
            OutputFormat::AnycubicBinary("pws")
        );
        assert_eq!(OutputFormat::parse("lgs4k"), OutputFormat::Lgs("lgs4k"));
    }

    #[test]
    fn every_default_profile_has_validated_native_output_or_an_explicit_block() {
        let database = PrinterDatabase::built_in().unwrap();
        assert_eq!(database.printers().len(), 198);
        let mut supported = 0;
        let mut blocked_ids = BTreeSet::new();
        for printer in database.printers() {
            let format = OutputFormat::native(printer);
            if format.is_supported() {
                let expected = job(printer);
                let bytes = write_native(&expected, printer)
                    .unwrap_or_else(|error| panic!("{}: {error}", printer.id));
                let inspected = if matches!(
                    format,
                    OutputFormat::AnycubicBinary(_) | OutputFormat::Zip | OutputFormat::Crmaslice
                ) {
                    inspect::read_for_printer(&bytes, printer)
                } else {
                    inspect::read(&bytes)
                }
                .unwrap_or_else(|error| panic!("{}: {error}", printer.id));
                let decoded = &inspected.job;
                assert_eq!(decoded.resolution, expected.resolution, "{}", printer.id);
                assert_eq!(
                    decoded.layers.len(),
                    expected.layers.len(),
                    "{}",
                    printer.id
                );
                assert!(decoded.layers[0].image.nonzero() > 0, "{}", printer.id);
                decoded.layers[0]
                    .image
                    .validate()
                    .unwrap_or_else(|error| panic!("{}: {error}", printer.id));
                assert!(decoded.display_mm.0 > 0.0, "{}", printer.id);
                assert!(decoded.display_mm.1 > 0.0, "{}", printer.id);
                assert!(decoded.machine_z_mm > 0.0, "{}", printer.id);
                assert!(decoded.normal.exposure_s > 0.0, "{}", printer.id);
                assert!(decoded.bottom.exposure_s > 0.0, "{}", printer.id);
                assert!(
                    (decoded.layer_height_mm - expected.layer_height_mm).abs() < 0.000_01,
                    "{}: {} != {}",
                    printer.id,
                    decoded.layer_height_mm,
                    expected.layer_height_mm
                );
                if printer.file_format != "qdx" {
                    assert!(
                        (decoded.normal.exposure_s - expected.normal.exposure_s).abs() < 0.001,
                        "{}: normal exposure {} != {}",
                        printer.id,
                        decoded.normal.exposure_s,
                        expected.normal.exposure_s
                    );
                    assert!(
                        (decoded.bottom.exposure_s - expected.bottom.exposure_s).abs() < 0.001,
                        "{}: bottom exposure {} != {}",
                        printer.id,
                        decoded.bottom.exposure_s,
                        expected.bottom.exposure_s
                    );
                }
                supported += 1;
            } else {
                let error = format.ensure_supported().unwrap_err().to_string();
                assert_eq!(
                    error,
                    format!(
                        "invalid data: Native .{} export is unavailable: this printer-file writer is not implemented.",
                        printer.file_format
                    )
                );
                blocked_ids.insert(printer.id.as_str());
            }
        }
        assert_eq!(supported, 196);
        let expected_blocked = database
            .printers()
            .iter()
            .filter(|printer| printer.file_format == "cxline")
            .map(|printer| printer.id.as_str())
            .collect::<BTreeSet<_>>();
        assert_eq!(blocked_ids, expected_blocked);
        assert_eq!(blocked_ids.len(), 2);
        assert_eq!(
            database
                .printers()
                .iter()
                .filter(|printer| printer.file_format == "crmaslice")
                .count(),
            12
        );
        assert_eq!(
            database
                .printers()
                .iter()
                .filter(|printer| printer.file_format == "cxline")
                .count(),
            2
        );
    }

    #[test]
    fn shuffle_slc_alternate_writes_and_reads_contours() {
        let database = PrinterDatabase::built_in().unwrap();
        for id in ["phrozen-shuffle", "phrozen-shuffle-xl"] {
            let printer = database.get(id).unwrap();
            let expected = job(printer);
            let bytes = write(&expected, printer, &OutputFormat::Slc).unwrap();
            let contours = crate::slc::read_contours(&bytes).unwrap();
            assert_eq!(contours.layers.len(), expected.layers.len(), "{id}");
            assert_eq!(contours.resolution, expected.resolution, "{id}");
            let inspected = inspect::read(&bytes).unwrap();
            assert_eq!(inspected.format, "slc", "{id}");
            assert_eq!(inspected.job.layers.len(), expected.layers.len(), "{id}");
            assert_eq!(
                inspected.job.layers[0].image.pixels, expected.layers[0].image.pixels,
                "{id}"
            );
        }
    }

    #[test]
    fn magic_dispatch_covers_binary_anycubic_and_phrozen_zip() {
        let database = PrinterDatabase::built_in().unwrap();
        for (id, expected_format) in [
            ("anycubic-photon-mono-m5", "pm5"),
            ("phrozen-shuffle-4k", "zip"),
        ] {
            let printer = database.get(id).unwrap();
            let bytes = write_native(&job(printer), printer).unwrap();
            let inspected = inspect::read(&bytes).unwrap_or_else(|error| panic!("{id}: {error}"));
            assert_eq!(inspected.format, expected_format, "{id}");
            assert!(inspected.job.layers[0].image.nonzero() > 0, "{id}");
        }
    }

    #[test]
    fn machine_aware_dispatch_uses_the_selected_printer() {
        let database = PrinterDatabase::built_in().unwrap();
        for id in [
            "elegoo-jupiter-2",
            "phrozen-sonic-mini-8k-s",
            "creality-halot-x1",
            "nova3d-whale2",
            "wanhao-d7",
        ] {
            let printer = database.get(id).unwrap();
            let mut expected = job(printer);
            expected.machine_name = "unrelated job label".into();
            let bytes =
                write_native(&expected, printer).unwrap_or_else(|error| panic!("{id}: {error}"));
            let inspected = inspect::read_for_printer(&bytes, printer)
                .unwrap_or_else(|error| panic!("{id}: {error}"));
            assert_eq!(inspected.job.layers.len(), 1, "{id}");
            assert!(inspected.job.layers[0].image.nonzero() > 0, "{id}");
            assert_ne!(inspected.job.machine_name, "unrelated job label", "{id}");
        }
    }
}
