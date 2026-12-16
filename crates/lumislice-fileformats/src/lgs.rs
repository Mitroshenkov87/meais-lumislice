//! Longer Orange LGS/LGS30/LGS4K reader and writer.

use crate::ctb;
use byteorder::{BigEndian, LittleEndian, WriteBytesExt};
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use std::io::Write;

pub const FORMATS: &[&str] = &["lgs", "lgs30", "lgs4k"];
pub const MAGIC: &[u8; 8] = b"Longer3D";
const HEADER_LEN: usize = 0xB4;
const PREVIEW_SIZE: (u32, u32) = (120, 150);
const MAGIC_KEY: u32 = 34;

#[derive(Clone, Copy)]
struct Profile {
    suffix: &'static str,
    model: u32,
    machine_z_mm: f32,
    machine_name: &'static str,
}

const ORANGE_10: Profile = Profile {
    suffix: "lgs",
    model: 10,
    machine_z_mm: 140.0,
    machine_name: "Imported Longer Orange 10",
};
const ORANGE_30: Profile = Profile {
    suffix: "lgs30",
    model: 30,
    machine_z_mm: 170.0,
    machine_name: "Imported Longer Orange 30",
};
const ORANGE_4K: Profile = Profile {
    suffix: "lgs4k",
    model: 4500,
    machine_z_mm: 190.0,
    machine_name: "Imported Longer Orange 4K",
};

pub fn encode_layer_rle(pixels: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(pixels.len() / 32 + 1);
    let mut index = 0;
    while index < pixels.len() {
        let color = pixels[index] & 0xF0;
        let mut run = 1_usize;
        while index + run < pixels.len() && pixels[index + run] & 0xF0 == color {
            run += 1;
        }
        let start = output.len();
        let mut remaining = run;
        while remaining > 0 {
            output.push(color | (remaining & 0x0F) as u8);
            remaining >>= 4;
        }
        output[start..].reverse();
        index += run;
    }
    output
}

pub fn decode_layer_rle(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let mut output = Vec::with_capacity(expected.min(1024 * 1024));
    let mut index = 0;
    while index < data.len() {
        let color_code = data[index] >> 4;
        let mut run = 0_usize;
        while index < data.len() && data[index] >> 4 == color_code {
            run = run
                .checked_mul(16)
                .and_then(|value| value.checked_add((data[index] & 0x0F) as usize))
                .ok_or_else(|| Error::Invalid("LGS run length overflow".into()))?;
            index += 1;
        }
        if run == 0 {
            return Err(Error::Invalid("LGS RLE contains a zero-length run".into()));
        }
        if output
            .len()
            .checked_add(run)
            .is_none_or(|length| length > expected)
        {
            return Err(Error::Invalid(
                "LGS RLE exceeds the layer dimensions".into(),
            ));
        }
        let color = (color_code << 4) | color_code;
        output.extend(std::iter::repeat_n(color, run));
    }
    if output.len() != expected {
        return Err(Error::Invalid(format!(
            "LGS RLE produced {} pixels, expected {expected}",
            output.len()
        )));
    }
    Ok(output)
}

pub fn write(job: &PrintJob, suffix: &str) -> Result<Vec<u8>> {
    let profile = profile_for_suffix(suffix).ok_or_else(|| {
        Error::Invalid(format!(
            "unsupported Longer suffix .{suffix}; supported formats: {}",
            FORMATS.join(", ")
        ))
    })?;
    if job.layers.is_empty() {
        return Err(Error::Invalid(
            "LGS output requires at least one layer".into(),
        ));
    }
    let layer_count = u32::try_from(job.layers.len())
        .map_err(|_| Error::Invalid("LGS layer count exceeds u32::MAX".into()))?;
    let expected = pixel_count(job.resolution.0, job.resolution.1)?;
    if job.display_mm.0 <= 0.0
        || job.display_mm.1 <= 0.0
        || !job.display_mm.0.is_finite()
        || !job.display_mm.1.is_finite()
    {
        return Err(Error::Invalid(
            "LGS display dimensions must be positive".into(),
        ));
    }
    if job.layer_height_mm <= 0.0 || !job.layer_height_mm.is_finite() {
        return Err(Error::Invalid("LGS layer height must be positive".into()));
    }
    let exposure_ms = milliseconds(job.normal.exposure_s, "LGS normal exposure")?;
    let bottom_exposure_ms = milliseconds(job.bottom.exposure_s, "LGS bottom exposure")?;
    let delay_ms = milliseconds(job.normal.light_off_delay_s, "LGS normal delay")?;
    let bottom_delay_ms = milliseconds(job.bottom.light_off_delay_s, "LGS bottom delay")?;
    let bottom_height = job.bottom_layers as f32 * job.layer_height_mm;
    finite(bottom_height, "LGS bottom height")?;
    for (value, name) in [
        (job.bottom.lift_height_mm, "LGS bottom lift height"),
        (job.normal.lift_height_mm, "LGS normal lift height"),
        (job.normal.lift_speed_mm_min, "LGS normal lift speed"),
        (job.bottom.lift_speed_mm_min, "LGS bottom lift speed"),
    ] {
        finite(value, name)?;
    }

    let rotate = profile.model == ORANGE_4K.model;
    let mut encoded = Vec::with_capacity(job.layers.len());
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if (layer.image.width, layer.image.height) != job.resolution {
            return Err(Error::Invalid(format!(
                "LGS layer {index} dimensions do not match the job resolution"
            )));
        }
        let pixels = layer.image.pixels.to_vec();
        let rle = if rotate {
            encode_layer_rle(&rotate_clockwise(
                &pixels,
                job.resolution.0 as usize,
                job.resolution.1 as usize,
            ))
        } else {
            encode_layer_rle(&pixels)
        };
        debug_assert_eq!(pixels.len(), expected);
        encoded.push(rle);
    }

    let preview = ctb::project_preview(&job.layers, job.resolution, PREVIEW_SIZE);
    let mut output = Vec::new();
    output.write_all(MAGIC)?;
    output.write_u32::<LittleEndian>(1)?;
    output.write_u32::<LittleEndian>(1)?;
    output.write_u32::<LittleEndian>(profile.model)?;
    output.write_u32::<LittleEndian>(0)?;
    output.write_u32::<LittleEndian>(MAGIC_KEY)?;
    output.write_f32::<LittleEndian>(job.resolution.0 as f32 / job.display_mm.0)?;
    output.write_f32::<LittleEndian>(job.resolution.1 as f32 / job.display_mm.1)?;
    output.write_f32::<LittleEndian>(job.resolution.0 as f32)?;
    output.write_f32::<LittleEndian>(job.resolution.1 as f32)?;
    output.write_f32::<LittleEndian>(job.layer_height_mm)?;
    output.write_f32::<LittleEndian>(exposure_ms)?;
    output.write_f32::<LittleEndian>(bottom_exposure_ms)?;
    output.write_f32::<LittleEndian>(10.0)?;
    output.write_f32::<LittleEndian>(delay_ms)?;
    output.write_f32::<LittleEndian>(bottom_delay_ms)?;
    output.write_f32::<LittleEndian>(bottom_height)?;
    output.write_f32::<LittleEndian>(0.6)?;
    output.write_f32::<LittleEndian>(job.bottom.lift_height_mm)?;
    output.write_f32::<LittleEndian>(job.normal.lift_height_mm)?;
    output.write_f32::<LittleEndian>(job.normal.lift_speed_mm_min)?;
    output.write_f32::<LittleEndian>(job.normal.lift_speed_mm_min)?;
    output.write_f32::<LittleEndian>(job.bottom.lift_speed_mm_min)?;
    output.write_f32::<LittleEndian>(job.bottom.lift_speed_mm_min)?;
    for value in [
        5.0, 60.0, 10.0, 600.0, 600.0, 2.0, 0.2, 60.0, 1.0, 6.0, 150.0, 1001.0,
    ] {
        output.write_f32::<LittleEndian>(value)?;
    }
    output.write_f32::<LittleEndian>(profile.machine_z_mm)?;
    output.write_u32::<LittleEndian>(0)?;
    output.write_u32::<LittleEndian>(0)?;
    output.write_u32::<LittleEndian>(0)?;
    output.write_u32::<LittleEndian>(layer_count)?;
    output.write_u32::<LittleEndian>(4)?;
    output.write_u32::<LittleEndian>(PREVIEW_SIZE.0)?;
    output.write_u32::<LittleEndian>(PREVIEW_SIZE.1)?;
    debug_assert_eq!(output.len(), HEADER_LEN);
    for pixel in preview {
        output.write_u16::<BigEndian>(pixel)?;
    }
    for rle in encoded {
        output
            .write_u32::<LittleEndian>(u32::try_from(rle.len()).map_err(|_| {
                Error::Invalid("LGS encoded layer exceeds u32::MAX bytes".into())
            })?)?;
        output.write_all(&rle)?;
    }
    Ok(output)
}

pub fn read(data: &[u8]) -> Result<(PrintJob, String)> {
    if bytes_at(data, 0, 8, "LGS signature")? != MAGIC {
        return Err(Error::Invalid("not an LGS container".into()));
    }
    bytes_at(data, 0, HEADER_LEN, "LGS header")?;
    if u32_at(data, 0x18)? != MAGIC_KEY {
        return Err(Error::Invalid("invalid LGS magic key".into()));
    }
    let model = u32_at(data, 0x10)?;
    let profile = match model {
        10 => ORANGE_10,
        30 => ORANGE_30,
        4000 | 4500 => ORANGE_4K,
        _ => {
            return Err(Error::Invalid(format!(
                "unsupported Longer printer model {model}"
            )));
        }
    };
    let resolution = (
        resolution_component(f32_at(data, 0x24)?, "LGS resolution X")?,
        resolution_component(f32_at(data, 0x28)?, "LGS resolution Y")?,
    );
    let expected = pixel_count(resolution.0, resolution.1)?;
    let layer_count = u32_at(data, 0xA4)? as usize;
    if layer_count == 0 {
        return Err(Error::Invalid("LGS file contains no layers".into()));
    }
    let preview_width = u32_at(data, 0xAC)?;
    let preview_height = u32_at(data, 0xB0)?;
    let preview_pixels = preview_width
        .checked_mul(preview_height)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| Error::Invalid("invalid LGS preview dimensions".into()))?;
    let preview_bytes = preview_pixels
        .checked_mul(2)
        .ok_or_else(|| Error::Invalid("LGS preview size overflow".into()))?;
    let mut cursor = HEADER_LEN;
    bytes_at(data, cursor, preview_bytes, "LGS preview")?;
    cursor = cursor
        .checked_add(preview_bytes)
        .ok_or_else(|| Error::Invalid("LGS layer offset overflow".into()))?;

    let layer_height_mm = f32_at(data, 0x2C)?;
    if layer_height_mm <= 0.0 {
        return Err(Error::Invalid("LGS layer height must be positive".into()));
    }
    let pixels_per_mm = (f32_at(data, 0x1C)?, f32_at(data, 0x20)?);
    if pixels_per_mm.0 <= 0.0 || pixels_per_mm.1 <= 0.0 {
        return Err(Error::Invalid("LGS pixel pitch must be positive".into()));
    }
    let normal = LayerParams {
        exposure_s: f32_at(data, 0x30)? / 1000.0,
        light_off_delay_s: f32_at(data, 0x3C)? / 1000.0,
        lift_height_mm: f32_at(data, 0x50)?,
        lift_speed_mm_min: f32_at(data, 0x54)?,
        retract_speed_mm_min: f32_at(data, 0x54)?,
        ..LayerParams::default()
    };
    let bottom = LayerParams {
        exposure_s: f32_at(data, 0x34)? / 1000.0,
        light_off_delay_s: f32_at(data, 0x40)? / 1000.0,
        lift_height_mm: f32_at(data, 0x4C)?,
        lift_speed_mm_min: f32_at(data, 0x5C)?,
        ..normal
    };
    let bottom_ratio = f32_at(data, 0x44)? / layer_height_mm;
    if bottom_ratio < 0.0 || bottom_ratio > u32::MAX as f32 || !bottom_ratio.is_finite() {
        return Err(Error::Invalid("invalid LGS bottom layer height".into()));
    }
    let bottom_layers = bottom_ratio.round() as u32;
    let rotate = model == 4000 || model == 4500;
    let mut layers = Vec::with_capacity(layer_count.min(data.len() / 5));
    for index in 0..layer_count {
        let data_len = u32_at(data, cursor)? as usize;
        cursor = cursor
            .checked_add(4)
            .ok_or_else(|| Error::Invalid("LGS layer offset overflow".into()))?;
        let rle = bytes_at(data, cursor, data_len, "LGS layer RLE")?;
        cursor = cursor
            .checked_add(data_len)
            .ok_or_else(|| Error::Invalid("LGS layer offset overflow".into()))?;
        let decoded = decode_layer_rle(rle, expected)?;
        let pixels = if rotate {
            rotate_counterclockwise(&decoded, resolution.0 as usize, resolution.1 as usize)
        } else {
            decoded
        };
        layers.push(Layer {
            image: LayerImage {
                width: resolution.0,
                height: resolution.1,
                pixels: pixels.into(),
            },
            z_mm: (index + 1) as f32 * layer_height_mm,
            params: if index < bottom_layers as usize {
                bottom
            } else {
                normal
            },
        });
    }
    Ok((
        PrintJob {
            machine_name: profile.machine_name.into(),
            resolution,
            display_mm: (
                resolution.0 as f32 / pixels_per_mm.0,
                resolution.1 as f32 / pixels_per_mm.1,
            ),
            machine_z_mm: f32_at(data, 0x94)?,
            layer_height_mm,
            bottom_layers,
            bottom,
            normal,
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers,
        },
        profile.suffix.into(),
    ))
}

fn profile_for_suffix(suffix: &str) -> Option<Profile> {
    match suffix {
        "lgs" => Some(ORANGE_10),
        "lgs30" => Some(ORANGE_30),
        "lgs4k" => Some(ORANGE_4K),
        _ => None,
    }
}

fn rotate_clockwise(pixels: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut rotated = vec![0; pixels.len()];
    for y in 0..height {
        for x in 0..width {
            rotated[x * height + (height - 1 - y)] = pixels[y * width + x];
        }
    }
    rotated
}

fn rotate_counterclockwise(pixels: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut original = vec![0; pixels.len()];
    for y in 0..height {
        for x in 0..width {
            original[y * width + x] = pixels[x * height + (height - 1 - y)];
        }
    }
    original
}

fn milliseconds(value: f32, name: &str) -> Result<f32> {
    let converted = value * 1000.0;
    finite(converted, name)?;
    Ok(converted)
}

fn resolution_component(value: f32, name: &str) -> Result<u32> {
    if value.is_finite() && value > 0.0 && value.fract() == 0.0 && value <= u32::MAX as f32 {
        Ok(value as u32)
    } else {
        Err(Error::Invalid(format!("invalid {name}")))
    }
}

fn pixel_count(width: u32, height: u32) -> Result<usize> {
    width
        .checked_mul(height)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| Error::Invalid(format!("invalid LGS resolution {width}x{height}")))
}

fn bytes_at<'a>(data: &'a [u8], offset: usize, len: usize, name: &str) -> Result<&'a [u8]> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| Error::Invalid(format!("{name} range overflow")))?;
    data.get(offset..end)
        .ok_or_else(|| Error::Invalid(format!("{name} is outside the file")))
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes_at(data, offset, 4, "LGS field")?.try_into().unwrap(),
    ))
}

fn f32_at(data: &[u8], offset: usize) -> Result<f32> {
    let value = f32::from_bits(u32_at(data, offset)?);
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Invalid(format!(
            "LGS field at {offset:#x} is not finite"
        )))
    }
}

fn finite(value: f32, name: &str) -> Result<()> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(Error::Invalid(format!("{name} is not finite")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job_with_size(width: u32, height: u32) -> PrintJob {
        let normal = LayerParams {
            exposure_s: 8.0,
            lift_height_mm: 2.0,
            lift_speed_mm_min: 150.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 1.0,
            ..LayerParams::default()
        };
        let bottom = LayerParams {
            exposure_s: 80.0,
            lift_height_mm: 4.0,
            lift_speed_mm_min: 60.0,
            light_off_delay_s: 2.0,
            ..normal
        };
        let pixels = (0..width * height)
            .map(|index| (index % 16 * 16) as u8)
            .collect::<Vec<_>>();
        PrintJob {
            machine_name: "Longer".into(),
            resolution: (width, height),
            display_mm: (68.04, 120.96),
            machine_z_mm: 1.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom,
            normal,
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers: vec![
                Layer {
                    image: LayerImage {
                        width,
                        height,
                        pixels: pixels.into(),
                    },
                    z_mm: 0.05,
                    params: bottom,
                },
                Layer {
                    image: LayerImage::new(width, height),
                    z_mm: 0.1,
                    params: normal,
                },
            ],
        }
    }

    fn quantized(pixels: &[u8]) -> Vec<u8> {
        pixels
            .iter()
            .map(|pixel| {
                let nibble = pixel >> 4;
                (nibble << 4) | nibble
            })
            .collect()
    }

    #[test]
    fn layer_known_bytes_and_long_runs() {
        assert_eq!(encode_layer_rle(&[0; 16]), [0x01, 0x00]);
        assert_eq!(encode_layer_rle(&[255; 17]), [0xF1, 0xF1]);
        assert_eq!(encode_layer_rle(&[255; 5000]), [0xF1, 0xF3, 0xF8, 0xF8]);
        assert_eq!(encode_layer_rle(&[0x12, 0x12, 0x34]), [0x12, 0x31]);
        assert_eq!(decode_layer_rle(&[0x01, 0x00], 16).unwrap(), vec![0; 16]);
        assert_eq!(
            decode_layer_rle(&[0xF1, 0xF3, 0xF8, 0xF8], 5000).unwrap(),
            vec![255; 5000]
        );
        assert_eq!(decode_layer_rle(&[0x11, 0x12], 18).unwrap(), vec![0x11; 18]);
    }

    #[test]
    fn layer_round_trip_grayscale_and_rejects_damage() {
        let pixels = (0..8192)
            .map(|index| ((index * 29) & 0xFF) as u8)
            .collect::<Vec<_>>();
        let encoded = encode_layer_rle(&pixels);
        assert_eq!(
            decode_layer_rle(&encoded, pixels.len()).unwrap(),
            quantized(&pixels)
        );
        assert!(decode_layer_rle(&encoded[..encoded.len() - 1], pixels.len()).is_err());
        assert!(decode_layer_rle(&[0], 1).is_err());
        assert!(decode_layer_rle(&[0x02], 1).is_err());
        assert!(decode_layer_rle(&[0x0F; 40], usize::MAX).is_err());
    }

    #[test]
    fn rotation_known_bytes() {
        let pixels = [1, 2, 3, 4, 5, 6];
        assert_eq!(rotate_clockwise(&pixels, 3, 2), [4, 1, 5, 2, 6, 3]);
        assert_eq!(rotate_counterclockwise(&[4, 1, 5, 2, 6, 3], 3, 2), pixels);
    }

    #[test]
    fn suffix_policy_headers_previews_and_round_trip() {
        for (suffix, model, machine_z) in [
            ("lgs", 10, 140.0),
            ("lgs30", 30, 170.0),
            ("lgs4k", 4500, 190.0),
        ] {
            let job = job_with_size(4, 3);
            let bytes = write(&job, suffix).unwrap();
            assert_eq!(&bytes[..8], MAGIC);
            assert_eq!(u32_at(&bytes, 0x10).unwrap(), model);
            assert_eq!(u32_at(&bytes, 0x18).unwrap(), MAGIC_KEY);
            assert_eq!(f32_at(&bytes, 0x94).unwrap(), machine_z);
            assert_eq!(f32_at(&bytes, 0x30).unwrap(), 8000.0);
            assert_eq!(f32_at(&bytes, 0x34).unwrap(), 80000.0);
            assert_eq!(u32_at(&bytes, 0xA4).unwrap(), 2);
            assert_eq!(u32_at(&bytes, 0xAC).unwrap(), 120);
            assert_eq!(u32_at(&bytes, 0xB0).unwrap(), 150);
            assert_eq!(bytes.len() > HEADER_LEN + 120 * 150 * 2, true);
            let (decoded, decoded_suffix) = read(&bytes).unwrap();
            assert_eq!(decoded_suffix, suffix);
            assert_eq!(decoded.resolution, job.resolution);
            assert_eq!(decoded.machine_z_mm, machine_z);
            assert_eq!(decoded.bottom_layers, 1);
            assert_eq!(decoded.layers[0].params.exposure_s, 80.0);
            assert_eq!(decoded.layers[1].params.exposure_s, 8.0);
            assert_eq!(
                decoded.layers[0].image.pixels.to_vec(),
                quantized(&job.layers[0].image.pixels.to_vec())
            );
        }
    }

    #[test]
    fn rejects_unknown_suffix_zero_layers_truncation_and_bad_headers() {
        let job = job_with_size(4, 3);
        for suffix in ["lgs120", "LGS", "fdg", ""] {
            assert!(write(&job, suffix).is_err());
        }
        let mut empty = job_with_size(4, 3);
        empty.layers.clear();
        assert!(write(&empty, "lgs").is_err());
        let bytes = write(&job, "lgs4k").unwrap();
        for length in [0, 8, HEADER_LEN - 1, HEADER_LEN + 10, bytes.len() - 1] {
            assert!(read(&bytes[..length]).is_err());
        }
        let mut damaged = bytes.clone();
        damaged[0] = 0;
        assert!(read(&damaged).is_err());
        let mut damaged = bytes.clone();
        damaged[0x10..0x14].copy_from_slice(&120_u32.to_le_bytes());
        assert!(read(&damaged).is_err());
        let mut damaged = bytes.clone();
        damaged[0x18..0x1C].copy_from_slice(&0_u32.to_le_bytes());
        assert!(read(&damaged).is_err());
        let mut damaged = bytes.clone();
        damaged[0x24..0x28].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(read(&damaged).is_err());
        let mut damaged = bytes.clone();
        damaged[0xA4..0xA8].copy_from_slice(&0_u32.to_le_bytes());
        assert!(read(&damaged).is_err());
        let mut damaged = bytes.clone();
        damaged[0xA4..0xA8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&damaged).is_err());
        let mut damaged = bytes.clone();
        damaged[0xAC..0xB0].copy_from_slice(&u32::MAX.to_le_bytes());
        damaged[0xB0..0xB4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&damaged).is_err());
        let layer_offset = HEADER_LEN + 120 * 150 * 2;
        let mut damaged = bytes;
        damaged[layer_offset..layer_offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&damaged).is_err());
    }

    #[test]
    fn representative_full_resolution_4k_layer() {
        let mut job = job_with_size(6480, 3840);
        job.layers.truncate(1);
        let mut image = LayerImage::new(6480, 3840);
        for (index, value) in [(0, 255), (1, 128), (6480, 96), (6480 * 3840 - 1, 48)] {
            image.pixels[index] = value;
        }
        job.layers[0].image = image;
        let expected = quantized(&job.layers[0].image.pixels.to_vec());
        let (decoded, suffix) = read(&write(&job, "lgs4k").unwrap()).unwrap();
        assert_eq!(suffix, "lgs4k");
        assert_eq!(decoded.resolution, (6480, 3840));
        assert_eq!(decoded.layers[0].image.pixels.len(), 6480 * 3840);
        assert_eq!(decoded.layers[0].image.pixels.to_vec(), expected);
    }
}
