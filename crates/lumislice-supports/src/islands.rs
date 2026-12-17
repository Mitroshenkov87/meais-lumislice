use crate::{ContactKind, ContactPoint};
use lumislice_core::{Error, MachineProfile, Result};
use lumislice_slice::{rasterize, slice_at_z, Mesh};
use rayon::prelude::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};

pub const SUPPORT_GENERATION_CANCELLED: &str = "support generation cancelled";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerIsland {
    pub layer: u32,
    pub bounds_px: [u32; 4],
    pub area_px: u64,
    pub contact: ContactPoint,
}

pub fn detect_layer_islands(
    mesh: &Mesh,
    machine: &MachineProfile,
    layer_height_mm: f32,
    minimum_area_px: u32,
) -> Result<Vec<LayerIsland>> {
    detect_layer_islands_with_control(
        mesh,
        machine,
        layer_height_mm,
        minimum_area_px,
        |_, _| {},
        || false,
    )
}

pub fn detect_layer_islands_with_control(
    mesh: &Mesh,
    machine: &MachineProfile,
    layer_height_mm: f32,
    minimum_area_px: u32,
    progress: impl Fn(u32, u32) + Sync,
    cancelled: impl Fn() -> bool + Sync,
) -> Result<Vec<LayerIsland>> {
    if !layer_height_mm.is_finite() || layer_height_mm <= 0.0 || minimum_area_px == 0 {
        return Err(Error::Invalid(
            "layer island analysis requires a positive layer height and pixel area".into(),
        ));
    }
    let (width, height) = machine.resolution;
    let (display_x, display_y) = machine.display_mm;
    if width == 0
        || height == 0
        || !display_x.is_finite()
        || !display_y.is_finite()
        || display_x <= 0.0
        || display_y <= 0.0
    {
        return Err(Error::Invalid(
            "layer island analysis requires a valid machine display".into(),
        ));
    }
    let (lo, hi) = mesh.bounds();
    if mesh.tris.is_empty() || !lo.iter().chain(hi.iter()).all(|value| value.is_finite()) {
        return Ok(Vec::new());
    }
    let layer_count = ((hi[2] - lo[2]) / layer_height_mm).ceil();
    if !layer_count.is_finite() || layer_count > 1_000_000.0 {
        return Err(Error::Invalid(
            "layer island analysis exceeds one million layers".into(),
        ));
    }
    let layer_count = layer_count as u32;
    let px_per_mm = [width as f32 / display_x, height as f32 / display_y];
    let completed = AtomicU32::new(0);
    const CHUNK_LAYERS: u32 = 8;
    let chunks = layer_count.div_ceil(CHUNK_LAYERS);
    let raster_layer = |layer_index: u32| {
        let z_middle = lo[2] + (layer_index as f32 + 0.5) * layer_height_mm;
        rasterize(
            &slice_at_z(mesh, z_middle),
            width,
            height,
            [0.0, 0.0],
            px_per_mm,
        )
        .pixels
        .to_vec()
    };
    let results: Vec<Result<Vec<LayerIsland>>> = (0..chunks)
        .into_par_iter()
        .map(|chunk| {
            let start = chunk * CHUNK_LAYERS;
            let end = (start + CHUNK_LAYERS).min(layer_count);
            let mut previous = raster_layer(start.saturating_sub(1));
            let mut islands = Vec::new();
            for layer_index in start..end {
                if cancelled() {
                    return Err(Error::Invalid(SUPPORT_GENERATION_CANCELLED.into()));
                }
                let z_middle = lo[2] + (layer_index as f32 + 0.5) * layer_height_mm;
                let pixels = if layer_index == 0 {
                    previous.clone()
                } else {
                    raster_layer(layer_index)
                };
                if layer_index > 0 {
                    analyze_layer(
                        &pixels,
                        &previous,
                        width,
                        height,
                        layer_index,
                        z_middle - layer_height_mm * 0.5,
                        px_per_mm,
                        minimum_area_px,
                        &mut islands,
                    );
                }
                previous = pixels;
                let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
                progress(done, layer_count);
            }
            Ok(islands)
        })
        .collect();
    let mut islands = Vec::new();
    for result in results {
        islands.extend(result?);
    }
    Ok(islands)
}

#[allow(clippy::too_many_arguments)]
fn analyze_layer(
    pixels: &[u8],
    previous: &[u8],
    width: u32,
    height: u32,
    layer_index: u32,
    contact_z: f32,
    px_per_mm: [f32; 2],
    minimum_area_px: u32,
    islands: &mut Vec<LayerIsland>,
) {
    let mut visited = vec![false; pixels.len()];
    for start in 0..pixels.len() {
        if visited[start] || pixels[start] == 0 {
            continue;
        }
        let mut queue = VecDeque::from([start]);
        let mut area = 0_u64;
        let mut sum_x = 0_u64;
        let mut sum_y = 0_u64;
        let mut bounds = [width, height, 0, 0];
        let mut supported = false;
        visited[start] = true;
        while let Some(index) = queue.pop_front() {
            let x = index as u32 % width;
            let y = index as u32 / width;
            area += 1;
            sum_x += u64::from(x);
            sum_y += u64::from(y);
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(y);
            bounds[2] = bounds[2].max(x);
            bounds[3] = bounds[3].max(y);
            let neighbors = neighbors(x, y, width, height);
            supported |= neighbors
                .iter()
                .flatten()
                .any(|&neighbor| previous[neighbor] != 0);
            for neighbor in neighbors.into_iter().flatten() {
                if !visited[neighbor] && pixels[neighbor] != 0 {
                    visited[neighbor] = true;
                    queue.push_back(neighbor);
                }
            }
        }
        if !supported && area >= u64::from(minimum_area_px) {
            islands.push(LayerIsland {
                layer: layer_index + 1,
                bounds_px: bounds,
                area_px: area,
                contact: ContactPoint {
                    position: [
                        (sum_x as f32 / area as f32 + 0.5) / px_per_mm[0],
                        (sum_y as f32 / area as f32 + 0.5) / px_per_mm[1],
                        contact_z,
                    ],
                    kind: ContactKind::Island,
                },
            });
        }
    }
}

fn neighbors(x: u32, y: u32, width: u32, height: u32) -> [Option<usize>; 8] {
    let at = |x: u32, y: u32| (y * width + x) as usize;
    let left = x.checked_sub(1);
    let right = (x + 1 < width).then_some(x + 1);
    let up = y.checked_sub(1);
    let down = (y + 1 < height).then_some(y + 1);
    [
        left.map(|x| at(x, y)),
        right.map(|x| at(x, y)),
        up.map(|y| at(x, y)),
        down.map(|y| at(x, y)),
        left.zip(up).map(|(x, y)| at(x, y)),
        right.zip(up).map(|(x, y)| at(x, y)),
        left.zip(down).map(|(x, y)| at(x, y)),
        right.zip(down).map(|(x, y)| at(x, y)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{auto_support_points_with_profile_and_machine, SupportProfile};
    use lumislice_core::PrinterDefaults;

    fn machine() -> MachineProfile {
        MachineProfile {
            name: "Island test".into(),
            resolution: (20, 20),
            display_mm: (10.0, 10.0),
            build_height_mm: 20.0,
            mirror: "LCD_mirror".into(),
            file_format: "cbddlp".into(),
            format_version: None,
            encryption_required: None,
            defaults: PrinterDefaults::default(),
        }
    }

    fn cuboid(min: [f32; 3], max: [f32; 3]) -> Mesh {
        let v = [
            [min[0], min[1], min[2]],
            [max[0], min[1], min[2]],
            [max[0], max[1], min[2]],
            [min[0], max[1], min[2]],
            [min[0], min[1], max[2]],
            [max[0], min[1], max[2]],
            [max[0], max[1], max[2]],
            [min[0], max[1], max[2]],
        ];
        let quad = |a: usize, b: usize, c: usize, d: usize| {
            vec![[v[a], v[b], v[c]], [v[a], v[c], v[d]]]
        };
        let mut tris = Vec::new();
        tris.extend(quad(0, 3, 2, 1));
        tris.extend(quad(4, 5, 6, 7));
        tris.extend(quad(0, 1, 5, 4));
        tris.extend(quad(1, 2, 6, 5));
        tris.extend(quad(2, 3, 7, 6));
        tris.extend(quad(3, 0, 4, 7));
        Mesh { tris }
    }

    fn connected_arch() -> Mesh {
        let mut mesh = cuboid([0.0, 0.0, 0.0], [1.0, 1.0, 3.0]);
        mesh.tris
            .extend(cuboid([4.0, 0.0, 1.0], [5.0, 1.0, 3.0]).tris);
        mesh.tris
            .extend(cuboid([0.0, 0.0, 2.0], [5.0, 1.0, 3.0]).tris);
        mesh
    }

    #[test]
    fn detects_connected_mesh_island_at_its_first_layer() {
        let islands = detect_layer_islands(&connected_arch(), &machine(), 1.0, 1).unwrap();
        assert_eq!(islands.len(), 1);
        assert_eq!(islands[0].layer, 2);
        assert_eq!(islands[0].area_px, 4);
        assert_eq!(islands[0].bounds_px, [8, 0, 9, 1]);
        assert_eq!(islands[0].contact.kind, ContactKind::Island);
        assert_eq!(islands[0].contact.position, [4.5, 0.5, 1.0]);

        let filtered = detect_layer_islands(&connected_arch(), &machine(), 1.0, 5).unwrap();
        assert!(filtered.is_empty());
    }

    #[test]
    fn layer_islands_become_automatic_support_contacts() {
        let contacts = auto_support_points_with_profile_and_machine(
            &connected_arch(),
            SupportProfile::load_named("Medium").unwrap(),
            &machine(),
            1.0,
        )
        .unwrap();
        assert!(contacts.iter().any(|contact| {
            contact.kind == ContactKind::Island && contact.position == [4.5, 0.5, 1.0]
        }));
    }

    #[test]
    fn rejects_invalid_analysis_settings() {
        assert!(detect_layer_islands(&connected_arch(), &machine(), 0.0, 1).is_err());
        assert!(detect_layer_islands(&connected_arch(), &machine(), 1.0, 0).is_err());
        let mut invalid = machine();
        invalid.resolution.0 = 0;
        assert!(detect_layer_islands(&connected_arch(), &invalid, 1.0, 1).is_err());
    }

    #[test]
    fn layer_chunks_are_deterministic_and_report_progress() {
        let mut mesh = connected_arch();
        for vertex in mesh.tris.iter_mut().flatten() {
            vertex[2] *= 6.0;
        }
        let detect = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| detect_layer_islands(&mesh, &machine(), 0.5, 1).unwrap())
        };
        assert_eq!(detect(1), detect(4));

        let progress = std::sync::Mutex::new(Vec::new());
        rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap()
            .install(|| {
                detect_layer_islands_with_control(
                    &mesh,
                    &machine(),
                    0.5,
                    1,
                    |completed, total| progress.lock().unwrap().push((completed, total)),
                    || false,
                )
                .unwrap()
            });
        let progress = progress.into_inner().unwrap();
        assert_eq!(progress.len(), 36);
        assert_eq!(progress.last(), Some(&(36, 36)));
        assert!(progress.windows(2).all(|pair| pair[0].0 < pair[1].0));
    }

    #[test]
    fn layer_analysis_honors_cancellation() {
        let error = detect_layer_islands_with_control(
            &connected_arch(),
            &machine(),
            0.5,
            1,
            |_, _| {},
            || true,
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "invalid data: support generation cancelled");
    }
}
