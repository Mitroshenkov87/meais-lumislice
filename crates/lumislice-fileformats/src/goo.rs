//! Elegoo GOO V3/V5 container and VUF codec.
//!
//! The public UVtools format behavior defines the big-endian headers, fixed
//! RGB565 previews, per-layer records, V5 little-endian index tables, resin
//! block, and trailing hexadecimal MD5 digest.

use crate::ctb::{estimated_print_time, project_preview, resin_estimates};
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};

pub const MAGIC: [u8; 8] = [0x07, 0x00, 0x00, 0x00, b'D', b'L', b'P', 0x00];
pub const VERSION_V3: &str = "V3.0";
pub const VERSION_V5: &str = "V5.1";
pub const V3_HEADER_LEN: usize = 195_477;
pub const V5_HEADER_LEN: usize = 195_496;
pub const V3_LAYER_DEF_LEN: usize = 70;
pub const V5_LAYER_DEF_LEN: usize = 66;
pub const SMALL_PREVIEW_SIZE: (u32, u32) = (116, 116);
pub const LARGE_PREVIEW_SIZE: (u32, u32) = (290, 290);
pub const DEFAULT_V5_PARTITIONS: u8 = 2;
pub const DEFAULT_V5_PIXEL_BITS: u8 = 3;

const DELIMITER: [u8; 2] = [0x0D, 0x0A];
const LAYER_MAGIC: u8 = 0x55;
const RESIN_MAGIC: u8 = 0x66;
const LDT_MAGIC: u8 = 0xA1;
const IEDT_MAGIC: u8 = 0xA2;
const RDT_MAGIC: u8 = 0xA3;
const RESIN_DEF_LEN: usize = 270;
const MD5_TEXT_LEN: usize = 32;
const MAX_V5_PARTITIONS: u8 = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GooVersion {
    V3,
    V5_1,
}

impl GooVersion {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::V3 => VERSION_V3,
            Self::V5_1 => VERSION_V5,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GooProfile {
    Jupiter2,
    Mars4Dlp,
    Mars4Max,
    Mars4,
    Mars5,
    Saturn4,
}

impl GooProfile {
    pub const ALL: [Self; 6] = [
        Self::Jupiter2,
        Self::Mars4Dlp,
        Self::Mars4Max,
        Self::Mars4,
        Self::Mars5,
        Self::Saturn4,
    ];

    pub const fn machine_name(self) -> &'static str {
        match self {
            Self::Jupiter2 => "Elegoo Jupiter 2",
            Self::Mars4Dlp => "Elegoo Mars 4 DLP",
            Self::Mars4Max => "Elegoo Mars 4 Max",
            Self::Mars4 => "Elegoo Mars 4",
            Self::Mars5 => "Elegoo Mars 5",
            Self::Saturn4 => "Elegoo Saturn 4",
        }
    }

    pub const fn version(self) -> GooVersion {
        match self {
            Self::Jupiter2 => GooVersion::V5_1,
            _ => GooVersion::V3,
        }
    }

    pub const fn resolution(self) -> (u32, u32) {
        match self {
            Self::Jupiter2 => (15_120, 6_230),
            Self::Mars4Dlp => (2_560, 1_440),
            Self::Mars4Max => (5_760, 3_600),
            Self::Mars4 => (8_520, 4_320),
            Self::Mars5 => (4_098, 2_560),
            Self::Saturn4 => (11_520, 5_120),
        }
    }
}

fn normalized_machine_name(name: &str) -> String {
    name.trim()
        .to_ascii_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn profile_for_machine(machine_name: &str) -> Result<GooProfile> {
    let normalized = normalized_machine_name(machine_name);
    let model = normalized.strip_prefix("elegoo ").unwrap_or(&normalized);
    GooProfile::ALL
        .into_iter()
        .find(|profile| {
            normalized_machine_name(profile.machine_name())
                .strip_prefix("elegoo ")
                .unwrap()
                == model
        })
        .ok_or_else(|| {
            Error::Invalid(format!(
                "no authoritative GOO profile for machine {machine_name:?}"
            ))
        })
}

pub fn version_for_machine(machine_name: &str) -> Result<GooVersion> {
    Ok(profile_for_machine(machine_name)?.version())
}

pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    write_with_profile(job, profile_for_machine(&job.machine_name)?)
}

pub fn write_with_profile(job: &PrintJob, profile: GooProfile) -> Result<Vec<u8>> {
    write_with_profile_and_machine(job, profile, &job.machine_name)
}

pub fn write_with_profile_and_machine(
    job: &PrintJob,
    profile: GooProfile,
    machine_name: &str,
) -> Result<Vec<u8>> {
    match profile.version() {
        GooVersion::V3 => {
            write_v3_for_machine(job, true, profile != GooProfile::Mars4Dlp, machine_name)
        }
        GooVersion::V5_1 => write_v5(job, machine_name),
    }
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    match data.get(..4) {
        Some(b"V3.0") => read_v3(data),
        Some(b"V5.0" | b"V5.1" | b"V5.2") => read_v5(data),
        Some(version) if version.starts_with(b"V5") => Err(Error::UnsupportedVersion(5)),
        _ => Err(invalid("not a supported GOO container")),
    }
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

fn as_u32(value: usize, name: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| invalid(format!("{name} exceeds u32::MAX")))
}

fn checked_range(
    offset: usize,
    len: usize,
    total: usize,
    name: &str,
) -> Result<std::ops::Range<usize>> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| invalid(format!("{name} range overflows usize")))?;
    if end > total {
        return Err(invalid(format!(
            "{name} range {offset}..{end} is outside the file"
        )));
    }
    Ok(offset..end)
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn put_f32(out: &mut Vec<u8>, value: f32) {
    put_u32(out, value.to_bits());
}

fn put_fixed_string(out: &mut Vec<u8>, value: &str, len: usize, name: &str) -> Result<()> {
    if value.len() >= len || value.as_bytes().contains(&0) {
        return Err(invalid(format!(
            "{name} must be a NUL-free string shorter than {len} bytes"
        )));
    }
    out.extend_from_slice(value.as_bytes());
    out.resize(out.len() + len - value.len(), 0);
    Ok(())
}

fn valid_layer_params(params: LayerParams) -> bool {
    [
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
    ]
    .into_iter()
    .all(f32::is_finite)
        && params.light_pwm <= 255
}

fn validate_job(job: &PrintJob, v5: bool) -> Result<()> {
    if job.layers.is_empty() {
        return Err(invalid("GOO output requires at least one layer"));
    }
    let (width, height) = job.resolution;
    if width == 0 || height == 0 || width > u16::MAX.into() || height > u16::MAX.into() {
        return Err(invalid(format!(
            "GOO resolution {width}x{height} is outside 1..=65535"
        )));
    }
    width
        .checked_mul(height)
        .and_then(|count| usize::try_from(count).ok())
        .ok_or_else(|| invalid("GOO resolution overflows pixel count"))?;
    as_u32(job.layers.len(), "layer count")?;
    if job.anti_alias_level == 0 || job.anti_alias_level > if v5 { 255 } else { u16::MAX.into() } {
        return Err(invalid(
            "GOO anti-alias level is outside the container range",
        ));
    }
    if job.blur_level > u16::MAX.into() || job.transition_layers > u16::MAX.into() {
        return Err(invalid("GOO blur or transition count exceeds u16::MAX"));
    }
    if !job.display_mm.0.is_finite()
        || !job.display_mm.1.is_finite()
        || !job.machine_z_mm.is_finite()
        || !job.layer_height_mm.is_finite()
        || job.layer_height_mm <= 0.0
        || !job.resin_density_g_ml.is_finite()
        || job.resin_density_g_ml <= 0.0
        || !job.resin_cost_per_kg.is_finite()
        || job.resin_cost_per_kg < 0.0
    {
        return Err(invalid("invalid GOO geometry or resin metadata"));
    }
    if v5 && width % u32::from(DEFAULT_V5_PARTITIONS) != 0 {
        return Err(invalid("GOO V5 width must be divisible by two partitions"));
    }
    if !valid_layer_params(job.bottom) || !valid_layer_params(job.normal) {
        return Err(invalid("invalid GOO global layer parameters"));
    }
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if layer.image.width != width || layer.image.height != height {
            return Err(invalid(format!(
                "layer {index} dimensions do not match GOO resolution"
            )));
        }
        if !layer.z_mm.is_finite() || !valid_layer_params(layer.params) {
            return Err(invalid(format!("layer {index} has invalid parameters")));
        }
    }
    Ok(())
}

fn preview_words(job: &PrintJob, little_endian: bool) -> (Vec<u8>, Vec<u8>) {
    let small = project_preview(&job.layers, job.resolution, SMALL_PREVIEW_SIZE);
    let large = project_preview(&job.layers, job.resolution, LARGE_PREVIEW_SIZE);
    let convert = |pixels: Vec<u16>| {
        let mut bytes = Vec::with_capacity(pixels.len() * 2);
        for pixel in pixels {
            let encoded = if little_endian {
                pixel.to_le_bytes()
            } else {
                pixel.to_be_bytes()
            };
            bytes.extend_from_slice(&encoded);
        }
        bytes
    };
    (convert(small), convert(large))
}

#[allow(clippy::too_many_arguments)]
fn write_header(
    job: &PrintJob,
    machine_name: &str,
    version: GooVersion,
    small_preview: &[u8],
    large_preview: &[u8],
    layer_content_offset: u32,
    tables: Option<(u32, u32, u32)>,
    mirror_x: bool,
) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(match version {
        GooVersion::V3 => V3_HEADER_LEN,
        GooVersion::V5_1 => V5_HEADER_LEN,
    });
    out.extend_from_slice(version.as_str().as_bytes());
    out.extend_from_slice(&MAGIC);
    put_fixed_string(&mut out, "Lumislice", 32, "software name")?;
    put_fixed_string(&mut out, env!("CARGO_PKG_VERSION"), 24, "software version")?;
    put_fixed_string(&mut out, "1970-01-01 00:00:00", 24, "creation time")?;
    put_fixed_string(&mut out, machine_name, 32, "machine name")?;
    put_fixed_string(&mut out, "DLP", 32, "machine type")?;
    put_fixed_string(&mut out, "Lumislice", 32, "profile name")?;
    put_u16(&mut out, job.anti_alias_level as u16);
    put_u16(&mut out, 1);
    put_u16(&mut out, job.blur_level as u16);
    out.extend_from_slice(small_preview);
    out.extend_from_slice(&DELIMITER);
    out.extend_from_slice(large_preview);
    out.extend_from_slice(&DELIMITER);
    put_u32(&mut out, as_u32(job.layers.len(), "layer count")?);
    put_u16(&mut out, job.resolution.0 as u16);
    put_u16(&mut out, job.resolution.1 as u16);
    out.push(u8::from(mirror_x));
    out.push(0);
    put_f32(&mut out, job.display_mm.0);
    put_f32(&mut out, job.display_mm.1);
    put_f32(&mut out, job.machine_z_mm);
    put_f32(&mut out, job.layer_height_mm);
    put_f32(&mut out, job.normal.exposure_s);
    out.push(u8::from(job.normal.light_off_delay_s <= 0.0));
    put_f32(&mut out, job.normal.light_off_delay_s);
    put_f32(&mut out, job.bottom.rest_before_lift_s);
    put_f32(&mut out, job.bottom.rest_after_lift_s);
    put_f32(&mut out, 0.0);
    put_f32(&mut out, job.normal.rest_before_lift_s);
    put_f32(&mut out, job.normal.rest_after_lift_s);
    put_f32(&mut out, 0.0);
    put_f32(&mut out, job.bottom.exposure_s);
    put_u32(&mut out, job.bottom_layers);
    put_f32(&mut out, job.bottom.lift_height_mm);
    put_f32(&mut out, job.bottom.lift_speed_mm_min);
    put_f32(&mut out, job.normal.lift_height_mm);
    put_f32(&mut out, job.normal.lift_speed_mm_min);
    put_f32(&mut out, job.bottom.lift_height_mm);
    put_f32(&mut out, job.bottom.retract_speed_mm_min);
    put_f32(&mut out, job.normal.lift_height_mm);
    put_f32(&mut out, job.normal.retract_speed_mm_min);
    put_f32(&mut out, job.bottom.lift_height_2_mm);
    put_f32(&mut out, job.bottom.lift_speed_2_mm_min);
    put_f32(&mut out, job.normal.lift_height_2_mm);
    put_f32(&mut out, job.normal.lift_speed_2_mm_min);
    put_f32(&mut out, job.bottom.retract_height_2_mm);
    put_f32(&mut out, job.bottom.retract_speed_2_mm_min);
    put_f32(&mut out, job.normal.retract_height_2_mm);
    put_f32(&mut out, job.normal.retract_speed_2_mm_min);
    put_u16(&mut out, job.bottom.light_pwm);
    put_u16(&mut out, job.normal.light_pwm);
    out.push(1);
    put_u32(&mut out, estimated_print_time(job));
    let (volume, weight, cost) = resin_estimates(job);
    put_f32(&mut out, volume);
    put_f32(&mut out, weight);
    put_f32(&mut out, cost);
    put_fixed_string(&mut out, "$", 8, "currency")?;
    put_u32(&mut out, layer_content_offset);
    out.push(1);
    put_u16(&mut out, job.transition_layers as u16);
    if let Some((ldt, iedt, rdt)) = tables {
        out.push(DEFAULT_V5_PARTITIONS);
        put_u32(&mut out, ldt);
        put_u32(&mut out, iedt);
        put_u32(&mut out, rdt);
        out.push(1);
        out.push(DEFAULT_V5_PIXEL_BITS);
        put_u32(&mut out, 0);
    }
    let expected = match version {
        GooVersion::V3 => V3_HEADER_LEN,
        GooVersion::V5_1 => V5_HEADER_LEN,
    };
    if out.len() != expected {
        return Err(invalid(format!(
            "internal GOO header size {} does not match {expected}",
            out.len()
        )));
    }
    Ok(out)
}

fn write_layer_def(out: &mut Vec<u8>, job: &PrintJob, layer: &Layer, v3_data_len: Option<u32>) {
    put_u16(out, 0);
    put_f32(out, job.machine_z_mm);
    put_f32(out, layer.z_mm);
    put_f32(out, layer.params.exposure_s);
    put_f32(out, layer.params.light_off_delay_s);
    put_f32(out, layer.params.rest_before_lift_s);
    put_f32(out, layer.params.rest_after_lift_s);
    put_f32(out, 0.0);
    put_f32(out, layer.params.lift_height_mm);
    put_f32(out, layer.params.lift_speed_mm_min);
    put_f32(out, layer.params.lift_height_2_mm);
    put_f32(out, layer.params.lift_speed_2_mm_min);
    put_f32(out, layer.params.lift_height_mm);
    put_f32(out, layer.params.retract_speed_mm_min);
    put_f32(out, layer.params.retract_height_2_mm);
    put_f32(out, layer.params.retract_speed_2_mm_min);
    put_u16(out, layer.params.light_pwm);
    out.extend_from_slice(&DELIMITER);
    if let Some(data_len) = v3_data_len {
        put_u32(out, data_len);
    }
}

pub(crate) fn write_v3_for_machine(
    job: &PrintJob,
    color_difference: bool,
    mirror_x: bool,
    machine_name: &str,
) -> Result<Vec<u8>> {
    validate_job(job, false)?;
    let (small, large) = preview_words(job, false);
    let machine_name = if machine_name.len() >= 32 {
        machine_name
            .strip_prefix("Phrozen ")
            .or_else(|| machine_name.strip_prefix("Elegoo "))
            .unwrap_or(machine_name)
    } else {
        machine_name
    };
    let mut out = write_header(
        job,
        machine_name,
        GooVersion::V3,
        &small,
        &large,
        V3_HEADER_LEN as u32,
        None,
        mirror_x,
    )?;
    for layer in &job.layers {
        let encoded = encode_v3_framed(&layer.image.pixels.to_vec(), color_difference)?;
        let data_len = as_u32(encoded.len(), "layer RLE size")?;
        write_layer_def(&mut out, job, layer, Some(data_len));
        out.extend_from_slice(&encoded);
        out.extend_from_slice(&DELIMITER);
    }
    out.extend_from_slice(&[0, 0, 0]);
    out.extend_from_slice(&MAGIC);
    Ok(out)
}

fn resin_definition(job: &PrintJob) -> Vec<u8> {
    let mut out = Vec::with_capacity(RESIN_DEF_LEN);
    out.push(RESIN_MAGIC);
    out.resize(1 + 128 + 128, 0);
    out.extend_from_slice(&[0x80, 0x80, 0x80]);
    put_f32(&mut out, job.resin_density_g_ml);
    put_f32(&mut out, 0.5);
    out.extend_from_slice(&DELIMITER);
    out
}

fn write_v5(job: &PrintJob, machine_name: &str) -> Result<Vec<u8>> {
    validate_job(job, true)?;
    let layer_count = job.layers.len();
    let image_count = layer_count
        .checked_mul(usize::from(DEFAULT_V5_PARTITIONS))
        .ok_or_else(|| invalid("GOO V5 image table length overflow"))?;
    let ldt_offset = V5_HEADER_LEN;
    let ldt_size = layer_count
        .checked_mul(8)
        .and_then(|size| size.checked_add(1))
        .ok_or_else(|| invalid("GOO V5 LDT size overflow"))?;
    let iedt_offset = ldt_offset
        .checked_add(ldt_size)
        .ok_or_else(|| invalid("GOO V5 LDT offset overflow"))?;
    let iedt_size = image_count
        .checked_mul(8)
        .and_then(|size| size.checked_add(1))
        .ok_or_else(|| invalid("GOO V5 IEDT size overflow"))?;
    let rdt_offset = iedt_offset
        .checked_add(iedt_size)
        .ok_or_else(|| invalid("GOO V5 IEDT offset overflow"))?;
    let content_offset = rdt_offset
        .checked_add(1 + 4 + 8)
        .ok_or_else(|| invalid("GOO V5 RDT offset overflow"))?;
    let (small, large) = preview_words(job, true);
    let mut out = write_header(
        job,
        machine_name,
        GooVersion::V5_1,
        &small,
        &large,
        (V5_HEADER_LEN - 19) as u32,
        Some((
            as_u32(ldt_offset, "LDT offset")?,
            as_u32(iedt_offset, "IEDT offset")?,
            as_u32(rdt_offset, "RDT offset")?,
        )),
        true,
    )?;
    out.resize(content_offset, 0);

    let mut layer_entries = Vec::with_capacity(layer_count);
    for layer in &job.layers {
        let offset = as_u32(out.len(), "V5 layer definition offset")?;
        write_layer_def(&mut out, job, layer, None);
        layer_entries.push((offset, V5_LAYER_DEF_LEN as u32));
    }

    let partition_width = (job.resolution.0 / u32::from(DEFAULT_V5_PARTITIONS)) as usize;
    let height = job.resolution.1 as usize;
    let partition_len = partition_width
        .checked_mul(height)
        .ok_or_else(|| invalid("GOO V5 partition size overflow"))?;
    let mut image_entries = Vec::with_capacity(image_count);
    for layer in &job.layers {
        let pixels = layer.image.pixels.to_vec();
        for partition in 0..usize::from(DEFAULT_V5_PARTITIONS) {
            let mut partition_pixels = Vec::with_capacity(partition_len);
            for row in pixels.chunks_exact(job.resolution.0 as usize) {
                let start = partition * partition_width;
                partition_pixels.extend_from_slice(&row[start..start + partition_width]);
            }
            let encoded = encode_vuf_framed(&partition_pixels, DEFAULT_V5_PIXEL_BITS)?;
            let offset = as_u32(out.len(), "V5 image offset")?;
            let size = as_u32(encoded.len() + DELIMITER.len(), "V5 image size")?;
            out.extend_from_slice(&encoded);
            out.extend_from_slice(&DELIMITER);
            image_entries.push((offset, size));
        }
    }

    let resin = resin_definition(job);
    let resin_offset = as_u32(out.len(), "resin definition offset")?;
    let resin_size = as_u32(resin.len(), "resin definition size")?;
    out.extend_from_slice(&resin);

    out[ldt_offset] = LDT_MAGIC;
    let mut cursor = ldt_offset + 1;
    for (offset, size) in layer_entries {
        out[cursor..cursor + 4].copy_from_slice(&offset.to_le_bytes());
        out[cursor + 4..cursor + 8].copy_from_slice(&size.to_le_bytes());
        cursor += 8;
    }
    out[iedt_offset] = IEDT_MAGIC;
    cursor = iedt_offset + 1;
    for (offset, size) in image_entries {
        out[cursor..cursor + 4].copy_from_slice(&offset.to_le_bytes());
        out[cursor + 4..cursor + 8].copy_from_slice(&size.to_le_bytes());
        cursor += 8;
    }
    out[rdt_offset] = RDT_MAGIC;
    out[rdt_offset + 1..rdt_offset + 5].copy_from_slice(&1u32.to_le_bytes());
    out[rdt_offset + 5..rdt_offset + 9].copy_from_slice(&resin_offset.to_le_bytes());
    out[rdt_offset + 9..rdt_offset + 13].copy_from_slice(&resin_size.to_le_bytes());

    let digest = md5(&out);
    let hexadecimal = hexadecimal(&digest);
    out.extend_from_slice(hexadecimal.as_bytes());
    Ok(out)
}

fn checksum_frame(payload: Vec<u8>) -> Vec<u8> {
    let sum = payload
        .iter()
        .skip(1)
        .fold(0u8, |sum, &byte| sum.wrapping_add(byte));
    let mut framed = payload;
    framed.push(!sum);
    framed
}

pub(crate) fn encode_v3_framed(pixels: &[u8], color_difference: bool) -> Result<Vec<u8>> {
    if pixels.is_empty() {
        return Ok(vec![LAYER_MAGIC, !0]);
    }
    let mut out = Vec::with_capacity(pixels.len() / 8 + 4);
    out.push(LAYER_MAGIC);
    let mut index = 0;
    let mut previous = 0u8;
    while index < pixels.len() {
        let color = pixels[index];
        let mut run = 1usize;
        while index + run < pixels.len() && pixels[index + run] == color {
            run += 1;
        }
        let difference = i16::from(color) - i16::from(previous);
        if color_difference
            && color > 0
            && color < 255
            && run <= 255
            && (1..=15).contains(&difference.abs())
        {
            let mut tag = 0x80 | difference.unsigned_abs() as u8;
            if difference < 0 {
                tag |= 0x20;
            }
            if run > 1 {
                tag |= 0x10;
            }
            out.push(tag);
            if run > 1 {
                out.push(run as u8);
            }
        } else {
            let mut tag = match color {
                0 => 0x00,
                255 => 0xC0,
                _ => 0x40,
            } | (run & 0x0F) as u8;
            let extra = if run <= 0x0F {
                0
            } else if run <= 0x0FFF {
                1
            } else if run <= 0x0F_FFFF {
                2
            } else if run <= 0x0FFF_FFFF {
                3
            } else {
                return Err(invalid("V3 run exceeds the 28-bit container limit"));
            };
            tag |= extra << 4;
            out.push(tag);
            if color > 0 && color < 255 {
                out.push(color);
            }
            if extra >= 3 {
                out.push((run >> 20) as u8);
            }
            if extra >= 2 {
                out.push((run >> 12) as u8);
            }
            if extra >= 1 {
                out.push((run >> 4) as u8);
            }
        }
        previous = color;
        index += run;
    }
    Ok(checksum_frame(out))
}

pub(crate) fn decode_v3_framed(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    if data.len() < 3 || data[0] != LAYER_MAGIC {
        return Err(invalid("invalid V3 layer frame"));
    }
    let payload = &data[1..data.len() - 1];
    let sum = payload
        .iter()
        .fold(0u8, |sum, &byte| sum.wrapping_add(byte));
    if data[data.len() - 1] != !sum {
        return Err(invalid("V3 layer checksum mismatch"));
    }
    let mut out = Vec::with_capacity(expected);
    let mut previous = 0u8;
    let mut index = 0usize;
    while index < payload.len() {
        let tag = payload[index];
        index += 1;
        let kind = tag >> 6;
        let (color, run) = match kind {
            2 => {
                let negative = tag & 0x20 != 0;
                let extended = tag & 0x10 != 0;
                let difference = i16::from(tag & 0x0F);
                previous = if negative {
                    previous.wrapping_sub(difference as u8)
                } else {
                    previous.wrapping_add(difference as u8)
                };
                let run = if extended {
                    let &value = payload
                        .get(index)
                        .ok_or_else(|| invalid("truncated V3 difference run"))?;
                    index += 1;
                    usize::from(value)
                } else {
                    1
                };
                (previous, run)
            }
            0 | 1 | 3 => {
                let color = if kind == 1 {
                    let &value = payload
                        .get(index)
                        .ok_or_else(|| invalid("truncated V3 grayscale run"))?;
                    index += 1;
                    value
                } else if kind == 3 {
                    255
                } else {
                    0
                };
                let length_code = (tag >> 4) & 3;
                let mut run = usize::from(tag & 0x0F);
                for extra in 0..usize::from(length_code) {
                    let &value = payload
                        .get(index)
                        .ok_or_else(|| invalid("truncated V3 run length"))?;
                    index += 1;
                    let shift = 4 + (usize::from(length_code) - 1 - extra) * 8;
                    run |= usize::from(value) << shift;
                }
                previous = color;
                (color, run)
            }
            _ => unreachable!(),
        };
        if run == 0
            || out
                .len()
                .checked_add(run)
                .map_or(true, |len| len > expected)
        {
            return Err(invalid(format!(
                "V3 RLE tag {tag:#04x} run {run} at pixel {} exceeds image length {expected}",
                out.len()
            )));
        }
        out.resize(out.len() + run, color);
    }
    if out.len() != expected {
        return Err(invalid(format!(
            "V3 RLE decoded {} pixels, expected {expected}",
            out.len()
        )));
    }
    Ok(out)
}

pub fn encode_vuf(pixels: &[u8], pixel_bits: u8) -> Result<Vec<u8>> {
    if pixels.is_empty() || !(1..=8).contains(&pixel_bits) {
        return Err(invalid("VUF requires pixels and a bit width in 1..=8"));
    }
    let gray_max = if pixel_bits == 8 {
        255
    } else {
        ((1u16 << pixel_bits) - 1) as u8
    };
    let quantize = |pixel: u8| ((u16::from(pixel) * u16::from(gray_max) + 127) / 255) as u8;
    let mut out = Vec::with_capacity(pixels.len() / 8 + 2);
    let mut index = 0usize;
    let mut previous = 0u8;
    while index < pixels.len() {
        let value = quantize(pixels[index]);
        let mut run = 1usize;
        while index + run < pixels.len() && quantize(pixels[index + run]) == value {
            run += 1;
        }
        let difference = i16::from(value) - i16::from(previous);
        if difference == 0 {
            vuf_run(&mut out, run);
        } else if run == 1 && (-32..=32).contains(&difference) {
            vuf_difference(&mut out, difference);
        } else if run <= 7 && pixel_bits <= 3 {
            vuf_gray(&mut out, run, value, gray_max);
        } else if (-32..=32).contains(&difference) && run > 1 {
            vuf_difference(&mut out, difference);
            vuf_run(&mut out, run - 1);
        } else if (value == 0 || value == gray_max) && run <= 7 {
            vuf_gray(&mut out, run, value, gray_max);
        } else if (value == 0 || value == gray_max) && run > 7 {
            vuf_gray(&mut out, 7, value, gray_max);
            vuf_run(&mut out, run - 7);
        } else {
            let head = run.min(8);
            vuf_gray(&mut out, head, value, gray_max);
            if run > head {
                vuf_run(&mut out, run - head);
            }
        }
        previous = value;
        index += run;
    }
    Ok(out)
}

fn vuf_run(out: &mut Vec<u8>, mut run: usize) {
    while run > 0 {
        let chunk = run.min(0x1000_0000);
        let count = chunk - 1;
        let extra = if chunk <= 0x10 {
            0
        } else if chunk <= 0x1000 {
            1
        } else if chunk <= 0x10_0000 {
            2
        } else {
            3
        };
        out.push(0x40 | (extra << 4) | (count & 0x0F) as u8);
        for index in 0..extra {
            out.push((count >> (4 + index * 8)) as u8);
        }
        run -= chunk;
    }
}

fn vuf_difference(out: &mut Vec<u8>, difference: i16) {
    if difference == 32 {
        out.push(0xA0);
    } else {
        out.push(0x80 | (difference + 32) as u8);
    }
}

fn vuf_gray(out: &mut Vec<u8>, run: usize, value: u8, gray_max: u8) {
    if run <= 7 && (value < 7 || value == gray_max) {
        let short_value = if value == gray_max { 7 } else { value };
        out.push(((run as u8) << 3) | short_value);
    } else {
        out.push((run - 1) as u8);
        out.push(value);
    }
}

pub(crate) fn encode_vuf_framed(pixels: &[u8], pixel_bits: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.push(LAYER_MAGIC);
    out.extend_from_slice(&encode_vuf(pixels, pixel_bits)?);
    Ok(checksum_frame(out))
}

pub fn decode_vuf(data: &[u8], expected: usize, pixel_bits: u8) -> Result<Vec<u8>> {
    if !(1..=8).contains(&pixel_bits) {
        return Err(invalid("VUF bit width must be in 1..=8"));
    }
    let gray_max = if pixel_bits == 8 {
        255
    } else {
        ((1u16 << pixel_bits) - 1) as u8
    };
    let scale = |value: u8| {
        ((u16::from(value) * 255 + u16::from(gray_max) / 2) / u16::from(gray_max)) as u8
    };
    let mut out = Vec::with_capacity(expected);
    let mut previous = 0u8;
    let mut index = 0usize;
    while index < data.len() {
        let tag = data[index];
        index += 1;
        match tag >> 6 {
            1 => {
                let extra = usize::from((tag >> 4) & 3);
                let mut count = usize::from(tag & 0x0F);
                for part in 0..extra {
                    let &byte = data
                        .get(index)
                        .ok_or_else(|| invalid("truncated VUF run"))?;
                    index += 1;
                    count |= usize::from(byte) << (4 + part * 8);
                }
                count += 1;
                if out
                    .len()
                    .checked_add(count)
                    .map_or(true, |len| len > expected)
                {
                    return Err(invalid("VUF run exceeds image bounds"));
                }
                out.resize(out.len() + count, scale(previous));
            }
            2 => {
                let difference = if tag == 0xA0 {
                    32
                } else {
                    i16::from(tag & 0x3F) - 32
                };
                let value = i16::from(previous) + difference;
                if value < 0 || value > i16::from(gray_max) || out.len() == expected {
                    return Err(invalid("VUF difference produces an invalid pixel"));
                }
                previous = value as u8;
                out.push(scale(previous));
            }
            0 => {
                let short_count = (tag >> 3) & 7;
                let (count, value) = if short_count == 0 {
                    let &value = data
                        .get(index)
                        .ok_or_else(|| invalid("truncated VUF grayscale chunk"))?;
                    index += 1;
                    (usize::from(tag & 7) + 1, value)
                } else {
                    let low = tag & 7;
                    (
                        usize::from(short_count),
                        if low == 7 { gray_max } else { low },
                    )
                };
                if value > gray_max
                    || out
                        .len()
                        .checked_add(count)
                        .map_or(true, |len| len > expected)
                {
                    return Err(invalid("VUF grayscale chunk is invalid or too long"));
                }
                previous = value;
                out.resize(out.len() + count, scale(value));
            }
            _ => return Err(invalid("unsupported VUF chunk type")),
        }
    }
    if out.len() != expected {
        return Err(invalid(format!(
            "VUF decoded {} pixels, expected {expected}",
            out.len()
        )));
    }
    Ok(out)
}

fn decode_vuf_framed(data: &[u8], expected: usize, pixel_bits: u8) -> Result<Vec<u8>> {
    if data.len() < 3 || data[0] != LAYER_MAGIC {
        return Err(invalid("invalid VUF layer frame"));
    }
    let payload = &data[1..data.len() - 1];
    let sum = payload
        .iter()
        .fold(0u8, |sum, &byte| sum.wrapping_add(byte));
    if data[data.len() - 1] != !sum {
        return Err(invalid("VUF layer checksum mismatch"));
    }
    decode_vuf(payload, expected, pixel_bits)
}

struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn take(&mut self, len: usize, name: &str) -> Result<&'a [u8]> {
        let range = checked_range(self.position, len, self.data.len(), name)?;
        self.position = range.end;
        Ok(&self.data[range])
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1, "u8")?[0])
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.take(2, "u16")?.try_into().unwrap()))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take(4, "u32")?.try_into().unwrap()))
    }

    fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }

    fn string(&mut self, len: usize, name: &str) -> Result<String> {
        let bytes = self.take(len, name)?;
        let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(len);
        std::str::from_utf8(&bytes[..end])
            .map(str::to_owned)
            .map_err(|_| invalid(format!("{name} is not UTF-8")))
    }

    fn delimiter(&mut self) -> Result<()> {
        if self.take(2, "delimiter")? != DELIMITER {
            return Err(invalid("GOO delimiter mismatch"));
        }
        Ok(())
    }
}

struct Header {
    machine_name: String,
    anti_alias_level: u32,
    blur_level: u32,
    resolution: (u32, u32),
    display_mm: (f32, f32),
    machine_z_mm: f32,
    layer_height_mm: f32,
    normal: LayerParams,
    bottom: LayerParams,
    bottom_layers: u32,
    transition_layers: u32,
    resin_density_g_ml: f32,
    resin_cost_per_kg: f32,
    layer_content_offset: u32,
    partitions: u8,
    pixel_bits: u8,
    ldt_offset: u32,
    iedt_offset: u32,
    rdt_offset: u32,
}

fn read_header(data: &[u8], v5: bool) -> Result<Header> {
    let expected_len = if v5 { V5_HEADER_LEN } else { V3_HEADER_LEN };
    if data.len() < expected_len {
        return Err(invalid("truncated GOO header"));
    }
    let mut r = Reader::new(data);
    r.take(4, "version")?;
    if r.take(8, "magic")? != MAGIC {
        return Err(invalid("GOO magic mismatch"));
    }
    r.string(32, "software name")?;
    r.string(24, "software version")?;
    r.string(24, "creation time")?;
    let machine_name = r.string(32, "machine name")?;
    r.string(32, "machine type")?;
    r.string(32, "profile name")?;
    let anti_alias_level = u32::from(r.u16()?);
    r.u16()?;
    let blur_level = u32::from(r.u16()?);
    r.take(
        SMALL_PREVIEW_SIZE.0 as usize * SMALL_PREVIEW_SIZE.1 as usize * 2,
        "small preview",
    )?;
    r.delimiter()?;
    r.take(
        LARGE_PREVIEW_SIZE.0 as usize * LARGE_PREVIEW_SIZE.1 as usize * 2,
        "large preview",
    )?;
    r.delimiter()?;
    let layer_count = r.u32()?;
    if layer_count == 0 {
        return Err(invalid("GOO file contains zero layers"));
    }
    let width = u32::from(r.u16()?);
    let height = u32::from(r.u16()?);
    if width == 0 || height == 0 {
        return Err(invalid("GOO file has zero resolution"));
    }
    width
        .checked_mul(height)
        .and_then(|count| usize::try_from(count).ok())
        .ok_or_else(|| invalid("GOO resolution overflows pixel count"))?;
    if r.u8()? > 1 || r.u8()? > 1 {
        return Err(invalid("invalid GOO mirror flags"));
    }
    let display_mm = (r.f32()?, r.f32()?);
    let machine_z_mm = r.f32()?;
    let layer_height_mm = r.f32()?;
    let normal_exposure = r.f32()?;
    if r.u8()? > 1 {
        return Err(invalid("invalid GOO delay mode"));
    }
    let normal_light_off = r.f32()?;
    let bottom_before_lift = r.f32()?;
    let bottom_after_lift = r.f32()?;
    r.f32()?;
    let normal_before_lift = r.f32()?;
    let normal_after_lift = r.f32()?;
    r.f32()?;
    let bottom_exposure = r.f32()?;
    let bottom_layers = r.u32()?;
    let bottom_lift = r.f32()?;
    let bottom_lift_speed = r.f32()?;
    let normal_lift = r.f32()?;
    let normal_lift_speed = r.f32()?;
    r.f32()?;
    let bottom_retract_speed = r.f32()?;
    r.f32()?;
    let normal_retract_speed = r.f32()?;
    let bottom_lift_2 = r.f32()?;
    let bottom_lift_speed_2 = r.f32()?;
    let normal_lift_2 = r.f32()?;
    let normal_lift_speed_2 = r.f32()?;
    let bottom_retract_2 = r.f32()?;
    let bottom_retract_speed_2 = r.f32()?;
    let normal_retract_2 = r.f32()?;
    let normal_retract_speed_2 = r.f32()?;
    let bottom_pwm = r.u16()?;
    let normal_pwm = r.u16()?;
    if r.u8()? > 1 {
        return Err(invalid("invalid GOO per-layer flag"));
    }
    r.u32()?;
    let volume_ml = r.f32()?;
    let weight_g = r.f32()?;
    let material_cost = r.f32()?;
    r.string(8, "currency")?;
    let layer_content_offset = r.u32()?;
    if r.u8()? > 1 {
        return Err(invalid("invalid GOO grayscale level"));
    }
    let transition_layers = u32::from(r.u16()?);
    let (partitions, pixel_bits, ldt_offset, iedt_offset, rdt_offset) = if v5 {
        let raw_partitions = r.u8()?;
        let ldt_offset = r.u32()?;
        let iedt_offset = r.u32()?;
        let rdt_offset = r.u32()?;
        r.u8()?;
        let raw_pixel_bits = r.u8()?;
        r.u32()?;
        (
            if raw_partitions == 0 {
                DEFAULT_V5_PARTITIONS
            } else {
                raw_partitions
            },
            if raw_pixel_bits == 0 {
                DEFAULT_V5_PIXEL_BITS
            } else {
                raw_pixel_bits
            },
            ldt_offset,
            iedt_offset,
            rdt_offset,
        )
    } else {
        (0, 0, 0, 0, 0)
    };
    if r.position != expected_len {
        return Err(invalid("GOO header length mismatch"));
    }
    let normal = LayerParams {
        exposure_s: normal_exposure,
        lift_height_mm: normal_lift,
        lift_speed_mm_min: normal_lift_speed,
        retract_speed_mm_min: normal_retract_speed,
        light_off_delay_s: normal_light_off,
        rest_before_lift_s: normal_before_lift,
        rest_after_lift_s: normal_after_lift,
        lift_height_2_mm: normal_lift_2,
        lift_speed_2_mm_min: normal_lift_speed_2,
        retract_height_2_mm: normal_retract_2,
        retract_speed_2_mm_min: normal_retract_speed_2,
        light_pwm: normal_pwm,
    };
    let bottom = LayerParams {
        exposure_s: bottom_exposure,
        lift_height_mm: bottom_lift,
        lift_speed_mm_min: bottom_lift_speed,
        retract_speed_mm_min: bottom_retract_speed,
        rest_before_lift_s: bottom_before_lift,
        rest_after_lift_s: bottom_after_lift,
        lift_height_2_mm: bottom_lift_2,
        lift_speed_2_mm_min: bottom_lift_speed_2,
        retract_height_2_mm: bottom_retract_2,
        retract_speed_2_mm_min: bottom_retract_speed_2,
        light_pwm: bottom_pwm,
        ..normal
    };
    let resin_density_g_ml = if volume_ml > 0.0 && weight_g > 0.0 {
        weight_g / volume_ml
    } else if v5 {
        1.0
    } else {
        1.1
    };
    let resin_cost_per_kg = if weight_g > 0.0 {
        material_cost * 1000.0 / weight_g
    } else {
        30.0
    };
    Ok(Header {
        machine_name,
        anti_alias_level,
        blur_level,
        resolution: (width, height),
        display_mm,
        machine_z_mm,
        layer_height_mm,
        normal,
        bottom,
        bottom_layers,
        transition_layers,
        resin_density_g_ml,
        resin_cost_per_kg,
        layer_content_offset,
        partitions,
        pixel_bits,
        ldt_offset,
        iedt_offset,
        rdt_offset,
    })
}

fn read_layer_def(data: &[u8], v3: bool) -> Result<(f32, LayerParams, Option<u32>)> {
    let len = if v3 {
        V3_LAYER_DEF_LEN
    } else {
        V5_LAYER_DEF_LEN
    };
    if data.len() < len {
        return Err(invalid("truncated GOO layer definition"));
    }
    let mut r = Reader::new(data);
    r.u16()?;
    r.f32()?;
    let z_mm = r.f32()?;
    let exposure_s = r.f32()?;
    let light_off_delay_s = r.f32()?;
    let rest_before_lift_s = r.f32()?;
    let rest_after_lift_s = r.f32()?;
    r.f32()?;
    let lift_height_mm = r.f32()?;
    let lift_speed_mm_min = r.f32()?;
    let lift_height_2_mm = r.f32()?;
    let lift_speed_2_mm_min = r.f32()?;
    r.f32()?;
    let retract_speed_mm_min = r.f32()?;
    let retract_height_2_mm = r.f32()?;
    let retract_speed_2_mm_min = r.f32()?;
    let light_pwm = r.u16()?;
    r.delimiter()?;
    let data_len = if v3 { Some(r.u32()?) } else { None };
    Ok((
        z_mm,
        LayerParams {
            exposure_s,
            lift_height_mm,
            lift_speed_mm_min,
            retract_speed_mm_min,
            light_off_delay_s,
            rest_before_lift_s,
            rest_after_lift_s,
            lift_height_2_mm,
            lift_speed_2_mm_min,
            retract_height_2_mm,
            retract_speed_2_mm_min,
            light_pwm,
        },
        data_len,
    ))
}

fn u32_be_at(data: &[u8], offset: usize, name: &str) -> Result<u32> {
    let range = checked_range(offset, 4, data.len(), name)?;
    Ok(u32::from_be_bytes(data[range].try_into().unwrap()))
}

fn u32_le_at(data: &[u8], offset: usize, name: &str) -> Result<u32> {
    let range = checked_range(offset, 4, data.len(), name)?;
    Ok(u32::from_le_bytes(data[range].try_into().unwrap()))
}

fn read_v3(data: &[u8]) -> Result<PrintJob> {
    let header = read_header(data, false)?;
    let expected_pixels = (header.resolution.0 * header.resolution.1) as usize;
    let layer_count = as_usize(u32_be_at(data, 195_310, "layer count")?, "layer count")?;
    if header.layer_content_offset as usize != V3_HEADER_LEN {
        return Err(invalid(
            "V3 layer content offset does not follow the header",
        ));
    }
    let footer_len = 11usize;
    if data.len() < V3_HEADER_LEN + footer_len || data[data.len() - 8..] != MAGIC {
        return Err(invalid("V3 footer is missing or invalid"));
    }
    let content_end = data.len() - footer_len;
    let minimum_layer_bytes = layer_count
        .checked_mul(V3_LAYER_DEF_LEN + DELIMITER.len())
        .ok_or_else(|| invalid("V3 layer content size overflow"))?;
    if minimum_layer_bytes > content_end - V3_HEADER_LEN {
        return Err(invalid("V3 layer count exceeds the available content"));
    }
    let mut cursor = V3_HEADER_LEN;
    let mut layers = Vec::with_capacity(layer_count);
    for index in 0..layer_count {
        let def_range =
            checked_range(cursor, V3_LAYER_DEF_LEN, content_end, "V3 layer definition")?;
        let (z_mm, params, data_len) = read_layer_def(&data[def_range.clone()], true)?;
        cursor = def_range.end;
        let data_len = as_usize(data_len.unwrap(), "V3 RLE length")?;
        let rle_range = checked_range(cursor, data_len, content_end, "V3 layer RLE")?;
        let pixels = if data_len <= 3 {
            vec![0; expected_pixels]
        } else {
            decode_v3_framed(&data[rle_range.clone()], expected_pixels)
                .map_err(|error| invalid(format!("layer {index}: {error}")))?
        };
        cursor = rle_range.end;
        let delimiter_range = checked_range(cursor, 2, content_end, "V3 layer delimiter")?;
        if data[delimiter_range.clone()] != DELIMITER {
            return Err(invalid("V3 layer delimiter mismatch"));
        }
        cursor = delimiter_range.end;
        layers.push(Layer {
            image: LayerImage {
                width: header.resolution.0,
                height: header.resolution.1,
                pixels: pixels.into(),
            },
            z_mm,
            params,
        });
    }
    if cursor != content_end || data[content_end..content_end + 3] != [0, 0, 0] {
        return Err(invalid("V3 trailing content or footer padding is invalid"));
    }
    Ok(job_from_header(header, layers))
}

fn as_usize(value: u32, name: &str) -> Result<usize> {
    usize::try_from(value).map_err(|_| invalid(format!("{name} does not fit usize")))
}

#[derive(Clone, Copy)]
struct IndexEntry {
    offset: usize,
    size: usize,
}

fn read_index_table(data: &[u8], offset: u32, count: usize, magic: u8) -> Result<Vec<IndexEntry>> {
    let offset = as_usize(offset, "index table offset")?;
    let table_size = count
        .checked_mul(8)
        .and_then(|size| size.checked_add(1))
        .ok_or_else(|| invalid("index table size overflow"))?;
    let range = checked_range(offset, table_size, data.len(), "index table")?;
    if data[range.start] != magic {
        return Err(invalid(format!(
            "GOO V5 index table magic {magic:#x} mismatch"
        )));
    }
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let at = range.start + 1 + index * 8;
        let entry_offset = as_usize(
            u32_le_at(data, at, "index entry offset")?,
            "index entry offset",
        )?;
        let size = as_usize(
            u32_le_at(data, at + 4, "index entry size")?,
            "index entry size",
        )?;
        if entry_offset == 0 || size == 0 {
            return Err(invalid("GOO V5 index entry is empty"));
        }
        checked_range(entry_offset, size, data.len(), "indexed block")?;
        entries.push(IndexEntry {
            offset: entry_offset,
            size,
        });
    }
    Ok(entries)
}

fn read_v5(data: &[u8]) -> Result<PrintJob> {
    if data.len() < V5_HEADER_LEN + MD5_TEXT_LEN {
        return Err(invalid("truncated GOO V5 file"));
    }
    let content_end = data.len() - MD5_TEXT_LEN;
    let checksum_text = std::str::from_utf8(&data[content_end..])
        .map_err(|_| invalid("GOO V5 checksum is not ASCII"))?;
    let expected = decode_hex_digest(checksum_text)?;
    if md5(&data[..content_end]) != expected {
        return Err(invalid("GOO V5 MD5 checksum mismatch"));
    }
    let content = &data[..content_end];
    let mut header = read_header(content, true)?;
    if !(1..=MAX_V5_PARTITIONS).contains(&header.partitions)
        || !(1..=8).contains(&header.pixel_bits)
    {
        return Err(invalid("invalid GOO V5 partition count or pixel bit width"));
    }
    if header.resolution.0 % u32::from(header.partitions) != 0 {
        return Err(invalid("GOO V5 width is not divisible by its partitions"));
    }
    if header.layer_content_offset != (V5_HEADER_LEN - 19) as u32 {
        return Err(invalid("GOO V5 layer content marker is invalid"));
    }
    let layer_count = as_usize(u32_be_at(content, 195_310, "layer count")?, "layer count")?;
    let image_count = layer_count
        .checked_mul(usize::from(header.partitions))
        .ok_or_else(|| invalid("GOO V5 image count overflow"))?;
    let layer_entries = read_index_table(content, header.ldt_offset, layer_count, LDT_MAGIC)?;
    let image_entries = read_index_table(content, header.iedt_offset, image_count, IEDT_MAGIC)?;
    let rdt_offset = as_usize(header.rdt_offset, "RDT offset")?;
    let rdt_header = checked_range(rdt_offset, 5, content.len(), "RDT header")?;
    if content[rdt_header.start] != RDT_MAGIC {
        return Err(invalid("GOO V5 RDT magic mismatch"));
    }
    let resin_count = u32_le_at(content, rdt_offset + 1, "RDT count")?;
    if resin_count > 1 {
        return Err(invalid("GOO V5 supports at most one resin definition"));
    }
    if resin_count == 1 {
        let at = rdt_offset + 5;
        let resin_offset = as_usize(u32_le_at(content, at, "resin offset")?, "resin offset")?;
        let resin_size = as_usize(u32_le_at(content, at + 4, "resin size")?, "resin size")?;
        if resin_size != RESIN_DEF_LEN {
            return Err(invalid("GOO V5 resin definition is not 270 bytes"));
        }
        let range = checked_range(resin_offset, resin_size, content.len(), "resin definition")?;
        let resin = &content[range];
        if resin[0] != RESIN_MAGIC || resin[268..270] != DELIMITER {
            return Err(invalid("GOO V5 resin definition is malformed"));
        }
        header.resin_density_g_ml =
            f32::from_bits(u32::from_be_bytes(resin[260..264].try_into().unwrap()));
        if !header.resin_density_g_ml.is_finite() || header.resin_density_g_ml <= 0.0 {
            return Err(invalid("GOO V5 resin density is invalid"));
        }
    }
    let partition_width = (header.resolution.0 / u32::from(header.partitions)) as usize;
    let width = header.resolution.0 as usize;
    let height = header.resolution.1 as usize;
    let partition_pixels = partition_width
        .checked_mul(height)
        .ok_or_else(|| invalid("GOO V5 partition pixel count overflow"))?;
    let expected_pixels = width
        .checked_mul(height)
        .ok_or_else(|| invalid("GOO V5 pixel count overflow"))?;
    let max_image_size = partition_pixels
        .checked_mul(2)
        .and_then(|size| size.checked_add(4))
        .ok_or_else(|| invalid("GOO V5 maximum image size overflow"))?;
    let mut layers = Vec::with_capacity(layer_count);
    for layer_index in 0..layer_count {
        let layer_entry = layer_entries[layer_index];
        if layer_entry.size < V5_LAYER_DEF_LEN {
            return Err(invalid("GOO V5 layer definition is truncated"));
        }
        let def_range = checked_range(
            layer_entry.offset,
            V5_LAYER_DEF_LEN,
            content.len(),
            "V5 layer definition",
        )?;
        let (z_mm, params, _) = read_layer_def(&content[def_range], false)?;
        let mut pixels = vec![0u8; expected_pixels];
        for partition in 0..usize::from(header.partitions) {
            let image_entry =
                image_entries[layer_index * usize::from(header.partitions) + partition];
            if image_entry.size < 3 || image_entry.size > max_image_size {
                return Err(invalid("GOO V5 image size is invalid"));
            }
            let range = checked_range(
                image_entry.offset,
                image_entry.size,
                content.len(),
                "V5 image",
            )?;
            let mut block = &content[range];
            if block.ends_with(&DELIMITER) {
                block = &block[..block.len() - 2];
            }
            let partition_data = decode_vuf_framed(block, partition_pixels, header.pixel_bits)?;
            for (row, source) in partition_data.chunks_exact(partition_width).enumerate() {
                let start = row * width + partition * partition_width;
                pixels[start..start + partition_width].copy_from_slice(source);
            }
        }
        layers.push(Layer {
            image: LayerImage {
                width: header.resolution.0,
                height: header.resolution.1,
                pixels: pixels.into(),
            },
            z_mm,
            params,
        });
    }
    Ok(job_from_header(header, layers))
}

fn job_from_header(header: Header, layers: Vec<Layer>) -> PrintJob {
    PrintJob {
        machine_name: header.machine_name,
        resolution: header.resolution,
        display_mm: header.display_mm,
        machine_z_mm: header.machine_z_mm,
        layer_height_mm: header.layer_height_mm,
        bottom_layers: header.bottom_layers,
        bottom: header.bottom,
        normal: header.normal,
        transition_layers: header.transition_layers,
        anti_alias_level: header.anti_alias_level,
        blur_level: header.blur_level,
        resin_density_g_ml: header.resin_density_g_ml,
        resin_cost_per_kg: header.resin_cost_per_kg,
        support_volume_ml: 0.0,
        modified_timestamp_minutes: 0,
        layers,
    }
}

fn hexadecimal(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 0x0F)] as char);
    }
    out
}

fn decode_hex_digest(text: &str) -> Result<[u8; 16]> {
    if text.len() != MD5_TEXT_LEN {
        return Err(invalid(
            "GOO V5 checksum must contain 32 hexadecimal digits",
        ));
    }
    let mut digest = [0u8; 16];
    for (index, output) in digest.iter_mut().enumerate() {
        let pair = &text.as_bytes()[index * 2..index * 2 + 2];
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        };
        let high = digit(pair[0]).ok_or_else(|| invalid("invalid GOO V5 checksum digit"))?;
        let low = digit(pair[1]).ok_or_else(|| invalid("invalid GOO V5 checksum digit"))?;
        *output = (high << 4) | low;
    }
    Ok(digest)
}

fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 72) & !63);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_le_bytes());
    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    for block in padded.chunks_exact(64) {
        let mut words = [0u32; 16];
        for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_le_bytes(bytes.try_into().unwrap());
        }
        let mut work = state;
        for index in 0..64 {
            let (f, g) = match index {
                0..=15 => ((work[1] & work[2]) | (!work[1] & work[3]), index),
                16..=31 => (
                    (work[3] & work[1]) | (!work[3] & work[2]),
                    (5 * index + 1) % 16,
                ),
                32..=47 => (work[1] ^ work[2] ^ work[3], (3 * index + 5) % 16),
                _ => (work[2] ^ (work[1] | !work[3]), (7 * index) % 16),
            };
            let next = work[0]
                .wrapping_add(f)
                .wrapping_add(K[index])
                .wrapping_add(words[g]);
            work = [
                work[3],
                work[1].wrapping_add(next.rotate_left(S[index])),
                work[1],
                work[2],
            ];
        }
        for (value, addition) in state.iter_mut().zip(work) {
            *value = value.wrapping_add(addition);
        }
    }
    let mut digest = [0u8; 16];
    for (chunk, value) in digest.chunks_exact_mut(4).zip(state) {
        chunk.copy_from_slice(&value.to_le_bytes());
    }
    digest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_job(machine_name: &str, resolution: (u32, u32)) -> PrintJob {
        let normal = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.5,
            rest_before_lift_s: 0.25,
            rest_after_lift_s: 0.75,
            lift_height_2_mm: 1.0,
            lift_speed_2_mm_min: 30.0,
            retract_height_2_mm: 2.0,
            retract_speed_2_mm_min: 90.0,
            light_pwm: 240,
        };
        let bottom = LayerParams {
            exposure_s: 35.0,
            light_pwm: 255,
            ..normal
        };
        let mut pixels = vec![0u8; (resolution.0 * resolution.1) as usize];
        for (index, pixel) in pixels.iter_mut().enumerate() {
            *pixel = match index % 11 {
                0..=2 => 0,
                3 | 4 => 255,
                5..=7 => 128,
                8 => 32,
                _ => 16,
            };
        }
        let layers = (0..3)
            .map(|index| Layer {
                image: LayerImage {
                    width: resolution.0,
                    height: resolution.1,
                    pixels: pixels.clone().into(),
                },
                z_mm: (index + 1) as f32 * 0.05,
                params: if index == 0 { bottom } else { normal },
            })
            .collect();
        PrintJob {
            machine_name: machine_name.into(),
            resolution,
            display_mm: (20.0, 20.0),
            machine_z_mm: 50.0,
            layer_height_mm: 0.05,
            bottom_layers: 1,
            bottom,
            normal,
            transition_layers: 0,
            anti_alias_level: 8,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 123,
            layers,
        }
    }

    fn one_layer_job(machine_name: &str, resolution: (u32, u32), pixels: Vec<u8>) -> PrintJob {
        let mut job = demo_job(machine_name, resolution);
        job.layers.truncate(1);
        job.layers[0].image.pixels = pixels.into();
        job
    }

    fn assert_common_round_trip(actual: &PrintJob, expected: &PrintJob) {
        assert_eq!(actual.machine_name, expected.machine_name);
        assert_eq!(actual.resolution, expected.resolution);
        assert_eq!(actual.display_mm, expected.display_mm);
        assert_eq!(actual.machine_z_mm, expected.machine_z_mm);
        assert_eq!(actual.layer_height_mm, expected.layer_height_mm);
        assert_eq!(actual.bottom_layers, expected.bottom_layers);
        assert_eq!(actual.normal, expected.normal);
        assert_eq!(actual.bottom, expected.bottom);
        assert_eq!(actual.anti_alias_level, expected.anti_alias_level);
        assert!((actual.resin_density_g_ml - expected.resin_density_g_ml).abs() < 0.0001);
        assert!((actual.resin_cost_per_kg - expected.resin_cost_per_kg).abs() < 0.001);
        assert_eq!(actual.layers.len(), expected.layers.len());
        for (actual, expected) in actual.layers.iter().zip(&expected.layers) {
            assert_eq!(actual.z_mm, expected.z_mm);
            assert_eq!(actual.params, expected.params);
        }
    }

    #[test]
    fn profile_selection_covers_exactly_six_goo_machines() {
        let expected = [
            (GooProfile::Jupiter2, GooVersion::V5_1),
            (GooProfile::Mars4Dlp, GooVersion::V3),
            (GooProfile::Mars4Max, GooVersion::V3),
            (GooProfile::Mars4, GooVersion::V3),
            (GooProfile::Mars5, GooVersion::V3),
            (GooProfile::Saturn4, GooVersion::V3),
        ];
        for (profile, version) in expected {
            assert_eq!(
                profile_for_machine(profile.machine_name()).unwrap(),
                profile
            );
            assert_eq!(
                version_for_machine(profile.machine_name()).unwrap(),
                version
            );
            let short_name = profile.machine_name().strip_prefix("Elegoo ").unwrap();
            assert_eq!(profile_for_machine(short_name).unwrap(), profile);
        }
        assert_eq!(
            profile_for_machine("  ELEGOO   MARS 4 dlp ").unwrap(),
            GooProfile::Mars4Dlp
        );
        assert!(profile_for_machine("Elegoo Mars 4 Ultra").is_err());
        assert!(profile_for_machine("Elegoo Jupiter").is_err());
        assert!(profile_for_machine("").is_err());
    }

    #[test]
    fn writers_apply_each_profile_version_and_mirror() {
        for profile in GooProfile::ALL {
            let job = one_layer_job(profile.machine_name(), (8, 8), vec![0; 64]);
            let bytes = write(&job).unwrap();
            assert_eq!(&bytes[..4], profile.version().as_str().as_bytes());
            let expected_mirror = u8::from(profile != GooProfile::Mars4Dlp);
            assert_eq!(bytes[195_318], expected_mirror);
        }
    }

    #[test]
    fn v3_known_byte_vectors() {
        let gray = [0, 0, 0, 255, 255, 128, 128, 128, 0];
        let encoded = encode_v3_framed(&gray, false).unwrap();
        assert_eq!(encoded, [0x55, 0x03, 0xC2, 0x43, 0x80, 0x01, 0x76]);
        assert_eq!(decode_v3_framed(&encoded, gray.len()).unwrap(), gray);

        let differences = [0, 8, 8, 4];
        let encoded = encode_v3_framed(&differences, true).unwrap();
        assert_eq!(encoded, [0x55, 0x01, 0x98, 0x02, 0xA4, 0xC0]);
        assert_eq!(
            decode_v3_framed(&encoded, differences.len()).unwrap(),
            differences
        );

        let encoded = encode_v3_framed(&differences, false).unwrap();
        assert_eq!(encoded, [0x55, 0x01, 0x42, 0x08, 0x41, 0x04, 0x6F]);
        assert_eq!(
            decode_v3_framed(&encoded, differences.len()).unwrap(),
            differences
        );

        let long = vec![0u8; 300];
        let encoded = encode_v3_framed(&long, true).unwrap();
        assert_eq!(encoded, [0x55, 0x1C, 0x12, 0xD1]);
        assert_eq!(decode_v3_framed(&encoded, long.len()).unwrap(), long);
    }

    #[test]
    fn vuf_known_byte_vectors_and_long_runs() {
        let encoded = encode_vuf_framed(&[0; 17], 3).unwrap();
        assert_eq!(encoded, [0x55, 0x50, 0x01, 0xAE]);
        assert_eq!(decode_vuf_framed(&encoded, 17, 3).unwrap(), [0; 17]);

        let encoded = encode_vuf_framed(&[0, 255], 3).unwrap();
        assert_eq!(encoded, [0x55, 0x40, 0xA7, 0x18]);
        assert_eq!(decode_vuf_framed(&encoded, 2, 3).unwrap(), [0, 255]);

        let long = vec![0u8; 5_000];
        let encoded = encode_vuf_framed(&long, 3).unwrap();
        assert_eq!(encoded, [0x55, 0x67, 0x38, 0x01, 0x5F]);
        assert_eq!(decode_vuf_framed(&encoded, long.len(), 3).unwrap(), long);
    }

    #[test]
    fn v3_and_vuf_round_trip_grayscale_and_long_runs() {
        let mut pixels = Vec::new();
        for (value, run) in [
            (0, 1),
            (255, 300),
            (1, 2),
            (254, 500),
            (128, 4_000),
            (0, 20_000),
        ] {
            pixels.extend(std::iter::repeat_n(value, run));
        }
        let v3 = encode_v3_framed(&pixels, true).unwrap();
        assert_eq!(decode_v3_framed(&v3, pixels.len()).unwrap(), pixels);

        for bits in [1, 3, 8] {
            let encoded = encode_vuf(&pixels, bits).unwrap();
            let decoded = decode_vuf(&encoded, pixels.len(), bits).unwrap();
            let gray_max = if bits == 8 {
                255u16
            } else {
                (1u16 << bits) - 1
            };
            let expected: Vec<u8> = pixels
                .iter()
                .map(|&pixel| {
                    let value = (u16::from(pixel) * gray_max + 127) / 255;
                    ((value * 255 + gray_max / 2) / gray_max) as u8
                })
                .collect();
            assert_eq!(decoded, expected);
        }
    }

    #[test]
    fn codecs_reject_malformed_truncated_and_overlong_data() {
        assert!(decode_v3_framed(&[0x55, 0x00, 0xFF], 1).is_err());
        assert!(decode_v3_framed(&[0x55, 0x02, 0xFD], 1).is_err());
        assert!(decode_v3_framed(&[0x55, 0x43], 1).is_err());
        assert!(decode_v3_framed(&[0x55, 0x01, 0x00], 1).is_err());
        assert!(decode_vuf(&[0x50], 1, 3).is_err());
        assert!(decode_vuf(&[0x40], 2, 3).is_err());
        assert!(decode_vuf(&[0x4F, 0xFF, 0xFF, 0xFF], 2, 3).is_err());
        assert!(decode_vuf(&[0x07, 0x08], 8, 3).is_err());
        assert!(decode_vuf(&[0xC0], 1, 3).is_err());
        assert!(decode_vuf(&[0x9F], 1, 3).is_err());
        assert!(encode_vuf(&[], 3).is_err());
        assert!(encode_vuf(&[0], 0).is_err());
    }

    #[test]
    fn v3_container_has_known_header_preview_layer_and_footer_bytes() {
        let job = one_layer_job("Mars 4 Dlp", (8, 8), vec![128; 64]);
        let bytes = write(&job).unwrap();
        assert_eq!(&bytes[..4], b"V3.0");
        assert_eq!(&bytes[4..12], &MAGIC);
        assert_eq!(&bytes[194..196], &[0x84, 0x10]);
        assert_eq!(&bytes[27_106..27_108], &DELIMITER);
        assert_eq!(&bytes[195_308..195_310], &DELIMITER);
        assert_eq!(u32_be_at(&bytes, 195_310, "count").unwrap(), 1);
        assert_eq!(&bytes[195_314..195_318], &[0, 8, 0, 8]);
        assert_eq!(bytes[195_318], 0);
        assert_eq!(u32_be_at(&bytes, 195_470, "content").unwrap(), 195_477);
        assert_eq!(&bytes[V3_HEADER_LEN + 64..V3_HEADER_LEN + 66], &DELIMITER);
        assert_eq!(&bytes[bytes.len() - 8..], &MAGIC);
        let decoded = read(&bytes).unwrap();
        assert_common_round_trip(&decoded, &job);
        assert_eq!(decoded.layers[0].image.pixels.to_vec(), vec![128; 64]);
    }

    #[test]
    fn v3_round_trip_preserves_grayscale_layers_and_motion() {
        let job = demo_job("Mars 4 Max", (32, 16));
        let bytes = write(&job).unwrap();
        let decoded = read(&bytes).unwrap();
        assert_common_round_trip(&decoded, &job);
        for (actual, expected) in decoded.layers.iter().zip(&job.layers) {
            assert_eq!(actual.image.pixels, expected.image.pixels);
        }
    }

    #[test]
    fn v5_container_has_index_tables_resin_metadata_and_md5() {
        let job = one_layer_job("Jupiter 2", (8, 8), vec![128; 64]);
        let bytes = write(&job).unwrap();
        assert_eq!(&bytes[..4], b"V5.1");
        assert_eq!(&bytes[194..196], &[0x10, 0x84]);
        assert_eq!(bytes[195_318], 1);
        assert_eq!(u32_be_at(&bytes, 195_470, "content").unwrap(), 195_477);
        assert_eq!(bytes[195_477], 2);
        assert_eq!(u32_be_at(&bytes, 195_478, "ldt").unwrap(), 195_496);
        assert_eq!(u32_be_at(&bytes, 195_482, "iedt").unwrap(), 195_505);
        assert_eq!(u32_be_at(&bytes, 195_486, "rdt").unwrap(), 195_522);
        assert_eq!(bytes[195_491], 3);
        assert_eq!(bytes[195_496], LDT_MAGIC);
        assert_eq!(bytes[195_505], IEDT_MAGIC);
        assert_eq!(bytes[195_522], RDT_MAGIC);
        assert_eq!(u32_le_at(&bytes, 195_523, "rdt count").unwrap(), 1);
        let resin_offset = u32_le_at(&bytes, 195_527, "resin offset").unwrap() as usize;
        assert_eq!(u32_le_at(&bytes, 195_531, "resin size").unwrap(), 270);
        assert_eq!(bytes[resin_offset], RESIN_MAGIC);
        assert_eq!(
            f32::from_bits(u32::from_be_bytes(
                bytes[resin_offset + 260..resin_offset + 264]
                    .try_into()
                    .unwrap()
            )),
            1.1
        );
        assert_eq!(
            hexadecimal(&md5(&bytes[..bytes.len() - 32])),
            std::str::from_utf8(&bytes[bytes.len() - 32..]).unwrap()
        );
        let decoded = read(&bytes).unwrap();
        assert_common_round_trip(&decoded, &job);
        assert_eq!(decoded.layers[0].image.pixels.to_vec(), vec![146; 64]);
        assert_eq!(decoded.resin_density_g_ml, 1.1);
    }

    #[test]
    fn v5_round_trip_quantizes_partitions_and_preserves_motion() {
        let levels = [0, 36, 73, 109, 146, 182, 219, 255];
        let pixels: Vec<u8> = (0..32 * 16)
            .map(|index| levels[index % levels.len()])
            .collect();
        let mut job = demo_job("Jupiter 2", (32, 16));
        for layer in &mut job.layers {
            layer.image.pixels = pixels.clone().into();
        }
        let bytes = write(&job).unwrap();
        let decoded = read(&bytes).unwrap();
        assert_common_round_trip(&decoded, &job);
        for layer in decoded.layers {
            assert_eq!(layer.image.pixels.to_vec(), pixels);
        }
    }

    #[test]
    fn zero_layers_and_numeric_overflow_are_rejected() {
        let mut job = demo_job("Mars 4", (8, 8));
        job.layers.clear();
        assert!(write(&job).is_err());
        let mut job = demo_job("Jupiter 2", (8, 8));
        job.layers.clear();
        assert!(write(&job).is_err());
        let mut job = demo_job("Mars 4", (8, 8));
        job.resolution = (u32::MAX, 2);
        assert!(write(&job).is_err());
        let mut job = demo_job("Mars 4", (8, 8));
        job.transition_layers = u32::MAX;
        assert!(write(&job).is_err());
        let mut job = demo_job("Jupiter 2", (7, 8));
        job.layers[0].image.width = 7;
        job.layers[0].image.pixels = vec![0; 56].into();
        job.layers.truncate(1);
        assert!(write(&job).is_err());
    }

    #[test]
    fn readers_reject_zero_layers_truncation_corruption_and_overflow() {
        let v3 = write(&demo_job("Mars 4", (8, 8))).unwrap();
        for len in [0, 4, 12, V3_HEADER_LEN - 1, V3_HEADER_LEN, v3.len() - 1] {
            assert!(read(&v3[..len]).is_err(), "V3 truncation at {len}");
        }
        let mut malformed = v3.clone();
        malformed[195_310..195_314].copy_from_slice(&0u32.to_be_bytes());
        assert!(read(&malformed).is_err());
        let mut malformed = v3.clone();
        malformed[195_310..195_314].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(read(&malformed).is_err());
        let mut malformed = v3.clone();
        malformed[V3_HEADER_LEN + 66..V3_HEADER_LEN + 70].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(read(&malformed).is_err());
        let mut malformed = v3;
        malformed[V3_HEADER_LEN + 70] ^= 1;
        assert!(read(&malformed).is_err());

        let v5 = write(&demo_job("Jupiter 2", (8, 8))).unwrap();
        for len in [0, 4, V5_HEADER_LEN - 1, V5_HEADER_LEN, v5.len() - 1] {
            assert!(read(&v5[..len]).is_err(), "V5 truncation at {len}");
        }
        let mut malformed = v5.clone();
        malformed[195_310..195_314].copy_from_slice(&0u32.to_be_bytes());
        refresh_v5_md5(&mut malformed);
        assert!(read(&malformed).is_err());
        let mut malformed = v5.clone();
        let ldt = u32_be_at(&malformed, 195_478, "ldt").unwrap() as usize;
        malformed[ldt + 1..ldt + 5].copy_from_slice(&u32::MAX.to_le_bytes());
        refresh_v5_md5(&mut malformed);
        assert!(read(&malformed).is_err());
        let mut malformed = v5;
        let last = malformed.len() - 1;
        malformed[last] = if malformed[last] == b'0' { b'1' } else { b'0' };
        assert!(read(&malformed).is_err());
    }

    fn refresh_v5_md5(data: &mut [u8]) {
        let content_end = data.len() - MD5_TEXT_LEN;
        let text = hexadecimal(&md5(&data[..content_end]));
        data[content_end..].copy_from_slice(text.as_bytes());
    }

    #[test]
    fn md5_known_vectors() {
        assert_eq!(hexadecimal(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(
            hexadecimal(&md5(b"abc")),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            hexadecimal(&md5(b"The quick brown fox jumps over the lazy dog")),
            "9e107d9d372bb6826bd81d3542a419d6"
        );
    }

    #[test]
    fn v3_full_resolution_mars_5_round_trip() {
        let resolution = GooProfile::Mars5.resolution();
        let mut pixels = vec![0u8; (resolution.0 * resolution.1) as usize];
        pixels[resolution.0 as usize + 1] = 255;
        let job = one_layer_job("Mars 5", resolution, pixels);
        let decoded = read(&write(&job).unwrap()).unwrap();
        assert_eq!(decoded.resolution, resolution);
        let actual = decoded.layers[0].image.pixels.to_vec();
        assert_eq!(actual.len(), (resolution.0 * resolution.1) as usize);
        assert_eq!(actual[resolution.0 as usize + 1], 255);
        assert_eq!(actual.iter().filter(|&&pixel| pixel != 0).count(), 1);
    }

    #[test]
    fn v5_full_resolution_jupiter_2_round_trip() {
        let resolution = GooProfile::Jupiter2.resolution();
        let mut pixels = vec![0u8; (resolution.0 * resolution.1) as usize];
        pixels[0] = 255;
        pixels[resolution.0 as usize - 1] = 146;
        pixels[resolution.0 as usize] = 73;
        let pixel_count = pixels.len();
        let expected_prefix = pixels[..resolution.0 as usize + 1].to_vec();
        let job = one_layer_job("Jupiter 2", resolution, pixels);
        let decoded = read(&write(&job).unwrap()).unwrap();
        assert_eq!(decoded.resolution, resolution);
        let actual = decoded.layers[0].image.pixels.to_vec();
        assert_eq!(actual.len(), pixel_count);
        assert_eq!(&actual[..resolution.0 as usize + 1], expected_prefix);
        assert_eq!(actual.iter().filter(|&&pixel| pixel != 0).count(), 3);
    }
}
