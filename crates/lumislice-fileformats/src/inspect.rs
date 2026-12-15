use crate::{anycubic, cbddlp, ctb, ctb_encrypted};
use lumislice_core::{Error, PrintJob, Result};
use std::path::Path;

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
        _ if data.starts_with(b"PK\x03\x04") => {
            let (job, format) = anycubic::read(data)?;
            Ok(InspectedFile {
                job,
                format,
                version: None,
                encrypted: false,
            })
        }
        _ => Err(Error::Invalid(
            "Unsupported sliced printer file. Supported inspection formats: CTB v4, encrypted CTB v5, CBDDLP, PM4U, PM7, PM7M, PWSZ, PP1, and PP1M."
                .into(),
        )),
    }
}

pub fn read_path(path: &Path) -> Result<InspectedFile> {
    let data = std::fs::read(path)
        .map_err(|error| Error::Invalid(format!("failed to read {}: {error}", path.display())))?;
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
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "ctb" | "cbddlp" | "pm4u" | "pm7" | "pm7m" | "pwsz" | "pp1" | "pp1m"
            )
        })
}
