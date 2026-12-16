//! Phrozen PHZ version 2 reader and writer with RGB15 previews,
//! row-oriented grayscale RLE, and optional layer XOR encryption.

use crate::ctb;
use byteorder::{LittleEndian, WriteBytesExt};
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use std::io::Write;

pub const MAGIC_PHZ: u32 = 0x9FDA83AE;
pub const VERSION: u32 = 2;

const HEADER_LEN: usize = 0xD8;
const PREVIEW_HEADER_LEN: u32 = 32;
const LAYER_DEF_LEN: usize = 36;
const SMALL_PREVIEW_SIZE: (u32, u32) = (200, 125);
const LARGE_PREVIEW_SIZE: (u32, u32) = (400, 300);
const PAGE_SIZE: u64 = 1u64 << 32;
const MAX_REPEAT: u32 = 125;

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

fn as_u32(value: usize, name: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| invalid(format!("PHZ {name} exceeds u32::MAX")))
}

fn checked_resolution(resolution: (u32, u32)) -> Result<usize> {
    resolution
        .0
        .checked_mul(resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| {
            invalid(format!(
                "invalid PHZ resolution {}x{}",
                resolution.0, resolution.1
            ))
        })
}

/// Apply the symmetric PHZ layer key stream.
pub fn crypt_layer_rle(seed: u32, layer_index: u32, data: &mut [u8]) {
    if seed == 0 {
        return;
    }
    let seed = seed % 0x4324;
    let init = seed.wrapping_mul(0x34A32231);
    let mut key = (layer_index ^ 0x3FAD2212)
        .wrapping_mul(seed)
        .wrapping_mul(0x4910913D);
    for (index, byte) in data.iter_mut().enumerate() {
        *byte ^= (key >> (8 * (index & 3))) as u8;
        if index & 3 == 3 {
            key = key.wrapping_add(init);
        }
    }
}

/// Encode independent rows, splitting each row at its horizontal midpoint.
pub fn encode_rle(pixels: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let expected = checked_resolution((width, height))?;
    if pixels.len() != expected {
        return Err(invalid("PHZ pixel buffer length does not match dimensions"));
    }
    let width = width as usize;
    let half_width = width / 2;
    let mut out = Vec::with_capacity(pixels.len() / 8 + height as usize * 2);
    fn flush(out: &mut Vec<u8>, color: u8, run: u32) {
        out.push(color | 0x80);
        let mut remaining = run - 1;
        while remaining > 0 {
            let chunk = remaining.min(MAX_REPEAT);
            out.push(chunk as u8);
            remaining -= chunk;
        }
    }
    for row in pixels.chunks_exact(width) {
        let mut color = 0u8;
        let mut run = 0u32;
        for (x, &pixel) in row.iter().enumerate() {
            let gray = (pixel >> 1).min(124);
            if run == 0 {
                color = gray;
                run = 1;
            } else if gray != color || x == half_width {
                flush(&mut out, color, run);
                color = gray;
                run = 1;
            } else {
                run += 1;
            }
        }
        flush(&mut out, color, run);
    }
    Ok(out)
}

/// Decode PHZ grayscale RLE, allowing omitted trailing black pixels.
pub fn decode_rle(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let capacity = data
        .len()
        .checked_mul(MAX_REPEAT as usize)
        .ok_or_else(|| invalid("PHZ RLE capacity overflow"))?;
    if expected > capacity {
        return Err(invalid("PHZ RLE is too short for its dimensions"));
    }
    let mut pixels = Vec::with_capacity(expected);
    let mut last_color = 0u8;
    for &code in data {
        let run = if code & 0x80 != 0 {
            last_color = ((code & 0x7F) << 1) | (code & 1);
            if last_color >= 0xFC {
                last_color = 0xFF;
            }
            1
        } else {
            code as usize
        };
        if pixels
            .len()
            .checked_add(run)
            .is_none_or(|end| end > expected)
        {
            return Err(invalid("PHZ RLE exceeds layer dimensions"));
        }
        pixels.extend(std::iter::repeat(last_color).take(run));
    }
    pixels.resize(expected, 0);
    Ok(pixels)
}

fn validate_job(job: &PrintJob) -> Result<u32> {
    if job.layers.is_empty() {
        return Err(invalid("PHZ output requires at least one layer"));
    }
    checked_resolution(job.resolution)?;
    if !(1..=16).contains(&job.anti_alias_level) {
        return Err(invalid("PHZ anti-alias level is outside 1..=16"));
    }
    if !job.machine_name.is_ascii() {
        return Err(invalid(
            "PHZ machine name must contain ASCII characters only",
        ));
    }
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
            return Err(invalid(format!("PHZ {name} is not finite")));
        }
    }
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if (layer.image.width, layer.image.height) != job.resolution {
            return Err(invalid(format!(
                "PHZ layer {index} dimensions do not match job resolution"
            )));
        }
        if !layer.z_mm.is_finite()
            || !layer.params.exposure_s.is_finite()
            || !layer.params.light_off_delay_s.is_finite()
        {
            return Err(invalid(format!(
                "PHZ layer {index} contains a non-finite parameter"
            )));
        }
    }
    Ok(count)
}

fn write_preview(out: &mut Vec<u8>, offset: u32, size: (u32, u32), pixels: &[u16]) -> Result<u32> {
    let encoded = ctb::encode_preview_rle(pixels);
    let data_len = as_u32(encoded.len(), "preview payload size")?;
    out.write_u32::<LittleEndian>(size.0)?;
    out.write_u32::<LittleEndian>(size.1)?;
    out.write_u32::<LittleEndian>(
        offset
            .checked_add(PREVIEW_HEADER_LEN)
            .ok_or_else(|| invalid("PHZ preview image offset overflow"))?,
    )?;
    out.write_u32::<LittleEndian>(data_len)?;
    for _ in 0..4 {
        out.write_u32::<LittleEndian>(0)?;
    }
    out.write_all(&encoded)?;
    PREVIEW_HEADER_LEN
        .checked_add(data_len)
        .ok_or_else(|| invalid("PHZ preview block size overflow"))
}

pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    write_with_encryption(job, 0)
}

/// Serialize a PHZ file, encrypting each layer when `encryption_key` is nonzero.
pub fn write_with_encryption(job: &PrintJob, encryption_key: u32) -> Result<Vec<u8>> {
    let layer_count = validate_job(job)?;
    let small_pixels = ctb::project_preview(&job.layers, job.resolution, SMALL_PREVIEW_SIZE);
    let large_pixels = ctb::project_preview(&job.layers, job.resolution, LARGE_PREVIEW_SIZE);
    let small_offset = HEADER_LEN as u32;
    let mut previews = Vec::new();
    let small_size = write_preview(
        &mut previews,
        small_offset,
        SMALL_PREVIEW_SIZE,
        &small_pixels,
    )?;
    let large_offset = small_offset
        .checked_add(small_size)
        .ok_or_else(|| invalid("PHZ large preview offset overflow"))?;
    let large_size = write_preview(
        &mut previews,
        large_offset,
        LARGE_PREVIEW_SIZE,
        &large_pixels,
    )?;
    let name = job.machine_name.as_bytes();
    let name_len = as_u32(name.len(), "machine name size")?;
    let name_offset = if name.is_empty() {
        0
    } else {
        large_offset
            .checked_add(large_size)
            .ok_or_else(|| invalid("PHZ machine name offset overflow"))?
    };
    let table_offset = large_offset
        .checked_add(large_size)
        .and_then(|offset| offset.checked_add(name_len))
        .ok_or_else(|| invalid("PHZ layer table offset overflow"))?;
    let table_size = job
        .layers
        .len()
        .checked_mul(LAYER_DEF_LEN)
        .ok_or_else(|| invalid("PHZ layer table size overflow"))?;
    let data_offset = (table_offset as usize)
        .checked_add(table_size)
        .ok_or_else(|| invalid("PHZ layer data offset overflow"))?;

    let mut encoded = Vec::with_capacity(job.layers.len());
    let mut running = data_offset;
    let mut locations = Vec::with_capacity(job.layers.len());
    for (index, layer) in job.layers.iter().enumerate() {
        let mut bytes = encode_rle(
            &layer.image.pixels.to_vec(),
            job.resolution.0,
            job.resolution.1,
        )?;
        crypt_layer_rle(encryption_key, index as u32, &mut bytes);
        let len = as_u32(bytes.len(), "layer payload size")?;
        let offset = as_u32(running, "layer data offset")?;
        locations.push((offset, len));
        running = running
            .checked_add(bytes.len())
            .ok_or_else(|| invalid("PHZ layer data size overflow"))?;
        encoded.push(bytes);
    }

    let total_height = job
        .layers
        .iter()
        .map(|layer| layer.z_mm)
        .fold(0.0, f32::max);
    let (volume, weight, cost) = ctb::resin_estimates(job);
    let mut out = Vec::with_capacity(running);
    out.write_u32::<LittleEndian>(MAGIC_PHZ)?;
    out.write_u32::<LittleEndian>(VERSION)?;
    out.write_f32::<LittleEndian>(job.layer_height_mm)?;
    out.write_f32::<LittleEndian>(job.normal.exposure_s)?;
    out.write_f32::<LittleEndian>(job.bottom.exposure_s)?;
    out.write_u32::<LittleEndian>(job.bottom_layers)?;
    out.write_u32::<LittleEndian>(job.resolution.0)?;
    out.write_u32::<LittleEndian>(job.resolution.1)?;
    out.write_u32::<LittleEndian>(large_offset)?;
    out.write_u32::<LittleEndian>(table_offset)?;
    out.write_u32::<LittleEndian>(layer_count)?;
    out.write_u32::<LittleEndian>(small_offset)?;
    out.write_u32::<LittleEndian>(ctb::estimated_print_time(job))?;
    out.write_u32::<LittleEndian>(1)?;
    out.write_u32::<LittleEndian>(1)?;
    out.write_u16::<LittleEndian>(job.normal.light_pwm)?;
    out.write_u16::<LittleEndian>(job.bottom.light_pwm)?;
    out.write_u32::<LittleEndian>(0)?;
    out.write_u32::<LittleEndian>(0)?;
    out.write_f32::<LittleEndian>(total_height)?;
    out.write_f32::<LittleEndian>(job.display_mm.0)?;
    out.write_f32::<LittleEndian>(job.display_mm.1)?;
    out.write_f32::<LittleEndian>(job.machine_z_mm)?;
    out.write_u32::<LittleEndian>(encryption_key)?;
    out.write_f32::<LittleEndian>(job.bottom.light_off_delay_s)?;
    out.write_f32::<LittleEndian>(job.normal.light_off_delay_s)?;
    out.write_u32::<LittleEndian>(job.bottom_layers)?;
    out.write_u32::<LittleEndian>(0)?;
    out.write_f32::<LittleEndian>(job.bottom.lift_height_mm)?;
    out.write_f32::<LittleEndian>(job.bottom.lift_speed_mm_min)?;
    out.write_f32::<LittleEndian>(job.normal.lift_height_mm)?;
    out.write_f32::<LittleEndian>(job.normal.lift_speed_mm_min)?;
    out.write_f32::<LittleEndian>(job.normal.retract_speed_mm_min)?;
    out.write_f32::<LittleEndian>(volume)?;
    out.write_f32::<LittleEndian>(weight)?;
    out.write_f32::<LittleEndian>(cost)?;
    out.write_u32::<LittleEndian>(0)?;
    out.write_u32::<LittleEndian>(name_offset)?;
    out.write_u32::<LittleEndian>(name_len)?;
    for _ in 0..6 {
        out.write_u32::<LittleEndian>(0)?;
    }
    out.write_u32::<LittleEndian>(28)?;
    out.write_u32::<LittleEndian>(job.modified_timestamp_minutes)?;
    out.write_u32::<LittleEndian>(job.anti_alias_level)?;
    out.write_u32::<LittleEndian>(0x01060300)?;
    for _ in 0..6 {
        out.write_u32::<LittleEndian>(0)?;
    }
    debug_assert_eq!(out.len(), HEADER_LEN);
    out.extend_from_slice(&previews);
    out.write_all(name)?;
    debug_assert_eq!(out.len(), table_offset as usize);
    for (layer, &(offset, len)) in job.layers.iter().zip(&locations) {
        out.write_f32::<LittleEndian>(layer.z_mm)?;
        out.write_f32::<LittleEndian>(layer.params.exposure_s)?;
        out.write_f32::<LittleEndian>(layer.params.light_off_delay_s)?;
        out.write_u32::<LittleEndian>(offset)?;
        out.write_u32::<LittleEndian>(len)?;
        out.write_u32::<LittleEndian>(0)?;
        out.write_u32::<LittleEndian>(0)?;
        out.write_u32::<LittleEndian>(0)?;
        out.write_u32::<LittleEndian>(0)?;
    }
    for bytes in encoded {
        out.write_all(&bytes)?;
    }
    debug_assert_eq!(out.len(), running);
    Ok(out)
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    bytes_at(data, 0, HEADER_LEN, "PHZ header")?;
    if u32_at(data, 0)? != MAGIC_PHZ {
        return Err(invalid("not a PHZ container"));
    }
    let version = u32_at(data, 4)?;
    if version != VERSION {
        return Err(Error::UnsupportedVersion(version));
    }
    let resolution = (u32_at(data, 0x18)?, u32_at(data, 0x1C)?);
    let expected = checked_resolution(resolution)?;
    let layer_count = u32_at(data, 0x28)? as usize;
    if layer_count == 0 {
        return Err(invalid("PHZ file contains zero layers"));
    }
    let aa = u32_at(data, 0xB8)?;
    if !(1..=16).contains(&aa) {
        return Err(invalid("PHZ anti-alias level is outside 1..=16"));
    }
    let table_offset = u32_at(data, 0x24)? as usize;
    bytes_at(
        data,
        table_offset,
        layer_count
            .checked_mul(LAYER_DEF_LEN)
            .ok_or_else(|| invalid("PHZ layer table size overflow"))?,
        "PHZ layer table",
    )?;
    read_preview(data, u32_at(data, 0x2C)? as usize)?;
    read_preview(data, u32_at(data, 0x20)? as usize)?;

    let normal = LayerParams {
        exposure_s: f32_at(data, 0x0C)?,
        lift_height_mm: f32_at(data, 0x74)?,
        lift_speed_mm_min: f32_at(data, 0x78)?,
        retract_speed_mm_min: f32_at(data, 0x7C)?,
        light_off_delay_s: f32_at(data, 0x60)?,
        light_pwm: u16_at(data, 0x3C)?,
        ..LayerParams::default()
    };
    let bottom = LayerParams {
        exposure_s: f32_at(data, 0x10)?,
        lift_height_mm: f32_at(data, 0x6C)?,
        lift_speed_mm_min: f32_at(data, 0x70)?,
        light_off_delay_s: f32_at(data, 0x5C)?,
        light_pwm: u16_at(data, 0x3E)?,
        ..normal
    };
    let bottom_layers = u32_at(data, 0x14)?;
    let name_offset = u32_at(data, 0x90)? as usize;
    let name_len = u32_at(data, 0x94)? as usize;
    let machine_name = if name_len == 0 {
        "Imported PHZ".into()
    } else {
        let name = bytes_at(data, name_offset, name_len, "PHZ machine name")?;
        if !name.is_ascii() {
            return Err(invalid("PHZ machine name is not ASCII"));
        }
        std::str::from_utf8(name)
            .map_err(|_| invalid("PHZ machine name is not valid text"))?
            .to_owned()
    };
    let encryption_key = u32_at(data, 0x58)?;
    for index in 0..layer_count {
        let record = table_offset + index * LAYER_DEF_LEN;
        let (offset, len) = layer_range(data, record)?;
        bytes_at(data, offset, len, "PHZ layer RLE")?;
        let capacity = len
            .checked_mul(MAX_REPEAT as usize)
            .ok_or_else(|| invalid("PHZ RLE capacity overflow"))?;
        if expected > capacity {
            return Err(invalid("PHZ layer RLE is too short for its dimensions"));
        }
    }
    let mut layers = Vec::with_capacity(layer_count);
    for index in 0..layer_count {
        let record = table_offset + index * LAYER_DEF_LEN;
        let (offset, len) = layer_range(data, record)?;
        let mut encoded = bytes_at(data, offset, len, "PHZ layer RLE")?.to_vec();
        crypt_layer_rle(encryption_key, index as u32, &mut encoded);
        let pixels = decode_rle(&encoded, expected)?;
        let defaults = if index < bottom_layers as usize {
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
            z_mm: f32_at(data, record)?,
            params: LayerParams {
                exposure_s: f32_at(data, record + 4)?,
                light_off_delay_s: f32_at(data, record + 8)?,
                ..defaults
            },
        });
    }
    let volume = f32_at(data, 0x80)?;
    let weight = f32_at(data, 0x84)?;
    let cost = f32_at(data, 0x88)?;
    let density = if volume > 0.0 { weight / volume } else { 1.1 };
    let cost_per_kg = if weight > 0.0 {
        cost * 1000.0 / weight
    } else {
        30.0
    };
    Ok(PrintJob {
        machine_name,
        resolution,
        display_mm: (f32_at(data, 0x4C)?, f32_at(data, 0x50)?),
        machine_z_mm: f32_at(data, 0x54)?,
        layer_height_mm: f32_at(data, 0x08)?,
        bottom_layers,
        bottom,
        normal,
        transition_layers: 0,
        anti_alias_level: aa,
        blur_level: 0,
        resin_density_g_ml: density,
        resin_cost_per_kg: cost_per_kg,
        support_volume_ml: 0.0,
        modified_timestamp_minutes: u32_at(data, 0xB4)?,
        layers,
    })
}

fn layer_range(data: &[u8], record: usize) -> Result<(usize, usize)> {
    let page = u32_at(data, record + 20)? as u64;
    let address = u32_at(data, record + 12)? as u64;
    let offset = page
        .checked_mul(PAGE_SIZE)
        .and_then(|base| base.checked_add(address))
        .and_then(|offset| usize::try_from(offset).ok())
        .ok_or_else(|| invalid("PHZ layer data offset overflow"))?;
    Ok((offset, u32_at(data, record + 16)? as usize))
}

fn read_preview(data: &[u8], offset: usize) -> Result<()> {
    if offset == 0 {
        return Ok(());
    }
    bytes_at(
        data,
        offset,
        PREVIEW_HEADER_LEN as usize,
        "PHZ preview header",
    )?;
    let width = u32_at(data, offset)?;
    let height = u32_at(data, offset + 4)?;
    let image_offset = u32_at(data, offset + 8)? as usize;
    let image_len = u32_at(data, offset + 12)? as usize;
    if width == 0 || height == 0 {
        return Err(invalid("PHZ preview has zero dimensions"));
    }
    let payload = bytes_at(data, image_offset, image_len, "PHZ preview payload")?;
    let maximum = (payload.len() / 2)
        .checked_mul(4096)
        .ok_or_else(|| invalid("PHZ preview capacity overflow"))?;
    let expected = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| invalid("PHZ preview dimensions overflow"))?;
    if expected > maximum {
        return Err(invalid("PHZ preview is too short for its dimensions"));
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
        bytes_at(data, offset, 2, "PHZ field")?.try_into().unwrap(),
    ))
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes_at(data, offset, 4, "PHZ field")?.try_into().unwrap(),
    ))
}

fn f32_at(data: &[u8], offset: usize) -> Result<f32> {
    let value = f32::from_bits(u32_at(data, offset)?);
    if value.is_finite() {
        Ok(value)
    } else {
        Err(invalid(format!("PHZ field at {offset:#x} is not finite")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(resolution: (u32, u32)) -> PrintJob {
        let params = LayerParams {
            exposure_s: 4.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 15.0,
            ..LayerParams::default()
        };
        let mut image = LayerImage::new(resolution.0, resolution.1);
        for (index, pixel) in image.pixels.raw_mut().iter_mut().enumerate() {
            *pixel = [0, 32, 64, 128, 192, 248, 255][index % 7];
        }
        PrintJob {
            machine_name: "Phrozen Sonic Mini".into(),
            resolution,
            display_mm: (68.04, 120.96),
            machine_z_mm: 130.0,
            layer_height_mm: 0.05,
            bottom_layers: 2,
            bottom: LayerParams {
                exposure_s: 35.0,
                ..params
            },
            normal: params,
            transition_layers: 0,
            anti_alias_level: 4,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 123_456,
            layers: vec![Layer {
                image,
                z_mm: 0.05,
                params: LayerParams {
                    exposure_s: 35.0,
                    ..params
                },
            }],
        }
    }

    #[test]
    fn known_header_rle_and_encryption_vectors() {
        assert_eq!(
            encode_rle(&[0, 0, 0, 0, 255, 255, 255, 255], 8, 1).unwrap(),
            [0x80, 3, 0xFC, 3]
        );
        assert_eq!(encode_rle(&[0, 255], 2, 1).unwrap(), [0x80, 0xFC]);
        assert_eq!(
            encode_rle(&[255; 300], 300, 1).unwrap(),
            [0xFC, 0x7D, 0x18, 0xFC, 0x7D, 0x18]
        );
        assert_eq!(decode_rle(&[0xFC, 3], 4).unwrap(), [248; 4]);
        let mut encrypted: Vec<u8> = (0..12).collect();
        crypt_layer_rle(0x1234, 0, &mut encrypted);
        assert_eq!(
            encrypted,
            [0x08, 0x82, 0xDB, 0x1D, 0xF8, 0xE3, 0x65, 0x4F, 0xF8, 0x43, 0xE4, 0x7A]
        );
        crypt_layer_rle(0x1234, 0, &mut encrypted);
        assert_eq!(encrypted, (0..12).collect::<Vec<u8>>());

        let bytes = write(&job((8, 2))).unwrap();
        assert_eq!(&bytes[..8], &[0xAE, 0x83, 0xDA, 0x9F, 2, 0, 0, 0]);
        assert_eq!(u32_at(&bytes, 0x2C).unwrap(), HEADER_LEN as u32);
        assert_eq!(u32_at(&bytes, 0x38).unwrap(), 1);
        assert_eq!(u32_at(&bytes, 0xB0).unwrap(), 28);
        assert_eq!(u32_at(&bytes, 0xB8).unwrap(), 4);
        assert_eq!(u32_at(&bytes, 0xBC).unwrap(), 0x01060300);
    }

    #[test]
    fn grayscale_long_runs_and_metadata_round_trip() {
        let mut source = job((300, 3));
        source.layers[0].image.pixels.raw_mut()[..300].fill(255);
        source.layers[0].image.pixels.raw_mut()[300..600].fill(128);
        let decoded = read(&write(&source).unwrap()).unwrap();
        assert_eq!(decoded.machine_name, "Phrozen Sonic Mini");
        assert_eq!(decoded.modified_timestamp_minutes, 123_456);
        assert_eq!(decoded.anti_alias_level, 4);
        let expected: Vec<u8> = source.layers[0]
            .image
            .pixels
            .to_vec()
            .into_iter()
            .map(|pixel| (pixel >> 1).min(124) << 1)
            .collect();
        assert_eq!(decoded.layers[0].image.pixels.to_vec(), expected);
        assert_eq!(decoded.layers[0].params.exposure_s, 35.0);
        assert_eq!(decoded.normal.light_off_delay_s, 15.0);
    }

    #[test]
    fn encrypted_layers_round_trip() {
        let source = job((64, 32));
        let plain = write(&source).unwrap();
        let encrypted = write_with_encryption(&source, 0x1234).unwrap();
        assert_ne!(plain, encrypted);
        assert_eq!(u32_at(&encrypted, 0x58).unwrap(), 0x1234);
        let decoded = read(&encrypted).unwrap();
        let expected: Vec<u8> = source.layers[0]
            .image
            .pixels
            .to_vec()
            .into_iter()
            .map(|pixel| (pixel >> 1).min(124) << 1)
            .collect();
        assert_eq!(decoded.layers[0].image.pixels.to_vec(), expected);
    }

    #[test]
    fn representative_sonic_mini_profile_round_trip() {
        let source = job((1080, 1920));
        let decoded = read(&write(&source).unwrap()).unwrap();
        assert_eq!(decoded.machine_name, "Phrozen Sonic Mini");
        assert_eq!(decoded.resolution, (1080, 1920));
        assert_eq!(decoded.display_mm, (68.04, 120.96));
        assert_eq!(decoded.machine_z_mm, 130.0);
        assert_eq!(decoded.normal.exposure_s, 4.5);
        assert_eq!(decoded.bottom.exposure_s, 35.0);
        assert_eq!(decoded.normal.lift_speed_mm_min, 60.0);
        assert_eq!(decoded.normal.retract_speed_mm_min, 150.0);
    }

    #[test]
    fn rejects_malformed_truncated_and_overflowing_files() {
        let bytes = write(&job((16, 8))).unwrap();
        assert!(read(&[]).is_err());
        assert!(read(&bytes[..HEADER_LEN - 1]).is_err());
        assert!(read(&bytes[..bytes.len() - 1]).is_err());
        let mut magic = bytes.clone();
        magic[0] = 0;
        assert!(read(&magic).is_err());
        let mut version = bytes.clone();
        version[4..8].copy_from_slice(&3u32.to_le_bytes());
        assert!(matches!(read(&version), Err(Error::UnsupportedVersion(3))));
        let mut dimensions = bytes.clone();
        dimensions[0x18..0x1C].copy_from_slice(&u32::MAX.to_le_bytes());
        dimensions[0x1C..0x20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&dimensions).is_err());
        let mut zero = bytes.clone();
        zero[0x28..0x2C].copy_from_slice(&0u32.to_le_bytes());
        assert!(read(&zero).is_err());
        let mut offset = bytes;
        let table = u32_at(&offset, 0x24).unwrap() as usize;
        offset[table + 12..table + 16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&offset).is_err());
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
        source.layers[0].image = LayerImage::new(8, 8);
        assert!(write(&source).is_err());
        let mut source = job((16, 8));
        source.layers[0].image.pixels.pop();
        assert!(write(&source).is_err());
        let mut source = job((16, 8));
        source.machine_name = "Phrozen Sonic Mini 🚀".into();
        assert!(write(&source).is_err());
        assert!(decode_rle(&[0xFC, 2], 2).is_err());
        assert!(encode_rle(&[0; 3], 2, 2).is_err());
    }
}
