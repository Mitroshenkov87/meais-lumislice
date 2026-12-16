//! Anycubic Photon S reader and writer. Numeric fields are big-endian;
//! preview words and layer run bytes use their own on-disk representations.

use crate::ctb;
use byteorder::{BigEndian, WriteBytesExt};
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use std::io::Write;

pub const TAG1: u32 = 2;
pub const TAG2: u16 = 49;

const HEADER_LEN: usize = 98;
const PREVIEW_SIZE: (u32, u32) = (224, 168);
const LAYER_DEF_LEN: usize = 28;
const LAYER_TAG: u32 = 44_944;
const LAYER_TRAILER: u32 = 2_684_702_720;
const MAX_RUN: usize = 128;

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

fn reverse_bits(mut value: u8) -> u8 {
    value = value.rotate_left(4);
    value = ((value & 0x33) << 2) | ((value & 0xCC) >> 2);
    ((value & 0x55) << 1) | ((value & 0xAA) >> 1)
}

/// Encode thresholded pixels with a seven-bit, bit-reversed run length.
pub fn encode_rle(pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() / MAX_RUN + 1);
    let mut index = 0;
    while index < pixels.len() {
        let color = u8::from(pixels[index] > 127);
        let mut run = 1usize;
        while index + run < pixels.len() && u8::from(pixels[index + run] > 127) == color {
            run += 1;
        }
        let mut remaining = run;
        while remaining > 0 {
            let chunk = remaining.min(MAX_RUN);
            out.push(reverse_bits((chunk - 1) as u8) | color);
            remaining -= chunk;
        }
        index += run;
    }
    out
}

/// Decode a Photon S layer, allowing omitted trailing black pixels.
pub fn decode_rle(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let capacity = data
        .len()
        .checked_mul(MAX_RUN)
        .ok_or_else(|| invalid("Photon S RLE capacity overflow"))?;
    if expected > capacity {
        return Err(invalid("Photon S RLE is too short for its dimensions"));
    }
    let mut pixels = Vec::with_capacity(expected);
    for &code in data {
        let run = reverse_bits(code & 0xFE) as usize + 1;
        if pixels
            .len()
            .checked_add(run)
            .is_none_or(|end| end > expected)
        {
            return Err(invalid("Photon S RLE exceeds layer dimensions"));
        }
        let color = if code & 1 == 0 { 0 } else { 255 };
        pixels.extend(std::iter::repeat(color).take(run));
    }
    pixels.resize(expected, 0);
    Ok(pixels)
}

fn checked_resolution(resolution: (u32, u32)) -> Result<usize> {
    resolution
        .0
        .checked_mul(resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| {
            invalid(format!(
                "invalid Photon S resolution {}x{}",
                resolution.0, resolution.1
            ))
        })
}

fn validate_job(job: &PrintJob) -> Result<u32> {
    if job.layers.is_empty() {
        return Err(invalid("Photon S output requires at least one layer"));
    }
    if job.anti_alias_level != 1 {
        return Err(invalid("Photon S supports anti-alias level 1 only"));
    }
    checked_resolution(job.resolution)?;
    let count = u32::try_from(job.layers.len())
        .map_err(|_| invalid("Photon S layer count exceeds u32::MAX"))?;
    for (name, value) in [
        ("display width", job.display_mm.0),
        ("display height", job.display_mm.1),
        ("layer height", job.layer_height_mm),
        ("normal exposure", job.normal.exposure_s),
        ("bottom exposure", job.bottom.exposure_s),
        ("light-off delay", job.normal.light_off_delay_s),
        ("lift height", job.normal.lift_height_mm),
        ("lift speed", job.normal.lift_speed_mm_min),
        ("retract speed", job.normal.retract_speed_mm_min),
    ] {
        if !value.is_finite() {
            return Err(invalid(format!("Photon S {name} is not finite")));
        }
    }
    if job.layer_height_mm <= 0.0 || job.display_mm.0 <= 0.0 || job.display_mm.1 <= 0.0 {
        return Err(invalid(
            "Photon S geometry and layer height must be positive",
        ));
    }
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if (layer.image.width, layer.image.height) != job.resolution {
            return Err(invalid(format!(
                "Photon S layer {index} dimensions do not match job resolution"
            )));
        }
    }
    Ok(count)
}

pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    let layer_count = validate_job(job)?;
    let pixel_size = (job.display_mm.0 / job.resolution.0 as f32)
        .max(job.display_mm.1 / job.resolution.1 as f32);
    let pixel_size = (f64::from(pixel_size) * 1000.0).round() / 1000.0;
    let (volume, _, _) = ctb::resin_estimates(job);
    let preview = ctb::project_preview(&job.layers, job.resolution, PREVIEW_SIZE);
    let preview_len = preview
        .len()
        .checked_mul(2)
        .ok_or_else(|| invalid("Photon S preview size overflow"))?;
    let capacity = HEADER_LEN
        .checked_add(preview_len)
        .and_then(|size| size.checked_add(4))
        .ok_or_else(|| invalid("Photon S file size overflow"))?;
    let mut out = Vec::with_capacity(capacity);
    out.write_u32::<BigEndian>(TAG1)?;
    out.write_u16::<BigEndian>(TAG2)?;
    out.write_f64::<BigEndian>(pixel_size)?;
    out.write_f64::<BigEndian>(f64::from(job.layer_height_mm))?;
    out.write_f64::<BigEndian>(f64::from(job.normal.exposure_s))?;
    out.write_f64::<BigEndian>(f64::from(job.normal.light_off_delay_s))?;
    out.write_f64::<BigEndian>(f64::from(job.bottom.exposure_s))?;
    out.write_u32::<BigEndian>(job.bottom_layers)?;
    out.write_f64::<BigEndian>(f64::from(job.normal.lift_height_mm))?;
    out.write_f64::<BigEndian>(f64::from(job.normal.lift_speed_mm_min / 60.0))?;
    out.write_f64::<BigEndian>(f64::from(job.normal.retract_speed_mm_min / 60.0))?;
    out.write_f64::<BigEndian>(f64::from(volume))?;
    out.write_u32::<BigEndian>(PREVIEW_SIZE.0)?;
    out.write_u32::<BigEndian>(42)?;
    out.write_u32::<BigEndian>(PREVIEW_SIZE.1)?;
    out.write_u32::<BigEndian>(10)?;
    debug_assert_eq!(out.len(), HEADER_LEN);
    for pixel in preview {
        out.write_u16::<byteorder::LittleEndian>(pixel)?;
    }
    out.write_u32::<BigEndian>(layer_count)?;

    for layer in &job.layers {
        let encoded = encode_rle(&layer.image.pixels.to_vec());
        let data_size = encoded
            .len()
            .checked_add(4)
            .and_then(|len| len.checked_mul(8))
            .and_then(|bits| u32::try_from(bits).ok())
            .ok_or_else(|| invalid("Photon S layer payload size exceeds u32::MAX"))?;
        out.write_u32::<BigEndian>(LAYER_TAG)?;
        out.write_u32::<BigEndian>(0)?;
        out.write_u32::<BigEndian>(0)?;
        out.write_u32::<BigEndian>(job.resolution.0)?;
        out.write_u32::<BigEndian>(job.resolution.1)?;
        out.write_u32::<BigEndian>(data_size)?;
        out.write_u32::<BigEndian>(LAYER_TRAILER)?;
        out.write_all(&encoded)?;
    }
    Ok(out)
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    bytes_at(data, 0, HEADER_LEN, "Photon S header")?;
    if u32_at(data, 0)? != TAG1 || u16_at(data, 4)? != TAG2 {
        return Err(invalid("not a Photon S container"));
    }
    let pixel_size = f64_at(data, 6)?;
    let layer_height = f64_at(data, 14)?;
    let exposure = f64_at(data, 22)?;
    let light_off = f64_at(data, 30)?;
    let bottom_exposure = f64_at(data, 38)?;
    let bottom_layers = u32_at(data, 46)?;
    let lift_height = f64_at(data, 50)?;
    let lift_speed = f64_at(data, 58)?;
    let retract_speed = f64_at(data, 66)?;
    let preview_width = u32_at(data, 82)?;
    let preview_height = u32_at(data, 90)?;
    if pixel_size <= 0.0 || layer_height <= 0.0 {
        return Err(invalid(
            "Photon S pixel size and layer height must be positive",
        ));
    }
    let preview_pixels = (preview_width as usize)
        .checked_mul(preview_height as usize)
        .filter(|count| *count > 0)
        .ok_or_else(|| invalid("invalid Photon S preview dimensions"))?;
    let preview_len = preview_pixels
        .checked_mul(2)
        .ok_or_else(|| invalid("Photon S preview size overflow"))?;
    bytes_at(data, HEADER_LEN, preview_len, "Photon S preview")?;
    let count_offset = HEADER_LEN
        .checked_add(preview_len)
        .ok_or_else(|| invalid("Photon S layer count offset overflow"))?;
    let layer_count = u32_at(data, count_offset)? as usize;
    if layer_count == 0 {
        return Err(invalid("Photon S file contains zero layers"));
    }
    let definitions_offset = count_offset
        .checked_add(4)
        .ok_or_else(|| invalid("Photon S layer definitions offset overflow"))?;
    let remaining = data.len() - definitions_offset;
    if layer_count > remaining / LAYER_DEF_LEN {
        return Err(invalid("Photon S layer definitions are truncated"));
    }

    let normal = LayerParams {
        exposure_s: finite_f32(exposure, "exposure")?,
        lift_height_mm: finite_f32(lift_height, "lift height")?,
        lift_speed_mm_min: finite_f32(lift_speed * 60.0, "lift speed")?,
        retract_speed_mm_min: finite_f32(retract_speed * 60.0, "retract speed")?,
        light_off_delay_s: finite_f32(light_off, "light-off delay")?,
        ..LayerParams::default()
    };
    let bottom = LayerParams {
        exposure_s: finite_f32(bottom_exposure, "bottom exposure")?,
        ..normal
    };
    let layer_height = finite_f32(layer_height, "layer height")?;
    let mut layers = Vec::with_capacity(layer_count);
    let mut cursor = definitions_offset;
    let mut resolution = None;
    for index in 0..layer_count {
        let layer_resolution = (u32_at(data, cursor + 12)?, u32_at(data, cursor + 16)?);
        let expected = checked_resolution(layer_resolution)?;
        if let Some(resolution) = resolution {
            if layer_resolution != resolution {
                return Err(invalid("Photon S layer dimensions change within the file"));
            }
        } else {
            resolution = Some(layer_resolution);
        }
        let packed_size = u32_at(data, cursor + 20)? as usize;
        let rle_len = (packed_size >> 3)
            .checked_sub(4)
            .ok_or_else(|| invalid("Photon S layer has an invalid packed data size"))?;
        let payload_offset = cursor
            .checked_add(LAYER_DEF_LEN)
            .ok_or_else(|| invalid("Photon S layer payload offset overflow"))?;
        let payload = bytes_at(data, payload_offset, rle_len, "Photon S layer RLE")?;
        let pixels = decode_rle(payload, expected)?;
        let z = layer_height * (index + 1) as f32;
        if !z.is_finite() {
            return Err(invalid("Photon S layer Z overflow"));
        }
        layers.push(Layer {
            image: LayerImage {
                width: layer_resolution.0,
                height: layer_resolution.1,
                pixels: pixels.into(),
            },
            z_mm: z,
            params: if index < bottom_layers as usize {
                bottom
            } else {
                normal
            },
        });
        cursor = payload_offset
            .checked_add(rle_len)
            .ok_or_else(|| invalid("Photon S next layer offset overflow"))?;
    }
    let resolution = resolution.unwrap();
    let display_width = finite_f32(pixel_size * resolution.0 as f64, "display width")?;
    let display_height = finite_f32(pixel_size * resolution.1 as f64, "display height")?;
    Ok(PrintJob {
        machine_name: "Anycubic Photon S".into(),
        resolution,
        display_mm: (display_width, display_height),
        machine_z_mm: 165.0,
        layer_height_mm: layer_height,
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
    })
}

fn finite_f32(value: f64, name: &str) -> Result<f32> {
    let converted = value as f32;
    if value.is_finite() && converted.is_finite() {
        Ok(converted)
    } else {
        Err(invalid(format!("Photon S {name} is outside f32 range")))
    }
}

fn bytes_at<'a>(data: &'a [u8], offset: usize, len: usize, name: &str) -> Result<&'a [u8]> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| invalid(format!("{name} range overflow")))?;
    data.get(offset..end)
        .ok_or_else(|| invalid(format!("{name} is outside the file")))
}

fn u16_at(data: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_be_bytes(
        bytes_at(data, offset, 2, "Photon S field")?
            .try_into()
            .unwrap(),
    ))
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(
        bytes_at(data, offset, 4, "Photon S field")?
            .try_into()
            .unwrap(),
    ))
}

fn f64_at(data: &[u8], offset: usize) -> Result<f64> {
    let value = f64::from_bits(u64::from_be_bytes(
        bytes_at(data, offset, 8, "Photon S field")?
            .try_into()
            .unwrap(),
    ));
    if value.is_finite() {
        Ok(value)
    } else {
        Err(invalid(format!(
            "Photon S field at {offset:#x} is not finite"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(resolution: (u32, u32)) -> PrintJob {
        let params = LayerParams {
            exposure_s: 6.0,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 180.0,
            retract_speed_mm_min: 180.0,
            light_off_delay_s: 1.0,
            ..LayerParams::default()
        };
        let mut image = LayerImage::new(resolution.0, resolution.1);
        for (index, pixel) in image.pixels.raw_mut().iter_mut().enumerate() {
            *pixel = if index / 300 % 2 == 0 { 0 } else { 255 };
        }
        PrintJob {
            machine_name: "Anycubic Photon S".into(),
            resolution,
            display_mm: (68.04, 120.96),
            machine_z_mm: 165.0,
            layer_height_mm: 0.05,
            bottom_layers: 2,
            bottom: LayerParams {
                exposure_s: 60.0,
                ..params
            },
            normal: params,
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 40.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers: vec![Layer {
                image,
                z_mm: 0.05,
                params,
            }],
        }
    }

    #[test]
    fn known_header_and_rle_vectors() {
        assert_eq!(encode_rle(&[0]), [0x00]);
        assert_eq!(encode_rle(&[255]), [0x01]);
        assert_eq!(encode_rle(&[0, 0]), [0x80]);
        assert_eq!(encode_rle(&[255; 128]), [0xFF]);
        assert_eq!(encode_rle(&[255; 127]), [0x7F]);
        assert_eq!(encode_rle(&[0; 300]), [0xFE, 0xFE, 0xD4]);
        assert_eq!(decode_rle(&[0x80, 0x01], 3).unwrap(), [0, 0, 255]);
        assert_eq!(decode_rle(&[0x01], 4).unwrap(), [255, 0, 0, 0]);

        let bytes = write(&job((16, 8))).unwrap();
        assert_eq!(&bytes[..6], &[0, 0, 0, 2, 0, 49]);
        assert_eq!(u32_at(&bytes, 82).unwrap(), 224);
        assert_eq!(u32_at(&bytes, 86).unwrap(), 42);
        assert_eq!(u32_at(&bytes, 90).unwrap(), 168);
        assert_eq!(u32_at(&bytes, 94).unwrap(), 10);
        let definitions = HEADER_LEN + 224 * 168 * 2 + 4;
        assert_eq!(u32_at(&bytes, definitions).unwrap(), LAYER_TAG);
        assert_eq!(u32_at(&bytes, definitions + 24).unwrap(), LAYER_TRAILER);
    }

    #[test]
    fn thresholded_long_runs_round_trip() {
        let mut source = job((520, 2));
        let pixels = source.layers[0].image.pixels.raw_mut();
        pixels[..300].fill(255);
        pixels[300..600].fill(0);
        pixels[600..].fill(128);
        let decoded = read(&write(&source).unwrap()).unwrap();
        assert_eq!(decoded.layers.len(), 1);
        let expected: Vec<u8> = source.layers[0]
            .image
            .pixels
            .to_vec()
            .into_iter()
            .map(|pixel| if pixel > 127 { 255 } else { 0 })
            .collect();
        assert_eq!(decoded.layers[0].image.pixels.to_vec(), expected);
        assert_eq!(decoded.layers[0].params.exposure_s, 60.0);
        assert_eq!(decoded.layers[0].z_mm, 0.05);
    }

    #[test]
    fn representative_photon_s_profile_round_trip() {
        let source = job((1440, 2560));
        let decoded = read(&write(&source).unwrap()).unwrap();
        assert_eq!(decoded.machine_name, "Anycubic Photon S");
        assert_eq!(decoded.resolution, (1440, 2560));
        assert_eq!(decoded.machine_z_mm, 165.0);
        assert_eq!(decoded.normal.exposure_s, 6.0);
        assert_eq!(decoded.bottom.exposure_s, 60.0);
        assert_eq!(decoded.normal.lift_speed_mm_min, 180.0);
        assert!((decoded.display_mm.0 - 67.68).abs() < 0.0001);
        assert!((decoded.display_mm.1 - 120.32).abs() < 0.0001);
    }

    #[test]
    fn rejects_malformed_truncated_and_overflowing_files() {
        let bytes = write(&job((16, 8))).unwrap();
        assert!(read(&[]).is_err());
        assert!(read(&bytes[..HEADER_LEN - 1]).is_err());
        assert!(read(&bytes[..bytes.len() - 1]).is_err());
        let mut tags = bytes.clone();
        tags[3] = 3;
        assert!(read(&tags).is_err());
        let count_offset = HEADER_LEN + 224 * 168 * 2;
        let definitions = count_offset + 4;
        let mut zero = bytes.clone();
        zero[count_offset..count_offset + 4].copy_from_slice(&0u32.to_be_bytes());
        assert!(read(&zero).is_err());
        let mut dimensions = bytes.clone();
        dimensions[definitions + 12..definitions + 16].copy_from_slice(&u32::MAX.to_be_bytes());
        dimensions[definitions + 16..definitions + 20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(read(&dimensions).is_err());
        let mut size = bytes;
        size[definitions + 20..definitions + 24].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(read(&size).is_err());
    }

    #[test]
    fn rejects_invalid_jobs_and_rle_overflow() {
        let mut source = job((16, 8));
        source.layers.clear();
        assert!(write(&source).is_err());
        let mut source = job((16, 8));
        source.resolution = (0, 8);
        assert!(write(&source).is_err());
        let mut source = job((16, 8));
        source.resolution = (u32::MAX, u32::MAX);
        assert!(write(&source).is_err());
        let mut source = job((16, 8));
        source.anti_alias_level = 2;
        assert!(write(&source).is_err());
        let mut source = job((16, 8));
        source.layers[0].image = LayerImage::new(8, 8);
        assert!(write(&source).is_err());
        let mut source = job((16, 8));
        source.layers[0].image.pixels.pop();
        assert!(write(&source).is_err());
        assert!(decode_rle(&[0xFF], 127).is_err());
        assert!(decode_rle(&[0xFF], 129).is_err());
    }
}
