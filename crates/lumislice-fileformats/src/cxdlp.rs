//! Creality CXDLP v2/v3 container and grayscale column-run codec.

use crate::ctb;
use byteorder::{BigEndian, LittleEndian, WriteBytesExt};
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use std::io::Write;

pub const MAGIC: &[u8; 9] = b"CXSW3DV2\0";
pub const VERSION: u16 = 3;

const MAGIC_SIZE: u32 = 9;
const MAX_RESOLUTION_X: u32 = 16_384;
const MAX_RESOLUTION_Y: u32 = 8_192;
const PREVIEW_SIZES: [(u32, u32); 3] = [(116, 116), (290, 290), (290, 290)];
const PAGE_BREAK: [u8; 2] = [0x0D, 0x0A];
const FOOTER_LEN: usize = 13;
const CHECKSUM_LEN: usize = 4;
const CRC_TABLE: [u32; 256] = make_crc_table();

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

#[derive(Clone, Copy)]
struct Settings {
    display_width: f32,
    display_height: f32,
    layer_height: f32,
    exposure: u16,
    wait_before_cure: u16,
    bottom_exposure: u16,
    bottom_layers: u16,
    bottom_lift_height: u16,
    bottom_lift_speed: u16,
    lift_height: u16,
    lift_speed: u16,
    retract_speed: u16,
    bottom_light_pwm: u16,
    light_pwm: u16,
}

/// Serialize a job as CXDLP version 3.
pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    write_version(job, VERSION)
}

fn write_version(job: &PrintJob, version: u16) -> Result<Vec<u8>> {
    if !matches!(version, 2 | 3) {
        return Err(Error::UnsupportedVersion(u32::from(version)));
    }
    validate_geometry(job)?;
    let layer_count = u16::try_from(job.layers.len())
        .map_err(|_| Error::Invalid("CXDLP layer count exceeds u16::MAX".into()))?;
    if layer_count == 0 {
        return Err(Error::Invalid(
            "CXDLP output requires at least one layer".into(),
        ));
    }
    let settings = quantize_settings(job)?;
    if job.blur_level > u32::from(u8::MAX) {
        return Err(Error::Invalid("CXDLP blur level exceeds u8::MAX".into()));
    }

    let mut output = Vec::new();
    write_header(&mut output, job, version, layer_count)?;
    for size in PREVIEW_SIZES {
        write_preview(&mut output, job, size)?;
    }
    write_settings(&mut output, settings)?;

    let pixel_area = f64::from(settings.display_width) * f64::from(settings.display_height)
        / f64::from(job.resolution.0 * job.resolution.1);
    let mut encoded_layers = Vec::with_capacity(job.layers.len());
    let mut areas = Vec::with_capacity(job.layers.len());
    for (index, layer) in job.layers.iter().enumerate() {
        let (area, encoded) = encode_layer(layer, job.resolution, pixel_area)
            .map_err(|error| Error::Invalid(format!("CXDLP layer {index}: {error}")))?;
        areas.push(area);
        encoded_layers.push(encoded);
    }
    for area in areas {
        output.write_u32::<BigEndian>(area)?;
    }
    output.write_all(&PAGE_BREAK)?;
    if version >= 3 {
        write_v3_settings(&mut output, job)?;
    }
    for encoded in encoded_layers {
        output.write_all(&encoded)?;
    }
    write_footer(&mut output, version)?;
    Ok(output)
}

fn validate_geometry(job: &PrintJob) -> Result<()> {
    let (width, height) = job.resolution;
    if width == 0 || height == 0 || width > MAX_RESOLUTION_X || height > MAX_RESOLUTION_Y {
        return Err(Error::Invalid(format!(
            "invalid CXDLP resolution {width}x{height}; maximum is {MAX_RESOLUTION_X}x{MAX_RESOLUTION_Y}"
        )));
    }
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if layer.image.width != width || layer.image.height != height {
            return Err(Error::Invalid(format!(
                "CXDLP layer {index} dimensions {}x{} do not match job resolution {width}x{height}",
                layer.image.width, layer.image.height
            )));
        }
    }
    if job.machine_name.as_bytes().contains(&0) {
        return Err(Error::Invalid(
            "CXDLP machine name contains a null byte".into(),
        ));
    }
    Ok(())
}

fn quantize_settings(job: &PrintJob) -> Result<Settings> {
    for (name, value) in [
        ("display width", job.display_mm.0),
        ("display height", job.display_mm.1),
        ("layer height", job.layer_height_mm),
    ] {
        if !value.is_finite() || value <= 0.0 {
            return Err(Error::Invalid(format!(
                "CXDLP {name} must be finite and positive"
            )));
        }
    }
    for (name, value) in [
        ("normal exposure", job.normal.exposure_s),
        ("bottom exposure", job.bottom.exposure_s),
        ("normal lift height", job.normal.lift_height_mm),
        ("bottom lift height", job.bottom.lift_height_mm),
        ("normal lift speed", job.normal.lift_speed_mm_min),
        ("bottom lift speed", job.bottom.lift_speed_mm_min),
        ("retract speed", job.normal.retract_speed_mm_min),
        ("wait before cure", job.normal.light_off_delay_s),
    ] {
        if !value.is_finite() || value < 0.0 {
            return Err(Error::Invalid(format!(
                "CXDLP {name} must be finite and non-negative"
            )));
        }
    }
    if job.normal.light_pwm > 255 || job.bottom.light_pwm > 255 {
        return Err(Error::Invalid("CXDLP light PWM exceeds 255".into()));
    }
    let display_width = round_to(job.display_mm.0, 100.0);
    let display_height = round_to(job.display_mm.1, 100.0);
    let layer_height = round_to(job.layer_height_mm, 10_000.0);
    if !display_width.is_finite() || !display_height.is_finite() || !layer_height.is_finite() {
        return Err(Error::Invalid(
            "CXDLP rounded geometry is outside the finite f32 range".into(),
        ));
    }
    let exposure = scaled_u16(
        round_to(job.normal.exposure_s, 10.0),
        10.0,
        "normal exposure",
    )?;
    let wait_before_cure = rounded_u16(job.normal.light_off_delay_s.max(1.0), "wait before cure")?;
    Ok(Settings {
        display_width,
        display_height,
        layer_height,
        exposure,
        wait_before_cure,
        bottom_exposure: rounded_u16(job.bottom.exposure_s, "bottom exposure")?,
        bottom_layers: u16::try_from(job.bottom_layers)
            .map_err(|_| Error::Invalid("CXDLP bottom layer count exceeds u16::MAX".into()))?,
        bottom_lift_height: rounded_u16(job.bottom.lift_height_mm, "bottom lift height")?,
        bottom_lift_speed: scaled_u16(
            job.bottom.lift_speed_mm_min,
            1.0 / 60.0,
            "bottom lift speed",
        )?,
        lift_height: rounded_u16(job.normal.lift_height_mm, "normal lift height")?,
        lift_speed: scaled_u16(
            job.normal.lift_speed_mm_min,
            1.0 / 60.0,
            "normal lift speed",
        )?,
        retract_speed: scaled_u16(job.normal.retract_speed_mm_min, 1.0 / 60.0, "retract speed")?,
        bottom_light_pwm: job.bottom.light_pwm,
        light_pwm: job.normal.light_pwm,
    })
}

fn round_to(value: f32, scale: f32) -> f32 {
    (value * scale).round_ties_even() / scale
}

fn rounded_u16(value: f32, name: &str) -> Result<u16> {
    let rounded = value.round();
    if !rounded.is_finite() || rounded < 0.0 || rounded > f32::from(u16::MAX) {
        Err(Error::Invalid(format!(
            "CXDLP {name} is outside the u16 storage range"
        )))
    } else {
        Ok(rounded as u16)
    }
}

fn scaled_u16(value: f32, scale: f32, name: &str) -> Result<u16> {
    rounded_u16(value * scale, name)
}

fn write_header(output: &mut Vec<u8>, job: &PrintJob, version: u16, layers: u16) -> Result<()> {
    output.write_u32::<BigEndian>(MAGIC_SIZE)?;
    output.write_all(MAGIC)?;
    output.write_u16::<BigEndian>(version)?;
    write_c_string(output, &job.machine_name)?;
    output.write_u16::<BigEndian>(layers)?;
    output.write_u16::<BigEndian>(job.resolution.0 as u16)?;
    output.write_u16::<BigEndian>(job.resolution.1 as u16)?;
    output.write_all(&[0; 64])?;
    Ok(())
}

fn write_preview(output: &mut Vec<u8>, job: &PrintJob, size: (u32, u32)) -> Result<()> {
    let pixels = ctb::project_preview(&job.layers, job.resolution, size);
    for pixel in pixels {
        output.write_u16::<BigEndian>(pixel)?;
    }
    output.write_all(&PAGE_BREAK)?;
    Ok(())
}

fn write_settings(output: &mut Vec<u8>, settings: Settings) -> Result<()> {
    write_utf16_string(output, &settings.display_width.to_string())?;
    write_utf16_string(output, &settings.display_height.to_string())?;
    write_utf16_string(output, &settings.layer_height.to_string())?;
    for value in [
        settings.exposure,
        settings.wait_before_cure,
        settings.bottom_exposure,
        settings.bottom_layers,
        settings.bottom_lift_height,
        settings.bottom_lift_speed,
        settings.lift_height,
        settings.lift_speed,
        settings.retract_speed,
        settings.bottom_light_pwm,
        settings.light_pwm,
    ] {
        output.write_u16::<BigEndian>(value)?;
    }
    Ok(())
}

fn write_v3_settings(output: &mut Vec<u8>, job: &PrintJob) -> Result<()> {
    write_c_string(output, &format!("Lumislice {}", env!("CARGO_PKG_VERSION")))?;
    write_c_string(output, "")?;
    output.write_u8(0)?;
    output.write_u32::<LittleEndian>(600)?;
    output.write_u32::<LittleEndian>(300_000)?;
    output.write_u8(1)?;
    output.write_u16::<LittleEndian>(0)?;
    output.write_u8(0)?;
    output.write_u16::<LittleEndian>(1_000)?;
    output.write_u8(u8::from(job.anti_alias_level > 1))?;
    output.write_u8(1)?;
    output.write_u8(u8::MAX)?;
    output.write_u8(u8::from(job.blur_level > 0))?;
    output.write_u8(job.blur_level as u8)?;
    output.write_all(&PAGE_BREAK)?;
    Ok(())
}

fn write_c_string(output: &mut Vec<u8>, value: &str) -> Result<()> {
    if value.as_bytes().contains(&0) {
        return Err(Error::Invalid("CXDLP string contains a null byte".into()));
    }
    let length = value
        .len()
        .checked_add(1)
        .and_then(|length| u32::try_from(length).ok())
        .ok_or_else(|| Error::Invalid("CXDLP string length exceeds u32::MAX".into()))?;
    output.write_u32::<BigEndian>(length)?;
    output.write_all(value.as_bytes())?;
    output.write_u8(0)?;
    Ok(())
}

fn write_utf16_string(output: &mut Vec<u8>, value: &str) -> Result<()> {
    let encoded: Vec<u16> = value.encode_utf16().collect();
    let length = encoded
        .len()
        .checked_mul(2)
        .and_then(|length| u32::try_from(length).ok())
        .ok_or_else(|| Error::Invalid("CXDLP UTF-16 string is too long".into()))?;
    output.write_u32::<BigEndian>(length)?;
    for unit in encoded {
        output.write_u16::<BigEndian>(unit)?;
    }
    Ok(())
}

fn encode_layer(layer: &Layer, resolution: (u32, u32), pixel_area: f64) -> Result<(u32, Vec<u8>)> {
    let pixels = layer.image.pixels.to_vec();
    let nonzero = pixels.iter().filter(|&&pixel| pixel != 0).count() as f64;
    let scaled_area = nonzero * pixel_area * 1_000.0;
    if !scaled_area.is_finite() || scaled_area < 0.0 || scaled_area > f64::from(u32::MAX) {
        return Err(Error::Invalid("layer area exceeds u32 storage".into()));
    }
    let area = scaled_area.round() as u32;
    let mut output = Vec::new();
    output.write_u32::<BigEndian>(area)?;
    encode_columns(&mut output, &pixels, resolution)?;
    output.write_all(&PAGE_BREAK)?;
    Ok((area, output))
}

fn encode_columns(output: &mut Vec<u8>, pixels: &[u8], resolution: (u32, u32)) -> Result<()> {
    let width = resolution.0 as usize;
    let height = resolution.1 as usize;
    let expected = width
        .checked_mul(height)
        .ok_or_else(|| Error::Invalid("layer dimensions overflow pixel count".into()))?;
    if pixels.len() != expected {
        return Err(Error::Invalid(
            "layer pixel count does not match dimensions".into(),
        ));
    }
    let line_count_offset = output.len();
    output.write_u32::<BigEndian>(0)?;
    let mut line_count = 0u32;
    for x in 0..width {
        let mut y = 0usize;
        while y < height {
            let gray = pixels[y * width + x];
            let start = y;
            y += 1;
            while y < height && pixels[y * width + x] == gray {
                y += 1;
            }
            write_line(output, x as u16, start as u16, (y - 1) as u16, gray)?;
            line_count = line_count
                .checked_add(1)
                .ok_or_else(|| Error::Invalid("layer line count exceeds u32::MAX".into()))?;
        }
    }
    output[line_count_offset..line_count_offset + 4].copy_from_slice(&line_count.to_be_bytes());
    Ok(())
}

fn write_line(output: &mut Vec<u8>, x: u16, start_y: u16, end_y: u16, gray: u8) -> Result<()> {
    if x >= MAX_RESOLUTION_X as u16 || start_y > end_y || end_y >= MAX_RESOLUTION_Y as u16 {
        return Err(Error::Invalid(
            "layer line coordinates exceed CXDLP fields".into(),
        ));
    }
    let x = u32::from(x);
    let start = u32::from(start_y);
    let end = u32::from(end_y);
    output.write_all(&[
        (start >> 5) as u8,
        ((start << 3) + (end >> 10)) as u8,
        (end >> 2) as u8,
        ((end << 6) + (x >> 8)) as u8,
        x as u8,
        gray,
    ])?;
    Ok(())
}

fn write_footer(output: &mut Vec<u8>, version: u16) -> Result<()> {
    output.write_u32::<BigEndian>(MAGIC_SIZE)?;
    output.write_all(MAGIC)?;
    let checksum = if version >= 3 {
        checksum_v3(output)
    } else {
        output.iter().fold(0u32, |sum, byte| sum ^ u32::from(*byte))
    };
    output.write_u32::<BigEndian>(checksum)?;
    Ok(())
}

fn checksum_v3(data: &[u8]) -> u32 {
    let mut checksum = 0u32;
    for &byte in data {
        let index = ((checksum as u8) ^ byte) as usize;
        checksum = CRC_TABLE[index] ^ (checksum >> 8);
    }
    checksum
}

/// Decode a CXDLP version 2 or 3 container.
pub fn read(data: &[u8]) -> Result<PrintJob> {
    let mut reader = Reader::new(data);
    let magic_size = reader.u32_be()?;
    if magic_size != MAGIC_SIZE || reader.take(MAGIC_SIZE as usize)? != MAGIC {
        return Err(Error::Invalid("not a CXDLP container".into()));
    }
    let version = reader.u16_be()?;
    if !matches!(version, 2 | 3) {
        return Err(Error::UnsupportedVersion(u32::from(version)));
    }
    let machine_name = reader.c_string()?;
    let layer_count = usize::from(reader.u16_be()?);
    let resolution = (u32::from(reader.u16_be()?), u32::from(reader.u16_be()?));
    if resolution.0 == 0
        || resolution.1 == 0
        || resolution.0 > MAX_RESOLUTION_X
        || resolution.1 > MAX_RESOLUTION_Y
    {
        return Err(Error::Invalid(format!(
            "invalid CXDLP resolution {}x{}",
            resolution.0, resolution.1
        )));
    }
    reader.take(64)?;

    let checksum_offset = data
        .len()
        .checked_sub(CHECKSUM_LEN)
        .ok_or_else(|| Error::Invalid("CXDLP checksum is truncated".into()))?;
    let footer_offset = checksum_offset
        .checked_sub(FOOTER_LEN)
        .ok_or_else(|| Error::Invalid("CXDLP footer is truncated".into()))?;
    let stored_checksum = u32::from_be_bytes(
        data[checksum_offset..]
            .try_into()
            .map_err(|_| Error::Invalid("CXDLP checksum is truncated".into()))?,
    );
    let expected_checksum = if version >= 3 {
        checksum_v3(&data[..checksum_offset])
    } else {
        data[..checksum_offset]
            .iter()
            .fold(0u32, |sum, byte| sum ^ u32::from(*byte))
    };
    let checksum_matches = if version >= 3 {
        stored_checksum == expected_checksum
    } else {
        stored_checksum & 0xFF == expected_checksum
    };
    if !checksum_matches {
        return Err(Error::Invalid(format!(
            "CXDLP checksum mismatch: stored {stored_checksum:#x}, expected {expected_checksum:#x}"
        )));
    }
    let footer = data
        .get(footer_offset..checksum_offset)
        .ok_or_else(|| Error::Invalid("CXDLP footer is outside the file".into()))?;
    if footer.len() != FOOTER_LEN
        || u32::from_be_bytes(footer[..4].try_into().unwrap()) != MAGIC_SIZE
        || &footer[4..] != MAGIC
    {
        return Err(Error::Invalid("invalid CXDLP footer".into()));
    }
    reader.limit = footer_offset;

    for size in PREVIEW_SIZES {
        let preview_len = (size.0 as usize)
            .checked_mul(size.1 as usize)
            .and_then(|count| count.checked_mul(2))
            .ok_or_else(|| Error::Invalid("CXDLP preview length overflow".into()))?;
        reader.take(preview_len)?;
        reader.page_break()?;
    }
    let display_width = parse_positive_f32(&reader.utf16_string()?, "display width")?;
    let display_height = parse_positive_f32(&reader.utf16_string()?, "display height")?;
    let layer_height_mm = parse_positive_f32(&reader.utf16_string()?, "layer height")?;
    let exposure = reader.u16_be()?;
    let wait_before_cure = reader.u16_be()?;
    let bottom_exposure = reader.u16_be()?;
    let bottom_layers = u32::from(reader.u16_be()?);
    let bottom_lift_height = reader.u16_be()?;
    let bottom_lift_speed = reader.u16_be()?;
    let lift_height = reader.u16_be()?;
    let lift_speed = reader.u16_be()?;
    let retract_speed = reader.u16_be()?;
    let bottom_light_pwm = reader.u16_be()?;
    let light_pwm = reader.u16_be()?;
    if bottom_light_pwm > 255 || light_pwm > 255 {
        return Err(Error::Invalid("CXDLP light PWM exceeds 255".into()));
    }
    let area_table_len = layer_count
        .checked_mul(4)
        .ok_or_else(|| Error::Invalid("CXDLP layer area table overflow".into()))?;
    reader.take(area_table_len)?;
    reader.page_break()?;

    let (anti_alias_level, blur_level) = if version >= 3 {
        let _software = reader.c_string()?;
        let _material = reader.c_string()?;
        reader.u8()?;
        reader.u32_le()?;
        reader.u32_le()?;
        reader.u8()?;
        reader.u16_le()?;
        reader.u8()?;
        reader.u16_le()?;
        let anti_alias = reader.u8()?;
        reader.u8()?;
        reader.u8()?;
        let blur_enabled = reader.u8()?;
        let blur = reader.u8()?;
        reader.page_break()?;
        (
            if anti_alias == 0 { 1 } else { 2 },
            if blur_enabled == 0 {
                0
            } else {
                u32::from(blur)
            },
        )
    } else {
        (1, 0)
    };

    let normal = LayerParams {
        exposure_s: f32::from(exposure) / 10.0,
        lift_height_mm: f32::from(lift_height),
        lift_speed_mm_min: f32::from(lift_speed) * 60.0,
        retract_speed_mm_min: f32::from(retract_speed) * 60.0,
        light_off_delay_s: f32::from(wait_before_cure),
        light_pwm,
        ..LayerParams::default()
    };
    let bottom = LayerParams {
        exposure_s: f32::from(bottom_exposure),
        lift_height_mm: f32::from(bottom_lift_height),
        lift_speed_mm_min: f32::from(bottom_lift_speed) * 60.0,
        light_pwm: bottom_light_pwm,
        ..normal
    };
    let expected_pixels = (resolution.0 as usize)
        .checked_mul(resolution.1 as usize)
        .ok_or_else(|| Error::Invalid("CXDLP resolution overflow".into()))?;
    let mut layers = Vec::with_capacity(layer_count);
    for index in 0..layer_count {
        let _area = reader.u32_be()?;
        let line_count = reader.u32_be()? as usize;
        let byte_len = line_count
            .checked_mul(6)
            .ok_or_else(|| Error::Invalid("CXDLP layer line byte count overflow".into()))?;
        let line_data = reader.take(byte_len)?;
        let pixels = decode_columns(line_data, resolution, expected_pixels)?;
        reader.page_break()?;
        layers.push(Layer {
            image: LayerImage {
                width: resolution.0,
                height: resolution.1,
                pixels: pixels.into(),
            },
            z_mm: layer_height_mm * (index + 1) as f32,
            params: if index < bottom_layers as usize {
                bottom
            } else {
                normal
            },
        });
    }
    if reader.position != footer_offset {
        return Err(Error::Invalid(
            "CXDLP layer data does not end at the footer".into(),
        ));
    }

    Ok(PrintJob {
        machine_name,
        resolution,
        display_mm: (display_width, display_height),
        machine_z_mm: layer_height_mm * layer_count as f32,
        layer_height_mm,
        bottom_layers,
        bottom,
        normal,
        transition_layers: 0,
        anti_alias_level,
        blur_level,
        resin_density_g_ml: 1.1,
        resin_cost_per_kg: 30.0,
        support_volume_ml: 0.0,
        modified_timestamp_minutes: 0,
        layers,
    })
}

fn parse_positive_f32(value: &str, name: &str) -> Result<f32> {
    let value = value
        .parse::<f32>()
        .map_err(|_| Error::Invalid(format!("invalid CXDLP {name}")))?;
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(Error::Invalid(format!(
            "CXDLP {name} must be finite and positive"
        )))
    }
}

fn decode_columns(data: &[u8], resolution: (u32, u32), expected: usize) -> Result<Vec<u8>> {
    if data.len() % 6 != 0 {
        return Err(Error::Invalid(
            "CXDLP layer line data is not a multiple of six bytes".into(),
        ));
    }
    let width = resolution.0 as usize;
    let height = resolution.1 as usize;
    let mut pixels = vec![0; expected];
    for line in data.chunks_exact(6) {
        let start_y = ((((u32::from(line[0]) << 8) + u32::from(line[1])) >> 3) & 0x1FFF) as usize;
        let end_y =
            ((((u32::from(line[1]) << 16) + (u32::from(line[2]) << 8) + u32::from(line[3])) >> 6)
                & 0x1FFF) as usize;
        let x = (((u32::from(line[3]) << 8) + u32::from(line[4])) & 0x3FFF) as usize;
        if start_y > end_y || end_y >= height || x >= width {
            return Err(Error::Invalid(format!(
                "CXDLP layer line x={x}, y={start_y}..={end_y} is outside {}x{}",
                resolution.0, resolution.1
            )));
        }
        for y in start_y..=end_y {
            pixels[y * width + x] = line[5];
        }
    }
    Ok(pixels)
}

struct Reader<'a> {
    data: &'a [u8],
    position: usize,
    limit: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            position: 0,
            limit: data.len(),
        }
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let end = self
            .position
            .checked_add(length)
            .ok_or_else(|| Error::Invalid("CXDLP field range overflow".into()))?;
        if end > self.limit {
            return Err(Error::Invalid(format!(
                "CXDLP field at {:#x} with length {length} exceeds its container section",
                self.position
            )));
        }
        let bytes = &self.data[self.position..end];
        self.position = end;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16_be(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn u16_le(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn u32_be(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u32_le(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn c_string(&mut self) -> Result<String> {
        let length = self.u32_be()? as usize;
        if length == 0 {
            return Err(Error::Invalid("CXDLP string has zero length".into()));
        }
        let bytes = self.take(length)?;
        if bytes.last() != Some(&0) || bytes[..bytes.len() - 1].contains(&0) {
            return Err(Error::Invalid(
                "CXDLP string is not properly null terminated".into(),
            ));
        }
        std::str::from_utf8(&bytes[..bytes.len() - 1])
            .map(str::to_owned)
            .map_err(|_| Error::Invalid("CXDLP string is not valid UTF-8".into()))
    }

    fn utf16_string(&mut self) -> Result<String> {
        let length = self.u32_be()? as usize;
        if length % 2 != 0 {
            return Err(Error::Invalid(
                "CXDLP UTF-16 string has an odd byte length".into(),
            ));
        }
        let bytes = self.take(length)?;
        let units = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
        std::char::decode_utf16(units)
            .collect::<std::result::Result<String, _>>()
            .map_err(|_| Error::Invalid("CXDLP string is not valid UTF-16".into()))
    }

    fn page_break(&mut self) -> Result<()> {
        if self.take(2)? == PAGE_BREAK {
            Ok(())
        } else {
            Err(Error::Invalid("CXDLP page break is missing".into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::{Printer, PrinterDatabase};

    fn sample_job() -> PrintJob {
        let normal = LayerParams {
            exposure_s: 2.56,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 65.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.0,
            ..LayerParams::default()
        };
        let bottom = LayerParams {
            exposure_s: 30.4,
            lift_speed_mm_min: 120.0,
            ..normal
        };
        PrintJob {
            machine_name: "CL-60".into(),
            resolution: (4, 3),
            display_mm: (12.346, 8.0),
            machine_z_mm: 160.0,
            layer_height_mm: 0.05004,
            bottom_layers: 1,
            bottom,
            normal,
            transition_layers: 0,
            anti_alias_level: 4,
            blur_level: 3,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers: vec![
                Layer {
                    image: LayerImage {
                        width: 4,
                        height: 3,
                        pixels: (0..12).collect::<Vec<u8>>().into(),
                    },
                    z_mm: 0.05,
                    params: bottom,
                },
                Layer {
                    image: LayerImage {
                        width: 4,
                        height: 3,
                        pixels: vec![0x80; 12].into(),
                    },
                    z_mm: 0.1,
                    params: normal,
                },
            ],
        }
    }

    fn known_job() -> PrintJob {
        let mut job = sample_job();
        job.machine_name = "T".into();
        job.resolution = (2, 2);
        job.display_mm = (2.0, 2.0);
        job.layer_height_mm = 0.05;
        job.normal.exposure_s = 2.5;
        job.normal.lift_speed_mm_min = 60.0;
        job.bottom.exposure_s = 30.0;
        job.bottom.lift_speed_mm_min = 60.0;
        job.anti_alias_level = 1;
        job.blur_level = 0;
        job.layers.truncate(1);
        job.layers[0].image = LayerImage::new(2, 2);
        job
    }

    fn reseal(data: &mut [u8]) {
        let version = u16::from_be_bytes(data[13..15].try_into().unwrap());
        let checksum_offset = data.len() - CHECKSUM_LEN;
        let checksum = if version >= 3 {
            checksum_v3(&data[..checksum_offset])
        } else {
            data[..checksum_offset]
                .iter()
                .fold(0u32, |sum, byte| sum ^ u32::from(*byte))
        };
        data[checksum_offset..].copy_from_slice(&checksum.to_be_bytes());
    }

    fn first_layer_offset(data: &[u8]) -> usize {
        let mut reader = Reader::new(data);
        reader.take(15).unwrap();
        reader.c_string().unwrap();
        let layer_count = usize::from(reader.u16_be().unwrap());
        reader.take(68).unwrap();
        for size in PREVIEW_SIZES {
            reader.take((size.0 * size.1 * 2) as usize).unwrap();
            reader.page_break().unwrap();
        }
        for _ in 0..3 {
            reader.utf16_string().unwrap();
        }
        reader.take(22).unwrap();
        reader.take(layer_count * 4).unwrap();
        reader.page_break().unwrap();
        reader.c_string().unwrap();
        reader.c_string().unwrap();
        reader.take(20).unwrap();
        reader.page_break().unwrap();
        reader.position
    }

    #[test]
    fn grayscale_settings_and_layers_round_trip() {
        let job = sample_job();
        let bytes = write(&job).unwrap();
        let decoded = read(&bytes).unwrap();
        assert_eq!(decoded.machine_name, "CL-60");
        assert_eq!(decoded.resolution, (4, 3));
        assert_eq!(decoded.display_mm, (12.35, 8.0));
        assert_eq!(decoded.layer_height_mm, 0.05);
        assert_eq!(decoded.machine_z_mm, 0.1);
        assert_eq!(decoded.bottom_layers, 1);
        assert_eq!(decoded.normal.exposure_s, 2.6);
        assert_eq!(decoded.bottom.exposure_s, 30.0);
        assert_eq!(decoded.normal.light_off_delay_s, 1.0);
        assert_eq!(decoded.normal.lift_speed_mm_min, 60.0);
        assert_eq!(decoded.normal.retract_speed_mm_min, 180.0);
        assert_eq!(decoded.bottom.lift_speed_mm_min, 120.0);
        assert_eq!(decoded.anti_alias_level, 2);
        assert_eq!(decoded.blur_level, 3);
        assert_eq!(decoded.layers.len(), 2);
        for (actual, expected) in decoded.layers.iter().zip(&job.layers) {
            assert_eq!(actual.image.pixels, expected.image.pixels);
        }
        assert_eq!(decoded.layers[0].params, decoded.bottom);
        assert_eq!(decoded.layers[1].params, decoded.normal);
        assert_eq!(decoded.layers[0].z_mm, 0.05);
        assert_eq!(decoded.layers[1].z_mm, 0.1);
    }

    #[test]
    fn version_two_round_trip_uses_xor_checksum() {
        let job = sample_job();
        let bytes = write_version(&job, 2).unwrap();
        let checksum_offset = bytes.len() - 4;
        let expected = bytes[..checksum_offset]
            .iter()
            .fold(0u32, |sum, byte| sum ^ u32::from(*byte));
        assert_eq!(bytes[checksum_offset..], expected.to_be_bytes());
        let decoded = read(&bytes).unwrap();
        assert_eq!(decoded.anti_alias_level, 1);
        assert_eq!(decoded.blur_level, 0);
        assert_eq!(decoded.layers[0].image.pixels, job.layers[0].image.pixels);
        assert_eq!(decoded.layers[1].image.pixels, job.layers[1].image.pixels);
    }

    #[test]
    fn known_container_bytes_match_the_format_layout() {
        let bytes = write(&known_job()).unwrap();
        assert_eq!(bytes.len(), 363_549);
        assert_eq!(
            &bytes[..27],
            &[
                0x00, 0x00, 0x00, 0x09, b'C', b'X', b'S', b'W', b'3', b'D', b'V', b'2', 0x00, 0x00,
                0x03, 0x00, 0x00, 0x00, 0x02, b'T', 0x00, 0x00, 0x01, 0x00, 0x02, 0x00, 0x02,
            ]
        );
        assert_eq!(&bytes[27..91], &[0; 64]);
        let settings_offset = 363_409;
        assert_eq!(
            &bytes[settings_offset..363_455],
            &[
                0x00, 0x00, 0x00, 0x02, 0x00, 0x32, 0x00, 0x00, 0x00, 0x02, 0x00, 0x32, 0x00, 0x00,
                0x00, 0x08, 0x00, 0x30, 0x00, 0x2e, 0x00, 0x30, 0x00, 0x35, 0x00, 0x19, 0x00, 0x01,
                0x00, 0x1e, 0x00, 0x01, 0x00, 0x06, 0x00, 0x01, 0x00, 0x06, 0x00, 0x01, 0x00, 0x03,
                0x00, 0xff, 0x00, 0xff,
            ]
        );
        assert_eq!(first_layer_offset(&bytes), 363_510);
        assert_eq!(
            &bytes[363_510..363_532],
            &[
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x40, 0x01, 0x00, 0x0d, 0x0a,
            ]
        );
        assert_eq!(
            &bytes[363_532..],
            &[
                0x00, 0x00, 0x00, 0x09, b'C', b'X', b'S', b'W', b'3', b'D', b'V', b'2', 0x00, 0xa8,
                0x26, 0x64, 0xc8,
            ]
        );
        assert_eq!(checksum_v3(b"123456789"), 0x2dfd_2d88);
        assert_eq!(read(&bytes).unwrap().layers[0].image.pixels, vec![0; 4]);
    }

    #[test]
    fn known_column_bytes_cover_long_grayscale_runs() {
        let width = 2;
        let height = 300;
        let mut pixels = vec![0; width * height];
        for y in 0..height {
            pixels[y * width + 1] = 200;
        }
        let mut encoded = Vec::new();
        encode_columns(&mut encoded, &pixels, (2, 300)).unwrap();
        assert_eq!(
            encoded,
            vec![
                0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x4a, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x4a, 0xc0,
                0x01, 0xc8,
            ]
        );
        assert_eq!(
            decode_columns(&encoded[4..], (2, 300), 600).unwrap(),
            pixels
        );

        let mut output = Vec::new();
        write_line(&mut output, 16_383, 0, 8_191, 0xab).unwrap();
        assert_eq!(output, vec![0x00, 0x07, 0xff, 0xff, 0xff, 0xab]);
    }

    #[test]
    fn mixed_grayscale_and_repeated_column_runs_round_trip() {
        let (width, height) = (3, 300);
        let mut pixels = vec![0; width * height];
        for y in 0..height {
            pixels[y * width] = (y % 256) as u8;
            pixels[y * width + 1] = if y < 128 {
                1
            } else if y < 256 {
                128
            } else {
                255
            };
            pixels[y * width + 2] = 77;
        }
        let mut encoded = Vec::new();
        encode_columns(&mut encoded, &pixels, (width as u32, height as u32)).unwrap();
        let line_count = u32::from_be_bytes(encoded[..4].try_into().unwrap());
        assert_eq!(line_count, 304);
        assert_eq!(
            decode_columns(&encoded[4..], (width as u32, height as u32), pixels.len()).unwrap(),
            pixels
        );
    }

    #[test]
    fn previews_are_raw_big_endian_rgb565_with_page_breaks() {
        let mut job = known_job();
        job.layers[0].image.pixels[0] = 255;
        let bytes = write(&job).unwrap();
        let mut offset = 91;
        for size in PREVIEW_SIZES {
            let len = (size.0 * size.1 * 2) as usize;
            let preview = &bytes[offset..offset + len];
            assert!(preview.chunks_exact(2).any(|pixel| pixel != [0, 0]));
            offset += len;
            assert_eq!(&bytes[offset..offset + 2], &PAGE_BREAK);
            offset += 2;
        }
        assert_eq!(offset, 363_409);
    }

    #[test]
    fn all_five_built_in_profiles_round_trip_at_full_resolution() {
        let database = PrinterDatabase::built_in().unwrap();
        let profiles: Vec<&Printer> = database
            .printers()
            .iter()
            .filter(|printer| printer.file_format == "cxdlp")
            .collect();
        assert_eq!(
            profiles
                .iter()
                .map(|printer| printer.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "creality-halot-lite",
                "creality-halot-one-plus",
                "creality-halot-one-pro",
                "creality-halot-one",
                "creality-halot-ray",
            ]
        );
        for printer in profiles {
            let (width, height) = (printer.resolution_x, printer.resolution_y);
            let mut pixels = vec![0; (width * height) as usize];
            pixels[0] = 1;
            pixels[width as usize - 1] = 2;
            pixels[((height - 1) * width) as usize] = 3;
            pixels[(width * height - 1) as usize] = 255;
            pixels[(height / 2 * width + width / 2) as usize] = 127;
            let params = LayerParams {
                exposure_s: 2.5,
                lift_height_mm: 6.0,
                lift_speed_mm_min: 60.0,
                retract_speed_mm_min: 120.0,
                light_off_delay_s: 1.0,
                ..LayerParams::default()
            };
            let job = PrintJob {
                machine_name: printer.model.clone(),
                resolution: (width, height),
                display_mm: (printer.display_mm_x, printer.display_mm_y),
                machine_z_mm: printer.build_height_mm,
                layer_height_mm: 0.05,
                bottom_layers: 1,
                bottom: params,
                normal: params,
                transition_layers: 0,
                anti_alias_level: 1,
                blur_level: 0,
                resin_density_g_ml: 1.1,
                resin_cost_per_kg: 30.0,
                support_volume_ml: 0.0,
                modified_timestamp_minutes: 0,
                layers: vec![Layer {
                    image: LayerImage {
                        width,
                        height,
                        pixels: pixels.clone().into(),
                    },
                    z_mm: 0.05,
                    params,
                }],
            };
            let bytes = write(&job).unwrap_or_else(|error| panic!("{}: {error}", printer.id));
            let decoded = read(&bytes).unwrap_or_else(|error| panic!("{}: {error}", printer.id));
            assert_eq!(decoded.machine_name, printer.model);
            assert_eq!(decoded.resolution, (width, height));
            assert_eq!(decoded.layers.len(), 1);
            assert_eq!(decoded.layers[0].image.pixels, pixels, "{}", printer.id);
        }
    }

    #[test]
    fn rejects_bad_magic_version_footer_checksum_and_truncation() {
        let bytes = write(&known_job()).unwrap();
        let mut bad = bytes.clone();
        bad[4] = b'X';
        assert!(read(&bad).unwrap_err().to_string().contains("not a CXDLP"));
        let mut bad = bytes.clone();
        bad[13..15].copy_from_slice(&4u16.to_be_bytes());
        assert!(matches!(read(&bad), Err(Error::UnsupportedVersion(4))));
        let mut bad = bytes.clone();
        bad[100] ^= 1;
        assert!(read(&bad)
            .unwrap_err()
            .to_string()
            .contains("checksum mismatch"));
        let mut bad = bytes.clone();
        let footer = bad.len() - CHECKSUM_LEN - FOOTER_LEN;
        bad[footer + 4] = b'X';
        reseal(&mut bad);
        assert!(read(&bad).unwrap_err().to_string().contains("footer"));

        let settings_offset = 363_409;
        let layer_offset = 363_510;
        for length in [
            0,
            3,
            13,
            16,
            20,
            26,
            27,
            90,
            91,
            100,
            settings_offset - 1,
            settings_offset,
            layer_offset,
            bytes.len() - 18,
            bytes.len() - 5,
            bytes.len() - 1,
        ] {
            assert!(read(&bytes[..length]).is_err(), "truncation at {length}");
        }
    }

    #[test]
    fn rejects_malformed_strings_layer_lengths_coordinates_and_page_breaks() {
        let bytes = write(&known_job()).unwrap();
        let mut bad = bytes.clone();
        bad[363_409..363_413].copy_from_slice(&3u32.to_be_bytes());
        reseal(&mut bad);
        assert!(read(&bad)
            .unwrap_err()
            .to_string()
            .contains("odd byte length"));

        let layer = first_layer_offset(&bytes);
        let mut bad = bytes.clone();
        bad[layer + 4..layer + 8].copy_from_slice(&u32::MAX.to_be_bytes());
        reseal(&mut bad);
        assert!(read(&bad).is_err());

        for line in [
            [0x00, 0x08, 0x00, 0x00, 0x00, 0x00],
            [0x00, 0x00, 0x00, 0x40, 0x02, 0x00],
            [0x00, 0x00, 0x00, 0x80, 0x00, 0x00],
        ] {
            let mut bad = bytes.clone();
            bad[layer + 8..layer + 14].copy_from_slice(&line);
            reseal(&mut bad);
            assert!(read(&bad).unwrap_err().to_string().contains("outside"));
        }

        let mut bad = bytes.clone();
        bad[363_530..363_532].copy_from_slice(&[0, 0]);
        reseal(&mut bad);
        assert!(read(&bad).unwrap_err().to_string().contains("page break"));

        let footer = bytes.len() - CHECKSUM_LEN - FOOTER_LEN;
        let mut bad = Vec::from(&bytes[..footer]);
        bad.push(0);
        bad.extend_from_slice(&bytes[footer..]);
        reseal(&mut bad);
        assert!(read(&bad).unwrap_err().to_string().contains("does not end"));
    }

    #[test]
    fn writer_rejects_invalid_dimensions_pixels_and_setting_overflow() {
        let mut job = known_job();
        job.layers.clear();
        assert!(write(&job).is_err());

        for resolution in [(0, 2), (2, 0), (16_385, 2), (2, 8_193)] {
            let mut job = known_job();
            job.resolution = resolution;
            assert!(write(&job).is_err(), "resolution {resolution:?}");
        }
        let mut job = known_job();
        job.layers[0].image.width = 1;
        assert!(write(&job).is_err());
        let mut job = known_job();
        job.layers[0].image.pixels.pop();
        assert!(write(&job).is_err());
        let mut job = known_job();
        job.bottom_layers = u32::from(u16::MAX) + 1;
        assert!(write(&job).is_err());
        let mut job = known_job();
        job.normal.exposure_s = f32::INFINITY;
        assert!(write(&job).is_err());
        let mut job = known_job();
        job.normal.lift_height_mm = -1.0;
        assert!(write(&job).is_err());
        let mut job = known_job();
        job.display_mm.0 = f32::NAN;
        assert!(write(&job).is_err());
        let mut job = known_job();
        job.normal.light_pwm = 256;
        assert!(write(&job).is_err());
        let mut job = known_job();
        job.blur_level = 256;
        assert!(write(&job).is_err());
    }
}
