//! EMAKE3D Galaxy 1 QDT text laser-path writer and reader.
//!
//! The public UVtools QDTFile implementation specifies version `019`, an
//! 8000x4000 raster, 800x400 thumbnails, vertical white runs, relative moves
//! within a column, absolute column changes, alternating-layer mirroring, and
//! an `FD` trailer containing only the layer count. The Galaxy profile uses a
//! transposed 4000x8000 raster, so this module rotates at the format boundary.
//! QDT carries no exposure or motion settings and thresholds pixels at 128.
//! <https://github.com/sn4k3/UVtools/blob/90b4382ccdc7ab48fe835f8945fc7175ad390db0/UVtools.Core/FileFormats/QDTFile.cs>

use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use std::fmt::Write as _;

const PROFILE_WIDTH: usize = 4000;
const PROFILE_HEIGHT: usize = 8000;
const QDT_WIDTH: usize = 8000;
const QDT_HEIGHT: usize = 4000;
const THUMB_WIDTH: usize = 800;
const THUMB_HEIGHT: usize = 400;
const SCALE: usize = 10;

pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    if job.resolution != (PROFILE_WIDTH as u32, PROFILE_HEIGHT as u32) {
        return Err(Error::Invalid(format!(
            "QDT requires the Galaxy 1 profile resolution {PROFILE_WIDTH}x{PROFILE_HEIGHT}, got {}x{}",
            job.resolution.0, job.resolution.1
        )));
    }
    if job.layers.is_empty() {
        return Err(Error::Invalid("QDT requires at least one layer".into()));
    }
    if job.anti_alias_level != 1 {
        return Err(Error::Invalid(
            "QDT supports binary layers only (anti-alias level 1)".into(),
        ));
    }
    let layer_height_um = layer_height_um(job.layer_height_mm)?;
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if layer.image.width != PROFILE_WIDTH as u32 || layer.image.height != PROFILE_HEIGHT as u32
        {
            return Err(Error::Invalid(format!(
                "QDT layer {index} dimensions {}x{} do not match {PROFILE_WIDTH}x{PROFILE_HEIGHT}",
                layer.image.width, layer.image.height
            )));
        }
    }

    let mut out = String::new();
    writeln!(
        out,
        "JieHe,{layer_height_um},{QDT_HEIGHT},{QDT_WIDTH},2,019,0,FA"
    )
    .expect("writing to String cannot fail");
    for (index, layer) in job.layers.iter().enumerate() {
        let mut raster = rotate_clockwise(&layer.image.pixels.to_vec());
        if index % 2 == 1 {
            mirror_horizontal(&mut raster, QDT_WIDTH, QDT_HEIGHT);
        }
        let thumbnail = thumbnail(&raster);
        writeln!(out, "{}", index + 1).expect("writing to String cannot fail");
        encode_runs(&mut out, &thumbnail, THUMB_WIDTH, THUMB_HEIGHT);
        out.push_str("FB\n");
        encode_runs(&mut out, &raster, QDT_WIDTH, QDT_HEIGHT);
        out.push_str("FC\n");
    }
    writeln!(out, "FD\n{}", job.layers.len()).expect("writing to String cannot fail");
    Ok(out.into_bytes())
}

pub fn is_qdt(data: &[u8]) -> bool {
    std::str::from_utf8(data)
        .ok()
        .and_then(|text| text.lines().next())
        .is_some_and(|header| header.split(',').nth(5) == Some("019"))
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    let text = std::str::from_utf8(data)
        .map_err(|_| Error::Invalid("QDT is not valid UTF-8 text".into()))?;
    let mut lines = text.lines();
    let layer_height_um = parse_header(
        lines
            .next()
            .ok_or_else(|| Error::Invalid("QDT file is empty".into()))?,
    )?;
    let layer_height_mm = layer_height_um as f32 / 1000.0;
    let normal = LayerParams::default();
    let mut layers = Vec::new();

    loop {
        let line = next_line(&mut lines, "layer number or FD")?;
        if line == "FD" {
            break;
        }
        let layer_number = parse_number::<u64>(line, "QDT layer number")?;
        if layer_number == 0 || layer_number != layers.len() as u64 + 1 {
            return Err(Error::Invalid(format!(
                "QDT expected layer {}, got {layer_number}",
                layers.len() + 1
            )));
        }

        let mut thumbnail = PathDecoder::new(THUMB_WIDTH, THUMB_HEIGHT, None);
        loop {
            let line = next_line(&mut lines, "thumbnail triplet or FB")?;
            if line == "FB" {
                break;
            }
            thumbnail.push(parse_triplet(line)?)?;
        }

        let mut pixels = vec![0_u8; QDT_WIDTH * QDT_HEIGHT];
        {
            let mut decoder = PathDecoder::new(QDT_WIDTH, QDT_HEIGHT, Some(pixels.as_mut_slice()));
            loop {
                let line = next_line(&mut lines, "print triplet or FC")?;
                if line == "FC" {
                    break;
                }
                decoder.push(parse_triplet(line)?)?;
            }
        }
        if layer_number % 2 == 0 {
            mirror_horizontal(&mut pixels, QDT_WIDTH, QDT_HEIGHT);
        }
        layers.push(Layer {
            image: LayerImage {
                width: PROFILE_WIDTH as u32,
                height: PROFILE_HEIGHT as u32,
                pixels: rotate_counterclockwise(&pixels).into(),
            },
            z_mm: layer_number as f32 * layer_height_mm,
            params: normal,
        });
    }

    let count = parse_number::<u64>(next_line(&mut lines, "QDT layer count")?, "QDT layer count")?;
    if count != layers.len() as u64 {
        return Err(Error::Invalid(format!(
            "QDT trailer declares {count} layers, decoded {}",
            layers.len()
        )));
    }
    if layers.is_empty() {
        return Err(Error::Invalid("QDT contains no layers".into()));
    }
    if lines.any(|line| !line.trim().is_empty()) {
        return Err(Error::Invalid("QDT has data after its trailer".into()));
    }

    Ok(PrintJob {
        machine_name: "EMAKE3D Galaxy 1".into(),
        resolution: (PROFILE_WIDTH as u32, PROFILE_HEIGHT as u32),
        display_mm: (200.0, 400.0),
        machine_z_mm: 400.0,
        layer_height_mm,
        bottom_layers: 0,
        bottom: normal,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Run {
    x: usize,
    start: usize,
    end: usize,
}

fn encode_runs(out: &mut String, pixels: &[u8], width: usize, height: usize) {
    let mut previous: Option<Run> = None;
    for current in white_runs(pixels, width, height) {
        if let Some(previous) = previous {
            if current.x == previous.x {
                writeln!(out, "{},{},0", current.x, current.start - previous.end)
                    .expect("writing to String cannot fail");
            } else {
                writeln!(out, "{},{},0", previous.x, previous.start)
                    .expect("writing to String cannot fail");
                writeln!(out, "{},{},0", current.x, current.start)
                    .expect("writing to String cannot fail");
            }
        } else {
            writeln!(out, "{},{},0", current.x, current.start)
                .expect("writing to String cannot fail");
        }
        writeln!(out, "{},{},1", current.x, current.end - current.start)
            .expect("writing to String cannot fail");
        previous = Some(current);
    }
    if let Some(previous) = previous {
        writeln!(out, "{},{},0", previous.x, previous.end).expect("writing to String cannot fail");
    }
}

fn white_runs(pixels: &[u8], width: usize, height: usize) -> impl Iterator<Item = Run> + '_ {
    (0..width).flat_map(move |x| {
        let mut runs = Vec::new();
        let mut start = None;
        for y in 0..=height {
            let white = y < height && pixels[y * width + x] >= 128;
            match (start, white) {
                (None, true) => start = Some(y),
                (Some(start_y), false) => {
                    runs.push(Run {
                        x,
                        start: start_y,
                        end: y,
                    });
                    start = None;
                }
                _ => {}
            }
        }
        runs
    })
}

struct PathDecoder<'a> {
    width: usize,
    height: usize,
    cursor: Option<(usize, usize)>,
    pending_zeros: Vec<(usize, usize)>,
    pixels: Option<&'a mut [u8]>,
}

impl<'a> PathDecoder<'a> {
    fn new(width: usize, height: usize, pixels: Option<&'a mut [u8]>) -> Self {
        Self {
            width,
            height,
            cursor: None,
            pending_zeros: Vec::new(),
            pixels,
        }
    }

    fn push(&mut self, (x, y, laser): (usize, usize, u8)) -> Result<()> {
        if x >= self.width || y > self.height {
            return Err(Error::Invalid(format!(
                "QDT coordinate {x},{y} exceeds {}x{}",
                self.width, self.height
            )));
        }
        if laser == 0 {
            self.pending_zeros.push((x, y));
            if self.pending_zeros.len() > 2 {
                return Err(Error::Invalid(
                    "QDT has more than two positioning moves before a white run".into(),
                ));
            }
            return Ok(());
        }
        if y == 0 {
            return Err(Error::Invalid(
                "QDT white-run length must be positive".into(),
            ));
        }
        let start = match (self.cursor, self.pending_zeros.as_slice()) {
            (None, [zero]) => *zero,
            (Some((_, end_y)), [zero]) => (x, end_y + zero.1),
            (Some(_), [_, zero]) => *zero,
            _ => {
                return Err(Error::Invalid(
                    "QDT white run requires one relative or two absolute positioning moves".into(),
                ))
            }
        };
        if start.0 != x {
            return Err(Error::Invalid(
                "QDT white-run column does not match its positioning move".into(),
            ));
        }
        let end = start
            .1
            .checked_add(y)
            .filter(|end| *end <= self.height)
            .ok_or_else(|| Error::Invalid("QDT white run exceeds raster height".into()))?;
        if let Some(pixels) = self.pixels.as_deref_mut() {
            for row in start.1..end {
                pixels[row * self.width + x] = 255;
            }
        }
        self.cursor = Some((x, end));
        self.pending_zeros.clear();
        Ok(())
    }
}

fn layer_height_um(height_mm: f32) -> Result<u32> {
    if !height_mm.is_finite() || height_mm <= 0.0 {
        return Err(Error::Invalid(
            "QDT layer height must be finite and positive".into(),
        ));
    }
    let value = (f64::from(height_mm) * 1000.0).round();
    if value > f64::from(u32::MAX) {
        return Err(Error::Invalid(
            "QDT layer height exceeds u32 microns".into(),
        ));
    }
    Ok(value as u32)
}

fn parse_header(line: &str) -> Result<u32> {
    let fields: Vec<_> = line.split(',').collect();
    if fields.len() != 8 || fields[0] != "JieHe" {
        return Err(Error::Invalid("invalid QDT JieHe header".into()));
    }
    let layer_height = parse_number::<u32>(fields[1], "QDT layer height")?;
    if layer_height == 0 {
        return Err(Error::Invalid("QDT layer height is zero".into()));
    }
    let height = parse_number::<usize>(fields[2], "QDT raster height")?;
    let width = parse_number::<usize>(fields[3], "QDT raster width")?;
    if (width, height) != (QDT_WIDTH, QDT_HEIGHT) {
        return Err(Error::Invalid(format!(
            "QDT requires an {QDT_WIDTH}x{QDT_HEIGHT} raster, got {width}x{height}"
        )));
    }
    if fields[4] != "2" {
        return Err(Error::Invalid("QDT header field 5 must be 2".into()));
    }
    let version = parse_number::<u32>(fields[5], "QDT version")?;
    if version != 19 {
        return Err(Error::UnsupportedVersion(version));
    }
    if fields[6] != "0" || fields[7] != "FA" {
        return Err(Error::Invalid("QDT header must end in 0,FA".into()));
    }
    Ok(layer_height)
}

fn parse_triplet(line: &str) -> Result<(usize, usize, u8)> {
    let mut fields = line.split(',');
    let (Some(column), Some(length), Some(laser), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return Err(Error::Invalid(format!(
            "QDT triplet must be column,length,laser; got {line:?}"
        )));
    };
    let column = parse_number::<usize>(column, "QDT column")?;
    let length = parse_number::<usize>(length, "QDT run length")?;
    let laser = parse_number::<u8>(laser, "QDT laser flag")?;
    if laser > 1 {
        return Err(Error::Invalid("QDT laser flag must be 0 or 1".into()));
    }
    Ok((column, length, laser))
}

fn parse_number<T: std::str::FromStr>(value: &str, name: &str) -> Result<T> {
    value
        .parse()
        .map_err(|_| Error::Invalid(format!("invalid {name}: {value:?}")))
}

fn next_line<'a>(lines: &mut impl Iterator<Item = &'a str>, expected: &str) -> Result<&'a str> {
    lines
        .next()
        .ok_or_else(|| Error::Invalid(format!("QDT ended before {expected}")))
}

fn thumbnail(raster: &[u8]) -> Vec<u8> {
    let mut thumbnail = vec![0_u8; THUMB_WIDTH * THUMB_HEIGHT];
    for y in 0..THUMB_HEIGHT {
        for x in 0..THUMB_WIDTH {
            let mut sum = 0_u32;
            for source_y in y * SCALE..(y + 1) * SCALE {
                for source_x in x * SCALE..(x + 1) * SCALE {
                    sum += u32::from(raster[source_y * QDT_WIDTH + source_x]);
                }
            }
            if sum >= 128 * (SCALE * SCALE) as u32 {
                thumbnail[y * THUMB_WIDTH + x] = 255;
            }
        }
    }
    thumbnail
}

fn rotate_clockwise(source: &[u8]) -> Vec<u8> {
    let mut dest = vec![0_u8; source.len()];
    for y in 0..PROFILE_HEIGHT {
        for x in 0..PROFILE_WIDTH {
            dest[x * PROFILE_HEIGHT + (PROFILE_HEIGHT - 1 - y)] = source[y * PROFILE_WIDTH + x];
        }
    }
    dest
}

fn rotate_counterclockwise(source: &[u8]) -> Vec<u8> {
    let mut dest = vec![0_u8; source.len()];
    for y in 0..QDT_HEIGHT {
        for x in 0..QDT_WIDTH {
            dest[(QDT_WIDTH - 1 - x) * QDT_HEIGHT + y] = source[y * QDT_WIDTH + x];
        }
    }
    dest
}

fn mirror_horizontal(pixels: &mut [u8], width: usize, height: usize) {
    for row in pixels.chunks_exact_mut(width).take(height) {
        row.reverse();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job_with_layers(count: usize) -> PrintJob {
        let normal = LayerParams::default();
        PrintJob {
            machine_name: "EMAKE3D Galaxy 1".into(),
            resolution: (PROFILE_WIDTH as u32, PROFILE_HEIGHT as u32),
            display_mm: (200.0, 400.0),
            machine_z_mm: 400.0,
            layer_height_mm: 0.05,
            bottom_layers: 0,
            bottom: normal,
            normal,
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers: (0..count)
                .map(|index| Layer {
                    image: LayerImage::new(PROFILE_WIDTH as u32, PROFILE_HEIGHT as u32),
                    z_mm: (index + 1) as f32 * 0.05,
                    params: normal,
                })
                .collect(),
        }
    }

    #[test]
    fn path_encoding_uses_relative_runs_and_an_end_move() {
        let pixels = [255, 0, 0, 0, 255, 0];
        let mut encoded = String::new();
        encode_runs(&mut encoded, &pixels, 2, 3);
        assert_eq!(encoded, "0,0,0\n0,1,1\n0,1,0\n0,1,1\n0,3,0\n");
        let mut decoded = vec![0_u8; 6];
        let mut decoder = PathDecoder::new(2, 3, Some(decoded.as_mut_slice()));
        for line in encoded.lines() {
            decoder.push(parse_triplet(line).unwrap()).unwrap();
        }
        assert_eq!(decoded, [255, 0, 0, 0, 255, 0]);
    }

    #[test]
    fn galaxy_round_trip_preserves_binary_pixels_and_orientation() {
        let mut job = job_with_layers(2);
        for (index, layer) in job.layers.iter_mut().enumerate() {
            let pixels = layer.image.pixels.raw_mut();
            for y in 100 + index..120 + index {
                for x in 50..80 {
                    pixels[y * PROFILE_WIDTH + x] = 255;
                }
            }
            pixels[(500 + index) * PROFILE_WIDTH + 700] = 127;
            pixels[(600 + index) * PROFILE_WIDTH + 800] = 128;
        }

        let encoded = write(&job).unwrap();
        assert!(is_qdt(&encoded));
        let text = std::str::from_utf8(&encoded).unwrap();
        assert!(text.starts_with("JieHe,50,4000,8000,2,019,0,FA\n1\n"));
        assert!(text.ends_with("FD\n2\n"));
        let decoded = read(&encoded).unwrap();
        assert_eq!(decoded.resolution, job.resolution);
        assert_eq!(decoded.layer_height_mm, 0.05);
        assert_eq!(decoded.layers.len(), 2);
        for (source, decoded) in job.layers.iter().zip(&decoded.layers) {
            let source = source.image.pixels.to_vec();
            let actual = decoded.image.pixels.to_vec();
            for (index, actual) in actual.into_iter().enumerate() {
                assert_eq!(actual, if source[index] >= 128 { 255 } else { 0 });
            }
        }
    }

    #[test]
    fn reader_distinguishes_qdx_from_qdt() {
        let error = read(b"JieHe,50,4000,8000,2,030,0,FA\n").unwrap_err();
        assert!(matches!(error, Error::UnsupportedVersion(30)));
        assert!(!is_qdt(b"JieHe,50,4000,8000,2,030,0,FA\n"));
    }

    #[test]
    fn writer_rejects_wrong_resolution_and_empty_jobs() {
        let mut job = job_with_layers(0);
        assert!(write(&job)
            .unwrap_err()
            .to_string()
            .contains("at least one"));
        job.resolution = (8000, 4000);
        assert!(write(&job).unwrap_err().to_string().contains("resolution"));
    }
}
