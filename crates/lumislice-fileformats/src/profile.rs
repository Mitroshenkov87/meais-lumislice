use crate::inspect;
use lumislice_core::{MachineProfile, PrinterDefaults, Result};

pub fn read_machine_profile(data: &[u8]) -> Result<MachineProfile> {
    let inspected = inspect::read(data)?;
    let has_motion = inspected.format != "cbddlp";
    let has_resin = inspected.encrypted || !matches!(inspected.format.as_str(), "ctb" | "cbddlp");
    let job = inspected.job;
    Ok(MachineProfile {
        name: job.machine_name,
        resolution: job.resolution,
        display_mm: job.display_mm,
        build_height_mm: job.machine_z_mm,
        mirror: "LCD_mirror".into(),
        file_format: inspected.format,
        format_version: inspected.version,
        encryption_required: Some(inspected.encrypted),
        defaults: PrinterDefaults {
            default_layer_height_mm: Some(job.layer_height_mm),
            default_exposure_s: Some(job.normal.exposure_s),
            default_bottom_exposure_s: Some(job.bottom.exposure_s),
            default_bottom_layers: Some(job.bottom_layers),
            default_lift_height_mm: has_motion.then_some(job.normal.lift_height_mm),
            default_lift_speed_mm_min: has_motion.then_some(job.normal.lift_speed_mm_min),
            default_retract_speed_mm_min: has_motion.then_some(job.normal.retract_speed_mm_min),
            default_light_off_delay_s: Some(job.normal.light_off_delay_s),
            default_resin_density_g_ml: has_resin.then_some(job.resin_density_g_ml),
            default_resin_cost_per_kg: has_resin.then_some(job.resin_cost_per_kg),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{anycubic, cbddlp, ctb, ctb_encrypted};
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
        assert_eq!(profile.defaults.default_lift_height_mm, None);
        assert_eq!(profile.defaults.default_resin_density_g_ml, None);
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
    fn reads_anycubic_profile() {
        let profile = read_machine_profile(&anycubic::write(&job(), "pm4u").unwrap()).unwrap();
        assert_eq!(profile.resolution, (64, 32));
        assert_eq!(profile.file_format, "pm4u");
        assert_eq!(profile.defaults.default_lift_height_mm, Some(6.0));
    }

    #[test]
    fn rejects_unknown_and_truncated_files() {
        assert!(read_machine_profile(&[0; 4]).is_err());
        assert!(read_machine_profile(&[0; 0x70]).is_err());
    }
}
