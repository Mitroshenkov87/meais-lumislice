//! EMAKE3D Galaxy 1 QDX text laser-path writer and reader.
//!
//! QDX stores 8000x4000 raster columns as `(column, length, laser)` runs,
//! with a 800x400 thumbnail before each `FB` marker and print data between
//! `FB` and `FC`. The trailer is `FD`, then `layers|triplets + 2 * layers`.
//! The public Galaxy profile stores the transposed 4000x8000 orientation;
//! this module rotates at the format boundary. QDX carries no exposure or
//! motion settings, and pixels are thresholded at 128.

use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use std::fmt::Write as _;

const PROFILE_WIDTH: usize = 4000;
const PROFILE_HEIGHT: usize = 8000;
const QDX_WIDTH: usize = 8000;
const QDX_HEIGHT: usize = 4000;
const THUMB_WIDTH: usize = 800;
const THUMB_HEIGHT: usize = 400;
const SCALE: usize = 10;

/// Serialize a Galaxy 1 print job to QDX.
pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    if job.resolution != (PROFILE_WIDTH as u32, PROFILE_HEIGHT as u32) {
        return Err(Error::Invalid(format!(
            "QDX requires the Galaxy 1 profile resolution {PROFILE_WIDTH}x{PROFILE_HEIGHT}, got {}x{}",
            job.resolution.0, job.resolution.1
        )));
    }
    if job.layers.is_empty() {
        return Err(Error::Invalid("QDX requires at least one layer".into()));
    }
    if job.anti_alias_level != 1 {
        return Err(Error::Invalid(
            "QDX supports binary layers only (anti-alias level 1)".into(),
        ));
    }
    let layer_height_um = layer_height_um(job.layer_height_mm)?;
    for (index, layer) in job.layers.iter().enumerate() {
        layer.image.validate()?;
        if layer.image.width != PROFILE_WIDTH as u32 || layer.image.height != PROFILE_HEIGHT as u32
        {
            return Err(Error::Invalid(format!(
                "QDX layer {index} dimensions {}x{} do not match {PROFILE_WIDTH}x{PROFILE_HEIGHT}",
                layer.image.width, layer.image.height
            )));
        }
    }

    let mut out = String::new();
    writeln!(
        out,
        "JieHe,{layer_height_um},{QDX_HEIGHT},{QDX_WIDTH},2,030,0,FA"
    )
    .expect("writing to String cannot fail");
    let mut triplets = 0_u64;
    for (index, layer) in job.layers.iter().enumerate() {
        let mut raster = rotate_clockwise(&layer.image.pixels.to_vec());
        if index % 2 == 1 {
            mirror_horizontal(&mut raster, QDX_WIDTH, QDX_HEIGHT);
        }
        let thumbnail = thumbnail(&raster);

        writeln!(out, "{}", index + 1).expect("writing to String cannot fail");
        triplets = triplets
            .checked_add(encode_runs(&mut out, &thumbnail, THUMB_WIDTH, THUMB_HEIGHT))
            .ok_or_else(|| Error::Invalid("QDX triplet count overflow".into()))?;
        out.push_str("FB\n");
        triplets = triplets
            .checked_add(encode_runs(&mut out, &raster, QDX_WIDTH, QDX_HEIGHT))
            .ok_or_else(|| Error::Invalid("QDX triplet count overflow".into()))?;
        out.push_str("FC\n");
    }
    out.push_str("FD\n");
    let magic = triplets
        .checked_add(
            u64::try_from(job.layers.len())
                .ok()
                .and_then(|count| count.checked_mul(2))
                .ok_or_else(|| Error::Invalid("QDX layer count overflow".into()))?,
        )
        .ok_or_else(|| Error::Invalid("QDX trailer count overflow".into()))?;
    writeln!(out, "{}|{magic}", job.layers.len()).expect("writing to String cannot fail");
    Ok(out.into_bytes())
}

/// Read a QDX file into the orientation used by the Galaxy 1 profile.
pub fn read(data: &[u8]) -> Result<PrintJob> {
    let text = std::str::from_utf8(data)
        .map_err(|_| Error::Invalid("QDX is not valid UTF-8 text".into()))?;
    let mut lines = text.lines();
    let layer_height_um = parse_header(
        lines
            .next()
            .ok_or_else(|| Error::Invalid("QDX file is empty".into()))?,
    )?;
    let layer_height_mm = layer_height_um as f32 / 1000.0;
    let normal = LayerParams::default();
    let mut layers = Vec::new();
    let mut triplets = 0_u64;

    loop {
        let line = next_line(&mut lines, "layer number or FD")?;
        if line == "FD" {
            break;
        }
        let layer_number = parse_number::<u64>(line, "QDX layer number")?;
        if layer_number == 0 || layer_number != layers.len() as u64 + 1 {
            return Err(Error::Invalid(format!(
                "QDX expected layer {}, got {layer_number}",
                layers.len() + 1
            )));
        }

        let mut thumbnail = ColumnDecoder::new(THUMB_WIDTH, THUMB_HEIGHT, None);
        loop {
            let line = next_line(&mut lines, "thumbnail triplet or FB")?;
            if line == "FB" {
                break;
            }
            thumbnail.push(parse_triplet(line)?)?;
            triplets = increment_triplets(triplets)?;
        }
        thumbnail.finish()?;

        let mut pixels = vec![0_u8; QDX_WIDTH * QDX_HEIGHT];
        {
            let mut decoder =
                ColumnDecoder::new(QDX_WIDTH, QDX_HEIGHT, Some(pixels.as_mut_slice()));
            loop {
                let line = next_line(&mut lines, "print triplet or FC")?;
                if line == "FC" {
                    break;
                }
                decoder.push(parse_triplet(line)?)?;
                triplets = increment_triplets(triplets)?;
            }
            decoder.finish()?;
        }
        if layer_number % 2 == 0 {
            mirror_horizontal(&mut pixels, QDX_WIDTH, QDX_HEIGHT);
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

    let trailer = next_line(&mut lines, "QDX trailer")?;
    let mut fields = trailer.split('|');
    let (Some(count), Some(magic), None) = (fields.next(), fields.next(), fields.next()) else {
        return Err(Error::Invalid(
            "QDX trailer must be layers|triplet_magic".into(),
        ));
    };
    let count = parse_number::<u64>(count, "QDX trailer layer count")?;
    let magic = parse_number::<u64>(magic, "QDX trailer magic")?;
    if count != layers.len() as u64 {
        return Err(Error::Invalid(format!(
            "QDX trailer declares {count} layers, decoded {}",
            layers.len()
        )));
    }
    let expected_magic = triplets
        .checked_add(
            count
                .checked_mul(2)
                .ok_or_else(|| Error::Invalid("QDX trailer count overflow".into()))?,
        )
        .ok_or_else(|| Error::Invalid("QDX trailer count overflow".into()))?;
    if magic != expected_magic {
        return Err(Error::Invalid(format!(
            "QDX trailer magic is {magic}, expected {expected_magic}"
        )));
    }
    if layers.is_empty() {
        return Err(Error::Invalid("QDX contains no layers".into()));
    }
    if lines.any(|line| !line.trim().is_empty()) {
        return Err(Error::Invalid("QDX has data after its trailer".into()));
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

fn layer_height_um(height_mm: f32) -> Result<u32> {
    if !height_mm.is_finite() || height_mm <= 0.0 {
        return Err(Error::Invalid(
            "QDX layer height must be finite and positive".into(),
        ));
    }
    let value = (f64::from(height_mm) * 1000.0).round();
    if value > f64::from(u32::MAX) {
        return Err(Error::Invalid(
            "QDX layer height exceeds u32 microns".into(),
        ));
    }
    Ok(value as u32)
}

fn parse_header(line: &str) -> Result<u32> {
    let fields: Vec<_> = line.split(',').collect();
    if fields.len() != 8 || fields[0] != "JieHe" {
        return Err(Error::Invalid("invalid QDX JieHe header".into()));
    }
    let layer_height = parse_number::<u32>(fields[1], "QDX layer height")?;
    if layer_height == 0 {
        return Err(Error::Invalid("QDX layer height is zero".into()));
    }
    let height = parse_number::<usize>(fields[2], "QDX raster height")?;
    let width = parse_number::<usize>(fields[3], "QDX raster width")?;
    if (width, height) != (QDX_WIDTH, QDX_HEIGHT) {
        return Err(Error::Invalid(format!(
            "QDX requires an {QDX_WIDTH}x{QDX_HEIGHT} raster, got {width}x{height}"
        )));
    }
    if fields[4] != "2" {
        return Err(Error::Invalid("QDX header field 5 must be 2".into()));
    }
    let version = parse_number::<u32>(fields[5], "QDX version")?;
    if version != 30 {
        return Err(Error::UnsupportedVersion(version));
    }
    if fields[6] != "0" || fields[7] != "FA" {
        return Err(Error::Invalid("QDX header must end in 0,FA".into()));
    }
    Ok(layer_height)
}

fn parse_triplet(line: &str) -> Result<(usize, usize, u8)> {
    let mut fields = line.split(',');
    let (Some(column), Some(length), Some(laser), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return Err(Error::Invalid(format!(
            "QDX triplet must be column,length,laser; got {line:?}"
        )));
    };
    let column = parse_number::<usize>(column, "QDX column")?;
    let length = parse_number::<usize>(length, "QDX run length")?;
    let laser = parse_number::<u8>(laser, "QDX laser flag")?;
    if length == 0 || laser > 1 {
        return Err(Error::Invalid(format!(
            "QDX run length must be positive and laser flag 0 or 1; got {line:?}"
        )));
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
        .ok_or_else(|| Error::Invalid(format!("QDX ended before {expected}")))
}

fn increment_triplets(triplets: u64) -> Result<u64> {
    triplets
        .checked_add(1)
        .ok_or_else(|| Error::Invalid("QDX triplet count overflow".into()))
}

struct ColumnDecoder<'a> {
    width: usize,
    height: usize,
    column: Option<usize>,
    offset: usize,
    pixels: Option<&'a mut [u8]>,
}

impl<'a> ColumnDecoder<'a> {
    fn new(width: usize, height: usize, pixels: Option<&'a mut [u8]>) -> Self {
        Self {
            width,
            height,
            column: None,
            offset: 0,
            pixels,
        }
    }

    fn push(&mut self, (column, length, laser): (usize, usize, u8)) -> Result<()> {
        if column >= self.width {
            return Err(Error::Invalid(format!(
                "QDX column {column} exceeds width {}",
                self.width
            )));
        }
        if self.column != Some(column) {
            self.finish_column()?;
            if let Some(previous) = self.column {
                if column <= previous {
                    return Err(Error::Invalid(format!(
                        "QDX columns must increase; got {column} after {previous}"
                    )));
                }
            }
            self.column = Some(column);
            self.offset = 0;
        }
        let end = self
            .offset
            .checked_add(length)
            .filter(|end| *end <= self.height)
            .ok_or_else(|| {
                Error::Invalid(format!(
                    "QDX run in column {column} exceeds height {}",
                    self.height
                ))
            })?;
        if laser == 1 {
            if let Some(pixels) = self.pixels.as_deref_mut() {
                for y in self.offset..end {
                    pixels[y * self.width + column] = 255;
                }
            }
        }
        self.offset = end;
        Ok(())
    }

    fn finish_column(&self) -> Result<()> {
        if let Some(column) = self.column {
            if self.offset != self.height {
                return Err(Error::Invalid(format!(
                    "QDX column {column} covers {} rows, expected {}",
                    self.offset, self.height
                )));
            }
        }
        Ok(())
    }

    fn finish(&self) -> Result<()> {
        self.finish_column()
    }
}

fn encode_runs(out: &mut String, pixels: &[u8], width: usize, height: usize) -> u64 {
    let mut count = 0_u64;
    for x in 0..width {
        let mut start = 0;
        let mut laser = pixels[x] >= 128;
        for y in 1..=height {
            let next = (y < height).then(|| pixels[y * width + x] >= 128);
            if next == Some(laser) {
                continue;
            }
            let length = y - start;
            if length != height || laser {
                writeln!(out, "{x},{length},{}", u8::from(laser))
                    .expect("writing to String cannot fail");
                count += 1;
            }
            if let Some(next) = next {
                laser = next;
                start = y;
            }
        }
    }
    count
}

fn thumbnail(raster: &[u8]) -> Vec<u8> {
    let mut thumbnail = vec![0_u8; THUMB_WIDTH * THUMB_HEIGHT];
    for y in 0..THUMB_HEIGHT {
        for x in 0..THUMB_WIDTH {
            let mut sum = 0_u32;
            for source_y in y * SCALE..(y + 1) * SCALE {
                for source_x in x * SCALE..(x + 1) * SCALE {
                    sum += u32::from(raster[source_y * QDX_WIDTH + source_x]);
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
    for y in 0..QDX_HEIGHT {
        for x in 0..QDX_WIDTH {
            dest[(QDX_WIDTH - 1 - x) * QDX_HEIGHT + y] = source[y * QDX_WIDTH + x];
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
        let text = std::str::from_utf8(&encoded).unwrap();
        assert!(text.starts_with("JieHe,50,4000,8000,2,030,0,FA\n1\n"));
        assert!(text.contains("\nFD\n2|"));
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
    fn run_encoder_keeps_full_white_and_omits_blank_columns() {
        let pixels = [255, 0, 255, 0, 255, 0];
        let mut encoded = String::new();
        assert_eq!(encode_runs(&mut encoded, &pixels, 2, 3), 1);
        assert_eq!(encoded, "0,3,1\n");
    }

    #[test]
    fn reader_distinguishes_qdt_from_qdx() {
        let error = read(b"JieHe,50,4000,8000,2,019,0,FA\n").unwrap_err();
        assert!(matches!(error, Error::UnsupportedVersion(19)));
    }

    #[test]
    fn reader_rejects_zero_length_runs() {
        let error =
            read(b"JieHe,50,4000,8000,2,030,0,FA\n1\nFB\n0,0,1\nFC\nFD\n1|3\n").unwrap_err();
        assert!(error.to_string().contains("run length"));
    }

    #[test]
    fn reader_rejects_out_of_bounds_thumbnail_columns() {
        let error =
            read(b"JieHe,50,4000,8000,2,030,0,FA\n1\n800,1,1\nFB\nFC\nFD\n1|3\n").unwrap_err();
        assert!(error.to_string().contains("exceeds width"));
    }

    #[test]
    fn reader_rejects_truncated_columns() {
        let error =
            read(b"JieHe,50,4000,8000,2,030,0,FA\n1\nFB\n0,1,1\nFC\nFD\n1|3\n").unwrap_err();
        assert!(error.to_string().contains("covers 1 rows"));
    }

    #[test]
    fn reader_rejects_a_bad_trailer_magic() {
        let error = read(b"JieHe,50,4000,8000,2,030,0,FA\n1\nFB\nFC\nFD\n1|3\n").unwrap_err();
        assert!(error.to_string().contains("expected 2"));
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
