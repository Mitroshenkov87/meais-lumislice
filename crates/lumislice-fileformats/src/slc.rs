//! 3D Systems SLC 2.0 contour writer and reader.
//!
//! Contours follow the public format description at
//! <https://paulbourke.net/dataformats/slc/>. Raster layers are thresholded at
//! 128 and traced along pixel edges. The writer stores raster dimensions as
//! additional ASCII header fields so its output can be reconstructed at the
//! original resolution.

use crate::archive;
use lumislice_core::{Error, Layer, LayerImage, LayerParams, PrintJob, Result};
use std::collections::BTreeMap;
use std::fmt::Write as _;

const HEADER_TERMINATOR: &[u8] = b"\r\n\x1a";
const MAX_HEADER_BYTES: usize = 2048;
const RESERVED_BYTES: usize = 256;
const TERMINATOR_BOUNDARIES: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SamplingEntry {
    pub min_z_mm: f32,
    pub layer_thickness_mm: f32,
    pub line_width_compensation_mm: f32,
    pub reserved: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ContourLayer {
    pub min_z_mm: f32,
    pub boundaries: Vec<Vec<[f32; 2]>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SlcFile {
    pub resolution: (u32, u32),
    pub display_mm: (f32, f32),
    pub machine_z_mm: f32,
    pub sampling_table: Vec<SamplingEntry>,
    pub layers: Vec<ContourLayer>,
    pub top_z_mm: f32,
}

pub fn write(job: &PrintJob) -> Result<Vec<u8>> {
    write_contours(&from_job(job)?)
}

pub fn write_contours(file: &SlcFile) -> Result<Vec<u8>> {
    validate_file(file)?;
    let (min_x, max_x, min_y, max_y) = contour_extents(file);
    let first_z = file.layers[0].min_z_mm;
    let mut header = String::new();
    write!(
        header,
        "-SLCVER 2.0\r\n-UNIT MM\r\n-TYPE PART\r\n-PACKAGE MEAIS Lumislice\r\n-EXTENTS {min_x},{max_x} {min_y},{max_y} {first_z},{}\r\n-RESOLUTION {} {}\r\n-DISPLAY {} {}\r\n-MACHINEZ {}\r\n",
        file.top_z_mm,
        file.resolution.0,
        file.resolution.1,
        file.display_mm.0,
        file.display_mm.1,
        file.machine_z_mm
    )
    .expect("writing to String cannot fail");
    header.push_str("\r\n");
    let mut output = header.into_bytes();
    output.push(0x1a);
    if output.len() > MAX_HEADER_BYTES {
        return Err(invalid("SLC header exceeds 2048 bytes"));
    }
    output.extend_from_slice(&[0; RESERVED_BYTES]);
    output.push(file.sampling_table.len() as u8);
    for entry in &file.sampling_table {
        for value in [
            entry.min_z_mm,
            entry.layer_thickness_mm,
            entry.line_width_compensation_mm,
            entry.reserved,
        ] {
            output.extend_from_slice(&value.to_le_bytes());
        }
    }
    for layer in &file.layers {
        output.extend_from_slice(&layer.min_z_mm.to_le_bytes());
        output.extend_from_slice(
            &as_u32(layer.boundaries.len(), "SLC boundary count")?.to_le_bytes(),
        );
        for boundary in &layer.boundaries {
            output.extend_from_slice(&as_u32(boundary.len(), "SLC vertex count")?.to_le_bytes());
            output.extend_from_slice(&0_u32.to_le_bytes());
            for point in boundary {
                output.extend_from_slice(&point[0].to_le_bytes());
                output.extend_from_slice(&point[1].to_le_bytes());
            }
        }
    }
    output.extend_from_slice(&file.top_z_mm.to_le_bytes());
    output.extend_from_slice(&TERMINATOR_BOUNDARIES.to_le_bytes());
    Ok(output)
}

pub fn read(data: &[u8]) -> Result<PrintJob> {
    let file = read_contours(data)?;
    if file.resolution.0 == 0
        || file.resolution.1 == 0
        || !file.display_mm.0.is_finite()
        || file.display_mm.0 <= 0.0
        || !file.display_mm.1.is_finite()
        || file.display_mm.1 <= 0.0
        || !file.machine_z_mm.is_finite()
        || file.machine_z_mm <= 0.0
    {
        return Err(invalid(
            "SLC raster reconstruction requires RESOLUTION, DISPLAY, and MACHINEZ header fields",
        ));
    }
    let pixel_count = file
        .resolution
        .0
        .checked_mul(file.resolution.1)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|count| *count > 0 && *count <= 250_000_000)
        .ok_or_else(|| invalid("SLC raster dimensions overflow or exceed 250 megapixels"))?;
    let normal = LayerParams::default();
    let mut layers = Vec::new();
    for (index, contour) in file.layers.iter().enumerate() {
        let thickness = sampling_thickness(&file.sampling_table, contour.min_z_mm)?;
        let limit = file
            .layers
            .get(index + 1)
            .map_or(file.top_z_mm, |next| next.min_z_mm);
        let tolerance = thickness * 0.0001;
        let mut repeat_count = 0_usize;
        let mut z = contour.min_z_mm;
        while z < limit - tolerance {
            repeat_count = repeat_count
                .checked_add(1)
                .ok_or_else(|| invalid("SLC expanded layer count overflow"))?;
            z += thickness;
        }
        if layers.len().saturating_add(repeat_count) > archive::MAX_LAYERS {
            return Err(invalid("SLC expanded layer count exceeds 1000000"));
        }
        let pixels = rasterize(
            &contour.boundaries,
            file.resolution,
            file.display_mm,
            pixel_count,
        );
        for repeat in 0..repeat_count {
            layers.push(Layer {
                image: LayerImage {
                    width: file.resolution.0,
                    height: file.resolution.1,
                    pixels: pixels.clone().into(),
                },
                z_mm: contour.min_z_mm + (repeat + 1) as f32 * thickness,
                params: normal,
            });
        }
    }
    if layers.is_empty() {
        return Err(invalid("SLC contains no printable layers"));
    }
    Ok(PrintJob {
        machine_name: "Imported SLC contours".into(),
        resolution: file.resolution,
        display_mm: file.display_mm,
        machine_z_mm: file.machine_z_mm,
        layer_height_mm: file.sampling_table[0].layer_thickness_mm,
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

pub fn read_contours(data: &[u8]) -> Result<SlcFile> {
    let terminator = data
        .windows(HEADER_TERMINATOR.len())
        .position(|window| window == HEADER_TERMINATOR)
        .ok_or_else(|| invalid("SLC ASCII header terminator is missing"))?;
    let header_end = terminator + HEADER_TERMINATOR.len();
    if header_end > MAX_HEADER_BYTES {
        return Err(invalid("SLC header exceeds 2048 bytes"));
    }
    let header =
        std::str::from_utf8(&data[..terminator]).map_err(|_| invalid("SLC header is not ASCII"))?;
    if !header.is_ascii() {
        return Err(invalid("SLC header is not ASCII"));
    }
    if header_value(header, "-SLCVER") != Some("2.0") {
        return Err(invalid("SLC header must declare -SLCVER 2.0"));
    }
    let unit_scale = match header_value(header, "-UNIT") {
        Some("MM") => 1.0,
        Some("INCH") => 25.4,
        _ => return Err(invalid("SLC header must declare -UNIT MM or INCH")),
    };
    let reserved_end = header_end
        .checked_add(RESERVED_BYTES)
        .filter(|end| *end <= data.len())
        .ok_or_else(|| invalid("SLC reserved section is truncated"))?;
    let mut input = BinaryReader {
        data,
        position: reserved_end,
    };
    let sampling_count = input.u8()? as usize;
    if sampling_count == 0 {
        return Err(invalid("SLC sampling table is empty"));
    }
    let mut sampling_table = Vec::with_capacity(sampling_count);
    for _ in 0..sampling_count {
        let entry = SamplingEntry {
            min_z_mm: input.f32()? * unit_scale,
            layer_thickness_mm: input.f32()? * unit_scale,
            line_width_compensation_mm: input.f32()? * unit_scale,
            reserved: input.f32()?,
        };
        validate_sampling(entry)?;
        sampling_table.push(entry);
    }
    let mut layers = Vec::new();
    let top_z_mm = loop {
        let min_z_mm = input.f32()? * unit_scale;
        if !min_z_mm.is_finite() || min_z_mm < 0.0 {
            return Err(invalid("SLC layer has an invalid minimum Z"));
        }
        let boundary_count = input.u32()?;
        if boundary_count == TERMINATOR_BOUNDARIES {
            if layers.is_empty() {
                return Err(invalid("SLC contains no contour layers"));
            }
            break min_z_mm;
        }
        let boundary_count = boundary_count as usize;
        if boundary_count > input.remaining() / 8 {
            return Err(invalid("SLC boundary count exceeds the remaining data"));
        }
        let mut boundaries = Vec::with_capacity(boundary_count);
        for _ in 0..boundary_count {
            let vertex_count = input.u32()? as usize;
            let gaps = input.u32()?;
            if gaps != 0 {
                return Err(invalid("SLC PART boundaries must have zero gaps"));
            }
            if vertex_count < 4 || vertex_count > input.remaining() / 8 {
                return Err(invalid("SLC boundary has an invalid vertex count"));
            }
            let mut boundary = Vec::with_capacity(vertex_count);
            for _ in 0..vertex_count {
                let point = [input.f32()? * unit_scale, input.f32()? * unit_scale];
                if !point[0].is_finite() || !point[1].is_finite() {
                    return Err(invalid("SLC boundary contains a non-finite vertex"));
                }
                boundary.push(point);
            }
            if boundary.first() != boundary.last() || signed_area(&boundary).abs() <= f64::EPSILON {
                return Err(invalid("SLC boundary must be closed and have nonzero area"));
            }
            boundaries.push(boundary);
        }
        if layers
            .last()
            .is_some_and(|previous: &ContourLayer| previous.min_z_mm >= min_z_mm)
        {
            return Err(invalid("SLC contour layers must have ascending Z values"));
        }
        layers.push(ContourLayer {
            min_z_mm,
            boundaries,
        });
        if layers.len() > archive::MAX_LAYERS {
            return Err(invalid("SLC contour layer count exceeds 1000000"));
        }
    };
    if input.remaining() != 0 {
        return Err(invalid("SLC has data after its terminator layer"));
    }
    if top_z_mm <= layers.last().expect("nonempty").min_z_mm {
        return Err(invalid("SLC top Z must exceed the last contour Z"));
    }
    let resolution = match header_value(header, "-RESOLUTION") {
        Some(value) => {
            let mut fields = value.split_whitespace();
            let width = fields
                .next()
                .and_then(|value| value.parse::<u32>().ok())
                .ok_or_else(|| invalid("invalid SLC RESOLUTION width"))?;
            let height = fields
                .next()
                .and_then(|value| value.parse::<u32>().ok())
                .ok_or_else(|| invalid("invalid SLC RESOLUTION height"))?;
            if fields.next().is_some() {
                return Err(invalid("invalid SLC RESOLUTION field"));
            }
            (width, height)
        }
        None => (0, 0),
    };
    let display_mm = header_pair(header, "-DISPLAY", unit_scale)?.unwrap_or((0.0, 0.0));
    let machine_z_mm = header_value(header, "-MACHINEZ")
        .map(|value| {
            value
                .parse::<f32>()
                .map(|value| value * unit_scale)
                .map_err(|_| invalid("invalid SLC MACHINEZ field"))
        })
        .transpose()?
        .unwrap_or(0.0);
    Ok(SlcFile {
        resolution,
        display_mm,
        machine_z_mm,
        sampling_table,
        layers,
        top_z_mm,
    })
}

fn from_job(job: &PrintJob) -> Result<SlcFile> {
    archive::validate_job(job, "SLC")?;
    if !job.layer_height_mm.is_finite() || job.layer_height_mm <= 0.0 {
        return Err(invalid("SLC layer height must be finite and positive"));
    }
    let mut sampling_table: Vec<SamplingEntry> = Vec::new();
    let mut layers = Vec::with_capacity(job.layers.len());
    for (index, layer) in job.layers.iter().enumerate() {
        let measured_thickness = if index == 0 {
            job.layer_height_mm
        } else {
            layer.z_mm - job.layers[index - 1].z_mm
        };
        if !measured_thickness.is_finite() || measured_thickness <= 0.0 {
            return Err(invalid(format!(
                "SLC layer {index} has an invalid Z interval"
            )));
        }
        let thickness = if same_thickness(measured_thickness, job.layer_height_mm) {
            job.layer_height_mm
        } else {
            measured_thickness
        };
        let min_z_mm = if index == 0 {
            layer.z_mm - thickness
        } else {
            job.layers[index - 1].z_mm
        };
        if !min_z_mm.is_finite() || min_z_mm < 0.0 {
            return Err(invalid(format!(
                "SLC layer {index} has an invalid Z interval"
            )));
        }
        if sampling_table
            .last()
            .is_none_or(|entry| !same_thickness(entry.layer_thickness_mm, thickness))
        {
            if sampling_table.len() == u8::MAX as usize {
                return Err(invalid("SLC requires more than 255 sampling entries"));
            }
            sampling_table.push(SamplingEntry {
                min_z_mm,
                layer_thickness_mm: thickness,
                line_width_compensation_mm: 0.0,
                reserved: 0.0,
            });
        }
        layers.push(ContourLayer {
            min_z_mm,
            boundaries: trace_mask(&layer.image, job.resolution, job.display_mm),
        });
    }
    Ok(SlcFile {
        resolution: job.resolution,
        display_mm: job.display_mm,
        machine_z_mm: job.machine_z_mm,
        sampling_table,
        layers,
        top_z_mm: job.layers.last().expect("validated nonempty").z_mm,
    })
}

fn same_thickness(first: f32, second: f32) -> bool {
    (first - second).abs() <= 0.000001_f32.max(first.abs().max(second.abs()) * 0.00001)
}

fn validate_file(file: &SlcFile) -> Result<()> {
    if file.layers.is_empty() {
        return Err(invalid("SLC output requires at least one layer"));
    }
    if file.layers.len() > archive::MAX_LAYERS {
        return Err(invalid("SLC contour layer count exceeds 1000000"));
    }
    if file.sampling_table.is_empty() || file.sampling_table.len() > u8::MAX as usize {
        return Err(invalid("SLC sampling table must contain 1 to 255 entries"));
    }
    for entry in &file.sampling_table {
        validate_sampling(*entry)?;
    }
    if file.sampling_table[0].min_z_mm.to_bits() != file.layers[0].min_z_mm.to_bits() {
        return Err(invalid(
            "SLC first sampling entry must start at the first contour Z",
        ));
    }
    if !file.top_z_mm.is_finite() || file.top_z_mm <= file.layers.last().expect("nonempty").min_z_mm
    {
        return Err(invalid("SLC top Z must exceed the last contour Z"));
    }
    for (index, layer) in file.layers.iter().enumerate() {
        if !layer.min_z_mm.is_finite()
            || layer.min_z_mm < 0.0
            || index > 0 && layer.min_z_mm <= file.layers[index - 1].min_z_mm
        {
            return Err(invalid(
                "SLC contour layers must have ascending finite Z values",
            ));
        }
        for boundary in &layer.boundaries {
            if boundary.len() < 4
                || boundary.len() > u32::MAX as usize
                || boundary.first() != boundary.last()
                || boundary
                    .iter()
                    .flatten()
                    .any(|coordinate| !coordinate.is_finite())
                || signed_area(boundary).abs() <= f64::EPSILON
            {
                return Err(invalid(
                    "SLC boundaries must be finite, closed, and have nonzero area",
                ));
            }
        }
    }
    Ok(())
}

fn validate_sampling(entry: SamplingEntry) -> Result<()> {
    if !entry.min_z_mm.is_finite()
        || entry.min_z_mm < 0.0
        || !entry.layer_thickness_mm.is_finite()
        || entry.layer_thickness_mm <= 0.0
        || !entry.line_width_compensation_mm.is_finite()
        || !entry.reserved.is_finite()
    {
        return Err(invalid("SLC sampling table contains invalid values"));
    }
    Ok(())
}

fn contour_extents(file: &SlcFile) -> (f32, f32, f32, f32) {
    let mut points = file
        .layers
        .iter()
        .flat_map(|layer| layer.boundaries.iter())
        .flatten();
    let Some(first) = points.next() else {
        return (
            -file.display_mm.0 / 2.0,
            file.display_mm.0 / 2.0,
            -file.display_mm.1 / 2.0,
            file.display_mm.1 / 2.0,
        );
    };
    let mut extents = (first[0], first[0], first[1], first[1]);
    for point in points {
        extents.0 = extents.0.min(point[0]);
        extents.1 = extents.1.max(point[0]);
        extents.2 = extents.2.min(point[1]);
        extents.3 = extents.3.max(point[1]);
    }
    extents
}

fn trace_mask(
    image: &LayerImage,
    resolution: (u32, u32),
    display_mm: (f32, f32),
) -> Vec<Vec<[f32; 2]>> {
    let width = resolution.0 as usize;
    let height = resolution.1 as usize;
    let pixels = image.pixels.to_vec();
    let lit = |x: usize, y: usize| pixels[y * width + x] >= 128;
    let mut edges: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    let mut add_edge = |from: (u32, u32), to: (u32, u32)| {
        edges
            .entry(key(from.0, from.1))
            .or_default()
            .push(key(to.0, to.1));
    };
    let mut edge_count = 0_usize;
    for y in 0..height {
        for x in 0..width {
            if !lit(x, y) {
                continue;
            }
            let left = x as u32;
            let right = left + 1;
            let top = y as u32;
            let bottom = top + 1;
            if y == 0 || !lit(x, y - 1) {
                add_edge((left, top), (right, top));
                edge_count += 1;
            }
            if x + 1 == width || !lit(x + 1, y) {
                add_edge((right, top), (right, bottom));
                edge_count += 1;
            }
            if y + 1 == height || !lit(x, y + 1) {
                add_edge((right, bottom), (left, bottom));
                edge_count += 1;
            }
            if x == 0 || !lit(x - 1, y) {
                add_edge((left, bottom), (left, top));
                edge_count += 1;
            }
        }
    }
    let mut boundaries = Vec::new();
    while edges.values().any(|outgoing| !outgoing.is_empty()) {
        let start = *edges
            .iter()
            .find(|(_, outgoing)| !outgoing.is_empty())
            .expect("an outgoing edge remains")
            .0;
        let mut current = start;
        let mut incoming = None;
        let mut points = Vec::new();
        for _ in 0..edge_count {
            points.push(unkey(current));
            let outgoing = edges
                .get(&current)
                .expect("current vertex has an outgoing edge");
            let index = (0..outgoing.len())
                .min_by_key(|index| {
                    let next = unkey(outgoing[*index]);
                    let direction = direction(unkey(current), next);
                    incoming.map_or(direction, |previous| turn_rank(previous, direction))
                })
                .expect("at least one outgoing edge");
            let next = {
                let outgoing = edges.get_mut(&current).expect("outgoing edge list exists");
                outgoing.remove(index)
            };
            if edges.get(&current).is_some_and(Vec::is_empty) {
                edges.remove(&current);
            }
            let direction = direction(unkey(current), unkey(next));
            current = next;
            incoming = Some(direction);
            if current == start {
                break;
            }
        }
        if current != start {
            continue;
        }
        let points = simplify(points);
        if points.len() < 3 || grid_area(&points).abs() <= f64::EPSILON {
            continue;
        }
        let mut boundary: Vec<[f32; 2]> = points
            .into_iter()
            .map(|(x, y)| {
                [
                    ((f64::from(x) / f64::from(resolution.0) - 0.5) * f64::from(display_mm.0))
                        as f32,
                    ((f64::from(y) / f64::from(resolution.1) - 0.5) * f64::from(display_mm.1))
                        as f32,
                ]
            })
            .collect();
        boundary.push(boundary[0]);
        boundaries.push(boundary);
    }
    boundaries.sort_by(|left, right| {
        let left_exterior = signed_area(left) > 0.0;
        let right_exterior = signed_area(right) > 0.0;
        right_exterior
            .cmp(&left_exterior)
            .then_with(|| left[0][0].total_cmp(&right[0][0]))
            .then_with(|| left[0][1].total_cmp(&right[0][1]))
    });
    boundaries
}

fn simplify(points: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    let count = points.len();
    (0..count)
        .filter(|index| {
            let previous = points[(index + count - 1) % count];
            let current = points[*index];
            let next = points[(index + 1) % count];
            let first = (
                i64::from(current.0) - i64::from(previous.0),
                i64::from(current.1) - i64::from(previous.1),
            );
            let second = (
                i64::from(next.0) - i64::from(current.0),
                i64::from(next.1) - i64::from(current.1),
            );
            first.0 * second.1 - first.1 * second.0 != 0
        })
        .map(|index| points[index])
        .collect()
}

fn key(x: u32, y: u32) -> u64 {
    u64::from(x) << 32 | u64::from(y)
}

fn unkey(value: u64) -> (u32, u32) {
    ((value >> 32) as u32, value as u32)
}

fn direction(from: (u32, u32), to: (u32, u32)) -> usize {
    match (to.0.cmp(&from.0), to.1.cmp(&from.1)) {
        (std::cmp::Ordering::Greater, std::cmp::Ordering::Equal) => 0,
        (std::cmp::Ordering::Equal, std::cmp::Ordering::Greater) => 1,
        (std::cmp::Ordering::Less, std::cmp::Ordering::Equal) => 2,
        (std::cmp::Ordering::Equal, std::cmp::Ordering::Less) => 3,
        _ => unreachable!("SLC raster edges are axis-aligned and nonzero"),
    }
}

fn turn_rank(incoming: usize, outgoing: usize) -> usize {
    match (outgoing + 4 - incoming) % 4 {
        1 => 0,
        0 => 1,
        3 => 2,
        _ => 3,
    }
}

fn grid_area(points: &[(u32, u32)]) -> f64 {
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .take(points.len())
        .map(|(first, second)| {
            f64::from(first.0) * f64::from(second.1) - f64::from(second.0) * f64::from(first.1)
        })
        .sum::<f64>()
        / 2.0
}

fn signed_area(points: &[[f32; 2]]) -> f64 {
    points
        .windows(2)
        .map(|edge| {
            f64::from(edge[0][0]) * f64::from(edge[1][1])
                - f64::from(edge[1][0]) * f64::from(edge[0][1])
        })
        .sum::<f64>()
        / 2.0
}

fn sampling_thickness(table: &[SamplingEntry], z_mm: f32) -> Result<f32> {
    table
        .iter()
        .rev()
        .find(|entry| entry.min_z_mm <= z_mm)
        .or_else(|| table.first())
        .map(|entry| entry.layer_thickness_mm)
        .ok_or_else(|| invalid("SLC sampling table is empty"))
}

fn rasterize(
    boundaries: &[Vec<[f32; 2]>],
    resolution: (u32, u32),
    display_mm: (f32, f32),
    pixel_count: usize,
) -> Vec<u8> {
    let width = resolution.0 as usize;
    let height = resolution.1 as usize;
    let mut pixels = vec![0_u8; pixel_count];
    let mut intersections = Vec::new();
    for y in 0..height {
        let scan_y = ((y as f64 + 0.5) / height as f64 - 0.5) * f64::from(display_mm.1);
        intersections.clear();
        for boundary in boundaries {
            for edge in boundary.windows(2) {
                let first = edge[0];
                let second = edge[1];
                let first_y = f64::from(first[1]);
                let second_y = f64::from(second[1]);
                if (first_y <= scan_y && second_y > scan_y)
                    || (second_y <= scan_y && first_y > scan_y)
                {
                    let fraction = (scan_y - first_y) / (second_y - first_y);
                    intersections
                        .push(f64::from(first[0]) + fraction * f64::from(second[0] - first[0]));
                }
            }
        }
        intersections.sort_by(f64::total_cmp);
        for pair in intersections.chunks_exact(2) {
            let to_pixel = |x: f64| (x / f64::from(display_mm.0) + 0.5) * resolution.0 as f64;
            let start = (to_pixel(pair[0]) - 0.5).ceil().max(0.0) as usize;
            let end = (to_pixel(pair[1]) - 0.5).ceil().clamp(0.0, width as f64) as usize;
            if start < end {
                pixels[y * width + start..y * width + end].fill(255);
            }
        }
    }
    pixels
}

fn header_value<'a>(header: &'a str, key: &str) -> Option<&'a str> {
    header.lines().find_map(|line| {
        line.strip_prefix(key)
            .map(str::trim)
            .filter(|_| line[key.len()..].starts_with(char::is_whitespace))
    })
}

fn header_pair(header: &str, key: &str, scale: f32) -> Result<Option<(f32, f32)>> {
    let Some(value) = header_value(header, key) else {
        return Ok(None);
    };
    let mut fields = value.split_whitespace();
    let first = fields
        .next()
        .and_then(|value| value.parse::<f32>().ok())
        .ok_or_else(|| invalid(format!("invalid SLC {key} field")))?;
    let second = fields
        .next()
        .and_then(|value| value.parse::<f32>().ok())
        .ok_or_else(|| invalid(format!("invalid SLC {key} field")))?;
    if fields.next().is_some() {
        return Err(invalid(format!("invalid SLC {key} field")));
    }
    Ok(Some((first * scale, second * scale)))
}

fn as_u32(value: usize, name: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| invalid(format!("{name} exceeds u32::MAX")))
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

struct BinaryReader<'a> {
    data: &'a [u8],
    position: usize,
}

impl BinaryReader<'_> {
    fn remaining(&self) -> usize {
        self.data.len() - self.position
    }

    fn take(&mut self, count: usize) -> Result<&[u8]> {
        let end = self
            .position
            .checked_add(count)
            .filter(|end| *end <= self.data.len())
            .ok_or_else(|| invalid("SLC binary data is truncated"))?;
        let bytes = &self.data[self.position..end];
        self.position = end;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_job() -> PrintJob {
        let normal = LayerParams::default();
        let mut layers = Vec::new();
        for index in 0..2 {
            let mut image = LayerImage::new(12, 10);
            for y in 1..8 {
                for x in 1..10 {
                    if !(4..6).contains(&x) || !(3..5).contains(&y) {
                        image.pixels[y * 12 + x] = if (x + y) % 7 == 0 { 128 } else { 255 };
                    }
                }
            }
            if index == 1 {
                image.pixels[0] = 255;
            }
            layers.push(Layer {
                image,
                z_mm: (index + 1) as f32 * 0.05,
                params: normal,
            });
        }
        PrintJob {
            machine_name: "Phrozen Shuffle".into(),
            resolution: (12, 10),
            display_mm: (12.0, 10.0),
            machine_z_mm: 200.0,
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
            layers,
        }
    }

    #[test]
    fn contour_round_trip_preserves_layers_boundaries_and_binary_pixels() {
        let job = sample_job();
        let source = from_job(&job).unwrap();
        let bytes = write(&job).unwrap();
        assert!(bytes.starts_with(b"-SLCVER 2.0\r\n-UNIT MM\r\n"));
        assert!(bytes.windows(3).any(|window| window == HEADER_TERMINATOR));
        let decoded = read_contours(&bytes).unwrap();
        assert_eq!(decoded.sampling_table, source.sampling_table);
        assert_eq!(decoded.layers, source.layers);
        assert_eq!(decoded.top_z_mm, source.top_z_mm);
        assert_eq!(decoded.resolution, job.resolution);
        assert_eq!(decoded.display_mm, job.display_mm);
        assert!(decoded.layers[0]
            .boundaries
            .iter()
            .any(|boundary| signed_area(boundary) > 0.0));
        assert!(decoded.layers[0]
            .boundaries
            .iter()
            .any(|boundary| signed_area(boundary) < 0.0));
        assert!(decoded.layers[0]
            .boundaries
            .iter()
            .all(|boundary| boundary.first() == boundary.last()));

        let raster = read(&bytes).unwrap();
        assert_eq!(raster.layers.len(), job.layers.len());
        for (actual, expected) in raster.layers.iter().zip(&job.layers) {
            let expected: Vec<u8> = expected
                .image
                .pixels
                .to_vec()
                .into_iter()
                .map(|pixel| if pixel >= 128 { 255 } else { 0 })
                .collect();
            assert_eq!(actual.image.pixels.to_vec(), expected);
            assert_eq!(actual.z_mm, expected_z(actual, &raster));
        }
    }

    fn expected_z(layer: &Layer, job: &PrintJob) -> f32 {
        let index = job
            .layers
            .iter()
            .position(|candidate| std::ptr::eq(candidate, layer))
            .unwrap();
        (index + 1) as f32 * 0.05
    }

    #[test]
    fn reader_expands_a_contour_until_the_top_layer() {
        let file = SlcFile {
            resolution: (2, 2),
            display_mm: (2.0, 2.0),
            machine_z_mm: 2.0,
            sampling_table: vec![SamplingEntry {
                min_z_mm: 0.0,
                layer_thickness_mm: 0.1,
                line_width_compensation_mm: 0.0,
                reserved: 0.0,
            }],
            layers: vec![ContourLayer {
                min_z_mm: 0.0,
                boundaries: vec![vec![
                    [-0.5, -0.5],
                    [0.5, -0.5],
                    [0.5, 0.5],
                    [-0.5, 0.5],
                    [-0.5, -0.5],
                ]],
            }],
            top_z_mm: 1.0,
        };
        let decoded = read(&write_contours(&file).unwrap()).unwrap();
        assert_eq!(decoded.layers.len(), 10);
        assert_eq!(decoded.layers[0].image.nonzero(), 1);
        assert!((decoded.layers.last().unwrap().z_mm - 1.0).abs() < 0.00001);
    }

    #[test]
    fn diagonal_pixels_form_separate_closed_exteriors() {
        let mut job = sample_job();
        job.layers.truncate(1);
        let image = LayerImage {
            width: 12,
            height: 10,
            pixels: vec![0; 120].into(),
        };
        job.layers[0].image = image;
        job.layers[0].image.pixels[0] = 255;
        job.layers[0].image.pixels[13] = 255;
        let file = from_job(&job).unwrap();
        assert_eq!(file.layers[0].boundaries.len(), 2);
        assert!(file.layers[0]
            .boundaries
            .iter()
            .all(|boundary| signed_area(boundary) > 0.0 && boundary.len() == 5));
        assert_eq!(
            read(&write(&job).unwrap()).unwrap().layers[0]
                .image
                .nonzero(),
            2
        );
    }

    #[test]
    fn uniform_float_z_steps_use_one_sampling_entry() {
        let mut job = sample_job();
        let template = job.layers[0].clone();
        job.layers = (1..=300)
            .map(|index| Layer {
                image: template.image.clone(),
                z_mm: index as f32 * 0.05,
                params: template.params,
            })
            .collect();
        let file = from_job(&job).unwrap();
        assert_eq!(file.sampling_table.len(), 1);
        assert_eq!(file.layers.len(), 300);
    }

    #[test]
    fn variable_layer_heights_create_sampling_entries() {
        let mut job = sample_job();
        job.layers[1].z_mm = 0.15;
        let file = from_job(&job).unwrap();
        assert_eq!(file.sampling_table.len(), 2);
        assert!((file.sampling_table[1].min_z_mm - 0.05).abs() < 0.000001);
        assert!((file.sampling_table[1].layer_thickness_mm - 0.1).abs() < 0.000001);
        let decoded = read(&write(&job).unwrap()).unwrap();
        assert_eq!(decoded.layers.len(), 2);
        assert_eq!(decoded.layers[1].z_mm, 0.15);
    }

    #[test]
    fn rejects_truncation_bad_winding_counts_and_missing_terminator() {
        let bytes = write(&sample_job()).unwrap();
        for length in [0, 20, 100, 300, bytes.len() - 1] {
            assert!(read_contours(&bytes[..length]).is_err(), "length {length}");
        }
        let mut no_terminator = bytes.clone();
        let end = no_terminator.len() - 4;
        no_terminator[end..].copy_from_slice(&0_u32.to_le_bytes());
        assert!(read_contours(&no_terminator).is_err());
        let mut bad_sampling = bytes;
        let header_end = bad_sampling
            .windows(3)
            .position(|window| window == HEADER_TERMINATOR)
            .unwrap()
            + 3;
        bad_sampling[header_end + RESERVED_BYTES] = 0;
        assert!(read_contours(&bad_sampling).is_err());
    }
}
