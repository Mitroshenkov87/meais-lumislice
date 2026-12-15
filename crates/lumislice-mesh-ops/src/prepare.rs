use crate::thickness::{check_wall_thickness, ThicknessOptions, ThicknessReport};
use crate::topology::{
    analyze_mesh, cross, repair_mesh, sub, MeshBounds, MeshReport, RepairOptions, RepairReport,
};
use crate::{drain_holes_with_report, has_enclosed_cavity, hollow, to_manifold, DrainReport};
use lumislice_core::{Error, Result};
use lumislice_slice::Mesh;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HollowOptions {
    pub wall_thickness_mm: f32,
    pub drain_diameter_mm: f32,
}

impl Default for HollowOptions {
    fn default() -> Self {
        Self {
            wall_thickness_mm: crate::DEFAULT_WALL_THICKNESS_MM,
            drain_diameter_mm: crate::DEFAULT_DRAIN_HOLE_DIAMETER_MM,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrepOptions {
    pub target_height_mm: f32,
    pub auto_orient: bool,
    pub repair: RepairOptions,
    pub hollow: Option<HollowOptions>,
    pub thickness: ThicknessOptions,
}

impl Default for PrepOptions {
    fn default() -> Self {
        Self {
            target_height_mm: 100.0,
            auto_orient: true,
            repair: RepairOptions::default(),
            hollow: Some(HollowOptions::default()),
            thickness: ThicknessOptions::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OrientationReport {
    pub rotation: [[f32; 3]; 3],
    pub before_bounds: MeshBounds,
    pub after_bounds: MeshBounds,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrepReport {
    pub input: MeshReport,
    pub repair: RepairReport,
    pub orientation: Option<OrientationReport>,
    pub before_scale_bounds: MeshBounds,
    pub after_bounds: MeshBounds,
    pub scale_factor: f32,
    pub drain: Option<DrainReport>,
    pub drain_count: usize,
    pub enclosed_cavity_count: usize,
    pub thickness: ThicknessReport,
}

pub fn scale_to_height(mesh: &Mesh, target_mm: f32) -> Result<(Mesh, f32)> {
    if !target_mm.is_finite() || target_mm <= 0.0 {
        return Err(Error::Invalid(
            "target height must be finite and greater than zero".into(),
        ));
    }
    let report = analyze_mesh(mesh);
    crate::topology::validate_closed(&report)?;
    let bounds = report
        .bounds
        .ok_or_else(|| Error::Invalid("cannot scale an empty mesh".into()))?;
    let height = bounds.max[2] - bounds.min[2];
    if !height.is_finite() || height <= 0.0 {
        return Err(Error::Invalid(
            "target-height scaling requires a non-zero world-Z extent".into(),
        ));
    }
    let factor = target_mm / height;
    if !factor.is_finite() || factor <= 0.0 {
        return Err(Error::Invalid(
            "target-height scale factor is not finite".into(),
        ));
    }
    Ok((scale_mesh(mesh, factor), factor))
}

pub fn auto_orient(mesh: &Mesh) -> Result<(Mesh, OrientationReport)> {
    let report = analyze_mesh(mesh);
    crate::topology::validate_closed(&report)?;
    let before_bounds = report
        .bounds
        .ok_or_else(|| Error::Invalid("cannot orient an empty mesh".into()))?;
    let mut normal_groups = BTreeMap::<[i32; 3], ([f32; 3], f32)>::new();
    let mut total_area = 0.0_f32;
    for triangle in &mesh.tris {
        let normal = cross(sub(triangle[1], triangle[0]), sub(triangle[2], triangle[0]));
        let length = dot(normal, normal).sqrt();
        if length <= 1e-12 {
            continue;
        }
        let area = length * 0.5;
        total_area += area;
        let unit = normal.map(|value| value / length);
        let key = unit.map(|value| (value * 10_000.0).round() as i32);
        let group = normal_groups.entry(key).or_insert(([0.0; 3], 0.0));
        for axis in 0..3 {
            group.0[axis] += unit[axis] * area;
        }
        group.1 += area;
    }
    if total_area <= 0.0 {
        return Err(Error::Invalid("cannot orient a zero-area mesh".into()));
    }

    let center = (0..3)
        .map(|axis| (before_bounds.min[axis] + before_bounds.max[axis]) * 0.5)
        .collect::<Vec<_>>();
    let center = [center[0], center[1], center[2]];
    let mut rotations = vec![identity()];
    for angle in [30.0_f32, -30.0, 45.0, -45.0, 90.0, -90.0, 180.0] {
        rotations.push(rotation_x(angle.to_radians()));
        rotations.push(rotation_y(angle.to_radians()));
    }
    for (normal, area) in normal_groups.values() {
        if *area < total_area * 0.001 {
            continue;
        }
        let length = dot(*normal, *normal).sqrt();
        if length > 1e-12 {
            rotations.push(rotation_laying_normal_down(
                normal.map(|value| value / length),
            ));
        }
    }
    rotations.sort_by_key(rotation_key);
    rotations.dedup_by(|a, b| rotation_key(a) == rotation_key(b));

    let size = total_area.sqrt().max(1e-6);
    let mut best: Option<(f32, [[f32; 3]; 3])> = None;
    for rotation in rotations {
        let mut low = f32::INFINITY;
        let mut high = f32::NEG_INFINITY;
        let mut overhang = 0.0_f32;
        for triangle in &mesh.tris {
            let rotated = triangle.map(|vertex| rotate(sub(vertex, center), rotation));
            for vertex in rotated {
                low = low.min(vertex[2]);
                high = high.max(vertex[2]);
            }
            let normal = cross(sub(rotated[1], rotated[0]), sub(rotated[2], rotated[0]));
            let length = dot(normal, normal).sqrt();
            if length > 1e-12 && normal[2] < -0.5 * length {
                overhang += -normal[2] * 0.5;
            }
        }
        let height = high - low;
        let score = overhang / total_area + 0.02 * height / size;
        let replace = best.as_ref().is_none_or(|(best_score, best_rotation)| {
            score < *best_score - 1e-7
                || ((score - *best_score).abs() <= 1e-7
                    && rotation_key(&rotation) < rotation_key(best_rotation))
        });
        if replace {
            best = Some((score, rotation));
        }
    }
    let rotation = best
        .map(|(_, rotation)| rotation)
        .ok_or_else(|| Error::Invalid("no finite orientation was found".into()))?;
    let mut oriented = Mesh {
        tris: mesh
            .tris
            .iter()
            .map(|triangle| triangle.map(|vertex| rotate(sub(vertex, center), rotation)))
            .collect(),
    };
    place_on_plate(&mut oriented);
    let after_bounds = analyze_mesh(&oriented).bounds.unwrap();
    Ok((
        oriented,
        OrientationReport {
            rotation,
            before_bounds,
            after_bounds,
        },
    ))
}

pub fn prepare_generated_mesh(mesh: &Mesh, options: PrepOptions) -> Result<(Mesh, PrepReport)> {
    let input = analyze_mesh(mesh);
    let (repaired, repair) = repair_mesh(mesh, options.repair)?;
    to_manifold(&repaired).map_err(|error| {
        Error::Invalid(format!(
            "repaired mesh failed validation before hollowing: {error}"
        ))
    })?;
    let (oriented, orientation) = if options.auto_orient {
        let (mesh, report) = auto_orient(&repaired)?;
        (mesh, Some(report))
    } else {
        (repaired, None)
    };
    let before_scale_bounds = analyze_mesh(&oriented)
        .bounds
        .ok_or_else(|| Error::Invalid("prepared mesh has no bounds".into()))?;
    let (mut prepared, scale_factor) = scale_to_height(&oriented, options.target_height_mm)?;
    let drain = if let Some(hollow_options) = options.hollow {
        prepared = hollow(&prepared, hollow_options.wall_thickness_mm)?;
        let (drained, report) =
            drain_holes_with_report(&prepared, hollow_options.drain_diameter_mm, &[])?;
        prepared = drained;
        Some(report)
    } else {
        None
    };
    let enclosed_cavity_count = crate::enclosed_cavity_count(&prepared);
    if has_enclosed_cavity(&prepared) {
        return Err(Error::Invalid(format!(
            "preparation left enclosed cavities: cavities={enclosed_cavity_count}, drains={}",
            drain.as_ref().map_or(0, |report| report.subtracted_count)
        )));
    }
    to_manifold(&prepared)
        .map_err(|error| Error::Invalid(format!("prepared mesh is not manifold: {error}")))?;
    let thickness = check_wall_thickness(&prepared, options.thickness)?;
    let after_bounds = analyze_mesh(&prepared)
        .bounds
        .ok_or_else(|| Error::Invalid("prepared mesh has no bounds".into()))?;
    let drain_count = drain.as_ref().map_or(0, |report| report.subtracted_count);
    Ok((
        prepared,
        PrepReport {
            input,
            repair,
            orientation,
            before_scale_bounds,
            after_bounds,
            scale_factor,
            drain,
            drain_count,
            enclosed_cavity_count,
            thickness,
        },
    ))
}

fn scale_mesh(mesh: &Mesh, factor: f32) -> Mesh {
    Mesh {
        tris: mesh
            .tris
            .iter()
            .map(|triangle| triangle.map(|vertex| vertex.map(|value| value * factor)))
            .collect(),
    }
}

fn place_on_plate(mesh: &mut Mesh) {
    let (low, high) = mesh.bounds();
    let center_x = (low[0] + high[0]) * 0.5;
    let center_y = (low[1] + high[1]) * 0.5;
    for vertex in mesh.tris.iter_mut().flatten() {
        vertex[0] -= center_x;
        vertex[1] -= center_y;
        vertex[2] -= low[2];
    }
}

fn rotation_laying_normal_down(normal: [f32; 3]) -> [[f32; 3]; 3] {
    let z = normal.map(|value| -value);
    let reference = if z[0].abs() < 0.8 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let x = normalize(cross(reference, z));
    let y = cross(z, x);
    [x, y, z]
}

fn rotation_x(angle: f32) -> [[f32; 3]; 3] {
    let (sin, cos) = angle.sin_cos();
    [[1.0, 0.0, 0.0], [0.0, cos, -sin], [0.0, sin, cos]]
}

fn rotation_y(angle: f32) -> [[f32; 3]; 3] {
    let (sin, cos) = angle.sin_cos();
    [[cos, 0.0, sin], [0.0, 1.0, 0.0], [-sin, 0.0, cos]]
}

fn identity() -> [[f32; 3]; 3] {
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
}

fn rotate(point: [f32; 3], rotation: [[f32; 3]; 3]) -> [f32; 3] {
    rotation.map(|row| dot(row, point))
}

fn normalize(vector: [f32; 3]) -> [f32; 3] {
    let length = dot(vector, vector).sqrt();
    vector.map(|value| value / length)
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn rotation_key(rotation: &[[f32; 3]; 3]) -> [i32; 9] {
    let mut key = [0; 9];
    for (index, value) in rotation.iter().flatten().enumerate() {
        key[index] = (value * 1_000_000.0).round() as i32;
    }
    key
}
