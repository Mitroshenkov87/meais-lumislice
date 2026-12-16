//! Phrozen PRZ profiles using the GOO V3 container without difference chunks.

use crate::goo;
use lumislice_core::{Error, PrintJob, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PrzProfile {
    SonicMini8KS,
    SonicMightyRevo16KMax,
}

impl PrzProfile {
    pub const ALL: [Self; 2] = [Self::SonicMini8KS, Self::SonicMightyRevo16KMax];

    pub const fn machine_name(self) -> &'static str {
        match self {
            Self::SonicMini8KS => "Sonic Mini 8K S",
            Self::SonicMightyRevo16KMax => "Sonic Mighty Revo 16K Max",
        }
    }

    pub const fn resolution(self) -> (u32, u32) {
        match self {
            Self::SonicMini8KS => (7_536, 3_240),
            Self::SonicMightyRevo16KMax => (15_104, 6_230),
        }
    }
}

pub fn profile_for_machine(machine_name: &str) -> Result<PrzProfile> {
    let normalized = machine_name
        .trim()
        .to_ascii_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let model = normalized.strip_prefix("phrozen ").unwrap_or(&normalized);
    PrzProfile::ALL
        .into_iter()
        .find(|profile| {
            let name = profile.machine_name().to_ascii_lowercase();
            name == model
        })
        .ok_or_else(|| {
            Error::Invalid(format!(
                "no authoritative PRZ profile for machine {machine_name:?}"
            ))
        })
}

pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    write_with_profile(job, profile_for_machine(&job.machine_name)?)
}

pub fn write_with_profile(job: &PrintJob, profile: PrzProfile) -> Result<Vec<u8>> {
    write_with_profile_and_machine(job, profile, &job.machine_name)
}

pub fn write_with_profile_and_machine(
    job: &PrintJob,
    _profile: PrzProfile,
    machine_name: &str,
) -> Result<Vec<u8>> {
    goo::write_v3_for_machine(job, false, true, machine_name)
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    if data.get(..4) != Some(goo::VERSION_V3.as_bytes()) {
        return Err(Error::Invalid("PRZ requires a GOO V3 container".into()));
    }
    goo::read(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::{Layer, LayerImage, LayerParams};

    fn job(profile: PrzProfile, resolution: (u32, u32), pixels: Vec<u8>) -> PrintJob {
        let params = LayerParams {
            exposure_s: 2.0,
            lift_height_mm: 3.0,
            lift_speed_mm_min: 40.0,
            retract_speed_mm_min: 180.0,
            light_off_delay_s: 0.0,
            ..LayerParams::default()
        };
        PrintJob {
            machine_name: profile.machine_name().into(),
            resolution,
            display_mm: (165.792, 71.28),
            machine_z_mm: 170.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom: params,
            normal: params,
            transition_layers: 0,
            anti_alias_level: 8,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers: vec![Layer {
                image: LayerImage {
                    width: resolution.0,
                    height: resolution.1,
                    pixels: pixels.into(),
                },
                z_mm: 0.05,
                params,
            }],
        }
    }

    #[test]
    fn selects_exactly_two_prz_profiles() {
        for profile in PrzProfile::ALL {
            assert_eq!(
                profile_for_machine(profile.machine_name()).unwrap(),
                profile
            );
            let short = profile.machine_name();
            assert_eq!(profile_for_machine(short).unwrap(), profile);
            let full = format!("Phrozen {short}");
            assert_eq!(profile_for_machine(&full).unwrap(), profile);
            let mut input = job(profile, (1, 1), vec![0]);
            input.machine_name = full.clone();
            let bytes = write(&input).unwrap();
            assert_eq!(&bytes[..4], b"V3.0");
            assert_eq!(bytes[195_318], 1);
            let decoded = read(&bytes).unwrap();
            let expected_name = if full.len() >= 32 {
                short
            } else {
                full.as_str()
            };
            assert_eq!(decoded.machine_name, expected_name);
        }
        assert_eq!(
            profile_for_machine(" PHROZEN  SONIC MINI 8K s ").unwrap(),
            PrzProfile::SonicMini8KS
        );
        assert!(profile_for_machine("Phrozen Sonic Mini 8K").is_err());
        assert!(profile_for_machine("Phrozen Sonic Mighty Revo").is_err());
    }

    #[test]
    fn prz_round_trip_uses_v3_without_difference_chunks() {
        let pixels = vec![0, 8, 8, 4];
        let job = job(PrzProfile::SonicMini8KS, (4, 1), pixels.clone());
        let bytes = write(&job).unwrap();
        assert_eq!(&bytes[..4], b"V3.0");
        assert_eq!(bytes[195_318], 1);
        let rle = goo::V3_HEADER_LEN + goo::V3_LAYER_DEF_LEN;
        assert_eq!(
            &bytes[rle..rle + 7],
            &[0x55, 0x01, 0x42, 0x08, 0x41, 0x04, 0x6F]
        );
        let decoded = read(&bytes).unwrap();
        assert_eq!(decoded.machine_name, job.machine_name);
        assert_eq!(decoded.layers[0].image.pixels.to_vec(), pixels);
        assert!(goo::read(&bytes).is_ok());
    }

    #[test]
    fn prz_rejects_unknown_profile_zero_layers_and_v5_input() {
        let mut unknown = job(PrzProfile::SonicMini8KS, (1, 1), vec![0]);
        unknown.machine_name = "Phrozen Sonic Mini 8K".into();
        assert!(write(&unknown).is_err());
        let mut empty = job(PrzProfile::SonicMini8KS, (1, 1), vec![0]);
        empty.layers.clear();
        assert!(write_with_profile(&empty, PrzProfile::SonicMini8KS).is_err());
        assert!(read(b"V5.1").is_err());
    }

    #[test]
    fn prz_full_resolution_sonic_mini_8k_s_round_trip() {
        let resolution = PrzProfile::SonicMini8KS.resolution();
        let mut pixels = vec![0u8; (resolution.0 * resolution.1) as usize];
        pixels[7] = 128;
        pixels[resolution.0 as usize + 9] = 255;
        let job = job(PrzProfile::SonicMini8KS, resolution, pixels);
        let decoded = read(&write(&job).unwrap()).unwrap();
        assert_eq!(decoded.resolution, resolution);
        let actual = decoded.layers[0].image.pixels.to_vec();
        assert_eq!(actual[7], 128);
        assert_eq!(actual[resolution.0 as usize + 9], 255);
        assert_eq!(actual.iter().filter(|&&pixel| pixel != 0).count(), 2);
    }
}
