use crate::{cbddlp, ctb, ctb_encrypted};
use lumislice_core::{Error, MachineProfile, PrinterDefaults, Result};

pub fn read_machine_profile(data: &[u8]) -> Result<MachineProfile> {
    let magic = u32_at(data, 0)?;
    match magic {
        ctb::MAGIC_CTB | ctb::MAGIC_CTB_V4 => read_ctb(data),
        cbddlp::MAGIC_CBDDLP => read_cbddlp(data),
        ctb_encrypted::MAGIC_CTB_ENCRYPTED => {
            let job = ctb_encrypted::read(
                data,
                &ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
            )?;
            Ok(MachineProfile {
                name: "Imported printer".into(),
                resolution: job.resolution,
                display_mm: job.display_mm,
                build_height_mm: job.machine_z_mm,
                mirror: "LCD_mirror".into(),
                file_format: "ctb".into(),
                format_version: Some(ctb_encrypted::VERSION),
                encryption_required: Some(true),
                defaults: PrinterDefaults {
                    default_layer_height_mm: Some(job.layer_height_mm),
                    default_exposure_s: Some(job.normal.exposure_s),
                    default_bottom_exposure_s: Some(job.bottom.exposure_s),
                    default_bottom_layers: Some(job.bottom_layers),
                    default_lift_height_mm: Some(job.normal.lift_height_mm),
                    default_lift_speed_mm_min: Some(job.normal.lift_speed_mm_min),
                    default_retract_speed_mm_min: Some(job.normal.retract_speed_mm_min),
                    default_light_off_delay_s: Some(job.normal.light_off_delay_s),
                    default_resin_density_g_ml: Some(job.resin_density_g_ml),
                    default_resin_cost_per_kg: Some(job.resin_cost_per_kg),
                },
            })
        }
        _ => Err(Error::Invalid(format!(
            "unsupported slice-file magic {magic:#010x}"
        ))),
    }
}

fn read_ctb(data: &[u8]) -> Result<MachineProfile> {
    require_header(data)?;
    Ok(MachineProfile {
        name: "Imported printer".into(),
        resolution: (u32_at(data, 0x34)?, u32_at(data, 0x38)?),
        display_mm: (f32_at(data, 0x08)?, f32_at(data, 0x0C)?),
        build_height_mm: f32_at(data, 0x10)?,
        mirror: projection_name(u32_at(data, 0x50)?),
        file_format: "ctb".into(),
        format_version: Some(u32_at(data, 0x04)?),
        encryption_required: Some(false),
        defaults: header_defaults(data, 0x20, 0x30)?,
    })
}

fn read_cbddlp(data: &[u8]) -> Result<MachineProfile> {
    require_header(data)?;
    Ok(MachineProfile {
        name: "Imported printer".into(),
        resolution: (u32_at(data, 0x30)?, u32_at(data, 0x34)?),
        display_mm: (f32_at(data, 0x08)?, f32_at(data, 0x0C)?),
        build_height_mm: f32_at(data, 0x10)?,
        mirror: projection_name(u32_at(data, 0x50)?),
        file_format: "cbddlp".into(),
        format_version: Some(u32_at(data, 0x04)?),
        encryption_required: Some(false),
        defaults: header_defaults(data, 0x1C, 0x2C)?,
    })
}

fn header_defaults(
    data: &[u8],
    layer_height: usize,
    bottom_layers: usize,
) -> Result<PrinterDefaults> {
    Ok(PrinterDefaults {
        default_layer_height_mm: Some(f32_at(data, layer_height)?),
        default_exposure_s: Some(f32_at(data, layer_height + 4)?),
        default_bottom_exposure_s: Some(f32_at(data, layer_height + 8)?),
        default_bottom_layers: Some(u32_at(data, bottom_layers)?),
        default_lift_height_mm: None,
        default_lift_speed_mm_min: None,
        default_retract_speed_mm_min: None,
        default_light_off_delay_s: Some(f32_at(data, layer_height + 12)?),
        default_resin_density_g_ml: None,
        default_resin_cost_per_kg: None,
    })
}

fn projection_name(projection: u32) -> String {
    if projection == 1 {
        "LCD_mirror".into()
    } else {
        "Normal".into()
    }
}

fn require_header(data: &[u8]) -> Result<()> {
    if data.len() < 0x70 {
        return Err(Error::Invalid("slice-file header is truncated".into()));
    }
    Ok(())
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or_else(|| Error::Invalid(format!("slice-file field at {offset:#x} is truncated")))?;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

fn f32_at(data: &[u8], offset: usize) -> Result<f32> {
    let value = f32::from_bits(u32_at(data, offset)?);
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Invalid(format!(
            "slice-file field at {offset:#x} is not finite"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::{Layer, LayerImage, LayerParams, PrintJob};

    fn job() -> PrintJob {
        let params = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.5,
            ..LayerParams::default()
        };
        PrintJob {
            machine_name: "Demo".into(),
            resolution: (64, 32),
            display_mm: (12.8, 6.4),
            machine_z_mm: 20.0,
            layer_height_mm: 0.05,
            bottom_layers: 2,
            bottom: params,
            normal: params,
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 1,
            layers: vec![Layer {
                image: LayerImage::new(64, 32),
                z_mm: 0.05,
                params,
            }],
        }
    }

    #[test]
    fn reads_ctb_profile() {
        let profile = read_machine_profile(&ctb::write(&job()).unwrap()).unwrap();
        assert_eq!(profile.resolution, (64, 32));
        assert_eq!(profile.display_mm, (12.8, 6.4));
        assert_eq!(profile.build_height_mm, 20.0);
        assert_eq!(profile.format_version, Some(4));
        assert_eq!(profile.encryption_required, Some(false));
    }

    #[test]
    fn reads_cbddlp_profile() {
        let profile = read_machine_profile(&cbddlp::write(&job()).unwrap()).unwrap();
        assert_eq!(profile.resolution, (64, 32));
        assert_eq!(profile.file_format, "cbddlp");
        assert_eq!(profile.format_version, Some(2));
    }

    #[test]
    fn reads_encrypted_ctb_profile() {
        let bytes = ctb_encrypted::write(
            &job(),
            &ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
        )
        .unwrap();
        let profile = read_machine_profile(&bytes).unwrap();
        assert_eq!(profile.resolution, (64, 32));
        assert_eq!(profile.format_version, Some(5));
        assert_eq!(profile.encryption_required, Some(true));
    }

    #[test]
    fn rejects_unknown_and_truncated_files() {
        assert!(read_machine_profile(&[0; 4]).is_err());
        assert!(read_machine_profile(&[0; 0x70]).is_err());
    }
}
