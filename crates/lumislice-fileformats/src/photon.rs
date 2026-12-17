//! Anycubic Photon / Chitubox version 1-2 reader and version 2 writer.
//! Anti-aliasing is stored as independent RLE1 bit planes.

use crate::{ctb, rle};
use byteorder::{LittleEndian, WriteBytesExt};
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use std::io::Write;

pub const MAGIC_PHOTON: u32 = 0x12FD0019;
pub const VERSION: u32 = 2;

const HEADER_LEN: u32 = 0x70;
const PREVIEW_HEADER_LEN: u32 = 32;
const PRINT_PARAMS_LEN: u32 = 60;
const LAYER_DEF_LEN: usize = 36;
const LARGE_PREVIEW_SIZE: (u32, u32) = (400, 300);
const SMALL_PREVIEW_SIZE: (u32, u32) = (200, 125);
const PAGE_SIZE: u64 = 1u64 << 32;

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

fn as_u32(value: usize, name: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| invalid(format!("Photon {name} exceeds u32::MAX")))
}

fn checked_resolution(resolution: (u32, u32)) -> Result<usize> {
    resolution
        .0
        .checked_mul(resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| {
            invalid(format!(
                "invalid Photon resolution {}x{}",
                resolution.0, resolution.1
            ))
        })
}

fn validate_aa(level: u32) -> Result<()> {
    if matches!(level, 1 | 2 | 4 | 8 | 16) {
        Ok(())
    } else {
        Err(invalid(format!(
            "Photon anti-alias level {level} is not 1, 2, 4, 8, or 16"
        )))
    }
}

fn validate_job(job: &PrintJob) -> Result<(usize, u32)> {
    if job.layers.is_empty() {
        return Err(invalid("Photon output requires at least one layer"));
    }
    checked_resolution(job.resolution)?;
    validate_aa(job.anti_alias_level)?;
    let count = as_u32(job.layers.len(), "layer count")?;
    for (name, value) in [
        ("display width", job.display_mm.0),
        ("display height", job.display_mm.1),
        ("machine Z", job.machine_z_mm),
        ("layer height", job.layer_height_mm),
        ("normal exposure", job.normal.exposure_s),
        ("bottom exposure", job.bottom.exposure_s),
        ("normal light-off delay", job.normal.light_off_delay_s),
        ("bottom light-off delay", job.bottom.light_off_delay_s),
    ] {
        if !value.is_finite() {
            return Err(invalid(format!("Photon {name} is not finite")));
        }
    }
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if (layer.image.width, layer.image.height) != job.resolution {
            return Err(invalid(format!(
                "Photon layer {index} dimensions {}x{} do not match job resolution {}x{}",
                layer.image.width, layer.image.height, job.resolution.0, job.resolution.1
            )));
        }
        if !layer.z_mm.is_finite()
            || !layer.params.exposure_s.is_finite()
            || !layer.params.light_off_delay_s.is_finite()
        {
            return Err(invalid(format!(
                "Photon layer {index} contains a non-finite parameter"
            )));
        }
    }
    Ok((checked_resolution(job.resolution)?, count))
}

fn write_preview(out: &mut Vec<u8>, offset: u32, size: (u32, u32), pixels: &[u16]) -> Result<u32> {
    let encoded = ctb::encode_preview_rle(pixels);
    let data_offset = offset
        .checked_add(PREVIEW_HEADER_LEN)
        .ok_or_else(|| invalid("Photon preview offset overflow"))?;
    let data_len = as_u32(encoded.len(), "preview payload size")?;
    out.write_u32::<LittleEndian>(size.0)?;
    out.write_u32::<LittleEndian>(size.1)?;
    out.write_u32::<LittleEndian>(data_offset)?;
    out.write_u32::<LittleEndian>(data_len)?;
    for _ in 0..4 {
        out.write_u32::<LittleEndian>(0)?;
    }
    out.write_all(&encoded)?;
    PREVIEW_HEADER_LEN
        .checked_add(data_len)
        .ok_or_else(|| invalid("Photon preview block size overflow"))
}

fn resin_from_estimates(volume: f32, weight: f32, cost: f32) -> (f32, f32) {
    let density = if volume > 0.0 && weight.is_finite() {
        weight / volume
    } else {
        1.1
    };
    let cost_per_kg = if weight > 0.0 && cost.is_finite() {
        cost * 1000.0 / weight
    } else {
        30.0
    };
    (density, cost_per_kg)
}

/// Serialize a job as a version 2 Photon file.
pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    let (_, layer_count) = validate_job(job)?;
    let aa = job.anti_alias_level;
    let mut encoded = Vec::with_capacity(job.layers.len());
    for layer in &job.layers {
        let pixels = layer.image.pixels.to_vec();
        let mut planes = Vec::with_capacity(aa as usize);
        for plane in 0..aa {
            let threshold = if aa == 1 {
                127
            } else {
                (256 / aa * plane).wrapping_sub(1) as u8
            };
            let bits: Vec<u8> = pixels
                .iter()
                .map(|&pixel| if pixel > threshold { 255 } else { 0 })
                .collect();
            planes.push(rle::encode(&bits));
        }
        encoded.push(planes);
    }

    let large_pixels = ctb::project_preview(&job.layers, job.resolution, LARGE_PREVIEW_SIZE);
    let small_pixels = ctb::project_preview(&job.layers, job.resolution, SMALL_PREVIEW_SIZE);
    let large_offset = HEADER_LEN;
    let mut previews = Vec::new();
    let large_size = write_preview(
        &mut previews,
        large_offset,
        LARGE_PREVIEW_SIZE,
        &large_pixels,
    )?;
    let small_offset = large_offset
        .checked_add(large_size)
        .ok_or_else(|| invalid("Photon small preview offset overflow"))?;
    let small_size = write_preview(
        &mut previews,
        small_offset,
        SMALL_PREVIEW_SIZE,
        &small_pixels,
    )?;
    let print_params_offset = small_offset
        .checked_add(small_size)
        .ok_or_else(|| invalid("Photon print parameters offset overflow"))?;
    let table_offset = print_params_offset
        .checked_add(PRINT_PARAMS_LEN)
        .ok_or_else(|| invalid("Photon layer table offset overflow"))?;
    let record_count = layer_count
        .checked_mul(aa)
        .ok_or_else(|| invalid("Photon layer record count overflow"))?;
    let table_size = (record_count as usize)
        .checked_mul(LAYER_DEF_LEN)
        .ok_or_else(|| invalid("Photon layer table size overflow"))?;
    let data_offset = (table_offset as usize)
        .checked_add(table_size)
        .ok_or_else(|| invalid("Photon layer data offset overflow"))?;
    let mut running = data_offset;
    let mut locations = vec![(0u32, 0u32); job.layers.len() * aa as usize];
    for (layer_index, planes) in encoded.iter().enumerate() {
        for (plane_index, bytes) in planes.iter().enumerate() {
            let len = as_u32(bytes.len(), "layer payload size")?;
            let absolute = as_u32(running, "layer data offset")?;
            locations[layer_index * aa as usize + plane_index] = (absolute, len);
            running = running
                .checked_add(bytes.len())
                .ok_or_else(|| invalid("Photon layer data size overflow"))?;
        }
    }

    let total_height = job
        .layers
        .iter()
        .map(|layer| layer.z_mm)
        .fold(0.0, f32::max);
    let mut out = Vec::with_capacity(running);
    out.write_u32::<LittleEndian>(MAGIC_PHOTON)?;
    out.write_u32::<LittleEndian>(VERSION)?;
    out.write_f32::<LittleEndian>(job.display_mm.0)?;
    out.write_f32::<LittleEndian>(job.display_mm.1)?;
    out.write_f32::<LittleEndian>(job.machine_z_mm)?;
    out.write_u32::<LittleEndian>(0)?;
    out.write_u32::<LittleEndian>(0)?;
    out.write_f32::<LittleEndian>(total_height)?;
    out.write_f32::<LittleEndian>(job.layer_height_mm)?;
    out.write_f32::<LittleEndian>(job.normal.exposure_s)?;
    out.write_f32::<LittleEndian>(job.bottom.exposure_s)?;
    out.write_f32::<LittleEndian>(job.normal.light_off_delay_s)?;
    out.write_u32::<LittleEndian>(job.bottom_layers)?;
    out.write_u32::<LittleEndian>(job.resolution.0)?;
    out.write_u32::<LittleEndian>(job.resolution.1)?;
    out.write_u32::<LittleEndian>(large_offset)?;
    out.write_u32::<LittleEndian>(table_offset)?;
    out.write_u32::<LittleEndian>(layer_count)?;
    out.write_u32::<LittleEndian>(small_offset)?;
    out.write_u32::<LittleEndian>(ctb::estimated_print_time(job))?;
    out.write_u32::<LittleEndian>(1)?;
    out.write_u32::<LittleEndian>(print_params_offset)?;
    out.write_u32::<LittleEndian>(PRINT_PARAMS_LEN)?;
    out.write_u32::<LittleEndian>(aa)?;
    out.write_u16::<LittleEndian>(job.normal.light_pwm)?;
    out.write_u16::<LittleEndian>(job.bottom.light_pwm)?;
    out.write_u32::<LittleEndian>(0)?;
    out.write_u32::<LittleEndian>(0)?;
    out.write_u32::<LittleEndian>(0)?;
    debug_assert_eq!(out.len(), HEADER_LEN as usize);
    out.extend_from_slice(&previews);

    let (volume, weight, cost) = ctb::resin_estimates(job);
    debug_assert_eq!(out.len(), print_params_offset as usize);
    out.write_f32::<LittleEndian>(job.bottom.lift_height_mm)?;
    out.write_f32::<LittleEndian>(job.bottom.lift_speed_mm_min)?;
    out.write_f32::<LittleEndian>(job.normal.lift_height_mm)?;
    out.write_f32::<LittleEndian>(job.normal.lift_speed_mm_min)?;
    out.write_f32::<LittleEndian>(job.normal.retract_speed_mm_min)?;
    out.write_f32::<LittleEndian>(volume)?;
    out.write_f32::<LittleEndian>(weight)?;
    out.write_f32::<LittleEndian>(cost)?;
    out.write_f32::<LittleEndian>(job.bottom.light_off_delay_s)?;
    out.write_f32::<LittleEndian>(job.normal.light_off_delay_s)?;
    out.write_u32::<LittleEndian>(job.bottom_layers)?;
    out.write_u32::<LittleEndian>(0)?;
    out.write_u32::<LittleEndian>(0)?;
    out.write_u32::<LittleEndian>(0)?;
    out.write_u32::<LittleEndian>(0x1234)?;
    debug_assert_eq!(out.len(), table_offset as usize);

    for plane in 0..aa as usize {
        for (layer_index, layer) in job.layers.iter().enumerate() {
            let (offset, len) = locations[layer_index * aa as usize + plane];
            out.write_f32::<LittleEndian>(layer.z_mm)?;
            out.write_f32::<LittleEndian>(layer.params.exposure_s)?;
            out.write_f32::<LittleEndian>(layer.params.light_off_delay_s)?;
            out.write_u32::<LittleEndian>(offset)?;
            out.write_u32::<LittleEndian>(len)?;
            out.write_u32::<LittleEndian>(0)?;
            out.write_u32::<LittleEndian>(LAYER_DEF_LEN as u32)?;
            out.write_u32::<LittleEndian>(0)?;
            out.write_u32::<LittleEndian>(0)?;
        }
    }
    for planes in &encoded {
        for bytes in planes {
            out.write_all(bytes)?;
        }
    }
    debug_assert_eq!(out.len(), running);
    Ok(out)
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    if u32_at(data, 0)? != MAGIC_PHOTON {
        return Err(invalid("not a Photon container"));
    }
    let version = u32_at(data, 4)?;
    if !(1..=2).contains(&version) {
        return Err(Error::UnsupportedVersion(version));
    }
    bytes_at(data, 0, HEADER_LEN as usize, "Photon header")?;
    let resolution = (u32_at(data, 0x34)?, u32_at(data, 0x38)?);
    let expected = checked_resolution(resolution)?;
    let layer_count = u32_at(data, 0x44)? as usize;
    if layer_count == 0 {
        return Err(invalid("Photon file contains zero layers"));
    }
    let mut aa = u32_at(data, 0x5C)?;
    if version == 1 || aa == 0 {
        aa = 1;
    }
    validate_aa(aa)?;
    let record_count = layer_count
        .checked_mul(aa as usize)
        .ok_or_else(|| invalid("Photon layer record count overflow"))?;
    let table_offset = u32_at(data, 0x40)? as usize;
    bytes_at(
        data,
        table_offset,
        record_count
            .checked_mul(LAYER_DEF_LEN)
            .ok_or_else(|| invalid("Photon layer table size overflow"))?,
        "Photon layer table",
    )?;
    read_preview(data, u32_at(data, 0x3C)? as usize)?;
    read_preview(data, u32_at(data, 0x48)? as usize)?;

    let normal = LayerParams {
        exposure_s: f32_at(data, 0x24)?,
        lift_height_mm: 0.0,
        lift_speed_mm_min: 0.0,
        retract_speed_mm_min: 0.0,
        light_off_delay_s: f32_at(data, 0x2C)?,
        light_pwm: u16_at(data, 0x60)?,
        ..LayerParams::default()
    };
    let mut bottom = LayerParams {
        exposure_s: f32_at(data, 0x28)?,
        light_pwm: u16_at(data, 0x62)?,
        ..normal
    };
    let mut density = 1.1;
    let mut cost_per_kg = 30.0;
    if version >= 2 {
        let params = u32_at(data, 0x54)? as usize;
        let params_size = u32_at(data, 0x58)? as usize;
        if params == 0 || params_size < PRINT_PARAMS_LEN as usize {
            return Err(invalid("Photon version 2 print parameters are missing"));
        }
        bytes_at(
            data,
            params,
            PRINT_PARAMS_LEN as usize,
            "Photon print parameters",
        )?;
        bottom.lift_height_mm = f32_at(data, params)?;
        bottom.lift_speed_mm_min = f32_at(data, params + 4)?;
        let normal = LayerParams {
            lift_height_mm: f32_at(data, params + 8)?,
            lift_speed_mm_min: f32_at(data, params + 12)?,
            retract_speed_mm_min: f32_at(data, params + 16)?,
            light_off_delay_s: f32_at(data, params + 36)?,
            ..normal
        };
        bottom.light_off_delay_s = f32_at(data, params + 32)?;
        bottom.retract_speed_mm_min = normal.retract_speed_mm_min;
        let volume = f32_at(data, params + 20)?;
        let weight = f32_at(data, params + 24)?;
        let cost = f32_at(data, params + 28)?;
        (density, cost_per_kg) = resin_from_estimates(volume, weight, cost);
        return read_layers(
            data,
            version,
            resolution,
            expected,
            layer_count,
            aa,
            table_offset,
            normal,
            bottom,
            density,
            cost_per_kg,
        );
    }
    bottom.light_off_delay_s = normal.light_off_delay_s;
    read_layers(
        data,
        version,
        resolution,
        expected,
        layer_count,
        aa,
        table_offset,
        normal,
        bottom,
        density,
        cost_per_kg,
    )
}

#[allow(clippy::too_many_arguments)]
fn read_layers(
    data: &[u8],
    _version: u32,
    resolution: (u32, u32),
    expected: usize,
    layer_count: usize,
    aa: u32,
    table_offset: usize,
    normal: LayerParams,
    bottom: LayerParams,
    density: f32,
    cost_per_kg: f32,
) -> Result<PrintJob> {
    let record =
        |plane: usize, layer: usize| table_offset + (plane * layer_count + layer) * LAYER_DEF_LEN;
    for plane in 0..aa as usize {
        for layer in 0..layer_count {
            let base = record(plane, layer);
            let page = u32_at(data, base + 20)? as u64;
            let address = u32_at(data, base + 12)? as u64;
            let offset = page
                .checked_mul(PAGE_SIZE)
                .and_then(|base| base.checked_add(address))
                .and_then(|offset| usize::try_from(offset).ok())
                .ok_or_else(|| invalid("Photon layer data offset overflow"))?;
            let len = u32_at(data, base + 16)? as usize;
            bytes_at(data, offset, len, "Photon layer RLE")?;
            let capacity = len
                .checked_mul(125)
                .ok_or_else(|| invalid("Photon RLE capacity overflow"))?;
            if expected > capacity {
                return Err(invalid("Photon layer RLE is too short for its dimensions"));
            }
        }
    }

    let mut layers = Vec::with_capacity(layer_count);
    for layer_index in 0..layer_count {
        let mut counts = vec![0u16; expected];
        for plane in 0..aa as usize {
            let base = record(plane, layer_index);
            let page = u32_at(data, base + 20)? as u64;
            let offset = (page * PAGE_SIZE + u32_at(data, base + 12)? as u64) as usize;
            let len = u32_at(data, base + 16)? as usize;
            let decoded = rle::decode(bytes_at(data, offset, len, "Photon layer RLE")?, expected)?;
            for (count, pixel) in counts.iter_mut().zip(decoded) {
                *count += u16::from(pixel != 0);
            }
        }
        let scale = 256 / aa;
        let pixels: Vec<u8> = counts
            .into_iter()
            .map(|count| {
                let value = count as u32 * scale;
                if value == 0 {
                    0
                } else {
                    (value - 1) as u8
                }
            })
            .collect();
        let base = record(0, layer_index);
        let defaults = if layer_index < u32_at(data, 0x30)? as usize {
            bottom
        } else {
            normal
        };
        layers.push(Layer {
            image: LayerImage {
                width: resolution.0,
                height: resolution.1,
                pixels: pixels.into(),
            },
            z_mm: f32_at(data, base)?,
            params: LayerParams {
                exposure_s: f32_at(data, base + 4)?,
                light_off_delay_s: f32_at(data, base + 8)?,
                ..defaults
            },
        });
    }
    Ok(PrintJob {
        machine_name: "Imported Photon".into(),
        resolution,
        display_mm: (f32_at(data, 0x08)?, f32_at(data, 0x0C)?),
        machine_z_mm: f32_at(data, 0x10)?,
        layer_height_mm: f32_at(data, 0x20)?,
        bottom_layers: u32_at(data, 0x30)?,
        bottom,
        normal,
        transition_layers: 0,
        anti_alias_level: aa,
        blur_level: 0,
        resin_density_g_ml: density,
        resin_cost_per_kg: cost_per_kg,
        support_volume_ml: 0.0,
        modified_timestamp_minutes: 0,
        layers,
    })
}

fn read_preview(data: &[u8], offset: usize) -> Result<()> {
    if offset == 0 {
        return Ok(());
    }
    bytes_at(
        data,
        offset,
        PREVIEW_HEADER_LEN as usize,
        "Photon preview header",
    )?;
    let width = u32_at(data, offset)?;
    let height = u32_at(data, offset + 4)?;
    let image_offset = u32_at(data, offset + 8)? as usize;
    let image_len = u32_at(data, offset + 12)? as usize;
    if width == 0 || height == 0 {
        return Err(invalid("Photon preview has zero dimensions"));
    }
    let payload = bytes_at(data, image_offset, image_len, "Photon preview payload")?;
    let maximum = (payload.len() / 2)
        .checked_mul(4096)
        .ok_or_else(|| invalid("Photon preview capacity overflow"))?;
    let expected = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| invalid("Photon preview dimensions overflow"))?;
    if expected > maximum {
        return Err(invalid("Photon preview is too short for its dimensions"));
    }
    ctb::decode_preview_rle(payload, width, height)?;
    Ok(())
}

fn bytes_at<'a>(data: &'a [u8], offset: usize, len: usize, name: &str) -> Result<&'a [u8]> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| invalid(format!("{name} range overflow")))?;
    data.get(offset..end)
        .ok_or_else(|| invalid(format!("{name} is outside the file")))
}

fn u16_at(data: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(
        bytes_at(data, offset, 2, "Photon field")?
            .try_into()
            .unwrap(),
    ))
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes_at(data, offset, 4, "Photon field")?
            .try_into()
            .unwrap(),
    ))
}

fn f32_at(data: &[u8], offset: usize) -> Result<f32> {
    let value = f32::from_bits(u32_at(data, offset)?);
    if value.is_finite() {
        Ok(value)
    } else {
        Err(invalid(format!(
            "Photon field at {offset:#x} is not finite"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(resolution: (u32, u32), layers: usize) -> PrintJob {
        let params = LayerParams {
            exposure_s: 8.0,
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
            machine_name: "Anycubic Photon".into(),
            resolution,
            display_mm: (68.04, 120.96),
            machine_z_mm: 150.0,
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
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 123,
            layers: (0..layers)
                .map(|index| Layer {
                    image: image.clone(),
                    z_mm: (index + 1) as f32 * 0.05,
                    params: if index < 2 {
                        LayerParams {
                            exposure_s: 60.0,
                            ..params
                        }
                    } else {
                        params
                    },
                })
                .collect(),
        }
    }

    #[test]
    fn known_header_and_rle_vectors() {
        let bytes = write(&job((8, 2), 1)).unwrap();
        assert_eq!(&bytes[..8], &[0x19, 0x00, 0xFD, 0x12, 2, 0, 0, 0]);
        assert_eq!(u32_at(&bytes, 0x34).unwrap(), 8);
        assert_eq!(u32_at(&bytes, 0x38).unwrap(), 2);
        assert_eq!(u32_at(&bytes, 0x5C).unwrap(), 1);
        assert_eq!(u32_at(&bytes, 0x64).unwrap(), 0);
        assert_eq!(rle::encode(&[255; 300]), [0xFD, 0xFD, 0xB2]);
        assert_eq!(rle::encode(&[0, 255, 0, 255]), [1, 0x81, 1, 0x81]);
    }

    #[test]
    fn grayscale_bitplanes_and_long_runs_round_trip() {
        let mut source = job((520, 3), 3);
        source.anti_alias_level = 4;
        let values = [0, 32, 63, 64, 100, 127, 128, 180, 191, 192, 254, 255];
        for layer in &mut source.layers {
            for (index, pixel) in layer.image.pixels.raw_mut().iter_mut().enumerate() {
                *pixel = values[index % values.len()];
            }
            layer.image.pixels.raw_mut()[0..300].fill(192);
        }
        let decoded = read(&write(&source).unwrap()).unwrap();
        assert_eq!(decoded.anti_alias_level, 4);
        for (actual, expected) in decoded.layers.iter().zip(&source.layers) {
            let expected: Vec<u8> = expected
                .image
                .pixels
                .to_vec()
                .into_iter()
                .map(|pixel| {
                    let count = (0..4)
                        .filter(|plane| {
                            let threshold = (64u32 * *plane as u32).wrapping_sub(1) as u8;
                            pixel > threshold
                        })
                        .count() as u32;
                    if count == 0 {
                        0
                    } else {
                        (count * 64 - 1) as u8
                    }
                })
                .collect();
            assert_eq!(actual.image.pixels.to_vec(), expected);
            assert_eq!(actual.z_mm, expected_z(actual, &source));
        }
    }

    fn expected_z(actual: &Layer, source: &PrintJob) -> f32 {
        source
            .layers
            .iter()
            .find(|layer| (layer.z_mm - actual.z_mm).abs() < f32::EPSILON)
            .unwrap()
            .z_mm
    }

    #[test]
    fn representative_photon_profile_round_trip() {
        let source = job((1440, 2560), 1);
        let decoded = read(&write(&source).unwrap()).unwrap();
        assert_eq!(decoded.resolution, (1440, 2560));
        assert_eq!(decoded.display_mm, (68.04, 120.96));
        assert_eq!(decoded.machine_z_mm, 150.0);
        assert_eq!(decoded.bottom_layers, 2);
        assert_eq!(decoded.normal.exposure_s, 8.0);
        assert_eq!(decoded.bottom.exposure_s, 60.0);
        assert_eq!(decoded.normal.lift_speed_mm_min, 180.0);
    }

    #[test]
    fn version_one_is_read_without_print_parameters() {
        let mut bytes = write(&job((16, 8), 1)).unwrap();
        bytes[4..8].copy_from_slice(&1u32.to_le_bytes());
        bytes[0x54..0x58].copy_from_slice(&0u32.to_le_bytes());
        bytes[0x58..0x5C].copy_from_slice(&0u32.to_le_bytes());
        let decoded = read(&bytes).unwrap();
        assert_eq!(decoded.layers.len(), 1);
        assert_eq!(decoded.normal.lift_height_mm, 0.0);
    }

    #[test]
    fn rejects_malformed_truncated_and_overflowing_files() {
        let source = job((16, 8), 1);
        let bytes = write(&source).unwrap();
        assert!(read(&[]).is_err());
        assert!(read(&bytes[..4]).is_err());
        assert!(read(&bytes[..HEADER_LEN as usize - 1]).is_err());
        assert!(read(&bytes[..bytes.len() - 1]).is_err());

        let mut wrong = bytes.clone();
        wrong[0] = 0;
        assert!(read(&wrong).is_err());
        let mut version = bytes.clone();
        version[4..8].copy_from_slice(&3u32.to_le_bytes());
        assert!(matches!(read(&version), Err(Error::UnsupportedVersion(3))));
        let mut dimensions = bytes.clone();
        dimensions[0x34..0x38].copy_from_slice(&u32::MAX.to_le_bytes());
        dimensions[0x38..0x3C].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&dimensions).is_err());
        let mut table = bytes.clone();
        table[0x40..0x44].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&table).is_err());
        let mut offset = bytes.clone();
        let table_offset = u32_at(&offset, 0x40).unwrap() as usize;
        offset[table_offset + 12..table_offset + 16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&offset).is_err());
        let mut zero = bytes;
        zero[0x44..0x48].copy_from_slice(&0u32.to_le_bytes());
        assert!(read(&zero).is_err());
    }

    #[test]
    fn rejects_invalid_jobs() {
        let mut source = job((16, 8), 1);
        source.layers.clear();
        assert!(write(&source).is_err());
        let mut source = job((16, 8), 1);
        source.resolution = (0, 8);
        assert!(write(&source).is_err());
        let mut source = job((16, 8), 1);
        source.resolution = (u32::MAX, u32::MAX);
        assert!(write(&source).is_err());
        let mut source = job((16, 8), 1);
        source.layers[0].image = LayerImage::new(8, 8);
        assert!(write(&source).is_err());
        let mut source = job((16, 8), 1);
        source.layers[0].image.pixels.pop();
        assert!(write(&source).is_err());
        let mut source = job((16, 8), 1);
        source.anti_alias_level = 3;
        assert!(write(&source).is_err());
    }
}
