//! SparkMaker Original WOW text container and packed bitmap codec.
//!
//! A layer is introduced by `;L:n;`, followed by relative Z moves and a `{{`
//! marker. The image is column-major, eight vertical pixels per byte, and ends
//! at `}}`. Original files store an 854x480 image rotated into the printer's
//! 480x854 portrait coordinate system.

use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use std::io::Write;

pub const RESOLUTION: (u32, u32) = (480, 854);
pub const DISPLAY_MM: (f32, f32) = (55.44, 98.673);
pub const BUILD_HEIGHT_MM: f32 = 125.0;
pub const PACKED_RESOLUTION: (u32, u32) = (854, 480);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Profile {
    Original,
    Fhd,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Packing {
    Columns,
    ColumnsRotated,
}

impl Profile {
    fn packed_resolution(self) -> (u32, u32) {
        match self {
            Self::Original => PACKED_RESOLUTION,
            Self::Fhd => crate::fhd::PACKED_RESOLUTION,
        }
    }

    fn resolution(self) -> (u32, u32) {
        match self {
            Self::Original => RESOLUTION,
            Self::Fhd => crate::fhd::RESOLUTION,
        }
    }

    fn packing(self) -> Packing {
        match self {
            Self::Original => Packing::ColumnsRotated,
            Self::Fhd => Packing::Columns,
        }
    }

    fn machine_name(self) -> &'static str {
        match self {
            Self::Original => "SparkMaker Original",
            Self::Fhd => "SparkMaker FHD",
        }
    }

    fn display_mm(self) -> (f32, f32) {
        match self {
            Self::Original => DISPLAY_MM,
            Self::Fhd => crate::fhd::DISPLAY_MM,
        }
    }
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

fn pixel_count(dimensions: (u32, u32)) -> Result<usize> {
    let count = dimensions
        .0
        .checked_mul(dimensions.1)
        .filter(|count| *count > 0)
        .ok_or_else(|| invalid("packed image dimensions overflow or are zero"))?;
    usize::try_from(count).map_err(|_| invalid("packed image dimensions exceed usize"))
}

fn packed_len(dimensions: (u32, u32)) -> Result<usize> {
    if dimensions.1 == 0 || dimensions.1 % 8 != 0 {
        return Err(invalid(
            "packed image height must be a non-zero multiple of eight",
        ));
    }
    let pixels = pixel_count(dimensions)?;
    pixels
        .checked_div(8)
        .filter(|_| pixels % 8 == 0)
        .ok_or_else(|| invalid("packed image size is not byte aligned"))
}

pub(crate) fn encode_packed(
    pixels: &[u8],
    packed_dimensions: (u32, u32),
    rotated: bool,
) -> Result<Vec<u8>> {
    let expected = if rotated {
        pixel_count((packed_dimensions.1, packed_dimensions.0))?
    } else {
        pixel_count(packed_dimensions)?
    };
    if pixels.len() != expected {
        return Err(invalid(format!(
            "packed image has {} pixels, expected {expected}",
            pixels.len()
        )));
    }
    let (width, height) = (packed_dimensions.0 as usize, packed_dimensions.1 as usize);
    let mut packed = vec![0u8; packed_len(packed_dimensions)?];
    for packed_x in 0..width {
        for packed_y in 0..height {
            let source = if rotated {
                (width - 1 - packed_x) * height + packed_y
            } else {
                packed_y * width + packed_x
            };
            if pixels[source] > 127 {
                packed[packed_x * (height / 8) + packed_y / 8] |= 1 << (packed_y % 8);
            }
        }
    }
    Ok(packed)
}

pub(crate) fn decode_packed(
    packed: &[u8],
    packed_dimensions: (u32, u32),
    rotated: bool,
) -> Result<Vec<u8>> {
    let expected = packed_len(packed_dimensions)?;
    if packed.len() != expected {
        return Err(invalid(format!(
            "packed image has {} bytes, expected {expected}",
            packed.len()
        )));
    }
    let (width, height) = (packed_dimensions.0 as usize, packed_dimensions.1 as usize);
    let output_dimensions = if rotated {
        (height, width)
    } else {
        (width, height)
    };
    let mut pixels = vec![0u8; output_dimensions.0 * output_dimensions.1];
    for packed_x in 0..width {
        for packed_y in 0..height {
            if packed[packed_x * (height / 8) + packed_y / 8] & (1 << (packed_y % 8)) != 0 {
                let target = if rotated {
                    (width - 1 - packed_x) * height + packed_y
                } else {
                    packed_y * width + packed_x
                };
                pixels[target] = 255;
            }
        }
    }
    Ok(pixels)
}

fn validate_job(job: &PrintJob, profile: Profile) -> Result<()> {
    if job.layers.is_empty() {
        return Err(invalid(format!(
            "{} output requires at least one layer",
            profile.machine_name()
        )));
    }
    if job.anti_alias_level != 1 {
        return Err(invalid(
            "SparkMaker packed images support anti-alias level 1 only",
        ));
    }
    if job.resolution != profile.resolution() {
        return Err(invalid(format!(
            "{} requires {}x{} layers, received {}x{}",
            profile.machine_name(),
            profile.resolution().0,
            profile.resolution().1,
            job.resolution.0,
            job.resolution.1
        )));
    }
    let mut previous_z = 0.0;
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if (layer.image.width, layer.image.height) != job.resolution {
            return Err(invalid(format!(
                "layer {index} dimensions do not match the SparkMaker profile"
            )));
        }
        let height = layer.height_mm(previous_z);
        if !height.is_finite()
            || height <= 0.0
            || !layer.params.exposure_s.is_finite()
            || layer.params.exposure_s < 0.0
            || !layer.params.lift_height_mm.is_finite()
            || layer.params.lift_height_mm < 0.0
            || layer.params.lift_height_mm <= height
            || !layer.params.lift_speed_mm_min.is_finite()
            || layer.params.lift_speed_mm_min <= 0.0
            || !layer.params.retract_speed_mm_min.is_finite()
            || layer.params.retract_speed_mm_min <= 0.0
            || layer.params.light_pwm > 255
        {
            return Err(invalid(format!(
                "layer {index} has invalid packed-file motion or exposure parameters"
            )));
        }
        previous_z = layer.z_mm;
    }
    Ok(())
}

pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    write_profile(job, Profile::Original)
}

pub(crate) fn write_profile(job: &PrintJob, profile: Profile) -> Result<Vec<u8>> {
    validate_job(job, profile)?;
    let packed_dimensions = profile.packed_resolution();
    let mut output = Vec::new();
    write!(
        output,
        "G21;\nG91;\nM17;\nM106 S0;\nG28 Z0;\n;W:{};\n;H:{};\n",
        packed_dimensions.0, packed_dimensions.1
    )?;
    let mut previous_z = 0.0;
    for (index, layer) in job.layers.iter().enumerate() {
        let height = layer.height_mm(previous_z);
        let down = height - layer.params.lift_height_mm;
        write!(
            output,
            ";L:{index};\nM106 S0;\nG1 Z{} F{};\nG1 Z{down} F{};\n",
            layer.params.lift_height_mm,
            layer.params.lift_speed_mm_min,
            layer.params.retract_speed_mm_min
        )?;
        output.write_all(b"{{\n")?;
        output.write_all(&encode_packed(
            &layer.image.pixels.to_vec(),
            packed_dimensions,
            profile.packing() == Packing::ColumnsRotated,
        )?)?;
        write!(
            output,
            "\n}}}}\nM106 S{};\nG4 S{};\n",
            layer.params.light_pwm, layer.params.exposure_s
        )?;
        previous_z = layer.z_mm;
    }
    output.write_all(b"M106 S0;\nG1 Z20.0;\nG4 S300;\nM18;\n")?;
    Ok(output)
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    read_profile(data, Profile::Original)
}

#[derive(Default)]
struct PendingLayer {
    up: f32,
    down: f32,
    lift_speed: f32,
    retract_speed: f32,
}

fn next_line<'a>(data: &'a [u8], position: &mut usize) -> Result<Option<&'a str>> {
    if *position == data.len() {
        return Ok(None);
    }
    let start = *position;
    let end = data[start..]
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(data.len(), |relative| start + relative);
    *position = if end < data.len() { end + 1 } else { end };
    let line = std::str::from_utf8(&data[start..end])
        .map_err(|_| invalid("WOW G-code is not valid ASCII/UTF-8"))?;
    Ok(Some(line.strip_suffix('\r').unwrap_or(line)))
}

fn parse_u32_comment(line: &str, prefix: &str) -> Result<u32> {
    line.strip_prefix(prefix)
        .and_then(|value| value.strip_suffix(';'))
        .ok_or_else(|| invalid("malformed WOW dimension comment"))?
        .parse()
        .map_err(|_| invalid("WOW dimension does not fit u32"))
}

fn parse_move(line: &str) -> Result<Option<(f32, f32)>> {
    if !line.starts_with("G1 ") {
        return Ok(None);
    }
    let mut z = None;
    let mut speed = None;
    for token in line.split_whitespace().skip(1) {
        let token = token.strip_suffix(';').unwrap_or(token);
        if let Some(value) = token.strip_prefix('Z') {
            z = Some(
                value
                    .parse::<f32>()
                    .map_err(|_| invalid("invalid WOW Z move"))?,
            );
        } else if let Some(value) = token.strip_prefix('F') {
            speed = Some(
                value
                    .parse::<f32>()
                    .map_err(|_| invalid("invalid WOW move speed"))?,
            );
        }
    }
    match (z, speed) {
        (Some(z), Some(speed)) if z.is_finite() && speed.is_finite() && speed > 0.0 => {
            Ok(Some((z, speed)))
        }
        (Some(_), Some(_)) => Err(invalid("invalid WOW move values")),
        _ => Err(invalid("WOW layer move requires Z and F values")),
    }
}

fn parameter(line: &str, command: &str, name: char) -> Result<f32> {
    if !line.starts_with(command) {
        return Err(invalid(format!("expected WOW {command} command")));
    }
    line.split_whitespace()
        .skip(1)
        .find_map(|token| token.strip_suffix(';').unwrap_or(token).strip_prefix(name))
        .ok_or_else(|| invalid(format!("WOW {command} command has no {name} parameter")))?
        .parse()
        .map_err(|_| invalid(format!("invalid WOW {command} parameter")))
}

pub(crate) fn read_profile(data: &[u8], profile: Profile) -> Result<PrintJob> {
    let mut position = 0;
    let mut dimensions = (None, None);
    let mut layers = Vec::new();
    let mut pending: Option<PendingLayer> = None;
    while let Some(line) = next_line(data, &mut position)? {
        if line.starts_with(";W:") {
            if dimensions.0.is_some() {
                return Err(invalid("duplicate WOW width declaration"));
            }
            dimensions.0 = Some(parse_u32_comment(line, ";W:")?);
            continue;
        }
        if line.starts_with(";H:") {
            if dimensions.1.is_some() {
                return Err(invalid("duplicate WOW height declaration"));
            }
            dimensions.1 = Some(parse_u32_comment(line, ";H:")?);
            continue;
        }
        if line.starts_with(";L:") {
            if pending.is_some() {
                return Err(invalid("WOW layer started before its image was complete"));
            }
            let index = parse_u32_comment(line, ";L:")? as usize;
            if index != layers.len() {
                return Err(invalid("WOW layer indices are not contiguous from zero"));
            }
            pending = Some(PendingLayer::default());
            continue;
        }
        if let Some(current) = pending.as_mut() {
            if let Some((distance, speed)) = parse_move(line)? {
                if distance >= 0.0 {
                    current.up = distance;
                    current.lift_speed = speed;
                } else {
                    current.down = distance;
                    current.retract_speed = speed;
                }
                continue;
            }
        }
        if line != "{{" {
            continue;
        }
        let current = pending
            .take()
            .ok_or_else(|| invalid("WOW image has no layer declaration"))?;
        let packed_dimensions = match dimensions {
            (Some(width), Some(height)) => (width, height),
            _ => return Err(invalid("WOW image has no width and height declarations")),
        };
        if packed_dimensions != profile.packed_resolution() {
            return Err(invalid(format!(
                "{} requires packed dimensions {}x{}, received {}x{}",
                profile.machine_name(),
                profile.packed_resolution().0,
                profile.packed_resolution().1,
                packed_dimensions.0,
                packed_dimensions.1
            )));
        }
        let byte_count = packed_len(packed_dimensions)?;
        let end = position
            .checked_add(byte_count)
            .filter(|end| *end <= data.len())
            .ok_or_else(|| invalid("truncated WOW packed image"))?;
        let pixels = decode_packed(
            &data[position..end],
            packed_dimensions,
            profile.packing() == Packing::ColumnsRotated,
        )?;
        position = end;
        if next_line(data, &mut position)? != Some("")
            || next_line(data, &mut position)? != Some("}}")
        {
            return Err(invalid("WOW packed image is missing its closing marker"));
        }
        let illumination_line = next_line(data, &mut position)?
            .ok_or_else(|| invalid("truncated WOW illumination command"))?;
        let exposure_line = next_line(data, &mut position)?
            .ok_or_else(|| invalid("truncated WOW exposure command"))?;
        let illumination = parameter(illumination_line, "M106", 'S')?;
        let exposure = parameter(exposure_line, "G4", 'S')?;
        if !illumination.is_finite()
            || !(0.0..=255.0).contains(&illumination)
            || !exposure.is_finite()
            || exposure < 0.0
        {
            return Err(invalid("invalid WOW illumination or exposure value"));
        }
        let thickness = ((current.up + current.down) * 100_000.0).round() / 100_000.0;
        if !thickness.is_finite() || thickness <= 0.0 {
            return Err(invalid(
                "WOW layer moves do not describe positive thickness",
            ));
        }
        let previous_z = layers.last().map_or(0.0, |layer: &Layer| layer.z_mm);
        layers.push(Layer {
            image: LayerImage {
                width: profile.resolution().0,
                height: profile.resolution().1,
                pixels: pixels.into(),
            },
            z_mm: ((previous_z + thickness) * 100_000.0).round() / 100_000.0,
            params: LayerParams {
                exposure_s: exposure,
                lift_height_mm: current.up,
                lift_speed_mm_min: current.lift_speed,
                retract_speed_mm_min: current.retract_speed,
                light_pwm: illumination.round() as u16,
                ..LayerParams::default()
            },
        });
    }
    if pending.is_some() {
        return Err(invalid("truncated WOW layer"));
    }
    let first = layers
        .first()
        .ok_or_else(|| invalid("WOW file contains no layers"))?;
    let bottom = first.params;
    let normal = layers.last().map_or(bottom, |layer| layer.params);
    let differing_bottom_layers = layers
        .iter()
        .take_while(|layer| {
            layer.params.exposure_s != normal.exposure_s
                || layer.params.light_pwm != normal.light_pwm
        })
        .count() as u32;
    let bottom_layers = if differing_bottom_layers == 0 {
        1
    } else {
        differing_bottom_layers
    };
    let layer_height_mm = first.z_mm;
    Ok(PrintJob {
        machine_name: profile.machine_name().into(),
        resolution: profile.resolution(),
        display_mm: profile.display_mm(),
        machine_z_mm: BUILD_HEIGHT_MM,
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_job(resolution: (u32, u32)) -> PrintJob {
        let normal = LayerParams {
            exposure_s: 2.5,
            lift_height_mm: 5.0,
            lift_speed_mm_min: 25.0,
            retract_speed_mm_min: 80.0,
            light_off_delay_s: 0.0,
            light_pwm: 255,
            ..LayerParams::default()
        };
        let bottom = LayerParams {
            exposure_s: 30.0,
            light_pwm: 240,
            ..normal
        };
        let mut layers = Vec::new();
        for index in 0..2 {
            let mut image = LayerImage::new(resolution.0, resolution.1);
            let width = resolution.0 as usize;
            let height = resolution.1 as usize;
            for y in 0..height {
                for x in 0..width {
                    if (x * 17 + y * 31 + index * 13) % 97 < 13 {
                        image.pixels[y * width + x] = if (x + y) % 3 == 0 { 128 } else { 255 };
                    }
                }
            }
            layers.push(Layer {
                image,
                z_mm: (index + 1) as f32 * 0.05,
                params: if index == 0 { bottom } else { normal },
            });
        }
        PrintJob {
            machine_name: "SparkMaker".into(),
            resolution,
            display_mm: DISPLAY_MM,
            machine_z_mm: BUILD_HEIGHT_MM,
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
            layers,
        }
    }

    fn expected_pixels(layer: &Layer) -> Vec<u8> {
        layer
            .image
            .pixels
            .to_vec()
            .into_iter()
            .map(|pixel| if pixel > 127 { 255 } else { 0 })
            .collect()
    }

    fn payload_range(data: &[u8]) -> (usize, usize) {
        let start = data
            .windows(3)
            .position(|window| window == b"{{\n")
            .unwrap()
            + 3;
        let length = packed_len(PACKED_RESOLUTION).unwrap();
        (start, start + length)
    }

    #[test]
    fn packed_column_vectors_have_exact_bits() {
        let mut pixels = vec![0; 16];
        pixels[0] = 255;
        pixels[14] = 255;
        pixels[3] = 255;
        let packed = encode_packed(&pixels, (2, 8), false).unwrap();
        assert_eq!(packed, [0x81, 0x02]);
        assert_eq!(decode_packed(&packed, (2, 8), false).unwrap(), pixels);

        let mut portrait = vec![0; 16];
        portrait[0] = 255;
        portrait[2 * 8 - 1] = 255;
        let packed = encode_packed(&portrait, (2, 8), true).unwrap();
        assert_eq!(packed, [0x80, 0x01]);
        assert_eq!(decode_packed(&packed, (2, 8), true).unwrap(), portrait);
    }

    #[test]
    fn long_packed_runs_and_thresholds_round_trip() {
        let all_lit = vec![255; 64 * 64];
        let packed = encode_packed(&all_lit, (64, 64), false).unwrap();
        assert_eq!(packed, vec![0xFF; 512]);
        assert_eq!(decode_packed(&packed, (64, 64), false).unwrap(), all_lit);
        let mut thresholds = vec![127; 64 * 64];
        thresholds[0] = 128;
        let packed = encode_packed(&thresholds, (64, 64), false).unwrap();
        let decoded = decode_packed(&packed, (64, 64), false).unwrap();
        assert_eq!(decoded[0], 255);
        assert!(decoded[1..].iter().all(|pixel| *pixel == 0));
    }

    #[test]
    fn original_full_resolution_has_known_framing_rotation_and_round_trip() {
        let mut job = sample_job(RESOLUTION);
        job.layers[0].image.pixels.to_vec();
        job.layers[0].image.pixels = vec![0; RESOLUTION.0 as usize * RESOLUTION.1 as usize].into();
        job.layers[0].image.pixels[0] = 255;
        job.layers[0].image.pixels[RESOLUTION.0 as usize * RESOLUTION.1 as usize - 1] = 255;
        let bytes = write(&job).unwrap();
        assert!(
            bytes.starts_with(b"G21;\nG91;\nM17;\nM106 S0;\nG28 Z0;\n;W:854;\n;H:480;\n;L:0;\n")
        );
        let (start, end) = payload_range(&bytes);
        assert_eq!(end - start, 51_240);
        assert_eq!(bytes[start + 51_180] & 1, 1);
        assert_eq!(bytes[start + 59] & 0x80, 0x80);
        assert_eq!(&bytes[end..end + 3], b"\n}}");
        let decoded = read(&bytes).unwrap();
        assert_eq!(decoded.resolution, RESOLUTION);
        assert_eq!(decoded.display_mm, DISPLAY_MM);
        assert_eq!(decoded.layers.len(), 2);
        assert_eq!(decoded.bottom.exposure_s, 30.0);
        assert_eq!(decoded.normal.exposure_s, 2.5);
        assert_eq!(decoded.bottom.light_pwm, 240);
        for (actual, expected) in decoded.layers.iter().zip(&job.layers) {
            assert_eq!(actual.image.pixels.to_vec(), expected_pixels(expected));
            assert_eq!(actual.z_mm, expected.z_mm);
            assert_eq!(actual.params.lift_height_mm, expected.params.lift_height_mm);
            assert_eq!(actual.params.lift_speed_mm_min, 25.0);
            assert_eq!(actual.params.retract_speed_mm_min, 80.0);
            assert_eq!(actual.params.exposure_s, expected.params.exposure_s);
        }
    }

    #[test]
    fn fhd_full_resolution_has_native_orientation_and_round_trip() {
        let mut job = sample_job(crate::fhd::RESOLUTION);
        job.display_mm = crate::fhd::DISPLAY_MM;
        let count = crate::fhd::RESOLUTION.0 as usize * crate::fhd::RESOLUTION.1 as usize;
        job.layers[0].image.pixels = vec![0; count].into();
        job.layers[0].image.pixels[0] = 255;
        job.layers[0].image.pixels[count - 1] = 255;
        let bytes = crate::fhd::write(&job).unwrap();
        assert!(bytes.starts_with(b"G21;\nG91;\nM17;\nM106 S0;\nG28 Z0;\n;W:1920;\n;H:1080;\n"));
        let start = bytes
            .windows(3)
            .position(|window| window == b"{{\n")
            .unwrap()
            + 3;
        assert_eq!(bytes[start] & 1, 1);
        assert_eq!(bytes[start + 259_199] & 0x80, 0x80);
        let decoded = crate::fhd::read(&bytes).unwrap();
        assert_eq!(decoded.resolution, crate::fhd::RESOLUTION);
        assert_eq!(decoded.display_mm, crate::fhd::DISPLAY_MM);
        assert_eq!(decoded.layers.len(), 2);
        for (actual, expected) in decoded.layers.iter().zip(&job.layers) {
            assert_eq!(actual.image.pixels.to_vec(), expected_pixels(expected));
            assert_eq!(actual.z_mm, expected.z_mm);
        }
    }

    #[test]
    fn bottom_layer_run_is_recovered_from_exposures() {
        let mut job = sample_job(RESOLUTION);
        let template = job.layers[1].clone();
        job.layers = (0..4)
            .map(|index| {
                let mut layer = template.clone();
                layer.z_mm = (index + 1) as f32 * 0.05;
                layer.params = if index < 3 { job.bottom } else { job.normal };
                layer
            })
            .collect();
        job.bottom_layers = 3;
        let decoded = read(&write(&job).unwrap()).unwrap();
        assert_eq!(decoded.bottom_layers, 3);
        assert_eq!(decoded.bottom.exposure_s, 30.0);
        assert_eq!(decoded.normal.exposure_s, 2.5);
    }

    #[test]
    fn rejects_zero_layers_wrong_resolution_and_bad_images() {
        let mut job = sample_job(RESOLUTION);
        job.layers.clear();
        assert!(write(&job).is_err());
        let mut job = sample_job(RESOLUTION);
        job.resolution = (8, 8);
        assert!(write(&job).is_err());
        let mut job = sample_job(RESOLUTION);
        job.anti_alias_level = 2;
        assert!(write(&job).is_err());
        let mut job = sample_job(RESOLUTION);
        job.layers[0].image.pixels = vec![0; 3].into();
        assert!(write(&job).is_err());
        let mut job = sample_job(RESOLUTION);
        job.layers[0].params.lift_height_mm = 0.01;
        assert!(write(&job).is_err());
        let mut job = sample_job(crate::fhd::RESOLUTION);
        job.layers[0].params.exposure_s = f32::NAN;
        assert!(crate::fhd::write(&job).is_err());
    }

    #[test]
    fn rejects_truncation_bad_markers_and_wrong_dimensions() {
        let bytes = write(&sample_job(RESOLUTION)).unwrap();
        let (start, end) = payload_range(&bytes);
        for length in [0, 20, start + 1, start + 100, end, end + 2, end + 4] {
            assert!(read(&bytes[..length]).is_err(), "length {length}");
        }
        let mut bad_marker = bytes.clone();
        bad_marker[end + 1] = b'X';
        assert!(read(&bad_marker).is_err());
        let mut bad_dimensions = bytes.clone();
        let width = bad_dimensions
            .windows(7)
            .position(|window| window == b";W:854;")
            .unwrap();
        bad_dimensions[width + 5] = b'5';
        assert!(read(&bad_dimensions).is_err());
        let duplicate = [b";W:854;\n".as_slice(), bytes.as_slice()].concat();
        assert!(read(&duplicate).is_err());
    }

    #[test]
    fn packed_codec_rejects_truncation_zero_and_overflow_dimensions() {
        assert!(decode_packed(&[0; 1], (2, 8), false).is_err());
        assert!(decode_packed(&[], (0, 8), false).is_err());
        assert!(decode_packed(&[], (2, 7), false).is_err());
        assert!(decode_packed(&[], (u32::MAX, 8), false).is_err());
        assert!(encode_packed(&[0; 2], (2, 8), false).is_err());
        assert!(read(b"G21;\n;W:4294967295;\n;H:8;\n").is_err());
    }
}
