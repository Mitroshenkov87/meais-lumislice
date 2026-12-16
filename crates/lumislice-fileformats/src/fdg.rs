//! Flashforge/Voxelab FDG version 2 reader and writer.

use crate::ctb;
use byteorder::{LittleEndian, WriteBytesExt};
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintEstimate, PrintJob, Result};
use std::io::Write;

pub const MAGIC: u32 = 0xBD3C_7AC8;
pub const VERSION: u32 = 2;
const HEADER_LEN: u32 = 0xD8;
const PREVIEW_HEADER_LEN: u32 = 32;
const LAYER_DEF_LEN: u32 = 36;
const SMALL_PREVIEW_SIZE: (u32, u32) = (200, 125);
const LARGE_PREVIEW_SIZE: (u32, u32) = (400, 300);
const SOFTWARE_VERSION: u32 = 0x0106_0300;
const MAX_RUN: usize = 125;
const MAX_GRAY: u8 = 124;
const PAGE_SIZE: u64 = 1_u64 << 32;

pub fn encode_layer_rle(pixels: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let expected = pixel_count(width, height, "FDG layer")?;
    if pixels.len() != expected {
        return Err(Error::Invalid(format!(
            "FDG layer has {} pixels, expected {expected}",
            pixels.len()
        )));
    }
    let width = width as usize;
    let half = width / 2;
    let mut output = Vec::with_capacity(pixels.len() / 4 + 1);
    for row in pixels.chunks_exact(width) {
        encode_segment(&row[..half], &mut output);
        encode_segment(&row[half..], &mut output);
    }
    Ok(output)
}

fn encode_segment(pixels: &[u8], output: &mut Vec<u8>) {
    let mut index = 0;
    while index < pixels.len() {
        let gray = (pixels[index] >> 1).min(MAX_GRAY);
        let mut run = 1;
        while index + run < pixels.len() && (pixels[index + run] >> 1).min(MAX_GRAY) == gray {
            run += 1;
        }
        output.push(0x80 | gray);
        let mut repetitions = run - 1;
        while repetitions > 0 {
            let chunk = repetitions.min(MAX_RUN);
            output.push(chunk as u8);
            repetitions -= chunk;
        }
        index += run;
    }
}

pub fn decode_layer_rle(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let mut output = Vec::with_capacity(expected.min(1024 * 1024));
    let mut color = 0_u8;
    for &code in data {
        if code & 0x80 != 0 {
            color = ((code & 0x7F) << 1) | (code & 1);
            if color >= 0xFC {
                color = 0xFF;
            }
            if output.len() == expected {
                return Err(Error::Invalid(
                    "FDG RLE exceeds the layer dimensions".into(),
                ));
            }
            output.push(color);
        } else {
            let run = code as usize;
            if run == 0 {
                return Err(Error::Invalid("FDG RLE contains a zero-length run".into()));
            }
            if output
                .len()
                .checked_add(run)
                .is_none_or(|length| length > expected)
            {
                return Err(Error::Invalid(
                    "FDG RLE exceeds the layer dimensions".into(),
                ));
            }
            output.extend(std::iter::repeat_n(color, run));
        }
    }
    if output.len() != expected {
        return Err(Error::Invalid(format!(
            "FDG RLE produced {} pixels, expected {expected}",
            output.len()
        )));
    }
    Ok(output)
}

pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    if job.layers.is_empty() {
        return Err(Error::Invalid(
            "FDG output requires at least one layer".into(),
        ));
    }
    if job.normal.light_pwm > 255 || job.bottom.light_pwm > 255 {
        return Err(Error::Invalid(
            "FDG light PWM values must fit in 8 bits".into(),
        ));
    }
    let layer_count = u32::try_from(job.layers.len())
        .map_err(|_| Error::Invalid("FDG layer count exceeds u32::MAX".into()))?;
    let mut encoded = Vec::with_capacity(job.layers.len());
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if (layer.image.width, layer.image.height) != job.resolution {
            return Err(Error::Invalid(format!(
                "FDG layer {index} dimensions do not match the job resolution"
            )));
        }
        finite(layer.z_mm, "FDG layer position")?;
        finite(layer.params.exposure_s, "FDG layer exposure")?;
        finite(layer.params.light_off_delay_s, "FDG layer light-off delay")?;
        encoded.push(encode_layer_rle(
            &layer.image.pixels.to_vec(),
            job.resolution.0,
            job.resolution.1,
        )?);
    }
    for (value, name) in [
        (job.display_mm.0, "display width"),
        (job.display_mm.1, "display height"),
        (job.machine_z_mm, "machine Z"),
        (job.layer_height_mm, "layer height"),
        (job.normal.exposure_s, "normal exposure"),
        (job.bottom.exposure_s, "bottom exposure"),
        (job.normal.light_off_delay_s, "normal light-off delay"),
        (job.bottom.light_off_delay_s, "bottom light-off delay"),
        (job.normal.lift_height_mm, "normal lift height"),
        (job.normal.lift_speed_mm_min, "normal lift speed"),
        (job.normal.retract_speed_mm_min, "retract speed"),
        (job.bottom.lift_height_mm, "bottom lift height"),
        (job.bottom.lift_speed_mm_min, "bottom lift speed"),
    ] {
        finite(value, name)?;
    }

    let machine_name = job
        .machine_name
        .chars()
        .map(|character| {
            if character.is_ascii() {
                character as u8
            } else {
                b'?'
            }
        })
        .collect::<Vec<_>>();
    let machine_name_len = to_u32(machine_name.len(), "FDG machine name")?;
    let small_pixels = ctb::project_preview(&job.layers, job.resolution, SMALL_PREVIEW_SIZE);
    let small_rle = ctb::encode_preview_rle(&small_pixels);
    let large_pixels = ctb::project_preview(&job.layers, job.resolution, LARGE_PREVIEW_SIZE);
    let large_rle = ctb::encode_preview_rle(&large_pixels);
    let small_size = checked_add(
        PREVIEW_HEADER_LEN,
        to_u32(small_rle.len(), "FDG preview")?,
        "FDG preview size",
    )?;
    let large_size = checked_add(
        PREVIEW_HEADER_LEN,
        to_u32(large_rle.len(), "FDG preview")?,
        "FDG preview size",
    )?;
    let estimate = PrintEstimate::from_job(job);
    let print_time = seconds_to_u32(estimate.print_time_s)?;
    let volume = metadata_f32(estimate.resin_volume_ml, "FDG resin volume")?;
    let weight = metadata_f32(estimate.resin_weight_g, "FDG resin weight")?;
    let cost = metadata_f32(estimate.resin_cost, "FDG resin cost")?;

    let mut output = Vec::new();
    output.write_u32::<LittleEndian>(MAGIC)?;
    output.write_u32::<LittleEndian>(VERSION)?;
    output.write_u32::<LittleEndian>(layer_count)?;
    output.write_u32::<LittleEndian>(job.bottom_layers)?;
    output.write_u32::<LittleEndian>(1)?;
    output.write_u32::<LittleEndian>(job.bottom_layers)?;
    output.write_u32::<LittleEndian>(job.resolution.0)?;
    output.write_u32::<LittleEndian>(job.resolution.1)?;
    output.write_f32::<LittleEndian>(job.layer_height_mm)?;
    output.write_f32::<LittleEndian>(job.normal.exposure_s)?;
    output.write_f32::<LittleEndian>(job.bottom.exposure_s)?;

    let large_preview_offset_slot = output.len();
    output.write_u32::<LittleEndian>(0)?;
    let small_preview_offset_slot = output.len();
    output.write_u32::<LittleEndian>(0)?;
    let layer_table_offset_slot = output.len();
    output.write_u32::<LittleEndian>(0)?;
    output.write_u32::<LittleEndian>(print_time)?;
    output.write_u32::<LittleEndian>(1)?;
    output.write_u16::<LittleEndian>(job.normal.light_pwm)?;
    output.write_u16::<LittleEndian>(job.bottom.light_pwm)?;
    output.write_u32::<LittleEndian>(0)?;
    output.write_u32::<LittleEndian>(0)?;
    let print_height = job
        .layers
        .iter()
        .fold(0.0_f32, |height, layer| height.max(layer.z_mm));
    output.write_f32::<LittleEndian>(print_height)?;
    output.write_f32::<LittleEndian>(job.display_mm.0)?;
    output.write_f32::<LittleEndian>(job.display_mm.1)?;
    output.write_f32::<LittleEndian>(job.machine_z_mm)?;
    output.write_u32::<LittleEndian>(0)?;
    output.write_u32::<LittleEndian>(job.anti_alias_level.clamp(1, 16))?;
    output.write_u32::<LittleEndian>(0x4C)?;
    output.write_f32::<LittleEndian>(volume)?;
    output.write_f32::<LittleEndian>(weight)?;
    output.write_f32::<LittleEndian>(cost)?;

    let small_offset = HEADER_LEN;
    patch_u32(&mut output, small_preview_offset_slot, small_offset)?;
    let large_offset = checked_add(small_offset, small_size, "FDG large preview offset")?;
    patch_u32(&mut output, large_preview_offset_slot, large_offset)?;

    let machine_name_offset = checked_add(large_offset, large_size, "FDG machine name offset")?;
    output.write_u32::<LittleEndian>(machine_name_offset)?;
    output.write_u32::<LittleEndian>(machine_name_len)?;
    output.write_f32::<LittleEndian>(job.bottom.light_off_delay_s)?;
    output.write_f32::<LittleEndian>(job.normal.light_off_delay_s)?;
    output.write_u32::<LittleEndian>(0)?;
    output.write_f32::<LittleEndian>(job.bottom.lift_height_mm)?;
    output.write_f32::<LittleEndian>(job.bottom.lift_speed_mm_min)?;
    output.write_f32::<LittleEndian>(job.normal.lift_height_mm)?;
    output.write_f32::<LittleEndian>(job.normal.lift_speed_mm_min)?;
    output.write_f32::<LittleEndian>(job.normal.retract_speed_mm_min)?;
    for _ in 0..7 {
        output.write_u32::<LittleEndian>(0)?;
    }
    output.write_u32::<LittleEndian>(job.modified_timestamp_minutes)?;
    output.write_u32::<LittleEndian>(SOFTWARE_VERSION)?;
    for _ in 0..6 {
        output.write_u32::<LittleEndian>(0)?;
    }
    debug_assert_eq!(output.len(), HEADER_LEN as usize);

    debug_assert_eq!(small_offset as usize, output.len());
    write_preview_block(&mut output, small_offset, SMALL_PREVIEW_SIZE, &small_rle)?;
    debug_assert_eq!(large_offset as usize, output.len());
    write_preview_block(&mut output, large_offset, LARGE_PREVIEW_SIZE, &large_rle)?;
    output.write_all(&machine_name)?;

    let table_offset = to_u32(output.len(), "FDG layer table offset")?;
    patch_u32(&mut output, layer_table_offset_slot, table_offset)?;
    let table_size = layer_count
        .checked_mul(LAYER_DEF_LEN)
        .ok_or_else(|| Error::Invalid("FDG layer table size overflow".into()))?;
    let mut data_offset = checked_add(table_offset, table_size, "FDG layer data offset")?;
    for (layer, rle) in job.layers.iter().zip(&encoded) {
        let data_len = to_u32(rle.len(), "FDG encoded layer")?;
        output.write_f32::<LittleEndian>(layer.z_mm)?;
        output.write_f32::<LittleEndian>(layer.params.exposure_s)?;
        output.write_f32::<LittleEndian>(layer.params.light_off_delay_s)?;
        output.write_u32::<LittleEndian>(data_offset)?;
        output.write_u32::<LittleEndian>(data_len)?;
        output.write_u32::<LittleEndian>(0)?;
        output.write_u32::<LittleEndian>(0)?;
        output.write_u32::<LittleEndian>(0)?;
        output.write_u32::<LittleEndian>(0)?;
        data_offset = checked_add(data_offset, data_len, "FDG layer data offset")?;
    }
    for rle in &encoded {
        output.write_all(rle)?;
    }
    Ok(output)
}

fn write_preview_block(
    output: &mut Vec<u8>,
    offset: u32,
    size: (u32, u32),
    data: &[u8],
) -> Result<()> {
    output.write_u32::<LittleEndian>(size.0)?;
    output.write_u32::<LittleEndian>(size.1)?;
    output.write_u32::<LittleEndian>(checked_add(
        offset,
        PREVIEW_HEADER_LEN,
        "FDG preview image offset",
    )?)?;
    output.write_u32::<LittleEndian>(to_u32(data.len(), "FDG preview")?)?;
    for _ in 0..4 {
        output.write_u32::<LittleEndian>(0)?;
    }
    output.write_all(data)?;
    Ok(())
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    if u32_at(data, 0)? != MAGIC {
        return Err(Error::Invalid("not an FDG container".into()));
    }
    let version = u32_at(data, 4)?;
    if version != VERSION {
        return Err(Error::UnsupportedVersion(version));
    }
    bytes_at(data, 0, HEADER_LEN as usize, "FDG header")?;
    validate_preview(data, u32_at(data, 0x2C)? as usize)?;
    validate_preview(data, u32_at(data, 0x30)? as usize)?;

    let resolution = (u32_at(data, 0x18)?, u32_at(data, 0x1C)?);
    let expected = pixel_count(resolution.0, resolution.1, "FDG layer")?;
    let layer_count = u32_at(data, 0x08)? as usize;
    if layer_count == 0 {
        return Err(Error::Invalid("FDG file contains no layers".into()));
    }
    let table_offset = u32_at(data, 0x34)? as usize;
    bytes_at(
        data,
        table_offset,
        layer_count
            .checked_mul(LAYER_DEF_LEN as usize)
            .ok_or_else(|| Error::Invalid("FDG layer table overflow".into()))?,
        "FDG layer table",
    )?;
    let machine_name = read_machine_name(data)?;
    let normal = LayerParams {
        exposure_s: f32_at(data, 0x24)?,
        light_off_delay_s: f32_at(data, 0x80)?,
        lift_height_mm: f32_at(data, 0x90)?,
        lift_speed_mm_min: f32_at(data, 0x94)?,
        retract_speed_mm_min: f32_at(data, 0x98)?,
        light_pwm: u16_at(data, 0x40)?,
        ..LayerParams::default()
    };
    let bottom = LayerParams {
        exposure_s: f32_at(data, 0x28)?,
        light_off_delay_s: f32_at(data, 0x7C)?,
        lift_height_mm: f32_at(data, 0x88)?,
        lift_speed_mm_min: f32_at(data, 0x8C)?,
        light_pwm: u16_at(data, 0x42)?,
        ..normal
    };
    let mut layers = Vec::with_capacity(layer_count);
    for index in 0..layer_count {
        let record = table_offset + index * LAYER_DEF_LEN as usize;
        let page = u32_at(data, record + 20)? as u64;
        let address = page
            .checked_mul(PAGE_SIZE)
            .and_then(|base| base.checked_add(u32_at(data, record + 12).ok()? as u64))
            .and_then(|address| usize::try_from(address).ok())
            .ok_or_else(|| Error::Invalid("FDG layer address overflow".into()))?;
        let data_len = u32_at(data, record + 16)? as usize;
        let pixels = decode_layer_rle(
            bytes_at(data, address, data_len, "FDG layer RLE")?,
            expected,
        )?;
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
                ..normal
            },
        });
    }
    let volume = f32_at(data, 0x68)?;
    let weight = f32_at(data, 0x6C)?;
    let cost = f32_at(data, 0x70)?;
    Ok(PrintJob {
        machine_name,
        resolution,
        display_mm: (f32_at(data, 0x50)?, f32_at(data, 0x54)?),
        machine_z_mm: f32_at(data, 0x58)?,
        layer_height_mm: f32_at(data, 0x20)?,
        bottom_layers: u32_at(data, 0x0C)?,
        bottom,
        normal,
        transition_layers: 0,
        anti_alias_level: u32_at(data, 0x60)?.clamp(1, 16),
        blur_level: 0,
        resin_density_g_ml: if volume > 0.0 { weight / volume } else { 1.1 },
        resin_cost_per_kg: if weight > 0.0 {
            cost * 1000.0 / weight
        } else {
            30.0
        },
        support_volume_ml: 0.0,
        modified_timestamp_minutes: u32_at(data, 0xB8)?,
        layers,
    })
}

fn validate_preview(data: &[u8], offset: usize) -> Result<()> {
    if offset == 0 {
        return Ok(());
    }
    bytes_at(
        data,
        offset,
        PREVIEW_HEADER_LEN as usize,
        "FDG preview header",
    )?;
    let width = u32_at(data, offset)?;
    let height = u32_at(data, offset + 4)?;
    let expected = pixel_count(width, height, "FDG preview")?;
    let image_offset = u32_at(data, offset + 8)? as usize;
    let image_len = u32_at(data, offset + 12)? as usize;
    let image = bytes_at(data, image_offset, image_len, "FDG preview image")?;
    if image_len == expected.saturating_mul(2) {
        return Ok(());
    }
    ctb::decode_preview_rle(image, width, height)?;
    Ok(())
}

fn read_machine_name(data: &[u8]) -> Result<String> {
    let offset = u32_at(data, 0x74)? as usize;
    let len = u32_at(data, 0x78)? as usize;
    if offset == 0 || len == 0 {
        return Ok("Imported FDG".into());
    }
    Ok(String::from_utf8_lossy(bytes_at(data, offset, len, "FDG machine name")?).into_owned())
}

fn pixel_count(width: u32, height: u32, name: &str) -> Result<usize> {
    width
        .checked_mul(height)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| Error::Invalid(format!("invalid {name} dimensions {width}x{height}")))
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
        bytes_at(data, offset, 4, "FDG field")?.try_into().unwrap(),
    ))
}

fn u16_at(data: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(
        bytes_at(data, offset, 2, "FDG field")?.try_into().unwrap(),
    ))
}

fn f32_at(data: &[u8], offset: usize) -> Result<f32> {
    let value = f32::from_bits(u32_at(data, offset)?);
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Invalid(format!(
            "FDG field at {offset:#x} is not finite"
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

fn metadata_f32(value: f64, name: &str) -> Result<f32> {
    let converted = value as f32;
    finite(converted, name)?;
    Ok(converted)
}

fn seconds_to_u32(value: f64) -> Result<u32> {
    if value.is_finite() && value >= 0.0 && value <= u32::MAX as f64 {
        Ok(value as u32)
    } else {
        Err(Error::Invalid("FDG print time is out of range".into()))
    }
}

fn to_u32(value: usize, name: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| Error::Invalid(format!("{name} exceeds u32::MAX")))
}

fn checked_add(left: u32, right: u32, name: &str) -> Result<u32> {
    left.checked_add(right)
        .ok_or_else(|| Error::Invalid(format!("{name} overflow")))
}

fn patch_u32(output: &mut [u8], offset: usize, value: u32) -> Result<()> {
    let target = output
        .get_mut(offset..offset + 4)
        .ok_or_else(|| Error::Invalid("FDG header patch is outside the header".into()))?;
    target.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job_with_size(width: u32, height: u32) -> PrintJob {
        let normal = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.5,
            ..LayerParams::default()
        };
        let bottom = LayerParams {
            exposure_s: 30.0,
            lift_height_mm: 8.0,
            lift_speed_mm_min: 90.0,
            ..normal
        };
        let mut pixels = vec![0; (width * height) as usize];
        for (index, pixel) in pixels.iter_mut().enumerate() {
            *pixel = match index % 17 {
                0 => 255,
                1 => 128,
                2 => 63,
                _ => 0,
            };
        }
        PrintJob {
            machine_name: "Voxelab Proxima 6".into(),
            resolution: (width, height),
            display_mm: (82.62, 130.56),
            machine_z_mm: 155.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom,
            normal,
            transition_layers: 0,
            anti_alias_level: 4,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 1_234_567,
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
                let gray = (pixel >> 1).min(124);
                (gray << 1) | (gray & 1)
            })
            .collect()
    }

    #[test]
    fn layer_known_bytes_and_long_runs() {
        assert_eq!(
            encode_layer_rle(&[0, 2, 255], 3, 1).unwrap(),
            [0x80, 0x81, 0xFC]
        );
        assert_eq!(
            decode_layer_rle(&[0x80, 0x81, 0xFC], 3).unwrap(),
            [0, 3, 248]
        );
        let encoded = encode_layer_rle(&[255; 300], 300, 1).unwrap();
        assert_eq!(encoded, [0xFC, 125, 24, 0xFC, 125, 24]);
        assert_eq!(decode_layer_rle(&encoded, 300).unwrap(), vec![248; 300]);
        assert_eq!(
            encode_layer_rle(&[255; 6], 3, 2).unwrap(),
            [0xFC, 0xFC, 1, 0xFC, 0xFC, 1]
        );
    }

    #[test]
    fn layer_round_trip_grayscale_and_rejects_damage() {
        let pixels = (0..4096)
            .map(|index| ((index * 37) & 0xFF) as u8)
            .collect::<Vec<_>>();
        let encoded = encode_layer_rle(&pixels, 64, 64).unwrap();
        assert_eq!(
            decode_layer_rle(&encoded, pixels.len()).unwrap(),
            quantized(&pixels)
        );
        assert!(decode_layer_rle(&encoded[..encoded.len() - 1], pixels.len()).is_err());
        assert!(decode_layer_rle(&[0], 1).is_err());
        assert!(decode_layer_rle(&[0x80, 2], 1).is_err());
        assert!(encode_layer_rle(&[0; 3], 2, 2).is_err());
    }

    #[test]
    fn container_round_trip_has_previews_tables_and_metadata() {
        let job = job_with_size(64, 32);
        let bytes = write(&job).unwrap();
        assert_eq!(u32_at(&bytes, 0).unwrap(), MAGIC);
        assert_eq!(u32_at(&bytes, 4).unwrap(), VERSION);
        assert_eq!(u32_at(&bytes, 0x60).unwrap(), 4);
        assert_eq!(u32_at(&bytes, 0xB8).unwrap(), 1_234_567);
        for (field, size) in [(0x2C, LARGE_PREVIEW_SIZE), (0x30, SMALL_PREVIEW_SIZE)] {
            let offset = u32_at(&bytes, field).unwrap() as usize;
            assert_eq!(
                (
                    u32_at(&bytes, offset).unwrap(),
                    u32_at(&bytes, offset + 4).unwrap()
                ),
                size
            );
            let image_offset = u32_at(&bytes, offset + 8).unwrap() as usize;
            let image_len = u32_at(&bytes, offset + 12).unwrap() as usize;
            ctb::decode_preview_rle(
                &bytes[image_offset..image_offset + image_len],
                size.0,
                size.1,
            )
            .unwrap();
        }
        let decoded = read(&bytes).unwrap();
        assert_eq!(decoded.machine_name, job.machine_name);
        assert_eq!(decoded.resolution, job.resolution);
        assert_eq!(decoded.layers.len(), 2);
        assert_eq!(
            decoded.layers[0].image.pixels.to_vec(),
            quantized(&job.layers[0].image.pixels.to_vec())
        );
        assert_eq!(decoded.layers[0].params.exposure_s, 30.0);
        assert_eq!(decoded.bottom.lift_speed_mm_min, 90.0);
        assert!((decoded.resin_density_g_ml - 1.1).abs() < 0.0001);
    }

    #[test]
    fn all_five_machine_profiles_round_trip() {
        for name in [
            "Flashforge Foto 6.0",
            "Flashforge Foto 8.9",
            "Voxelab Ceres 8.9",
            "Voxelab Polaris 5.5",
            "Voxelab Proxima 6",
        ] {
            let mut job = job_with_size(8, 8);
            job.machine_name = name.into();
            assert_eq!(read(&write(&job).unwrap()).unwrap().machine_name, name);
        }
    }

    #[test]
    fn rejects_zero_layers_bad_magic_truncation_and_overflow() {
        let mut job = job_with_size(8, 8);
        job.layers.clear();
        assert!(write(&job).is_err());
        let bytes = write(&job_with_size(8, 8)).unwrap();
        for length in [0, 4, HEADER_LEN as usize - 1, bytes.len() - 1] {
            assert!(read(&bytes[..length]).is_err());
        }
        let mut damaged = bytes.clone();
        damaged[0] = 0;
        assert!(read(&damaged).is_err());
        let mut damaged = bytes.clone();
        damaged[4..8].copy_from_slice(&3_u32.to_le_bytes());
        assert!(read(&damaged).is_err());
        let mut damaged = bytes.clone();
        damaged[0x18..0x1C].copy_from_slice(&u32::MAX.to_le_bytes());
        damaged[0x1C..0x20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&damaged).is_err());
        let table = u32_at(&bytes, 0x34).unwrap() as usize;
        let mut damaged = bytes;
        damaged[table + 20..table + 24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&damaged).is_err());
    }

    #[test]
    fn representative_full_resolution_layer() {
        let job = job_with_size(1620, 2560);
        let decoded = read(&write(&job).unwrap()).unwrap();
        assert_eq!(decoded.resolution, (1620, 2560));
        assert_eq!(decoded.layers[0].image.pixels.len(), 1620 * 2560);
        assert_eq!(
            decoded.layers[0].image.pixels.to_vec(),
            quantized(&job.layers[0].image.pixels.to_vec())
        );
    }
}
