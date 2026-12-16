//! Reader and writer for Creality CXDLPv4 (`CXSW3DV2`) slice files.

use crate::ctb;
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};

pub const MAGIC: &[u8; 8] = b"CXSW3DV2";
pub const VERSION: u16 = 4;
pub const SMALL_PREVIEW_SIZE: (u32, u32) = (120, 120);
pub const LARGE_PREVIEW_SIZE: (u32, u32) = (300, 300);

const FIXED_HEADER_LEN: usize = 80;
const PREVIEW_HEADER_LEN: usize = 32;
const PRINT_PARAMETERS_LEN: usize = 68;
const SLICER_INFO_LEN: usize = 76;
const LAYER_DEF_LEN: usize = 40;
const LAYER_EX_LEN: usize = 44;
const MAX_PREVIEW_PIXELS: usize = 16_777_216;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayerEncoding {
    Gray7,
    PixelPair3Bit,
}

#[derive(Clone, Copy, Debug, Default)]
struct Header {
    resolution: (u32, u32),
    display_mm: (f32, f32),
    machine_z_mm: f32,
    layer_height_mm: f32,
    bottom_layers: u32,
    small_preview_offset: u32,
    layer_table_offset: u32,
    layer_count: u32,
    large_preview_offset: u32,
    print_parameters_offset: u32,
    print_parameters_size: u32,
    light_pwm: u16,
    bottom_light_pwm: u16,
    encryption_key: u32,
    slicer_offset: u32,
    slicer_size: u32,
}

#[derive(Clone, Copy, Debug)]
struct LayerDef {
    z_mm: f32,
    exposure_s: f32,
    data_offset: u32,
    data_size: u32,
    data_type: u32,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

fn as_u32(value: usize, name: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| invalid(format!("{name} exceeds u32::MAX")))
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_f32(out: &mut Vec<u8>, value: f32) {
    push_u32(out, value.to_bits());
}

fn push_be_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_be_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn bytes_at<'a>(data: &'a [u8], offset: usize, len: usize, name: &str) -> Result<&'a [u8]> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| invalid(format!("{name} range overflows usize")))?;
    data.get(offset..end)
        .ok_or_else(|| invalid(format!("{name} range {offset}..{end} is outside the file")))
}

fn u16_at(data: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(
        bytes_at(data, offset, 2, "CXDLPv4 u16")?
            .try_into()
            .unwrap(),
    ))
}

fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes_at(data, offset, 4, "CXDLPv4 u32")?
            .try_into()
            .unwrap(),
    ))
}

fn be_u16_at(data: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_be_bytes(
        bytes_at(data, offset, 2, "CXDLPv4 big-endian u16")?
            .try_into()
            .unwrap(),
    ))
}

fn be_u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(
        bytes_at(data, offset, 4, "CXDLPv4 big-endian u32")?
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
            "CXDLPv4 floating-point field at {offset:#x} is not finite"
        )))
    }
}

const fn make_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 == 0 {
                value >> 1
            } else {
                (value >> 1) ^ 0xEDB8_8320
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

const CRC_TABLE: [u32; 256] = make_crc_table();

/// Calculate the reflected CRC32 variant stored at the end of CXDLPv4 files.
pub fn checksum(data: &[u8]) -> u32 {
    data.iter().fold(0u32, |crc, &byte| {
        CRC_TABLE[((crc as u8) ^ byte) as usize] ^ (crc >> 8)
    })
}

/// Apply the symmetric layer-stream cipher. A zero seed leaves data untouched.
pub fn crypt_layer_rle(seed: u32, layer_index: u32, data: &mut [u8]) {
    if seed == 0 {
        return;
    }
    let increment = seed.wrapping_mul(0x2D83_CDAC).wrapping_add(0xD8A8_3423);
    let mut key = layer_index
        .wrapping_mul(0x1E15_30CD)
        .wrapping_add(0xEC3D_47CD)
        .wrapping_mul(increment);
    for (index, byte) in data.iter_mut().enumerate() {
        *byte ^= (key >> (8 * (index & 3))) as u8;
        if index & 3 == 3 {
            key = key.wrapping_add(increment);
        }
    }
}

/// Encode 8-bit pixels with the CXDLPv4 gray7 run-length grammar.
pub fn encode_gray7(pixels: &[u8]) -> Vec<u8> {
    ctb::encode_rle_grayscale(pixels)
}

/// Decode a gray7 stream to exactly `expected` 8-bit pixels.
pub fn decode_gray7(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let mut pixels = Vec::with_capacity(expected.min(data.len().saturating_mul(128)));
    let mut cursor = 0usize;
    while cursor < data.len() {
        let code = data[cursor];
        cursor += 1;
        let gray = code & 0x7F;
        let run = if code & 0x80 == 0 {
            1usize
        } else {
            let first = *data
                .get(cursor)
                .ok_or_else(|| invalid("CXDLPv4 gray7 run is truncated"))?;
            cursor += 1;
            let (extra, mut value) = if first & 0x80 == 0 {
                (0, usize::from(first))
            } else if first & 0xC0 == 0x80 {
                (1, usize::from(first & 0x3F) << 8)
            } else if first & 0xE0 == 0xC0 {
                (2, usize::from(first & 0x1F) << 16)
            } else if first & 0xF0 == 0xE0 {
                (3, usize::from(first & 0x0F) << 24)
            } else {
                return Err(invalid("CXDLPv4 gray7 run has an invalid length prefix"));
            };
            let tail = bytes_at(data, cursor, extra, "CXDLPv4 gray7 run length")?;
            cursor += extra;
            for (&byte, shift) in tail.iter().rev().zip([0usize, 8, 16]) {
                value |= usize::from(byte) << shift;
            }
            value
        };
        if run == 0 {
            return Err(invalid("CXDLPv4 gray7 stream contains a zero-length run"));
        }
        let end = pixels
            .len()
            .checked_add(run)
            .filter(|&end| end <= expected)
            .ok_or_else(|| invalid("CXDLPv4 gray7 stream exceeds the image bounds"))?;
        let expanded = if gray == 0 { 0 } else { (gray << 1) | 1 };
        pixels.resize(end, expanded);
    }
    if pixels.len() != expected {
        return Err(invalid(format!(
            "CXDLPv4 gray7 stream decoded {} pixels, expected {expected}",
            pixels.len()
        )));
    }
    Ok(pixels)
}

/// Encode RGB565 preview pixels with the RGB15 run-length grammar.
pub fn encode_preview(pixels: &[u16]) -> Vec<u8> {
    ctb::encode_preview_rle(pixels)
}

/// Decode an RGB15 preview stream to RGB565 pixels.
pub fn decode_preview(data: &[u8], width: u32, height: u32) -> Result<Vec<u16>> {
    (width as usize)
        .checked_mul(height as usize)
        .filter(|&count| count > 0 && count <= MAX_PREVIEW_PIXELS)
        .ok_or_else(|| invalid("CXDLPv4 preview dimensions are invalid"))?;
    ctb::decode_preview_rle(data, width, height)
}

fn pair_dimensions(width: u32, height: u32) -> Result<(usize, usize)> {
    if width == 0 || width & 1 != 0 || height == 0 {
        return Err(invalid(
            "CXDLPv4 pixel-pair encoding needs a positive even width and nonzero height",
        ));
    }
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| invalid("CXDLPv4 pixel-pair dimensions overflow"))?;
    Ok(((width / 2) as usize, pixels))
}

fn expand_gray3(gray: u8) -> u8 {
    (gray << 5) | (gray << 2) | (gray >> 1)
}

/// Encode horizontal pixel pairs using 3-bit grayscale. Runs never cross rows.
pub fn encode_pixel_pairs(pixels: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let (units_per_row, expected) = pair_dimensions(width, height)?;
    if pixels.len() != expected {
        return Err(invalid(format!(
            "CXDLPv4 pixel-pair input has {} pixels, expected {expected}",
            pixels.len()
        )));
    }
    let mut out = Vec::with_capacity(pixels.len() / 16 + 1);
    for row in pixels.chunks_exact(width as usize) {
        let mut unit = 0usize;
        while unit < units_per_row {
            let index = unit * 2;
            let left = row[index] >> 5;
            let right = row[index + 1] >> 5;
            let code = 0x80 | left | (right << 3);
            let mut count = 1usize;
            while unit + count < units_per_row {
                let next = (unit + count) * 2;
                if row[next] >> 5 != left || row[next + 1] >> 5 != right {
                    break;
                }
                count += 1;
            }
            out.push(code);
            let repeat = count - 1;
            if repeat != 0 {
                let mut groups = [0u8; 10];
                let mut first = groups.len();
                let mut value = repeat;
                while value != 0 {
                    first -= 1;
                    groups[first] = (value & 0x7F) as u8;
                    value >>= 7;
                }
                out.extend_from_slice(&groups[first..]);
            }
            unit += count;
        }
    }
    Ok(out)
}

/// Decode a pixel-pair stream into exactly `width * height` pixels.
pub fn decode_pixel_pairs(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let (units_per_row, expected) = pair_dimensions(width, height)?;
    let total_units = expected / 2;
    let mut pixels = Vec::with_capacity(expected.min(data.len().saturating_mul(256)));
    let mut unit = 0usize;
    let mut cursor = 0usize;
    while cursor < data.len() {
        let code = data[cursor];
        cursor += 1;
        if code & 0x80 == 0 {
            return Err(invalid(
                "CXDLPv4 pixel-pair stream has a repeat without a pixel pair",
            ));
        }
        if code & 0x40 != 0 {
            return Err(invalid("CXDLPv4 pixel pair has its reserved bit set"));
        }
        if unit >= total_units {
            return Err(invalid("CXDLPv4 pixel-pair stream exceeds the image"));
        }
        let remaining = units_per_row - unit % units_per_row;
        let mut repeat = 0usize;
        while cursor < data.len() && data[cursor] & 0x80 == 0 {
            repeat = repeat
                .checked_mul(128)
                .and_then(|value| value.checked_add(usize::from(data[cursor])))
                .ok_or_else(|| invalid("CXDLPv4 pixel-pair repeat overflows usize"))?;
            cursor += 1;
            if repeat >= remaining {
                return Err(invalid("CXDLPv4 pixel-pair run crosses a row boundary"));
            }
        }
        let count = repeat + 1;
        let left = expand_gray3(code & 7);
        let right = expand_gray3((code >> 3) & 7);
        for _ in 0..count {
            pixels.push(left);
            pixels.push(right);
        }
        unit += count;
    }
    if unit != total_units {
        return Err(invalid(format!(
            "CXDLPv4 pixel-pair stream decoded {} pixels, expected {expected}",
            pixels.len()
        )));
    }
    Ok(pixels)
}

/// Test whether bytes form one complete pixel-pair image.
pub fn pixel_pairs_match(data: &[u8], width: u32, height: u32) -> bool {
    let Ok((units_per_row, expected)) = pair_dimensions(width, height) else {
        return false;
    };
    let total_units = expected / 2;
    let mut unit = 0usize;
    let mut cursor = 0usize;
    while cursor < data.len() {
        let code = data[cursor];
        cursor += 1;
        if code & 0xC0 != 0x80 || unit >= total_units {
            return false;
        }
        let remaining = units_per_row - unit % units_per_row;
        let mut repeat = 0usize;
        while cursor < data.len() && data[cursor] & 0x80 == 0 {
            let Some(value) = repeat
                .checked_mul(128)
                .and_then(|value| value.checked_add(usize::from(data[cursor])))
            else {
                return false;
            };
            repeat = value;
            cursor += 1;
            if repeat >= remaining {
                return false;
            }
        }
        unit += repeat + 1;
    }
    unit == total_units
}

fn canonical_machine_name(name: &str) -> String {
    let bytes = name.as_bytes();
    let mut index = 0usize;
    let mut halot_x1 = false;
    while index < bytes.len() {
        if bytes[index..].len() >= 5 && bytes[index..index + 5].eq_ignore_ascii_case(b"HALOT") {
            let mut cursor = index + 5;
            if cursor < bytes.len() && matches!(bytes[cursor], b'-' | b' ') {
                cursor += 1;
            }
            if bytes[cursor..].len() >= 2 && bytes[cursor..cursor + 2].eq_ignore_ascii_case(b"X1") {
                halot_x1 = true;
                break;
            }
        }
        index += 1;
    }
    if halot_x1 {
        return "HALOT-X1".into();
    }
    if name.starts_with("CL-") || name.starts_with("CT-") {
        return name.into();
    }
    for index in 0..bytes.len() {
        if !matches!(bytes[index], b'C' | b'c') || index + 1 >= bytes.len() {
            continue;
        }
        let mut end = index + 1;
        if !matches!(bytes[end], b'L' | b'l' | b'T' | b't') {
            continue;
        }
        end += 1;
        if end < bytes.len() && bytes[end] == b'-' {
            end += 1;
        }
        let digits = end;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == digits {
            continue;
        }
        if end < bytes.len() && bytes[end].is_ascii_alphabetic() {
            end += 1;
        }
        return name[index..end].into();
    }
    name.into()
}

/// Select the layer codec from machine naming and resolution.
pub fn select_layer_encoding(machine_name: &str, resolution: (u32, u32)) -> LayerEncoding {
    if resolution.0 & 1 != 0 {
        return LayerEncoding::Gray7;
    }
    let canonical = canonical_machine_name(machine_name);
    if canonical.eq_ignore_ascii_case("HALOT-X1")
        || canonical.eq_ignore_ascii_case("R009")
        || resolution == (15120, 6230)
    {
        LayerEncoding::PixelPair3Bit
    } else {
        LayerEncoding::Gray7
    }
}

fn validate_params(params: &LayerParams, name: &str) -> Result<()> {
    for value in [
        params.exposure_s,
        params.lift_height_mm,
        params.lift_speed_mm_min,
        params.retract_speed_mm_min,
        params.light_off_delay_s,
        params.rest_before_lift_s,
        params.rest_after_lift_s,
        params.lift_height_2_mm,
        params.lift_speed_2_mm_min,
        params.retract_height_2_mm,
        params.retract_speed_2_mm_min,
    ] {
        if !value.is_finite() {
            return Err(invalid(format!("CXDLPv4 {name} parameters are not finite")));
        }
    }
    Ok(())
}

fn append_preview(
    out: &mut Vec<u8>,
    absolute_offset: u32,
    size: (u32, u32),
    pixels: &[u16],
) -> Result<()> {
    let encoded = encode_preview(pixels);
    push_u32(out, size.0);
    push_u32(out, size.1);
    push_u32(
        out,
        absolute_offset
            .checked_add(PREVIEW_HEADER_LEN as u32)
            .ok_or_else(|| invalid("CXDLPv4 preview data offset overflow"))?,
    );
    push_u32(out, as_u32(encoded.len(), "CXDLPv4 preview size")?);
    for _ in 0..4 {
        push_u32(out, 0);
    }
    out.extend_from_slice(&encoded);
    Ok(())
}

fn append_print_parameters(out: &mut Vec<u8>, job: &PrintJob) {
    push_f32(out, job.bottom.lift_height_mm + job.bottom.lift_height_2_mm);
    push_f32(out, job.bottom.lift_speed_mm_min);
    push_f32(out, job.normal.lift_height_mm + job.normal.lift_height_2_mm);
    push_f32(out, job.normal.lift_speed_mm_min);
    push_f32(out, job.normal.retract_speed_mm_min);
    let (volume, weight, cost) = ctb::resin_estimates(job);
    push_f32(out, volume);
    push_f32(out, weight);
    push_f32(out, cost);
    push_f32(out, job.bottom.light_off_delay_s);
    push_f32(out, job.normal.light_off_delay_s);
    push_u32(out, job.bottom_layers);
    push_f32(out, job.normal.exposure_s);
    push_f32(out, job.bottom.exposure_s);
    for _ in 0..4 {
        push_u32(out, 0);
    }
}

fn append_slicer_info(out: &mut Vec<u8>, job: &PrintJob) {
    push_f32(out, job.bottom.lift_height_2_mm);
    push_f32(out, job.bottom.lift_speed_2_mm_min);
    push_f32(out, job.normal.lift_height_2_mm);
    push_f32(out, job.normal.lift_speed_2_mm_min);
    push_f32(out, job.normal.retract_height_2_mm);
    push_f32(out, job.normal.retract_speed_2_mm_min);
    push_f32(out, job.normal.rest_after_lift_s);
    push_u32(out, 1);
    push_u32(out, job.modified_timestamp_minutes);
    push_u32(out, job.anti_alias_level);
    push_u32(out, 0);
    push_f32(out, job.normal.light_off_delay_s);
    push_f32(out, job.normal.rest_before_lift_s);
    push_f32(out, job.normal.exposure_s);
    push_f32(out, job.bottom.exposure_s);
    push_f32(out, job.normal.rest_after_lift_s);
    push_u32(out, job.transition_layers);
    push_u32(out, 0);
    push_u32(out, 0);
}

fn append_layer_ex(out: &mut Vec<u8>, params: &LayerParams) {
    push_f32(out, params.lift_height_mm + params.lift_height_2_mm);
    push_f32(out, params.lift_speed_mm_min);
    push_f32(out, params.lift_height_2_mm);
    push_f32(out, params.lift_speed_2_mm_min);
    push_f32(out, params.retract_speed_mm_min);
    push_f32(out, params.retract_height_2_mm);
    push_f32(out, params.retract_speed_2_mm_min);
    push_f32(out, params.rest_before_lift_s);
    push_f32(out, params.rest_after_lift_s);
    push_f32(out, params.light_off_delay_s);
    push_f32(out, f32::from(params.light_pwm));
}

/// Serialize a print job. Layer streams are written without encryption.
pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    write_for_machine(job, &job.machine_name)
}

pub fn write_for_machine(job: &PrintJob, machine_name: &str) -> Result<Vec<u8>> {
    if job.layers.is_empty() {
        return Err(invalid("CXDLPv4 requires at least one layer"));
    }
    if job.resolution.0 == 0 || job.resolution.1 == 0 {
        return Err(invalid("CXDLPv4 resolution must be nonzero"));
    }
    let width = u16::try_from(job.resolution.0)
        .map_err(|_| invalid("CXDLPv4 horizontal resolution exceeds u16::MAX"))?;
    let height = u16::try_from(job.resolution.1)
        .map_err(|_| invalid("CXDLPv4 vertical resolution exceeds u16::MAX"))?;
    let expected = (job.resolution.0 as usize)
        .checked_mul(job.resolution.1 as usize)
        .ok_or_else(|| invalid("CXDLPv4 resolution overflows pixel count"))?;
    if !(1..=16).contains(&job.anti_alias_level) {
        return Err(invalid("CXDLPv4 anti-alias level must be in 1..=16"));
    }
    if !job.resin_density_g_ml.is_finite()
        || job.resin_density_g_ml <= 0.0
        || !job.resin_cost_per_kg.is_finite()
        || job.resin_cost_per_kg < 0.0
    {
        return Err(invalid(
            "CXDLPv4 resin density must be positive and cost per kilogram non-negative",
        ));
    }
    for (name, value) in [
        ("display width", job.display_mm.0),
        ("display height", job.display_mm.1),
        ("machine Z", job.machine_z_mm),
        ("layer height", job.layer_height_mm),
    ] {
        if !value.is_finite() || value <= 0.0 {
            return Err(invalid(format!(
                "CXDLPv4 {name} must be positive and finite"
            )));
        }
    }
    validate_params(&job.normal, "normal")?;
    validate_params(&job.bottom, "bottom")?;

    let machine_name = canonical_machine_name(machine_name);
    if machine_name.as_bytes().contains(&0) {
        return Err(invalid("CXDLPv4 machine name contains a NUL byte"));
    }
    let stored_name_len = machine_name
        .len()
        .checked_add(1)
        .ok_or_else(|| invalid("CXDLPv4 machine name length overflow"))?;
    let header_len = 19usize
        .checked_add(stored_name_len)
        .and_then(|len| len.checked_add(FIXED_HEADER_LEN))
        .ok_or_else(|| invalid("CXDLPv4 header length overflow"))?;
    let layer_count = as_u32(job.layers.len(), "CXDLPv4 layer count")?;
    let encoding = select_layer_encoding(&machine_name, job.resolution);
    let mut encoded_layers = Vec::with_capacity(job.layers.len());
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if layer.image.width != job.resolution.0 || layer.image.height != job.resolution.1 {
            return Err(invalid(format!(
                "CXDLPv4 layer {index} dimensions do not match the job resolution"
            )));
        }
        if layer.image.pixels.len() != expected {
            return Err(invalid(format!(
                "CXDLPv4 layer {index} has an invalid pixel count"
            )));
        }
        if !layer.z_mm.is_finite() {
            return Err(invalid(format!("CXDLPv4 layer {index} Z is not finite")));
        }
        validate_params(&layer.params, "layer")?;
        let pixels = layer.image.pixels.to_vec();
        encoded_layers.push(match encoding {
            LayerEncoding::Gray7 => encode_gray7(&pixels),
            LayerEncoding::PixelPair3Bit => {
                encode_pixel_pairs(&pixels, job.resolution.0, job.resolution.1)?
            }
        });
    }

    let mut body = Vec::new();
    let small_preview_offset = as_u32(header_len, "CXDLPv4 small preview offset")?;
    let small = ctb::project_preview(&job.layers, job.resolution, SMALL_PREVIEW_SIZE);
    append_preview(&mut body, small_preview_offset, SMALL_PREVIEW_SIZE, &small)?;
    let large_preview_offset = as_u32(header_len + body.len(), "CXDLPv4 large preview offset")?;
    let large = ctb::project_preview(&job.layers, job.resolution, LARGE_PREVIEW_SIZE);
    append_preview(&mut body, large_preview_offset, LARGE_PREVIEW_SIZE, &large)?;

    let print_parameters_offset =
        as_u32(header_len + body.len(), "CXDLPv4 print parameters offset")?;
    append_print_parameters(&mut body, job);
    let slicer_offset = as_u32(header_len + body.len(), "CXDLPv4 slicer info offset")?;
    append_slicer_info(&mut body, job);
    let layer_table_offset = as_u32(header_len + body.len(), "CXDLPv4 layer table offset")?;
    let table_size = (layer_count as usize)
        .checked_mul(LAYER_DEF_LEN)
        .ok_or_else(|| invalid("CXDLPv4 layer table size overflow"))?;
    let mut data_offset = header_len
        .checked_add(body.len())
        .and_then(|offset| offset.checked_add(table_size))
        .ok_or_else(|| invalid("CXDLPv4 layer data offset overflow"))?;

    for (layer, encoded) in job.layers.iter().zip(&encoded_layers) {
        let data_size = LAYER_EX_LEN
            .checked_add(encoded.len())
            .ok_or_else(|| invalid("CXDLPv4 layer data size overflow"))?;
        push_f32(&mut body, layer.z_mm);
        push_f32(&mut body, layer.params.exposure_s);
        push_f32(&mut body, layer.params.light_off_delay_s);
        push_u32(&mut body, as_u32(data_offset, "CXDLPv4 layer data offset")?);
        push_u32(&mut body, as_u32(data_size, "CXDLPv4 layer data size")?);
        for _ in 0..5 {
            push_u32(&mut body, 0);
        }
        data_offset = data_offset
            .checked_add(data_size)
            .ok_or_else(|| invalid("CXDLPv4 layer data offset overflow"))?;
    }
    as_u32(data_offset, "CXDLPv4 file size")?;
    for (layer, encoded) in job.layers.iter().zip(&encoded_layers) {
        append_layer_ex(&mut body, &layer.params);
        body.extend_from_slice(encoded);
    }

    let print_height = job
        .layers
        .iter()
        .map(|layer| layer.z_mm)
        .fold(0.0, f32::max);
    let mut out = Vec::with_capacity(header_len + body.len() + 4);
    push_be_u32(&mut out, 9);
    out.extend_from_slice(MAGIC);
    out.push(0);
    push_be_u16(&mut out, VERSION);
    push_be_u32(
        &mut out,
        as_u32(stored_name_len, "CXDLPv4 machine name size")?,
    );
    out.extend_from_slice(machine_name.as_bytes());
    out.push(0);
    push_u16(&mut out, width);
    push_u16(&mut out, height);
    push_f32(&mut out, job.display_mm.0);
    push_f32(&mut out, job.display_mm.1);
    push_f32(&mut out, job.machine_z_mm);
    push_f32(&mut out, print_height);
    push_f32(&mut out, job.layer_height_mm);
    push_u32(&mut out, job.bottom_layers);
    push_u32(&mut out, small_preview_offset);
    push_u32(&mut out, layer_table_offset);
    push_u32(&mut out, layer_count);
    push_u32(&mut out, large_preview_offset);
    push_u32(&mut out, ctb::estimated_print_time(job));
    push_u32(&mut out, 1);
    push_u32(&mut out, print_parameters_offset);
    push_u32(&mut out, PRINT_PARAMETERS_LEN as u32);
    push_u32(&mut out, 1);
    push_u16(&mut out, job.normal.light_pwm);
    push_u16(&mut out, job.bottom.light_pwm);
    push_u32(&mut out, 0);
    push_u32(&mut out, slicer_offset);
    push_u32(&mut out, SLICER_INFO_LEN as u32);
    debug_assert_eq!(out.len(), header_len);
    out.extend_from_slice(&body);
    let crc = checksum(&out);
    push_be_u32(&mut out, crc);
    Ok(out)
}

fn parse_header(data: &[u8]) -> Result<(Header, String)> {
    if be_u32_at(data, 0)? != 9 || bytes_at(data, 4, 9, "CXDLPv4 magic")? != b"CXSW3DV2\0" {
        return Err(invalid("not a CXDLPv4 CXSW3DV2 container"));
    }
    let version = be_u16_at(data, 13)?;
    if version != VERSION {
        return Err(Error::UnsupportedVersion(u32::from(version)));
    }
    let name_len = be_u32_at(data, 15)? as usize;
    if name_len == 0 {
        return Err(invalid("CXDLPv4 machine name has no terminator"));
    }
    let stored_name = bytes_at(data, 19, name_len, "CXDLPv4 machine name")?;
    if stored_name.last() != Some(&0) || stored_name[..stored_name.len() - 1].contains(&0) {
        return Err(invalid("CXDLPv4 machine name is not correctly terminated"));
    }
    let machine_name = std::str::from_utf8(&stored_name[..stored_name.len() - 1])
        .map_err(|_| invalid("CXDLPv4 machine name is not UTF-8"))?
        .to_owned();
    let base = 19usize
        .checked_add(name_len)
        .ok_or_else(|| invalid("CXDLPv4 header offset overflow"))?;
    bytes_at(data, base, FIXED_HEADER_LEN, "CXDLPv4 fixed header")?;
    f32_at(data, base + 16)?;
    let header = Header {
        resolution: (
            u32::from(u16_at(data, base)?),
            u32::from(u16_at(data, base + 2)?),
        ),
        display_mm: (f32_at(data, base + 4)?, f32_at(data, base + 8)?),
        machine_z_mm: f32_at(data, base + 12)?,
        layer_height_mm: f32_at(data, base + 20)?,
        bottom_layers: u32_at(data, base + 24)?,
        small_preview_offset: u32_at(data, base + 28)?,
        layer_table_offset: u32_at(data, base + 32)?,
        layer_count: u32_at(data, base + 36)?,
        large_preview_offset: u32_at(data, base + 40)?,
        print_parameters_offset: u32_at(data, base + 52)?,
        print_parameters_size: u32_at(data, base + 56)?,
        light_pwm: u16_at(data, base + 64)?,
        bottom_light_pwm: u16_at(data, base + 66)?,
        encryption_key: u32_at(data, base + 68)?,
        slicer_offset: u32_at(data, base + 72)?,
        slicer_size: u32_at(data, base + 76)?,
    };
    Ok((header, machine_name))
}

fn validate_preview(data: &[u8], offset: u32, name: &str) -> Result<()> {
    if offset == 0 {
        return Ok(());
    }
    let offset = offset as usize;
    let header = bytes_at(data, offset, PREVIEW_HEADER_LEN, name)?;
    let width = u32_at(header, 0)?;
    let height = u32_at(header, 4)?;
    let image_offset = u32_at(header, 8)? as usize;
    let image_len = u32_at(header, 12)? as usize;
    let image = bytes_at(data, image_offset, image_len, "CXDLPv4 preview image")?;
    decode_preview(image, width, height)?;
    Ok(())
}

fn read_layer_def(data: &[u8], offset: usize) -> Result<LayerDef> {
    f32_at(data, offset + 8)?;
    Ok(LayerDef {
        z_mm: f32_at(data, offset)?,
        exposure_s: f32_at(data, offset + 4)?,
        data_offset: u32_at(data, offset + 12)?,
        data_size: u32_at(data, offset + 16)?,
        data_type: u32_at(data, offset + 20)?,
    })
}

fn layer_payload(data: &[u8], header: &Header, def: &LayerDef, index: usize) -> Result<Vec<u8>> {
    if def.data_type != 0 {
        return Err(invalid(format!(
            "CXDLPv4 layer {index} uses unsupported data type {}",
            def.data_type
        )));
    }
    if (def.data_size as usize) < LAYER_EX_LEN {
        return Err(invalid(format!(
            "CXDLPv4 layer {index} is smaller than its extended definition"
        )));
    }
    let payload_offset = (def.data_offset as usize)
        .checked_add(LAYER_EX_LEN)
        .ok_or_else(|| invalid("CXDLPv4 layer payload offset overflow"))?;
    let payload_len = def.data_size as usize - LAYER_EX_LEN;
    let end = payload_offset
        .checked_add(payload_len)
        .ok_or_else(|| invalid("CXDLPv4 layer payload range overflow"))?;
    if end > data.len().saturating_sub(4) {
        return Err(invalid(format!(
            "CXDLPv4 layer {index} payload is outside the file"
        )));
    }
    let mut payload =
        bytes_at(data, payload_offset, payload_len, "CXDLPv4 layer payload")?.to_vec();
    crypt_layer_rle(header.encryption_key, index as u32, &mut payload);
    Ok(payload)
}

/// Read and validate a CXDLPv4 file, including encrypted layer streams.
pub fn read(data: &[u8]) -> Result<PrintJob> {
    let (header, machine_name) = parse_header(data)?;
    if data.len() < 4 {
        return Err(invalid("CXDLPv4 file has no checksum"));
    }
    let checksum_offset = data.len() - 4;
    let expected_crc = be_u32_at(data, checksum_offset)?;
    let actual_crc = checksum(&data[..checksum_offset]);
    if expected_crc != actual_crc {
        return Err(invalid(format!(
            "CXDLPv4 checksum mismatch: stored {expected_crc:#010x}, calculated {actual_crc:#010x}"
        )));
    }
    if header.resolution.0 == 0 || header.resolution.1 == 0 {
        return Err(invalid("CXDLPv4 resolution must be nonzero"));
    }
    let expected_pixels = (header.resolution.0 as usize)
        .checked_mul(header.resolution.1 as usize)
        .ok_or_else(|| invalid("CXDLPv4 resolution overflows pixel count"))?;
    if header.layer_count == 0 {
        return Err(invalid("CXDLPv4 file contains no layers"));
    }
    if header.print_parameters_size < PRINT_PARAMETERS_LEN as u32
        || header.slicer_size < SLICER_INFO_LEN as u32
    {
        return Err(invalid("CXDLPv4 parameter blocks are too small"));
    }
    let pp = header.print_parameters_offset as usize;
    let si = header.slicer_offset as usize;
    bytes_at(data, pp, PRINT_PARAMETERS_LEN, "CXDLPv4 print parameters")?;
    bytes_at(data, si, SLICER_INFO_LEN, "CXDLPv4 slicer info")?;
    validate_preview(data, header.small_preview_offset, "CXDLPv4 small preview")?;
    validate_preview(data, header.large_preview_offset, "CXDLPv4 large preview")?;

    let anti_alias_level = u32_at(data, si + 36)?;
    if !(1..=16).contains(&anti_alias_level) {
        return Err(invalid("CXDLPv4 anti-alias level is outside 1..=16"));
    }
    let normal = LayerParams {
        exposure_s: f32_at(data, pp + 44)?,
        lift_height_mm: (f32_at(data, pp + 8)? - f32_at(data, si + 8)?).max(0.0),
        lift_speed_mm_min: f32_at(data, pp + 12)?,
        retract_speed_mm_min: f32_at(data, pp + 16)?,
        light_off_delay_s: f32_at(data, si + 44)?,
        rest_before_lift_s: f32_at(data, si + 48)?,
        rest_after_lift_s: f32_at(data, si + 24)?,
        lift_height_2_mm: f32_at(data, si + 8)?,
        lift_speed_2_mm_min: f32_at(data, si + 12)?,
        retract_height_2_mm: f32_at(data, si + 16)?,
        retract_speed_2_mm_min: f32_at(data, si + 20)?,
        light_pwm: header.light_pwm,
    };
    let mut bottom = LayerParams {
        exposure_s: f32_at(data, pp + 48)?,
        lift_height_mm: f32_at(data, pp)? - f32_at(data, si)?,
        lift_speed_mm_min: f32_at(data, pp + 4)?,
        light_off_delay_s: f32_at(data, pp + 32)?,
        lift_height_2_mm: f32_at(data, si)?,
        lift_speed_2_mm_min: f32_at(data, si + 4)?,
        light_pwm: header.bottom_light_pwm,
        ..normal
    };

    let table = header.layer_table_offset as usize;
    let table_size = (header.layer_count as usize)
        .checked_mul(LAYER_DEF_LEN)
        .ok_or_else(|| invalid("CXDLPv4 layer table size overflow"))?;
    bytes_at(data, table, table_size, "CXDLPv4 layer table")?;
    let mut definitions = Vec::with_capacity(header.layer_count as usize);
    for index in 0..header.layer_count as usize {
        definitions.push(read_layer_def(data, table + index * LAYER_DEF_LEN)?);
    }
    let first_payload = layer_payload(data, &header, &definitions[0], 0)?;
    let encoding = if pixel_pairs_match(&first_payload, header.resolution.0, header.resolution.1) {
        LayerEncoding::PixelPair3Bit
    } else {
        LayerEncoding::Gray7
    };

    let mut layers = Vec::with_capacity(definitions.len());
    for (index, def) in definitions.iter().enumerate() {
        let ex = def.data_offset as usize;
        bytes_at(data, ex, LAYER_EX_LEN, "CXDLPv4 extended layer definition")?;
        let payload = if index == 0 {
            first_payload.clone()
        } else {
            layer_payload(data, &header, def, index)?
        };
        let pixels = match encoding {
            LayerEncoding::Gray7 => decode_gray7(&payload, expected_pixels)?,
            LayerEncoding::PixelPair3Bit => {
                decode_pixel_pairs(&payload, header.resolution.0, header.resolution.1)?
            }
        };
        let lift_height_2_mm = f32_at(data, ex + 8)?;
        let params = LayerParams {
            exposure_s: def.exposure_s,
            lift_height_mm: f32_at(data, ex)? - lift_height_2_mm,
            lift_speed_mm_min: f32_at(data, ex + 4)?,
            retract_speed_mm_min: f32_at(data, ex + 16)?,
            light_off_delay_s: f32_at(data, ex + 36)?,
            rest_before_lift_s: f32_at(data, ex + 28)?,
            rest_after_lift_s: f32_at(data, ex + 32)?,
            lift_height_2_mm,
            lift_speed_2_mm_min: f32_at(data, ex + 12)?,
            retract_height_2_mm: f32_at(data, ex + 20)?,
            retract_speed_2_mm_min: f32_at(data, ex + 24)?,
            light_pwm: f32_at(data, ex + 40)? as u16,
        };
        layers.push(Layer {
            image: LayerImage {
                width: header.resolution.0,
                height: header.resolution.1,
                pixels: pixels.into(),
            },
            z_mm: def.z_mm,
            params,
        });
    }
    if header.bottom_layers != 0 {
        if let Some(layer) = layers.first() {
            bottom = LayerParams {
                exposure_s: bottom.exposure_s,
                light_off_delay_s: bottom.light_off_delay_s,
                ..layer.params
            };
        }
    }
    Ok(PrintJob {
        machine_name,
        resolution: header.resolution,
        display_mm: header.display_mm,
        machine_z_mm: header.machine_z_mm,
        layer_height_mm: header.layer_height_mm,
        bottom_layers: header.bottom_layers,
        bottom,
        normal,
        transition_layers: u32_at(data, si + 64)?,
        anti_alias_level,
        blur_level: 0,
        resin_density_g_ml: 1.1,
        resin_cost_per_kg: 30.0,
        support_volume_ml: 0.0,
        modified_timestamp_minutes: u32_at(data, si + 32)?,
        layers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::PrinterDatabase;

    fn demo_job(name: &str, resolution: (u32, u32), layer_count: usize) -> PrintJob {
        let normal = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 120.0,
            retract_speed_mm_min: 180.0,
            light_off_delay_s: 0.5,
            rest_before_lift_s: 0.25,
            rest_after_lift_s: 0.75,
            lift_height_2_mm: 1.0,
            lift_speed_2_mm_min: 240.0,
            retract_height_2_mm: 2.0,
            retract_speed_2_mm_min: 90.0,
            light_pwm: 220,
        };
        let bottom = LayerParams {
            exposure_s: 25.0,
            lift_height_mm: 7.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 1.5,
            lift_height_2_mm: 2.0,
            lift_speed_2_mm_min: 100.0,
            light_pwm: 240,
            ..normal
        };
        let layers = (0..layer_count)
            .map(|index| {
                let mut image = LayerImage::new(resolution.0, resolution.1);
                for (pixel_index, pixel) in image.pixels.raw_mut().iter_mut().enumerate() {
                    *pixel = ((pixel_index / 3 + index * 17) % 256) as u8;
                }
                Layer {
                    image,
                    z_mm: (index + 1) as f32 * 0.05,
                    params: if index == 0 { bottom } else { normal },
                }
            })
            .collect();
        PrintJob {
            machine_name: name.into(),
            resolution,
            display_mm: (211.68, 118.37),
            machine_z_mm: 200.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom,
            normal,
            transition_layers: 3,
            anti_alias_level: 4,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 29_000_000,
            layers,
        }
    }

    fn fixed_header_offset(bytes: &[u8]) -> usize {
        19 + be_u32_at(bytes, 15).unwrap() as usize
    }

    fn refresh_checksum(bytes: &mut [u8]) {
        let end = bytes.len() - 4;
        let crc = checksum(&bytes[..end]);
        bytes[end..].copy_from_slice(&crc.to_be_bytes());
    }

    fn expected_gray7(pixel: u8) -> u8 {
        let gray = pixel >> 1;
        if gray == 0 {
            0
        } else {
            gray * 2 + 1
        }
    }

    fn expected_gray3(pixel: u8) -> u8 {
        expand_gray3(pixel >> 5)
    }

    fn assert_params_close(actual: &LayerParams, expected: &LayerParams) {
        for (actual, expected) in [
            (actual.exposure_s, expected.exposure_s),
            (actual.lift_height_mm, expected.lift_height_mm),
            (actual.lift_speed_mm_min, expected.lift_speed_mm_min),
            (actual.retract_speed_mm_min, expected.retract_speed_mm_min),
            (actual.light_off_delay_s, expected.light_off_delay_s),
            (actual.rest_before_lift_s, expected.rest_before_lift_s),
            (actual.rest_after_lift_s, expected.rest_after_lift_s),
            (actual.lift_height_2_mm, expected.lift_height_2_mm),
            (actual.lift_speed_2_mm_min, expected.lift_speed_2_mm_min),
            (actual.retract_height_2_mm, expected.retract_height_2_mm),
            (
                actual.retract_speed_2_mm_min,
                expected.retract_speed_2_mm_min,
            ),
        ] {
            assert!((actual - expected).abs() < 0.0001, "{actual} != {expected}");
        }
        assert_eq!(actual.light_pwm, expected.light_pwm);
    }

    #[test]
    fn checksum_and_encryption_known_vectors() {
        assert_eq!(checksum(b""), 0);
        assert_eq!(checksum(b"123456789"), 0x2DFD_2D88);
        assert_eq!(checksum(b"CXDLPv4"), 0xDDE2_F807);
        assert_eq!(checksum(&(0u8..16).collect::<Vec<_>>()), 0x2275_A9DD);

        let original: Vec<u8> = (0..9).collect();
        let mut encrypted = original.clone();
        crypt_layer_rle(0xEFBE_ADDE, 0, &mut encrypted);
        assert_eq!(
            encrypted,
            [0x0F, 0x99, 0x6A, 0xA0, 0x5E, 0x66, 0x04, 0x47, 0xAD]
        );
        crypt_layer_rle(0xEFBE_ADDE, 0, &mut encrypted);
        assert_eq!(encrypted, original);

        let mut layer_one = original.clone();
        crypt_layer_rle(0xEFBE_ADDE, 1, &mut layer_one);
        assert_eq!(
            layer_one,
            [0x1E, 0x72, 0xD7, 0x54, 0x6D, 0x3B, 0x69, 0xF3, 0xBC]
        );
        let mut unseeded = original.clone();
        crypt_layer_rle(0, 9, &mut unseeded);
        assert_eq!(unseeded, original);
    }

    #[test]
    fn gray7_known_bytes_and_grayscale_round_trip() {
        assert_eq!(encode_gray7(&[255]), [0x7F]);
        assert_eq!(encode_gray7(&[255; 42]), [0xFF, 0x2A]);
        assert_eq!(encode_gray7(&[128; 500]), [0xC0, 0x81, 0xF4]);
        assert_eq!(
            encode_gray7(&[0, 1, 128, 200, 255]),
            [0x80, 2, 64, 100, 127]
        );
        assert_eq!(decode_gray7(&[0x01, 0x40, 0x41], 3).unwrap(), [3, 129, 131]);

        let pixels: Vec<u8> = (0..=255).cycle().take(16_385).collect();
        let decoded = decode_gray7(&encode_gray7(&pixels), pixels.len()).unwrap();
        let expected: Vec<u8> = pixels.iter().copied().map(expected_gray7).collect();
        assert_eq!(decoded, expected);
    }

    #[test]
    fn gray7_long_run_boundaries_round_trip() {
        let mut pixels = vec![255];
        for (value, count) in [
            (0, 127),
            (255, 128),
            (0, 16_383),
            (255, 16_384),
            (128, 1_000_000),
        ] {
            pixels.extend(std::iter::repeat_n(value, count));
        }
        let decoded = decode_gray7(&encode_gray7(&pixels), pixels.len()).unwrap();
        assert_eq!(
            decoded,
            pixels
                .iter()
                .copied()
                .map(expected_gray7)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn pixel_pair_known_bytes_and_long_runs() {
        let pixels = [0, 0, 255, 255, 255, 255, 255, 255, 32, 64, 0, 0, 0, 0, 0, 0];
        let encoded = encode_pixel_pairs(&pixels, 8, 2).unwrap();
        assert_eq!(
            encoded,
            [
                0x80, 0xBF, 0x02, // first row
                0x91, 0x80, 0x02, // second row
            ]
        );
        assert_eq!(
            decode_pixel_pairs(&encoded, 8, 2).unwrap(),
            pixels.map(expected_gray3)
        );

        let long = encode_pixel_pairs(&vec![255; 260], 260, 1).unwrap();
        assert_eq!(long, [0xBF, 0x01, 0x01]);
        assert_eq!(decode_pixel_pairs(&long, 260, 1).unwrap(), vec![255; 260]);

        let rows = encode_pixel_pairs(&[255; 8], 4, 2).unwrap();
        assert_eq!(rows, [0xBF, 0x01, 0xBF, 0x01]);
        assert!(pixel_pairs_match(&rows, 4, 2));
        assert!(!pixel_pairs_match(&rows, 4, 1));
    }

    #[test]
    fn codecs_reject_malformed_and_truncated_streams() {
        for (data, expected) in [
            (&[0x80][..], 1),
            (&[0x80, 0x80][..], 1),
            (&[0x80, 0xC0, 0, 0][..], 4),
            (&[0x80, 0xF0][..], 1),
            (&[0x80, 0][..], 1),
            (&[0xFF, 10][..], 5),
            (&[0x7F][..], 2),
        ] {
            assert!(decode_gray7(data, expected).is_err(), "{data:?}");
        }
        assert!(decode_pixel_pairs(&[0x40], 2, 1).is_err());
        assert!(decode_pixel_pairs(&[0xC0], 2, 1).is_err());
        assert!(decode_pixel_pairs(&[0x80, 0x02], 4, 1).is_err());
        assert!(decode_pixel_pairs(&[0x80], 4, 1).is_err());
        assert!(decode_pixel_pairs(&[0x80, 0x01, 0x80], 4, 1).is_err());
        assert!(encode_pixel_pairs(&[0; 15], 5, 3).is_err());
        assert!(decode_pixel_pairs(&[], 0, 0).is_err());
        assert!(!pixel_pairs_match(&[0xC0], 2, 1));
    }

    #[test]
    fn preview_helpers_known_bytes() {
        let pixels = [0, 0, 0, 0xFFFF, 0xFFFF, 0x1234];
        let encoded = encode_preview(&pixels);
        assert_eq!(
            encoded,
            [0x20, 0x00, 0x02, 0x30, 0xDF, 0xFF, 0xDF, 0xFF, 0x14, 0x12,]
        );
        assert_eq!(
            decode_preview(&encoded, 6, 1).unwrap(),
            [0, 0, 0, 0xFFDF, 0xFFDF, 0x1214]
        );
        assert!(decode_preview(&encoded[..3], 6, 1).is_err());
        assert!(decode_preview(&encoded, u32::MAX, u32::MAX).is_err());
    }

    #[test]
    fn all_seventeen_machine_profiles_select_the_expected_codec() {
        let database = PrinterDatabase::built_in().unwrap();
        let printers: Vec<_> = database
            .printers()
            .iter()
            .filter(|printer| printer.file_format == "cxdlpv4")
            .collect();
        assert_eq!(printers.len(), 17);
        for printer in printers {
            let resolution = (printer.resolution_x, printer.resolution_y);
            let expected = if printer.model.to_ascii_lowercase().contains("halot-x1")
                || resolution == (15120, 6230)
            {
                LayerEncoding::PixelPair3Bit
            } else {
                LayerEncoding::Gray7
            };
            assert_eq!(
                select_layer_encoding(&printer.full_name(), resolution),
                expected,
                "{}",
                printer.full_name()
            );
        }
        assert_eq!(
            select_layer_encoding("R009", (7680, 4320)),
            LayerEncoding::PixelPair3Bit
        );
        assert_eq!(
            select_layer_encoding("HALOT-X1", (15121, 6230)),
            LayerEncoding::Gray7
        );
        assert_eq!(
            select_layer_encoding("Creality HALOT-MAGE PRO", (7680, 4320)),
            LayerEncoding::Gray7
        );
    }

    #[test]
    fn classic_container_metadata_and_layers_round_trip() {
        let job = demo_job("Example CT103L profile", (8, 6), 3);
        let bytes = write(&job).unwrap();
        assert_eq!(&bytes[..13], b"\0\0\0\x09CXSW3DV2\0");
        assert_eq!(be_u16_at(&bytes, 13).unwrap(), 4);
        assert_eq!(
            be_u32_at(&bytes, bytes.len() - 4).unwrap(),
            checksum(&bytes[..bytes.len() - 4])
        );
        let base = fixed_header_offset(&bytes);
        assert_eq!(u32_at(&bytes, base + 68).unwrap(), 0);
        assert_eq!(u32_at(&bytes, base + 56).unwrap(), 68);
        assert_eq!(u32_at(&bytes, base + 76).unwrap(), 76);

        let decoded = read(&bytes).unwrap();
        assert_eq!(decoded.machine_name, "CT103L");
        assert_eq!(decoded.resolution, job.resolution);
        assert_eq!(decoded.display_mm, job.display_mm);
        assert_eq!(decoded.machine_z_mm, job.machine_z_mm);
        assert_eq!(decoded.layer_height_mm, job.layer_height_mm);
        assert_eq!(decoded.bottom_layers, 1);
        assert_eq!(decoded.transition_layers, 3);
        assert_eq!(decoded.anti_alias_level, 4);
        assert_eq!(decoded.modified_timestamp_minutes, 29_000_000);
        assert_params_close(&decoded.normal, &job.normal);
        assert_params_close(&decoded.bottom, &job.bottom);
        assert_eq!(decoded.layers.len(), 3);
        for (actual, expected) in decoded.layers.iter().zip(&job.layers) {
            assert_eq!(actual.z_mm, expected.z_mm);
            assert_params_close(&actual.params, &expected.params);
            let expected_pixels: Vec<u8> = expected
                .image
                .pixels
                .to_vec()
                .into_iter()
                .map(expected_gray7)
                .collect();
            assert_eq!(actual.image.pixels.to_vec(), expected_pixels);
        }
    }

    #[test]
    fn halot_x1_container_and_pixel_pairs_round_trip() {
        let job = demo_job("Creality HALOT-X1 Max", (8, 6), 2);
        let bytes = write(&job).unwrap();
        let decoded = read(&bytes).unwrap();
        assert_eq!(decoded.machine_name, "HALOT-X1");
        for (actual, expected) in decoded.layers.iter().zip(&job.layers) {
            let expected_pixels: Vec<u8> = expected
                .image
                .pixels
                .to_vec()
                .into_iter()
                .map(expected_gray3)
                .collect();
            assert_eq!(actual.image.pixels.to_vec(), expected_pixels);
        }
    }

    #[test]
    fn reader_decrypts_each_layer_with_its_index() {
        let job = demo_job("CL-103L", (8, 6), 3);
        let mut bytes = write(&job).unwrap();
        let base = fixed_header_offset(&bytes);
        bytes[base + 68..base + 72].copy_from_slice(&0xEFBE_ADDEu32.to_le_bytes());
        let table = u32_at(&bytes, base + 32).unwrap() as usize;
        for index in 0..3 {
            let record = table + index * LAYER_DEF_LEN;
            let data_offset = u32_at(&bytes, record + 12).unwrap() as usize;
            let data_size = u32_at(&bytes, record + 16).unwrap() as usize;
            let payload = data_offset + LAYER_EX_LEN;
            crypt_layer_rle(
                0xEFBE_ADDE,
                index as u32,
                &mut bytes[payload..data_offset + data_size],
            );
        }
        refresh_checksum(&mut bytes);
        let decoded = read(&bytes).unwrap();
        for (actual, expected) in decoded.layers.iter().zip(&job.layers) {
            let expected_pixels: Vec<u8> = expected
                .image
                .pixels
                .to_vec()
                .into_iter()
                .map(expected_gray7)
                .collect();
            assert_eq!(actual.image.pixels.to_vec(), expected_pixels);
        }
    }

    #[test]
    fn writer_rejects_zero_layers_dimensions_and_invalid_images() {
        let mut job = demo_job("CL-103L", (8, 6), 1);
        job.layers.clear();
        assert!(write(&job).is_err());

        for resolution in [(0, 6), (8, 0), (u32::MAX, 6), (8, 65_536)] {
            let mut job = demo_job("CL-103L", (8, 6), 1);
            job.resolution = resolution;
            assert!(write(&job).is_err(), "{resolution:?}");
        }
        let mut job = demo_job("CL-103L", (8, 6), 1);
        job.layers[0].image.pixels.pop();
        assert!(write(&job).is_err());
        let mut job = demo_job("CL-103L", (8, 6), 1);
        job.anti_alias_level = 0;
        assert!(write(&job).is_err());
        let mut job = demo_job("CL-103L", (8, 6), 1);
        job.layers[0].params.exposure_s = f32::NAN;
        assert!(write(&job).is_err());
        let mut job = demo_job("CL-103L", (8, 6), 1);
        job.resin_density_g_ml = 0.0;
        assert!(write(&job).is_err());
        let mut job = demo_job("CL-103L", (8, 6), 1);
        job.resin_cost_per_kg = f32::NAN;
        assert!(write(&job).is_err());
    }

    #[test]
    fn reader_rejects_bad_checksum_truncation_overflow_and_zero_layers() {
        let job = demo_job("CL-103L", (8, 6), 1);
        let bytes = write(&job).unwrap();
        let mut wrong_magic = bytes.clone();
        wrong_magic[4] = b'X';
        assert!(read(&wrong_magic).is_err());
        let mut bad_checksum = bytes.clone();
        bad_checksum[20] ^= 1;
        assert!(read(&bad_checksum).is_err());
        for cut in [1, 4, 20, bytes.len() / 2] {
            assert!(read(&bytes[..bytes.len() - cut]).is_err());
        }

        let base = fixed_header_offset(&bytes);
        let table = u32_at(&bytes, base + 32).unwrap() as usize;
        let mut bad_offset = bytes.clone();
        bad_offset[table + 12..table + 16].copy_from_slice(&u32::MAX.to_le_bytes());
        refresh_checksum(&mut bad_offset);
        assert!(read(&bad_offset).is_err());

        let mut huge_table = bytes.clone();
        huge_table[base + 36..base + 40].copy_from_slice(&u32::MAX.to_le_bytes());
        refresh_checksum(&mut huge_table);
        assert!(read(&huge_table).is_err());

        let mut zero_layers = bytes.clone();
        zero_layers[base + 36..base + 40].copy_from_slice(&0u32.to_le_bytes());
        refresh_checksum(&mut zero_layers);
        assert!(read(&zero_layers).is_err());

        let mut zero_width = bytes.clone();
        zero_width[base..base + 2].copy_from_slice(&0u16.to_le_bytes());
        refresh_checksum(&mut zero_width);
        assert!(read(&zero_width).is_err());

        let mut truncated_rle = bytes.clone();
        truncated_rle[table + 16..table + 20]
            .copy_from_slice(&((LAYER_EX_LEN + 1) as u32).to_le_bytes());
        let payload = u32_at(&truncated_rle, table + 12).unwrap() as usize + LAYER_EX_LEN;
        truncated_rle[payload] = 0x80;
        refresh_checksum(&mut truncated_rle);
        assert!(read(&truncated_rle).is_err());
    }

    #[test]
    fn representative_full_resolution_images_round_trip() {
        for (name, resolution) in [("CL-103L", (7680, 4320)), ("HALOT-X1", (15120, 6230))] {
            let mut job = demo_job(name, resolution, 1);
            job.layers[0].image.pixels.raw_mut().fill(0);
            let pixels = job.layers[0].image.pixels.raw_mut();
            for index in 1024..2048 {
                pixels[index] = 255;
            }
            let bytes = write(&job).unwrap();
            let decoded = read(&bytes).unwrap();
            assert_eq!(decoded.resolution, resolution);
            let actual = decoded.layers[0].image.pixels.to_vec();
            assert_eq!(actual.len(), resolution.0 as usize * resolution.1 as usize);
            assert_eq!(actual.iter().filter(|&&pixel| pixel != 0).count(), 1024);
            assert!(actual[..1024].iter().all(|&pixel| pixel == 0));
            assert!(actual[1024..2048].iter().all(|&pixel| pixel == 255));
            assert!(actual[2048..].iter().all(|&pixel| pixel == 0));
        }
    }
}
