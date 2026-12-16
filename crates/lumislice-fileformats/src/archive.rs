use lumislice_core::{Error, PrintJob, Result};
use std::io::{Cursor, Read, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub(crate) const MAX_LAYERS: usize = 1_000_000;

pub(crate) fn validate_job(job: &PrintJob, format: &str) -> Result<usize> {
    if job.layers.is_empty() {
        return Err(Error::Invalid(format!(
            "{format} output requires at least one layer"
        )));
    }
    if job.layers.len() > MAX_LAYERS {
        return Err(Error::Invalid(format!(
            "{format} layer count exceeds {MAX_LAYERS}"
        )));
    }
    if job.resolution.0 == 0 || job.resolution.1 == 0 {
        return Err(Error::Invalid(format!("invalid {format} resolution")));
    }
    let expected = job
        .resolution
        .0
        .checked_mul(job.resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .ok_or_else(|| Error::Invalid(format!("{format} resolution overflows pixel count")))?;
    for (name, value) in [
        ("display width", job.display_mm.0),
        ("display height", job.display_mm.1),
        ("machine Z", job.machine_z_mm),
        ("layer height", job.layer_height_mm),
        ("normal exposure", job.normal.exposure_s),
        ("bottom exposure", job.bottom.exposure_s),
        ("normal lift height", job.normal.lift_height_mm),
        ("bottom lift height", job.bottom.lift_height_mm),
        ("normal lift speed", job.normal.lift_speed_mm_min),
        ("bottom lift speed", job.bottom.lift_speed_mm_min),
        ("normal retract speed", job.normal.retract_speed_mm_min),
        ("bottom retract speed", job.bottom.retract_speed_mm_min),
        ("normal light-off delay", job.normal.light_off_delay_s),
        ("bottom light-off delay", job.bottom.light_off_delay_s),
        ("resin density", job.resin_density_g_ml),
        ("resin cost", job.resin_cost_per_kg),
    ] {
        if !value.is_finite() || value < 0.0 {
            return Err(Error::Invalid(format!("invalid {format} {name}")));
        }
    }
    if job.display_mm.0 == 0.0 || job.display_mm.1 == 0.0 || job.machine_z_mm == 0.0 {
        return Err(Error::Invalid(format!(
            "{format} build volume must be positive"
        )));
    }
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if layer.image.width != job.resolution.0 || layer.image.height != job.resolution.1 {
            return Err(Error::Invalid(format!(
                "{format} layer {index} dimensions {}x{} do not match job resolution {}x{}",
                layer.image.width, layer.image.height, job.resolution.0, job.resolution.1
            )));
        }
        if layer.image.pixels.len() != expected {
            return Err(Error::Invalid(format!(
                "{format} layer {index} pixel count is invalid"
            )));
        }
        if !layer.z_mm.is_finite()
            || layer.z_mm < 0.0
            || !layer.params.exposure_s.is_finite()
            || layer.params.exposure_s < 0.0
            || !layer.params.light_off_delay_s.is_finite()
            || layer.params.light_off_delay_s < 0.0
        {
            return Err(Error::Invalid(format!(
                "{format} layer {index} has invalid print settings"
            )));
        }
    }
    Ok(expected)
}

pub(crate) fn options() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
}

pub(crate) fn add_entry(
    archive: &mut ZipWriter<Cursor<Vec<u8>>>,
    name: &str,
    bytes: &[u8],
) -> Result<()> {
    archive.start_file(name, options()).map_err(|error| {
        Error::Invalid(format!("failed to start archive entry {name}: {error}"))
    })?;
    archive
        .write_all(bytes)
        .map_err(|error| Error::Invalid(format!("failed to write archive entry {name}: {error}")))
}

pub(crate) fn finish_archive(archive: ZipWriter<Cursor<Vec<u8>>>, format: &str) -> Result<Vec<u8>> {
    Ok(archive
        .finish()
        .map_err(|error| Error::Invalid(format!("failed to finish {format} archive: {error}")))?
        .into_inner())
}

pub(crate) fn open_archive<'a>(
    data: &'a [u8],
    format: &str,
) -> Result<ZipArchive<Cursor<&'a [u8]>>> {
    ZipArchive::new(Cursor::new(data))
        .map_err(|error| Error::Invalid(format!("invalid {format} archive: {error}")))
}

pub(crate) fn read_entry(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    name: &str,
    max_len: usize,
    format: &str,
) -> Result<Vec<u8>> {
    let mut entry = archive
        .by_name(name)
        .map_err(|error| Error::Invalid(format!("missing {format} entry {name}: {error}")))?;
    let size = usize::try_from(entry.size())
        .map_err(|_| Error::Invalid(format!("{format} entry {name} is too large")))?;
    if size > max_len {
        return Err(Error::Invalid(format!(
            "{format} entry {name} exceeds its size limit"
        )));
    }
    let mut bytes = Vec::with_capacity(size);
    entry.read_to_end(&mut bytes).map_err(|error| {
        Error::Invalid(format!("failed to read {format} entry {name}: {error}"))
    })?;
    Ok(bytes)
}

pub(crate) fn encode_png(
    width: u32,
    height: u32,
    color: png::ColorType,
    pixels: &[u8],
) -> Result<Vec<u8>> {
    let channels = match color {
        png::ColorType::Grayscale => 1,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => return Err(Error::Invalid("unsupported PNG output color type".into())),
    };
    let expected = width
        .checked_mul(height)
        .and_then(|count| count.checked_mul(channels))
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| Error::Invalid("PNG dimensions overflow pixel buffer".into()))?;
    if pixels.len() != expected {
        return Err(Error::Invalid(format!(
            "PNG pixel buffer length {} does not match expected {expected}",
            pixels.len()
        )));
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(Cursor::new(&mut bytes), width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| Error::Invalid(format!("failed to write PNG header: {error}")))?;
        writer
            .write_image_data(pixels)
            .map_err(|error| Error::Invalid(format!("failed to write PNG pixels: {error}")))?;
    }
    Ok(bytes)
}

pub(crate) struct DecodedPng {
    pub width: u32,
    pub height: u32,
    pub color: png::ColorType,
    pub pixels: Vec<u8>,
}

pub(crate) fn png_dimensions(data: &[u8]) -> Result<(u32, u32)> {
    if data.len() < 24 || &data[..8] != b"\x89PNG\r\n\x1a\n" || &data[12..16] != b"IHDR" {
        return Err(Error::Invalid(
            "layer PNG header is missing or truncated".into(),
        ));
    }
    let width = u32::from_be_bytes(data[16..20].try_into().expect("four-byte PNG width"));
    let height = u32::from_be_bytes(data[20..24].try_into().expect("four-byte PNG height"));
    if width == 0 || height == 0 {
        return Err(Error::Invalid("layer PNG has zero dimensions".into()));
    }
    Ok((width, height))
}

pub(crate) fn decode_png(data: &[u8], expected_pixels: usize) -> Result<DecodedPng> {
    let allocation_limit = expected_pixels
        .checked_mul(4)
        .and_then(|bytes| bytes.checked_add(64 * 1024))
        .ok_or_else(|| Error::Invalid("PNG allocation limit overflow".into()))?;
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_limits(png::Limits {
        bytes: allocation_limit,
    });
    let mut reader = decoder
        .read_info()
        .map_err(|error| Error::Invalid(format!("invalid layer PNG: {error}")))?;
    let info = reader.info();
    let width = info.width;
    let height = info.height;
    let color = info.color_type;
    if info.bit_depth != png::BitDepth::Eight
        || !matches!(
            color,
            png::ColorType::Grayscale | png::ColorType::Rgb | png::ColorType::Rgba
        )
    {
        return Err(Error::Invalid(
            "layer PNG must use 8-bit grayscale, RGB, or RGBA pixels".into(),
        ));
    }
    let channels = match color {
        png::ColorType::Grayscale => 1,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => unreachable!(),
    };
    let actual_pixels = width
        .checked_mul(height)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| Error::Invalid("layer PNG has invalid dimensions".into()))?;
    let expected_len = actual_pixels
        .checked_mul(channels)
        .ok_or_else(|| Error::Invalid("layer PNG size overflow".into()))?;
    if actual_pixels > expected_pixels || expected_len > allocation_limit {
        return Err(Error::Invalid(
            "layer PNG dimensions exceed the declared resolution".into(),
        ));
    }
    let buffer_size = reader
        .output_buffer_size()
        .ok_or_else(|| Error::Invalid("layer PNG decoded size overflow".into()))?;
    if buffer_size != expected_len {
        return Err(Error::Invalid(
            "layer PNG has an unexpected data layout".into(),
        ));
    }
    let mut pixels = vec![0; buffer_size];
    let output = reader
        .next_frame(&mut pixels)
        .map_err(|error| Error::Invalid(format!("failed to decode layer PNG: {error}")))?;
    pixels.truncate(output.buffer_size());
    if pixels.len() != expected_len {
        return Err(Error::Invalid("layer PNG is truncated".into()));
    }
    Ok(DecodedPng {
        width,
        height,
        color,
        pixels,
    })
}

pub(crate) fn gray_pixels(png: DecodedPng, expected_pixels: usize) -> Result<Vec<u8>> {
    let DecodedPng {
        width,
        height,
        color,
        pixels,
    } = png;
    if width
        .checked_mul(height)
        .and_then(|count| usize::try_from(count).ok())
        != Some(expected_pixels)
    {
        return Err(Error::Invalid(
            "layer PNG dimensions do not match the declared resolution".into(),
        ));
    }
    match color {
        png::ColorType::Grayscale => Ok(pixels),
        png::ColorType::Rgb => {
            if pixels
                .chunks_exact(3)
                .any(|pixel| pixel[0] != pixel[1] || pixel[1] != pixel[2])
            {
                return Err(Error::Invalid(
                    "RGB layer PNG contains non-grayscale pixels".into(),
                ));
            }
            Ok(pixels.chunks_exact(3).map(|pixel| pixel[0]).collect())
        }
        png::ColorType::Rgba => {
            if pixels
                .chunks_exact(4)
                .any(|pixel| pixel[0] != pixel[1] || pixel[1] != pixel[2] || pixel[3] != 255)
            {
                return Err(Error::Invalid(
                    "RGBA layer PNG must contain opaque grayscale pixels".into(),
                ));
            }
            Ok(pixels.chunks_exact(4).map(|pixel| pixel[0]).collect())
        }
        _ => Err(Error::Invalid("unsupported layer PNG color type".into())),
    }
}

pub(crate) fn preview_png(job: &PrintJob, size: (u32, u32)) -> Result<Vec<u8>> {
    let preview = crate::ctb::project_preview(&job.layers, job.resolution, size);
    let mut rgb = Vec::with_capacity(preview.len() * 3);
    for pixel in preview {
        let red = ((pixel >> 11) & 0x1F) as u8;
        let green = ((pixel >> 5) & 0x3F) as u8;
        let blue = (pixel & 0x1F) as u8;
        rgb.extend_from_slice(&[
            (red << 3) | (red >> 2),
            (green << 2) | (green >> 4),
            (blue << 3) | (blue >> 2),
        ]);
    }
    encode_png(size.0, size.1, png::ColorType::Rgb, &rgb)
}

pub(crate) fn milliseconds(value: f32, name: &str) -> Result<u32> {
    if !value.is_finite() || value < 0.0 {
        return Err(Error::Invalid(format!("invalid {name}")));
    }
    let milliseconds = f64::from(value) * 1000.0;
    if milliseconds > f64::from(u32::MAX) {
        return Err(Error::Invalid(format!("{name} exceeds milliseconds range")));
    }
    Ok(milliseconds.round() as u32)
}

pub(crate) fn parse_f32(value: &str, name: &str) -> Result<f32> {
    let value = value
        .trim()
        .trim_matches(|character: char| {
            character.is_whitespace()
                || matches!(character, ')' | '(' | 'p' | 'x' | 'm' | 'n' | 's' | '/')
        })
        .parse::<f32>()
        .map_err(|_| Error::Invalid(format!("invalid {name}")))?;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Invalid(format!("invalid {name}")))
    }
}

pub(crate) fn parse_u32(value: &str, name: &str) -> Result<u32> {
    value
        .trim()
        .trim_matches(|character: char| {
            character.is_whitespace()
                || matches!(character, ')' | '(' | 'p' | 'x' | 'm' | 'n' | 's' | '/')
        })
        .parse::<u32>()
        .map_err(|_| Error::Invalid(format!("invalid {name}")))
}

pub(crate) fn checked_layer_count(
    count: usize,
    archive_entries: usize,
    format: &str,
) -> Result<()> {
    if count == 0 || count > MAX_LAYERS || count > archive_entries {
        return Err(Error::Invalid(format!(
            "invalid {format} layer count {count}"
        )));
    }
    Ok(())
}
