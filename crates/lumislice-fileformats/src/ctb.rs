//! Unencrypted CTB v4 writer (canonical magic 0x12FD0106, version 4).
//!
//! Byte layout and RLE codec follow the public CTB format description
//! documented by UVtools.
//!
//! Layout written here (all little-endian, unencrypted):
//!   - CTB Header (0x70 bytes)
//!   - Small 200x125 preview (32-byte header + RGB565/RLE15 payload)
//!   - Large 400x300 preview (32-byte header + RGB565/RLE15 payload)
//!   - PrintParameters block (0x3C bytes)
//!   - SlicerInfo block (0x4C bytes, packed fields)
//!   - Machine name UTF-8 bytes (if non-empty)
//!   - Zero-filled 320-byte notice area
//!   - PrintParametersV4 block (0x1D0 bytes)
//!   - Per-layer definition table (`layer_count * 36` bytes)
//!   - Per-layer 84-byte extended definition followed by CTB RLE image data
//!
//! AA=1 uses thresholded RLE; levels 2-16 use the verified 7-bit grayscale
//! encoding and the matching slicer-info fields.
//! See `docs/ctb-v4-format.md` for the compatibility and validation limits.

use byteorder::{LittleEndian, WriteBytesExt};
use lumislice_core::{Error, Layer, LayerParams, PrintJob, Result};
use std::io::Write;

/// Legacy CTB magic used by versions 1-3; accepted by UVtools when reading v4.
pub const MAGIC_CTB: u32 = 0x12FD0086;
/// Canonical magic written for CTB versions 4 and 5.
pub const MAGIC_CTB_V4: u32 = 0x12FD0106;
pub const VERSION: u32 = 4;

const HEADER_LEN: u32 = 0x70; // 112 bytes, including total model height
const PREVIEW_HEADER_LEN: u32 = 32; // 8 * u32
const LARGE_PREVIEW_SIZE: (u32, u32) = (400, 300);
const SMALL_PREVIEW_SIZE: (u32, u32) = (200, 125);
const MAX_PREVIEW_RUN: usize = 0x0FFF;
const PRINT_PARAMS_LEN: u32 = 0x3C; // 60 bytes (15 * 4)
const SLICER_INFO_LEN: u32 = 0x4C; // 76 packed bytes, excluding machine name
const NOTICE_LEN: u32 = 320;
const PRINT_PARAMS_V4_LEN: u32 = 0x1D0; // 21 fields (84 bytes) + 380 reserved
const LAYER_DEF_LEN: u32 = 36; // 9 * 4
const LAYER_DATA_EX_LEN: u32 = LAYER_DEF_LEN + 48;

const MAX_RLE_RUN: usize = 0x0FFF_FFFF;

/// Encode an AA=1 layer, thresholding pixels at `0x80` to gray7 0 or 127.
pub fn encode_rle(pixels: &[u8]) -> Vec<u8> {
    encode_rle_with(pixels, |pixel| if pixel >= 0x80 { 0x7F } else { 0 })
}

/// Encode 8-bit grayscale as CTB gray7 using the public UVtools `pixel >> 1`
/// quantization. The RLE grammar is identical for AA=1 and AA>1.
pub fn encode_rle_grayscale(pixels: &[u8]) -> Vec<u8> {
    encode_rle_with(pixels, |pixel| pixel >> 1)
}

/// Each run starts with gray7 in bits 0..=6. Bit 7 clear means one pixel; set
/// means a 1-4 byte big-endian length follows, with a 7/14/21/28-bit prefix.
fn encode_rle_with(pixels: &[u8], to_gray7: impl Fn(u8) -> u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() / 8 + 1);
    if pixels.is_empty() {
        return out;
    }

    let flush = |out: &mut Vec<u8>, gray7: u8, mut run: usize| {
        while run > 0 {
            let chunk = run.min(MAX_RLE_RUN);
            if chunk == 1 {
                out.push(gray7);
            } else {
                out.push(gray7 | 0x80);
                if chunk <= 0x7F {
                    out.push(chunk as u8);
                } else if chunk <= 0x3FFF {
                    out.push(0x80 | ((chunk >> 8) as u8));
                    out.push((chunk & 0xFF) as u8);
                } else if chunk <= 0x001F_FFFF {
                    out.push(0xC0 | ((chunk >> 16) as u8));
                    out.push(((chunk >> 8) & 0xFF) as u8);
                    out.push((chunk & 0xFF) as u8);
                } else {
                    out.push(0xE0 | ((chunk >> 24) as u8));
                    out.push(((chunk >> 16) & 0xFF) as u8);
                    out.push(((chunk >> 8) & 0xFF) as u8);
                    out.push((chunk & 0xFF) as u8);
                }
            }
            run -= chunk;
        }
    };

    let mut cur = to_gray7(pixels[0]);
    let mut run: usize = 0;
    for &p in pixels {
        let g = to_gray7(p);
        if g == cur {
            run += 1;
        } else {
            flush(&mut out, cur, run);
            cur = g;
            run = 1;
        }
    }
    flush(&mut out, cur, run);
    out
}

/// Decode CTB RLE bytes back into an 8-bit grayscale buffer of exactly
/// `expected` pixels (`0x00` -> `0x00`, `0x7F` -> `0xFF`).
pub fn decode_rle(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(expected);
    let mut i = 0usize;

    while i < data.len() {
        let color_byte = data[i];
        i += 1;

        let gray7 = color_byte & 0x7F;
        let gray8 = if gray7 == 0 { 0x00u8 } else { (gray7 << 1) | 1 };

        let run: usize = if (color_byte & 0x80) == 0 {
            1
        } else {
            if i >= data.len() {
                return Err(Error::Invalid(
                    "CTB RLE truncated before run-length byte".into(),
                ));
            }
            let b0 = data[i];
            i += 1;
            if (b0 & 0x80) == 0 {
                b0 as usize
            } else if (b0 & 0xC0) == 0x80 {
                if i >= data.len() {
                    return Err(Error::Invalid(
                        "CTB RLE truncated in 2-byte run length".into(),
                    ));
                }
                let b1 = data[i];
                i += 1;
                (((b0 & 0x3F) as usize) << 8) | (b1 as usize)
            } else if (b0 & 0xE0) == 0xC0 {
                if i + 1 >= data.len() {
                    return Err(Error::Invalid(
                        "CTB RLE truncated in 3-byte run length".into(),
                    ));
                }
                let b1 = data[i];
                let b2 = data[i + 1];
                i += 2;
                (((b0 & 0x1F) as usize) << 16) | ((b1 as usize) << 8) | (b2 as usize)
            } else if (b0 & 0xF0) == 0xE0 {
                if i + 2 >= data.len() {
                    return Err(Error::Invalid(
                        "CTB RLE truncated in 4-byte run length".into(),
                    ));
                }
                let b1 = data[i];
                let b2 = data[i + 1];
                let b3 = data[i + 2];
                i += 3;
                (((b0 & 0x0F) as usize) << 24)
                    | ((b1 as usize) << 16)
                    | ((b2 as usize) << 8)
                    | (b3 as usize)
            } else {
                return Err(Error::Invalid(format!(
                    "CTB RLE invalid run-length prefix byte {:#04x}",
                    b0
                )));
            }
        };

        if run == 0 {
            return Err(Error::Invalid("CTB RLE encountered zero-length run".into()));
        }
        if out.len().checked_add(run).map_or(true, |n| n > expected) {
            return Err(Error::Invalid(format!(
                "CTB RLE run of {} pixels exceeds expected length {}",
                run, expected
            )));
        }
        out.extend(std::iter::repeat(gray8).take(run));
    }

    if out.len() != expected {
        return Err(Error::Invalid(format!(
            "CTB RLE decoded {} pixels, expected {}",
            out.len(),
            expected
        )));
    }
    Ok(out)
}

pub(crate) fn project_preview(
    layers: &[Layer],
    resolution: (u32, u32),
    size: (u32, u32),
) -> Vec<u16> {
    let (source_w, source_h) = (resolution.0 as usize, resolution.1 as usize);
    let (target_w, target_h) = (size.0 as usize, size.1 as usize);
    let mut projection = vec![0u8; source_w * source_h];
    for layer in layers {
        for (projected, &pixel) in projection
            .iter_mut()
            .zip(layer.image.pixels.to_vec().iter())
        {
            *projected = (*projected).max(pixel);
        }
    }

    let source_aspect = source_w as u64 * target_h as u64;
    let target_aspect = target_w as u64 * source_h as u64;
    let (fit_w, fit_h) = if source_aspect > target_aspect {
        (target_w, (source_h * target_w / source_w).max(1))
    } else {
        ((source_w * target_h / source_h).max(1), target_h)
    };
    let offset_x = (target_w - fit_w) / 2;
    let offset_y = (target_h - fit_h) / 2;
    let mut result = vec![0u16; target_w * target_h];

    for y in 0..fit_h {
        let source_y0 = y * source_h / fit_h;
        let source_y1 = ((y + 1) * source_h / fit_h).max(source_y0 + 1);
        for x in 0..fit_w {
            let source_x0 = x * source_w / fit_w;
            let source_x1 = ((x + 1) * source_w / fit_w).max(source_x0 + 1);
            let mut sum = 0u64;
            let mut count = 0u64;
            for source_y in source_y0..source_y1 {
                for source_x in source_x0..source_x1 {
                    sum += projection[source_y * source_w + source_x] as u64;
                    count += 1;
                }
            }
            let gray = ((sum + count / 2) / count) as u16;
            result[(y + offset_y) * target_w + x + offset_x] =
                ((gray >> 3) << 11) | ((gray >> 2) << 5) | (gray >> 3);
        }
    }
    result
}

/// Encode canonical RGB565 pixels using CTB's RGB15/RLE15 preview grammar.
pub fn encode_preview_rle(pixels: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() * 2);
    let mut index = 0;
    while index < pixels.len() {
        let color = pixels[index];
        let mut run = 1;
        while index + run < pixels.len() && pixels[index + run] == color {
            run += 1;
        }
        let mut remaining = run;
        while remaining > 0 {
            let chunk = remaining.min(MAX_PREVIEW_RUN);
            if chunk <= 2 {
                for _ in 0..chunk {
                    out.extend_from_slice(&(color & !0x20).to_le_bytes());
                }
            } else {
                out.extend_from_slice(&(color | 0x20).to_le_bytes());
                out.extend_from_slice(&(0x3000 | (chunk as u16 - 1)).to_le_bytes());
            }
            remaining -= chunk;
        }
        index += run;
    }
    out
}

/// Decode preview RLE into canonical RGB565 words with the run flag cleared.
pub fn decode_preview_rle(data: &[u8], width: u32, height: u32) -> Result<Vec<u16>> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| Error::Invalid("preview dimensions overflow pixel count".into()))?;
    let mut pixels = Vec::with_capacity(expected);
    let mut index = 0;
    while index < data.len() {
        if index + 2 > data.len() {
            return Err(Error::Invalid("truncated preview pixel".into()));
        }
        let color = u16::from_le_bytes([data[index], data[index + 1]]);
        index += 2;
        let mut run = 1usize;
        if color & 0x20 != 0 {
            if index + 2 > data.len() {
                return Err(Error::Invalid("truncated preview run length".into()));
            }
            let encoded_run = u16::from_le_bytes([data[index], data[index + 1]]);
            index += 2;
            if encoded_run & 0xF000 != 0x3000 {
                return Err(Error::Invalid("invalid preview run-length prefix".into()));
            }
            run += (encoded_run & 0x0FFF) as usize;
        }
        if pixels.len().checked_add(run).map_or(true, |n| n > expected) {
            return Err(Error::Invalid("preview RLE exceeds image bounds".into()));
        }
        pixels.extend(std::iter::repeat(color & !0x20).take(run));
    }
    if pixels.len() != expected {
        return Err(Error::Invalid(format!(
            "preview RLE decoded {} pixels, expected {expected}",
            pixels.len()
        )));
    }
    Ok(pixels)
}

fn write_preview<W: Write>(
    w: &mut W,
    preview_off: u32,
    size: (u32, u32),
    data: &[u8],
) -> Result<u32> {
    let image_data_offset = preview_off
        .checked_add(PREVIEW_HEADER_LEN)
        .ok_or_else(|| Error::Invalid("preview image offset overflow".into()))?;
    let image_data_len = u32::try_from(data.len())
        .map_err(|_| Error::Invalid("preview image exceeds u32::MAX bytes".into()))?;
    let total_size = PREVIEW_HEADER_LEN
        .checked_add(image_data_len)
        .ok_or_else(|| Error::Invalid("preview block size overflow".into()))?;

    w.write_u32::<LittleEndian>(size.0)?;
    w.write_u32::<LittleEndian>(size.1)?;
    w.write_u32::<LittleEndian>(image_data_offset)?;
    w.write_u32::<LittleEndian>(image_data_len)?;
    for _ in 0..4 {
        w.write_u32::<LittleEndian>(0)?;
    }
    w.write_all(data)?;
    Ok(total_size)
}

fn write_layer_def<W: Write>(
    w: &mut W,
    z: f32,
    params: &LayerParams,
    data_offset: u32,
    data_len: u32,
) -> Result<()> {
    w.write_f32::<LittleEndian>(z)?;
    w.write_f32::<LittleEndian>(params.exposure_s)?;
    w.write_f32::<LittleEndian>(0.0)?; // legacy light-off delay; rest times are used for v4
    w.write_u32::<LittleEndian>(data_offset)?;
    w.write_u32::<LittleEndian>(data_len)?;
    w.write_u32::<LittleEndian>(0)?; // page number (files below 4 GiB)
    w.write_u32::<LittleEndian>(LAYER_DATA_EX_LEN)?;
    w.write_u32::<LittleEndian>(0)?;
    w.write_u32::<LittleEndian>(0)?;
    Ok(())
}

fn write_layer_data_ex<W: Write>(
    w: &mut W,
    layer: &Layer,
    data_offset: u32,
    data_len: u32,
) -> Result<()> {
    write_layer_def(w, layer.z_mm, &layer.params, data_offset, data_len)?;
    w.write_u32::<LittleEndian>(LAYER_DATA_EX_LEN + data_len)?;
    let params = &layer.params;
    w.write_f32::<LittleEndian>(params.lift_height_mm)?;
    w.write_f32::<LittleEndian>(params.lift_speed_mm_min)?;
    w.write_f32::<LittleEndian>(params.lift_height_2_mm)?;
    w.write_f32::<LittleEndian>(params.lift_speed_2_mm_min)?;
    w.write_f32::<LittleEndian>(params.retract_speed_mm_min)?;
    w.write_f32::<LittleEndian>(params.retract_height_2_mm)?;
    w.write_f32::<LittleEndian>(params.retract_speed_2_mm_min)?;
    w.write_f32::<LittleEndian>(params.rest_before_lift_s)?;
    w.write_f32::<LittleEndian>(params.rest_after_lift_s)?;
    w.write_f32::<LittleEndian>(params.light_off_delay_s)?; // rest after retract
    w.write_f32::<LittleEndian>(f32::from(params.light_pwm))?;
    Ok(())
}

pub(crate) fn estimated_print_time(job: &PrintJob) -> u32 {
    let seconds = lumislice_core::PrintEstimate::from_job(job).print_time_s;
    ((seconds * 100.0).round() / 100.0) as u32
}

pub(crate) fn resin_estimates(job: &PrintJob) -> (f32, f32, f32) {
    let estimate = lumislice_core::PrintEstimate::from_job(job);
    (
        estimate.resin_volume_ml as f32,
        estimate.resin_weight_g as f32,
        estimate.resin_cost as f32,
    )
}

/// Serialize a [`PrintJob`] to unencrypted CTB v4 bytes.
pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    let (px_w, px_h) = job.resolution;
    if px_w == 0 || px_h == 0 {
        return Err(Error::Invalid(format!(
            "invalid CTB resolution: {}x{}",
            px_w, px_h
        )));
    }
    px_w.checked_mul(px_h).ok_or_else(|| {
        Error::Invalid(format!(
            "CTB resolution {}x{} overflows pixel count",
            px_w, px_h
        ))
    })?;

    if !(1..=16).contains(&job.anti_alias_level) {
        return Err(Error::Invalid(format!(
            "CTB anti-alias level {} is outside 1..=16",
            job.anti_alias_level
        )));
    }
    if !job.resin_density_g_ml.is_finite()
        || job.resin_density_g_ml <= 0.0
        || !job.resin_cost_per_kg.is_finite()
        || job.resin_cost_per_kg < 0.0
    {
        return Err(Error::Invalid(
            "resin density must be positive and cost per kilogram must be non-negative".into(),
        ));
    }

    let n = u32::try_from(job.layers.len())
        .map_err(|_| Error::Invalid("layer count exceeds u32::MAX".into()))?;

    let grayscale = job.anti_alias_level > 1
        || job.layers.iter().any(|layer| {
            layer
                .image
                .pixels
                .runs()
                .any(|(pixel, _)| pixel != 0 && pixel != 255)
        });
    // Validate and encode all layers first so we know exact sizes.
    let mut encoded: Vec<Vec<u8>> = Vec::with_capacity(job.layers.len());
    for (i, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if layer.image.width != px_w || layer.image.height != px_h {
            return Err(Error::Invalid(format!(
                "layer {} dimensions {}x{} do not match job resolution {}x{}",
                i, layer.image.width, layer.image.height, px_w, px_h
            )));
        }
        encoded.push(if grayscale {
            encode_rle_grayscale(&layer.image.pixels.to_vec())
        } else {
            encode_rle(&layer.image.pixels.to_vec())
        });
    }

    // Preview blocks immediately follow the header.
    let small_pixels = project_preview(&job.layers, job.resolution, SMALL_PREVIEW_SIZE);
    let large_pixels = project_preview(&job.layers, job.resolution, LARGE_PREVIEW_SIZE);
    let small_data = encode_preview_rle(&small_pixels);
    let large_data = encode_preview_rle(&large_pixels);
    let mut previews = Vec::new();
    let small_off = HEADER_LEN;
    let small_size = write_preview(&mut previews, small_off, SMALL_PREVIEW_SIZE, &small_data)?;
    let large_off = small_off
        .checked_add(small_size)
        .ok_or_else(|| Error::Invalid("large preview offset overflow".into()))?;
    let large_size = write_preview(&mut previews, large_off, LARGE_PREVIEW_SIZE, &large_data)?;

    // PrintParameters and SlicerInfo blocks.
    let print_params_off = large_off
        .checked_add(large_size)
        .ok_or_else(|| Error::Invalid("print parameters offset overflow".into()))?;
    let slicer_info_off = print_params_off
        .checked_add(PRINT_PARAMS_LEN)
        .ok_or_else(|| Error::Invalid("slicer info offset overflow".into()))?;

    // Optional UTF-8 machine name right after SlicerInfo.
    let machine_name_bytes = job.machine_name.as_bytes();
    let machine_name_size = u32::try_from(machine_name_bytes.len())
        .map_err(|_| Error::Invalid("machine_name exceeds u32::MAX bytes".into()))?;
    let after_slicer_info = slicer_info_off
        .checked_add(SLICER_INFO_LEN)
        .ok_or_else(|| Error::Invalid("slicer info end offset overflow".into()))?;
    let machine_name_off = if machine_name_size > 0 {
        after_slicer_info
    } else {
        0
    };

    // Version 4 places a notice area and an additional parameter block between
    // the machine name and layer table. The notice bytes are intentionally zero.
    let notice_off = after_slicer_info
        .checked_add(machine_name_size)
        .ok_or_else(|| Error::Invalid("notice offset overflow".into()))?;
    let print_params_v4_off = notice_off
        .checked_add(NOTICE_LEN)
        .ok_or_else(|| Error::Invalid("v4 print parameters offset overflow".into()))?;
    let layer_table_off = print_params_v4_off
        .checked_add(PRINT_PARAMS_V4_LEN)
        .ok_or_else(|| Error::Invalid("layer table offset overflow".into()))?;
    let table_bytes = n
        .checked_mul(LAYER_DEF_LEN)
        .ok_or_else(|| Error::Invalid("layer table size overflow".into()))?;
    let layer_data_off = layer_table_off
        .checked_add(table_bytes)
        .ok_or_else(|| Error::Invalid("layer data offset overflow".into()))?;

    let (resin_volume_ml, resin_weight_g, resin_cost) = resin_estimates(job);

    // 1. CTB v4 Header (0x70 bytes).
    let mut buf = Vec::new();
    buf.write_u32::<LittleEndian>(MAGIC_CTB_V4)?; // 0x00
    buf.write_u32::<LittleEndian>(VERSION)?; // 0x04
    buf.write_f32::<LittleEndian>(job.display_mm.0)?; // 0x08
    buf.write_f32::<LittleEndian>(job.display_mm.1)?; // 0x0C
    buf.write_f32::<LittleEndian>(job.machine_z_mm)?; // 0x10
    buf.write_u32::<LittleEndian>(0)?; // 0x14 unknown
    buf.write_u32::<LittleEndian>(0)?; // 0x18 unknown
    let total_height = job
        .layers
        .iter()
        .map(|layer| layer.z_mm)
        .fold(0.0, f32::max);
    buf.write_f32::<LittleEndian>(total_height)?; // 0x1C total model height (mm)
    buf.write_f32::<LittleEndian>(job.layer_height_mm)?; // 0x20
    buf.write_f32::<LittleEndian>(job.normal.exposure_s)?; // 0x24
    buf.write_f32::<LittleEndian>(job.bottom.exposure_s)?; // 0x28
    buf.write_f32::<LittleEndian>(0.0)?; // 0x2C legacy light-off delay; rest times are used
    buf.write_u32::<LittleEndian>(job.bottom_layers)?; // 0x30
    buf.write_u32::<LittleEndian>(px_w)?; // 0x34
    buf.write_u32::<LittleEndian>(px_h)?; // 0x38
    buf.write_u32::<LittleEndian>(large_off)?; // 0x3C
    buf.write_u32::<LittleEndian>(layer_table_off)?; // 0x40
    buf.write_u32::<LittleEndian>(n)?; // 0x44
    buf.write_u32::<LittleEndian>(small_off)?; // 0x48
    buf.write_u32::<LittleEndian>(estimated_print_time(job))?; // 0x4C print time (s)
    buf.write_u32::<LittleEndian>(1)?; // 0x50 projection type (LCD mirror)
    buf.write_u32::<LittleEndian>(print_params_off)?; // 0x54
    buf.write_u32::<LittleEndian>(PRINT_PARAMS_LEN)?; // 0x58
    buf.write_u32::<LittleEndian>(1)?; // 0x5C image group count (CTB = 1)
    buf.write_u16::<LittleEndian>(job.normal.light_pwm)?; // 0x60 light PWM
    buf.write_u16::<LittleEndian>(job.bottom.light_pwm)?; // 0x62 bottom light PWM
    buf.write_u32::<LittleEndian>(0)?; // 0x64 encryption key (0 = unencrypted)
    buf.write_u32::<LittleEndian>(slicer_info_off)?; // 0x68
    buf.write_u32::<LittleEndian>(SLICER_INFO_LEN)?; // 0x6C
    debug_assert_eq!(buf.len() as u32, HEADER_LEN);

    // 2. Preview blocks.
    buf.extend_from_slice(&previews);

    // 3. PrintParameters block (0x3C bytes).
    debug_assert_eq!(buf.len() as u32, print_params_off);
    buf.write_f32::<LittleEndian>(job.bottom.lift_height_mm)?; // 0x00
    buf.write_f32::<LittleEndian>(job.bottom.lift_speed_mm_min)?; // 0x04
    buf.write_f32::<LittleEndian>(job.normal.lift_height_mm)?; // 0x08
    buf.write_f32::<LittleEndian>(job.normal.lift_speed_mm_min)?; // 0x0C
    buf.write_f32::<LittleEndian>(job.normal.retract_speed_mm_min)?; // 0x10
    buf.write_f32::<LittleEndian>(resin_volume_ml)?; // 0x14 resin volume (ml)
    buf.write_f32::<LittleEndian>(resin_weight_g)?; // 0x18 resin weight (g)
    buf.write_f32::<LittleEndian>(resin_cost)?; // 0x1C resin cost
    buf.write_f32::<LittleEndian>(0.0)?; // 0x20 legacy bottom light-off delay
    buf.write_f32::<LittleEndian>(0.0)?; // 0x24 legacy normal light-off delay
    buf.write_u32::<LittleEndian>(job.bottom_layers)?; // 0x28
    buf.write_u32::<LittleEndian>(0)?; // 0x2C padding
    buf.write_u32::<LittleEndian>(1)?; // 0x30 padding 2 (UVtools writer convention)
    buf.write_u32::<LittleEndian>(0)?; // 0x34 padding
    buf.write_u32::<LittleEndian>(0)?; // 0x38 padding

    // 4. SlicerInfo block (0x4C packed bytes).
    debug_assert_eq!(buf.len() as u32, slicer_info_off);
    buf.write_f32::<LittleEndian>(job.bottom.lift_height_2_mm)?; // 0x00 bottom lift height 2
    buf.write_f32::<LittleEndian>(job.bottom.lift_speed_2_mm_min)?; // 0x04 bottom lift speed 2
    buf.write_f32::<LittleEndian>(job.normal.lift_height_2_mm)?; // 0x08 lift height 2
    buf.write_f32::<LittleEndian>(job.normal.lift_speed_2_mm_min)?; // 0x0C lift speed 2
    buf.write_f32::<LittleEndian>(job.normal.retract_height_2_mm)?; // 0x10 retract height 2
    buf.write_f32::<LittleEndian>(job.normal.retract_speed_2_mm_min)?; // 0x14 retract speed 2
    buf.write_f32::<LittleEndian>(job.normal.rest_after_lift_s)?; // 0x18 rest time after lift
    buf.write_u32::<LittleEndian>(machine_name_off)?; // 0x1C
    buf.write_u32::<LittleEndian>(machine_name_size)?; // 0x20
    buf.write_u8(if grayscale { 0x0F } else { 0x07 })?; // 0x24
    buf.write_u16::<LittleEndian>(0)?; // 0x25 padding
    buf.write_u8(0x40)?; // 0x27 per-layer settings, v4
    buf.write_u32::<LittleEndian>(job.modified_timestamp_minutes)?; // 0x28
    buf.write_u32::<LittleEndian>(job.anti_alias_level)?; // 0x2C slicer anti-alias level
    buf.write_u32::<LittleEndian>(0)?; // 0x30 software version (not claimed)
    buf.write_f32::<LittleEndian>(job.normal.light_off_delay_s)?; // 0x34 rest time after retract
    buf.write_f32::<LittleEndian>(0.0)?; // 0x38 rest time after lift 2
    buf.write_u32::<LittleEndian>(job.transition_layers)?; // 0x3C transition layer count
    buf.write_u32::<LittleEndian>(print_params_v4_off)?; // 0x40
    buf.write_u32::<LittleEndian>(0)?; // 0x44 padding
    buf.write_u32::<LittleEndian>(0)?; // 0x48 padding

    // 5. Machine name and zero-filled notice area.
    buf.write_all(machine_name_bytes)?;
    debug_assert_eq!(buf.len() as u32, notice_off);
    buf.resize(buf.len() + NOTICE_LEN as usize, 0);

    // 6. PrintParametersV4 (21 fields plus 380 reserved bytes).
    debug_assert_eq!(buf.len() as u32, print_params_v4_off);
    buf.write_f32::<LittleEndian>(job.bottom.retract_speed_mm_min)?; // 0x00
    buf.write_f32::<LittleEndian>(job.bottom.retract_speed_2_mm_min)?; // 0x04 bottom retract speed 2
    buf.write_u32::<LittleEndian>(0)?; // 0x08 padding
    buf.write_f32::<LittleEndian>(4.0)?; // 0x0C observed constant 4
    buf.write_u32::<LittleEndian>(0)?; // 0x10 padding
    buf.write_f32::<LittleEndian>(4.0)?; // 0x14 observed constant 4
    buf.write_f32::<LittleEndian>(job.normal.light_off_delay_s)?; // 0x18 rest time after retract
    buf.write_f32::<LittleEndian>(job.normal.rest_after_lift_s)?; // 0x1C rest time after lift
    buf.write_f32::<LittleEndian>(job.normal.rest_before_lift_s)?; // 0x20 rest time before lift
    buf.write_f32::<LittleEndian>(job.bottom.retract_height_2_mm)?; // 0x24 bottom retract height 2
    buf.write_f32::<LittleEndian>(0.0)?; // 0x28 unknown
    buf.write_u32::<LittleEndian>(0)?; // 0x2C unknown
    buf.write_u32::<LittleEndian>(3)?; // 0x30 unknown 3 (inferred from observed output)
    buf.write_u32::<LittleEndian>(n.saturating_sub(1))?; // 0x34 last layer index
    for _ in 0..4 {
        buf.write_u32::<LittleEndian>(0)?; // 0x38..=0x44 padding
    }
    buf.write_u32::<LittleEndian>(notice_off)?; // 0x48 notice address
    buf.write_u32::<LittleEndian>(NOTICE_LEN)?; // 0x4C notice length
    buf.write_u32::<LittleEndian>(0)?; // 0x50 resin parameters (v5 only)
    buf.resize(buf.len() + 380, 0); // 0x54 reserved

    // 7. Layer definition table (36 bytes per layer).
    debug_assert_eq!(buf.len() as u32, layer_table_off);
    let mut running = layer_data_off;
    for (i, enc) in encoded.iter().enumerate() {
        let enc_len = u32::try_from(enc.len())
            .map_err(|_| Error::Invalid(format!("layer {} encoded size exceeds u32::MAX", i)))?;
        let layer = &job.layers[i];
        let data_offset = running
            .checked_add(LAYER_DATA_EX_LEN)
            .ok_or_else(|| Error::Invalid(format!("layer {} data offset overflow", i)))?;
        write_layer_def(&mut buf, layer.z_mm, &layer.params, data_offset, enc_len)?;
        running = data_offset
            .checked_add(enc_len)
            .ok_or_else(|| Error::Invalid(format!("layer {} data offset overflow", i)))?;
    }

    // 8. Per-layer extended definition followed by CTB RLE image data.
    debug_assert_eq!(buf.len() as u32, layer_data_off);
    for (i, enc) in encoded.iter().enumerate() {
        let layer = &job.layers[i];
        let data_offset = buf.len() as u32 + LAYER_DATA_EX_LEN;
        let data_len = enc.len() as u32;
        write_layer_data_ex(&mut buf, layer, data_offset, data_len)?;
        buf.write_all(enc)?;
    }
    debug_assert_eq!(buf.len() as u32, running);

    Ok(buf)
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    let magic = read_u32(data, 0)?;
    if !matches!(magic, MAGIC_CTB | MAGIC_CTB_V4) {
        return Err(Error::Invalid("not an unencrypted CTB container".into()));
    }
    let version = read_u32(data, 4)?;
    if version != VERSION {
        return Err(Error::UnsupportedVersion(version));
    }
    let resolution = (read_u32(data, 0x34)?, read_u32(data, 0x38)?);
    let expected_pixels = resolution
        .0
        .checked_mul(resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| Error::Invalid("invalid CTB resolution".into()))?;
    let layer_count = read_u32(data, 0x44)? as usize;
    let table_offset = read_u32(data, 0x40)? as usize;
    read_bytes(
        data,
        table_offset,
        layer_count
            .checked_mul(LAYER_DEF_LEN as usize)
            .ok_or_else(|| Error::Invalid("CTB layer table overflow".into()))?,
        "CTB layer table",
    )?;
    let print_params = read_u32(data, 0x54)? as usize;
    let slicer_info = read_u32(data, 0x68)? as usize;
    read_bytes(
        data,
        print_params,
        PRINT_PARAMS_LEN as usize,
        "CTB print parameters",
    )?;
    read_bytes(
        data,
        slicer_info,
        SLICER_INFO_LEN as usize,
        "CTB slicer info",
    )?;
    let print_params_v4 = read_u32(data, slicer_info + 0x40)? as usize;
    read_bytes(
        data,
        print_params_v4,
        PRINT_PARAMS_V4_LEN as usize,
        "CTB v4 print parameters",
    )?;
    let normal = LayerParams {
        exposure_s: read_f32(data, 0x24)?,
        lift_height_mm: read_f32(data, print_params + 0x08)?,
        lift_speed_mm_min: read_f32(data, print_params + 0x0C)?,
        retract_speed_mm_min: read_f32(data, print_params + 0x10)?,
        light_off_delay_s: read_f32(data, slicer_info + 0x34)?,
        rest_before_lift_s: read_f32(data, print_params_v4 + 0x20)?,
        rest_after_lift_s: read_f32(data, slicer_info + 0x18)?,
        lift_height_2_mm: read_f32(data, slicer_info + 0x08)?,
        lift_speed_2_mm_min: read_f32(data, slicer_info + 0x0C)?,
        retract_height_2_mm: read_f32(data, slicer_info + 0x10)?,
        retract_speed_2_mm_min: read_f32(data, slicer_info + 0x14)?,
        light_pwm: read_u16(data, 0x60)?,
    };
    let bottom = LayerParams {
        exposure_s: read_f32(data, 0x28)?,
        lift_height_mm: read_f32(data, print_params)?,
        lift_speed_mm_min: read_f32(data, print_params + 0x04)?,
        retract_speed_mm_min: read_f32(data, print_params_v4)?,
        lift_height_2_mm: read_f32(data, slicer_info)?,
        lift_speed_2_mm_min: read_f32(data, slicer_info + 0x04)?,
        retract_height_2_mm: read_f32(data, print_params_v4 + 0x24)?,
        retract_speed_2_mm_min: read_f32(data, print_params_v4 + 0x04)?,
        light_pwm: read_u16(data, 0x62)?,
        ..normal
    };
    let name_offset = read_u32(data, slicer_info + 0x1C)? as usize;
    let name_len = read_u32(data, slicer_info + 0x20)? as usize;
    let machine_name = if name_len == 0 {
        "Imported CTB".into()
    } else {
        std::str::from_utf8(read_bytes(data, name_offset, name_len, "CTB machine name")?)
            .map_err(|_| Error::Invalid("CTB machine name is not UTF-8".into()))?
            .to_owned()
    };
    let anti_alias_level = read_u32(data, slicer_info + 0x2C)?;
    if !(1..=16).contains(&anti_alias_level) {
        return Err(Error::Invalid(
            "CTB anti-alias level is outside 1..=16".into(),
        ));
    }
    let mut layers = Vec::with_capacity(layer_count);
    for index in 0..layer_count {
        let table_record = table_offset + index * LAYER_DEF_LEN as usize;
        let data_offset = read_u32(data, table_record + 12)? as usize;
        let data_len = read_u32(data, table_record + 16)? as usize;
        let record_offset = data_offset
            .checked_sub(LAYER_DATA_EX_LEN as usize)
            .ok_or_else(|| {
                Error::Invalid(format!("CTB layer {index} has no extended definition"))
            })?;
        let record = read_bytes(
            data,
            record_offset,
            LAYER_DATA_EX_LEN as usize,
            "CTB extended layer definition",
        )?;
        if read_u32(record, 24)? != LAYER_DATA_EX_LEN {
            return Err(Error::Invalid(format!(
                "CTB layer {index} extended definition has an unexpected size"
            )));
        }
        let pixels = decode_rle(
            read_bytes(data, data_offset, data_len, "CTB layer RLE")?,
            expected_pixels,
        )?;
        layers.push(lumislice_core::Layer {
            image: lumislice_core::LayerImage {
                width: resolution.0,
                height: resolution.1,
                pixels: pixels.into(),
            },
            z_mm: read_f32(record, 0)?,
            params: LayerParams {
                exposure_s: read_f32(record, 4)?,
                lift_height_mm: read_f32(record, 40)?,
                lift_speed_mm_min: read_f32(record, 44)?,
                retract_speed_mm_min: read_f32(record, 56)?,
                light_off_delay_s: read_f32(record, 76)?,
                rest_before_lift_s: read_f32(record, 68)?,
                rest_after_lift_s: read_f32(record, 72)?,
                lift_height_2_mm: read_f32(record, 48)?,
                lift_speed_2_mm_min: read_f32(record, 52)?,
                retract_height_2_mm: read_f32(record, 60)?,
                retract_speed_2_mm_min: read_f32(record, 64)?,
                light_pwm: read_f32(record, 80)? as u16,
            },
        });
    }
    Ok(PrintJob {
        machine_name,
        resolution,
        display_mm: (read_f32(data, 0x08)?, read_f32(data, 0x0C)?),
        machine_z_mm: read_f32(data, 0x10)?,
        layer_height_mm: read_f32(data, 0x20)?,
        bottom_layers: read_u32(data, 0x30)?,
        bottom,
        normal,
        transition_layers: read_u32(data, slicer_info + 0x3C)?,
        anti_alias_level,
        blur_level: 0,
        resin_density_g_ml: 1.1,
        resin_cost_per_kg: 30.0,
        support_volume_ml: 0.0,
        modified_timestamp_minutes: read_u32(data, slicer_info + 0x28)?,
        layers,
    })
}

fn read_bytes<'a>(data: &'a [u8], offset: usize, len: usize, name: &str) -> Result<&'a [u8]> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| Error::Invalid(format!("{name} range overflow")))?;
    data.get(offset..end)
        .ok_or_else(|| Error::Invalid(format!("{name} is outside the file")))
}

fn read_u16(data: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(
        read_bytes(data, offset, 2, "CTB field")?
            .try_into()
            .unwrap(),
    ))
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        read_bytes(data, offset, 4, "CTB field")?
            .try_into()
            .unwrap(),
    ))
}

fn read_f32(data: &[u8], offset: usize) -> Result<f32> {
    let value = f32::from_bits(read_u32(data, offset)?);
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Invalid(format!(
            "CTB field at {offset:#x} is not finite"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use byteorder::ReadBytesExt;
    use lumislice_core::LayerImage;
    use std::io::{Cursor, Read, Seek, SeekFrom};

    fn demo_job() -> PrintJob {
        let lp = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.5,
            ..LayerParams::default()
        };
        let mut img = LayerImage::new(64, 64);
        for y in 20..40 {
            for x in 20..40 {
                img.pixels[(y * 64 + x) as usize] = 0xFF;
            }
        }
        let layers = (0..3)
            .map(|i| Layer {
                image: img.clone(),
                z_mm: 0.05 * (i + 1) as f32,
                params: lp,
            })
            .collect();
        PrintJob {
            machine_name: "LumisliceDemo".into(),
            resolution: (64, 64),
            display_mm: (68.04, 120.96),
            machine_z_mm: 160.0,
            layer_height_mm: 0.05,
            bottom_layers: 4,
            bottom: LayerParams {
                exposure_s: 30.0,
                ..lp
            },
            normal: lp,
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 1_234_567,
            layers,
        }
    }

    #[test]
    fn header_magic_version_and_blocks_round_trip() {
        let job = demo_job();
        let bytes = write(&job).unwrap();
        let mut c = Cursor::new(&bytes);

        assert_eq!(c.read_u32::<LittleEndian>().unwrap(), MAGIC_CTB_V4);
        assert_eq!(c.read_u32::<LittleEndian>().unwrap(), VERSION);

        // Verify PrintParameters and SlicerInfo offsets/sizes are in bounds.
        c.seek(SeekFrom::Start(0x54)).unwrap();
        let pp_off = c.read_u32::<LittleEndian>().unwrap();
        let pp_size = c.read_u32::<LittleEndian>().unwrap();
        assert_eq!(pp_size, PRINT_PARAMS_LEN);
        assert!((pp_off as usize) + (pp_size as usize) <= bytes.len());

        c.seek(SeekFrom::Start(0x64)).unwrap();
        let enc_key = c.read_u32::<LittleEndian>().unwrap();
        assert_eq!(enc_key, 0);
        let si_off = c.read_u32::<LittleEndian>().unwrap();
        let si_size = c.read_u32::<LittleEndian>().unwrap();
        assert_eq!(si_size, SLICER_INFO_LEN);
        assert!((si_off as usize) + (si_size as usize) <= bytes.len());

        // Verify packed SlicerInfo fields and machine name.
        c.seek(SeekFrom::Start(si_off as u64 + 0x1C)).unwrap();
        let name_off = c.read_u32::<LittleEndian>().unwrap();
        let name_len = c.read_u32::<LittleEndian>().unwrap();
        assert_eq!(bytes[si_off as usize + 0x24], 0x07);
        assert_eq!(bytes[si_off as usize + 0x27], 0x40);
        assert_eq!(
            &bytes[name_off as usize..(name_off + name_len) as usize],
            b"LumisliceDemo"
        );

        c.seek(SeekFrom::Start(si_off as u64 + 0x40)).unwrap();
        let pp_v4_off = c.read_u32::<LittleEndian>().unwrap() as usize;
        assert_eq!(pp_v4_off, (name_off + name_len + NOTICE_LEN) as usize);
        assert_eq!(
            (&bytes[pp_v4_off..pp_v4_off + 4])
                .read_f32::<LittleEndian>()
                .unwrap(),
            150.0
        );
        c.seek(SeekFrom::Start(0x40)).unwrap();
        assert_eq!(
            pp_v4_off + PRINT_PARAMS_V4_LEN as usize,
            c.read_u32::<LittleEndian>().unwrap() as usize
        );
    }

    #[test]
    fn header_and_block_byte_vector() {
        let bytes = write(&demo_job()).unwrap();
        let u32_at =
            |offset: usize| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        let f32_at =
            |offset: usize| f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());

        assert_eq!(&bytes[0..8], &[0x06, 0x01, 0xFD, 0x12, 4, 0, 0, 0]);
        assert_eq!(MAGIC_CTB, 0x12FD0086);
        assert_eq!(f32_at(0x08), 68.04);
        assert_eq!(f32_at(0x0C), 120.96);
        assert_eq!(f32_at(0x10), 160.0);
        assert_eq!(u32_at(0x14), 0);
        assert_eq!(u32_at(0x18), 0);
        assert_eq!(f32_at(0x1C), 0.15);
        assert_eq!(f32_at(0x20), 0.05);
        assert_eq!(f32_at(0x24), 2.5);
        assert_eq!(f32_at(0x28), 30.0);
        assert_eq!(f32_at(0x2C), 0.0);
        assert_eq!(u32_at(0x30), 4);
        assert_eq!(u32_at(0x34), 64);
        assert_eq!(u32_at(0x38), 64);
        assert_eq!(u32_at(0x3C), 472);
        assert_eq!(u32_at(0x40), 2269);
        assert_eq!(u32_at(0x44), 3);
        assert_eq!(u32_at(0x48), 112);
        assert_eq!(u32_at(0x4C), 34);
        assert_eq!(u32_at(0x50), 1);
        assert_eq!(u32_at(0x54), 1336);
        assert_eq!(u32_at(0x58), 60);
        assert_eq!(u32_at(0x5C), 1);
        assert_eq!(u16::from_le_bytes([bytes[0x60], bytes[0x61]]), 255);
        assert_eq!(u16::from_le_bytes([bytes[0x62], bytes[0x63]]), 255);
        assert_eq!(u32_at(0x64), 0);
        assert_eq!(u32_at(0x68), 1396);
        assert_eq!(u32_at(0x6C), 76);
    }

    #[test]
    fn computed_parameters_and_rest_model_are_written() {
        let job = demo_job();
        let bytes = write(&job).unwrap();
        let u32_at =
            |offset: usize| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        let f32_at =
            |offset: usize| f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        let pp = u32_at(0x54) as usize;
        let si = u32_at(0x68) as usize;
        let pp_v4 = u32_at(si + 0x40) as usize;
        let (volume, weight, cost) = resin_estimates(&job);

        assert!(volume > 0.0);
        assert_eq!(f32_at(pp + 0x14), volume);
        assert_eq!(f32_at(pp + 0x18), weight);
        assert_eq!(f32_at(pp + 0x1C), cost);
        assert_eq!(f32_at(pp + 0x20), 0.0);
        assert_eq!(f32_at(pp + 0x24), 0.0);
        assert_eq!(u32_at(pp + 0x30), 1);
        assert_eq!(u32_at(si + 0x28), 1_234_567);
        assert_eq!(f32_at(si + 0x34), 0.5);
        assert_eq!(f32_at(pp_v4 + 0x18), 0.5);
        assert_eq!(u32_at(pp_v4 + 0x34), 2);
    }

    #[test]
    fn aa_level_controls_flags_and_grayscale_rle() {
        let mut job = demo_job();
        job.anti_alias_level = 4;
        job.layers[0].image.pixels[0] = 128;
        let bytes = write(&job).unwrap();
        let u32_at =
            |offset: usize| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        let si = u32_at(0x68) as usize;
        assert_eq!(bytes[si + 0x24], 0x0F);
        assert_eq!(u32_at(si + 0x2C), 4);
        assert_eq!(u32_at(0x5C), 1);

        let table = u32_at(0x40) as usize;
        let data_off = u32_at(table + 0x0C) as usize;
        let data_len = u32_at(table + 0x10) as usize;
        let decoded = decode_rle(&bytes[data_off..data_off + data_len], 64 * 64).unwrap();
        assert_eq!(decoded[0], 129);
        assert_eq!(decoded[1], 0);
    }

    #[test]
    fn preview_rle_known_pattern_round_trip() {
        let pixels = [
            0x0000, 0x0000, 0x0000, 0x0000, 0xFFFF, 0xFFFF, 0x1234, 0x1234, 0x1234, 0x0000,
        ];
        let encoded = encode_preview_rle(&pixels);
        assert_eq!(
            encoded,
            [
                0x20, 0x00, 0x03, 0x30, // four black pixels
                0xDF, 0xFF, 0xDF, 0xFF, // two white pixels, emitted individually
                0x34, 0x12, 0x02, 0x30, // three pixels of color 0x1234
                0x00, 0x00, // final black pixel
            ]
        );
        let decoded = decode_preview_rle(&encoded, 10, 1).unwrap();
        assert_eq!(
            decoded,
            [0, 0, 0, 0, 0xFFDF, 0xFFDF, 0x1214, 0x1214, 0x1214, 0]
        );

        let long = encode_preview_rle(&vec![0xFFFF; MAX_PREVIEW_RUN + 1]);
        assert_eq!(long, [0xFF, 0xFF, 0xFE, 0x3F, 0xDF, 0xFF]);
        assert_eq!(
            decode_preview_rle(&long, (MAX_PREVIEW_RUN + 1) as u32, 1).unwrap(),
            vec![0xFFDF; MAX_PREVIEW_RUN + 1]
        );
    }

    #[test]
    fn preview_headers_offsets_and_projection_are_valid() {
        let job = demo_job();
        let bytes = write(&job).unwrap();
        for (header_offset, size) in [
            (
                u32::from_le_bytes(bytes[0x48..0x4C].try_into().unwrap()),
                SMALL_PREVIEW_SIZE,
            ),
            (
                u32::from_le_bytes(bytes[0x3C..0x40].try_into().unwrap()),
                LARGE_PREVIEW_SIZE,
            ),
        ] {
            let base = header_offset as usize;
            assert_eq!(
                u32::from_le_bytes(bytes[base..base + 4].try_into().unwrap()),
                size.0
            );
            assert_eq!(
                u32::from_le_bytes(bytes[base + 4..base + 8].try_into().unwrap()),
                size.1
            );
            assert_eq!(
                u32::from_le_bytes(bytes[base + 8..base + 12].try_into().unwrap()),
                header_offset + PREVIEW_HEADER_LEN
            );
            let data_len =
                u32::from_le_bytes(bytes[base + 12..base + 16].try_into().unwrap()) as usize;
            assert!(data_len > 2);
            let data_off = base + PREVIEW_HEADER_LEN as usize;
            let decoded =
                decode_preview_rle(&bytes[data_off..data_off + data_len], size.0, size.1).unwrap();
            assert!(decoded.iter().any(|&pixel| pixel != 0));
            assert!(decoded.iter().any(|&pixel| pixel == 0));
            let expected = project_preview(&job.layers, job.resolution, size);
            assert_eq!(
                decoded,
                expected
                    .into_iter()
                    .map(|pixel| pixel & !0x20)
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn layer_table_offsets_in_bounds_and_rle_round_trip() {
        let job = demo_job();
        let bytes = write(&job).unwrap();
        let mut c = Cursor::new(&bytes);

        c.seek(SeekFrom::Start(0x40)).unwrap();
        let table_off = c.read_u32::<LittleEndian>().unwrap();
        let layer_count = c.read_u32::<LittleEndian>().unwrap();
        assert_eq!(layer_count, 3);
        assert!(
            (table_off as usize) + (layer_count as usize) * (LAYER_DEF_LEN as usize) <= bytes.len()
        );

        for i in 0..layer_count {
            c.seek(SeekFrom::Start(
                table_off as u64 + (i * LAYER_DEF_LEN) as u64,
            ))
            .unwrap();
            let z = c.read_f32::<LittleEndian>().unwrap();
            let _exp = c.read_f32::<LittleEndian>().unwrap();
            let off_delay = c.read_f32::<LittleEndian>().unwrap();
            assert_eq!(off_delay, 0.0);
            let data_off = c.read_u32::<LittleEndian>().unwrap();
            let data_len = c.read_u32::<LittleEndian>().unwrap();
            let page_number = c.read_u32::<LittleEndian>().unwrap();
            let table_size = c.read_u32::<LittleEndian>().unwrap();

            assert!((z - job.layers[i as usize].z_mm).abs() < 1e-6);
            assert_eq!(page_number, 0);
            assert_eq!(table_size, LAYER_DATA_EX_LEN);
            assert!((data_off as usize) + (data_len as usize) <= bytes.len());

            let ex_off = data_off - LAYER_DATA_EX_LEN;
            assert_eq!(
                u32::from_le_bytes(
                    bytes[(ex_off + 12) as usize..(ex_off + 16) as usize]
                        .try_into()
                        .unwrap()
                ),
                data_off
            );
            assert_eq!(
                u32::from_le_bytes(
                    bytes[(ex_off + 36) as usize..(ex_off + 40) as usize]
                        .try_into()
                        .unwrap()
                ),
                LAYER_DATA_EX_LEN + data_len
            );
            assert_eq!(
                (&bytes[(ex_off + 0x4C) as usize..(ex_off + 0x50) as usize])
                    .read_f32::<LittleEndian>()
                    .unwrap(),
                0.5
            );
            c.seek(SeekFrom::Start(data_off as u64)).unwrap();
            let mut raw = vec![0u8; data_len as usize];
            c.read_exact(&mut raw).unwrap();

            let decoded = decode_rle(&raw, 64 * 64).unwrap();
            let expect: Vec<u8> = job.layers[i as usize]
                .image
                .pixels
                .to_vec()
                .into_iter()
                .map(|p| if p >= 0x80 { 0xFF } else { 0x00 })
                .collect();
            assert_eq!(decoded, expect);
        }
    }

    #[test]
    fn rle_multi_byte_run_lengths_round_trip() {
        // Test 1-pixel, 1-byte (127), 2-byte (128 & 16383), and 3-byte (20000) runs.
        let mut pixels = Vec::new();
        pixels.push(0xFF); // 1 pixel
        pixels.extend(std::iter::repeat(0x00).take(127)); // 1-byte length
        pixels.extend(std::iter::repeat(0xFF).take(128)); // 2-byte length
        pixels.extend(std::iter::repeat(0x00).take(16_383)); // max 2-byte length
        pixels.extend(std::iter::repeat(0xFF).take(20_000)); // 3-byte length

        let enc = encode_rle(&pixels);
        let dec = decode_rle(&enc, pixels.len()).unwrap();
        assert_eq!(dec, pixels);
    }

    #[test]
    fn grayscale_rle_matches_public_vectors() {
        assert_eq!(encode_rle_grayscale(&[255]), [0x7F]);
        assert_eq!(encode_rle_grayscale(&[255; 42]), [0xFF, 0x2A]);
        assert_eq!(encode_rle_grayscale(&[128; 500]), [0xC0, 0x81, 0xF4]);
        assert_eq!(
            encode_rle_grayscale(&[0, 1, 128, 200, 255]),
            [0x80, 2, 64, 100, 127]
        );
        assert_eq!(decode_rle(&[0x01, 0x40, 0x41], 3).unwrap(), [3, 129, 131]);
    }

    #[test]
    fn rle_rejects_invalid_streams() {
        // Zero-length run (continuation set, length 0).
        assert!(decode_rle(&[0xFF, 0x00], 1).is_err());
        // Truncated continuation.
        assert!(decode_rle(&[0x80], 1).is_err());
        // Invalid prefix byte >= 0xF0.
        assert!(decode_rle(&[0x80, 0xF0], 1).is_err());
        // Overlong payload.
        assert!(decode_rle(&[0xFF, 10], 5).is_err());
    }

    #[test]
    fn rejects_invalid_inputs() {
        let mut job = demo_job();
        job.resolution = (0, 64);
        assert!(write(&job).is_err());

        let mut job = demo_job();
        job.resolution = (64, 0);
        assert!(write(&job).is_err());

        let mut job = demo_job();
        job.layers[0].image = LayerImage::new(32, 64);
        assert!(write(&job).is_err());

        let mut job = demo_job();
        job.layers[0].image.pixels.pop();
        assert!(write(&job).is_err());

        let mut job = demo_job();
        job.anti_alias_level = 17;
        assert!(write(&job).is_err());

        let mut job = demo_job();
        job.resin_density_g_ml = 0.0;
        assert!(write(&job).is_err());
    }
}
