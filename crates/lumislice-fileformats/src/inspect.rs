use crate::{
    anycubic, anycubic_binary, cbddlp, chitubox_zip, ctb, ctb_encrypted, cws, cxdlp, cxdlpv4, fdg,
    fhd, goo, lgs, photon, photons, phz, prz, qdt, qdx, slc, svgx, wow,
};
use lumislice_core::{Error, PrintJob, Printer, Result};
use std::path::Path;

pub const SLICED_FILE_EXTENSIONS: &[&str] = &[
    "ctb",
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
    "crmaslice",
    "svgx",
    "wow",
    "fhd",
    "qdx",
    "qdt",
    "slc",
];

#[derive(Clone, Debug)]
pub struct InspectedFile {
    pub job: PrintJob,
    pub format: String,
    pub version: Option<u32>,
    pub encrypted: bool,
}

pub fn read(data: &[u8]) -> Result<InspectedFile> {
    let magic = data
        .get(..4)
        .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()));
    match magic {
        Some(ctb::MAGIC_CTB | ctb::MAGIC_CTB_V4) => Ok(InspectedFile {
            version: Some(field_u32(data, 4)?),
            job: ctb::read(data)?,
            format: "ctb".into(),
            encrypted: false,
        }),
        Some(cbddlp::MAGIC_CBDDLP) if looks_like_photon(data) => Ok(InspectedFile {
            version: Some(field_u32(data, 4)?),
            job: photon::read(data)?,
            format: "photon".into(),
            encrypted: false,
        }),
        Some(cbddlp::MAGIC_CBDDLP) => Ok(InspectedFile {
            version: Some(field_u32(data, 4)?),
            job: cbddlp::read(data)?,
            format: "cbddlp".into(),
            encrypted: false,
        }),
        Some(ctb_encrypted::MAGIC_CTB_ENCRYPTED) => Ok(InspectedFile {
            version: Some(field_u32(data, 0x10)?),
            job: ctb_encrypted::read(
                data,
                &ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
            )?,
            format: "ctb".into(),
            encrypted: true,
        }),
        Some(phz::MAGIC_PHZ) => Ok(plain(phz::read(data)?, "phz")),
        Some(fdg::MAGIC) => Ok(plain(fdg::read(data)?, "fdg")),
        _ if data.starts_with(anycubic_binary::MAGIC) => {
            let (job, format) = anycubic_binary::read_auto(data)?;
            Ok(InspectedFile {
                job,
                format,
                version: Some(anycubic_binary::file_version(data)?),
                encrypted: false,
            })
        }
        _ if data.starts_with(b"PK\x03\x04") => read_zip(data),
        _ if data.starts_with(b"-SLCVER 2.0") => Ok(InspectedFile {
            job: slc::read(data)?,
            format: "slc".into(),
            version: Some(2),
            encrypted: false,
        }),
        _ if data.get(4..13) == Some(cxdlp::MAGIC)
            && data.get(13..15) == Some(cxdlpv4::VERSION.to_be_bytes().as_slice()) => Ok(InspectedFile {
            job: cxdlpv4::read(data)?,
            format: "cxdlpv4".into(),
            version: Some(u32::from(cxdlpv4::VERSION)),
            encrypted: false,
        }),
        _ if data.get(4..13) == Some(cxdlp::MAGIC) => Ok(InspectedFile {
            job: cxdlp::read(data)?,
            format: "cxdlp".into(),
            version: Some(u32::from(cxdlp::VERSION)),
            encrypted: false,
        }),
        _ if data.starts_with(lgs::MAGIC) => {
            let (job, format) = lgs::read(data)?;
            Ok(plain(job, format))
        }
        _ if data.starts_with(goo::VERSION_V3.as_bytes())
            || data.starts_with(b"V5.0")
            || data.starts_with(b"V5.1")
            || data.starts_with(b"V5.2") =>
        {
            let job = goo::read(data)?;
            let format = if prz::profile_for_machine(&job.machine_name).is_ok() {
                "prz"
            } else {
                "goo"
            };
            Ok(plain(job, format))
        }
        _ if data.starts_with(&[0, 0, 0, 2, 0, 49]) => Ok(plain(photons::read(data)?, "photons")),
        _ if data.starts_with(svgx::IDENTIFIER) => Ok(plain(svgx::read(data)?, "svgx")),
        _ if data.starts_with(b"JieHe,") && qdt::is_qdt(data) => {
            Ok(plain(qdt::read(data)?, "qdt"))
        }
        _ if data.starts_with(b"JieHe,") => Ok(plain(qdx::read(data)?, "qdx")),
        _ if data.starts_with(b"G21;\nG91;\nM17;\nM106 S0;\nG28 Z0;\n;W:1920;\n;H:1080;\n") => {
            Ok(plain(fhd::read(data)?, "fhd"))
        }
        _ if data.starts_with(b"G21;\nG91;\nM17;\nM106 S0;\nG28 Z0;\n;W:854;\n;H:480;\n") => {
            Ok(plain(wow::read(data)?, "wow"))
        }
        _ => Err(Error::Invalid(
            "Unsupported sliced printer file. The file does not match any implemented printer-format reader."
                .into(),
        )),
    }
}

pub fn read_for_printer(data: &[u8], printer: &Printer) -> Result<InspectedFile> {
    match crate::output::OutputFormat::native(printer) {
        crate::output::OutputFormat::Cws => {
            let machine = cws::CwsMachine::from_printer_id(&printer.id).ok_or_else(|| {
                Error::Invalid(format!("no CWS reader profile for {}", printer.id))
            })?;
            Ok(plain(cws::read(data, machine)?, "cws"))
        }
        crate::output::OutputFormat::Zip | crate::output::OutputFormat::Crmaslice => {
            let machine =
                chitubox_zip::ZipMachine::from_printer_id(&printer.id).ok_or_else(|| {
                    Error::Invalid(format!("no printer ZIP reader profile for {}", printer.id))
                })?;
            let format = if machine.is_carima() {
                "crmaslice"
            } else {
                "zip"
            };
            Ok(plain(chitubox_zip::read(data, machine)?, format))
        }
        crate::output::OutputFormat::AnycubicBinary(suffix) => Ok(InspectedFile {
            version: Some(anycubic_binary::file_version(data)?),
            job: anycubic_binary::read(data, suffix)?,
            format: suffix.into(),
            encrypted: false,
        }),
        crate::output::OutputFormat::Photon => Ok(InspectedFile {
            version: Some(field_u32(data, 4)?),
            job: photon::read(data)?,
            format: "photon".into(),
            encrypted: false,
        }),
        _ => read(data),
    }
}

fn read_zip(data: &[u8]) -> Result<InspectedFile> {
    if let Ok((job, format)) = anycubic::read(data) {
        return Ok(plain(job, format));
    }
    if let Ok(job) = cws::read_auto(data) {
        return Ok(plain(job, "cws"));
    }
    chitubox_zip::read_auto(data)
        .map(|job| {
            let format = if job.machine_name.starts_with("Carima ") {
                "crmaslice"
            } else {
                "zip"
            };
            plain(job, format)
        })
        .map_err(|_| Error::Invalid("ZIP archive is not a supported sliced printer file".into()))
}

fn looks_like_photon(data: &[u8]) -> bool {
    data.get(0x3C..0x40)
        .is_some_and(|bytes| bytes == 0x70_u32.to_le_bytes())
}

fn plain(job: PrintJob, format: impl Into<String>) -> InspectedFile {
    InspectedFile {
        job,
        format: format.into(),
        version: None,
        encrypted: false,
    }
}

pub fn read_path(path: &Path) -> Result<InspectedFile> {
    let data = std::fs::read(path)
        .map_err(|error| Error::Invalid(format!("failed to read {}: {error}", path.display())))?;
    if let Some(suffix) = path
        .extension()
        .and_then(|extension| extension.to_str())
        .and_then(|extension| {
            match crate::output::OutputFormat::parse(&extension.to_ascii_lowercase()) {
                crate::output::OutputFormat::AnycubicBinary(suffix) => Some(suffix),
                _ => None,
            }
        })
    {
        return Ok(InspectedFile {
            version: Some(anycubic_binary::file_version(&data)?),
            job: anycubic_binary::read(&data, suffix)?,
            format: suffix.into(),
            encrypted: false,
        });
    }
    read(&data)
}

fn field_u32(data: &[u8], offset: usize) -> Result<u32> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or_else(|| Error::Invalid("sliced-file version field is truncated".into()))?;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

pub fn is_supported_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            SLICED_FILE_EXTENSIONS
                .iter()
                .any(|supported| extension.eq_ignore_ascii_case(supported))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_filter_covers_every_implemented_file_suffix() {
        for format in crate::output::IMPLEMENTED_FORMATS {
            let expected = if *format == "ctb-encrypted" {
                "ctb"
            } else {
                format
            };
            assert!(
                SLICED_FILE_EXTENSIONS.contains(&expected),
                "missing {expected}"
            );
            assert!(is_supported_path(Path::new(&format!("job.{expected}"))));
        }
        assert!(is_supported_path(Path::new("job.qdt")));
        assert!(is_supported_path(Path::new("job.slc")));
        assert!(is_supported_path(Path::new("job.crmaslice")));
    }
}
