use crate::topology::{analyze_mesh, repair_mesh, MeshBounds, MeshReport, RepairOptions};
use crate::{from_manifold, to_manifold};
use lumislice_core::{Error, Result};
use lumislice_slice::Mesh;
use manifold_rust::manifold::Manifold;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdvancedRepairAction {
    Repair,
    ShellSelection,
    Coating,
    SharpTriangleRemoval,
    OuterWrapping,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AdvancedRepairReport {
    pub action: AdvancedRepairAction,
    pub before: MeshReport,
    pub after: MeshReport,
    pub removed_triangle_count: usize,
}

impl AdvancedRepairReport {
    fn new(action: AdvancedRepairAction, before: &Mesh, after: Mesh) -> (Mesh, Self) {
        let report = Self {
            action,
            before: analyze_mesh(before),
            after: analyze_mesh(&after),
            removed_triangle_count: before.tris.len().saturating_sub(after.tris.len()),
        };
        (after, report)
    }
}

#[derive(Clone, Debug)]
pub struct MeshShell {
    pub mesh: Mesh,
    pub volume_mm3: f64,
    pub bounds: MeshBounds,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SharpTriangle {
    pub triangle_index: usize,
    pub position: [f32; 3],
    pub minimum_angle_deg: f32,
}

pub fn repair(mesh: &Mesh) -> Result<(Mesh, AdvancedRepairReport)> {
    let (repaired, _) = repair_mesh(mesh, RepairOptions::default())?;
    to_manifold(&repaired)
        .map_err(|error| Error::Invalid(format!("repair validation failed: {error}")))?;
    Ok(AdvancedRepairReport::new(
        AdvancedRepairAction::Repair,
        mesh,
        repaired,
    ))
}

pub fn extract_shells(mesh: &Mesh) -> Result<Vec<MeshShell>> {
    let manifold = to_manifold(mesh)?;
    manifold
        .decompose()
        .iter()
        .map(|shell| {
            let volume_mm3 = shell.volume();
            let mesh = from_manifold(shell, "shell extraction")?;
            let bounds = analyze_mesh(&mesh)
                .bounds
                .ok_or_else(|| Error::Invalid("shell extraction produced no bounds".into()))?;
            Ok(MeshShell {
                mesh,
                volume_mm3,
                bounds,
            })
        })
        .collect()
}

pub fn select_shell(shells: &[MeshShell], index: usize) -> Result<Mesh> {
    let shell = shells
        .get(index)
        .ok_or_else(|| Error::Invalid("selected shell no longer exists".into()))?;
    to_manifold(&shell.mesh)
        .map_err(|error| Error::Invalid(format!("selected shell is invalid: {error}")))?;
    Ok(shell.mesh.clone())
}

pub fn shell_selection_report(
    original: &Mesh,
    shells: &[MeshShell],
    index: usize,
) -> Result<(Mesh, AdvancedRepairReport)> {
    let selected = select_shell(shells, index)?;
    Ok(AdvancedRepairReport::new(
        AdvancedRepairAction::ShellSelection,
        original,
        selected,
    ))
}

pub fn coat(mesh: &Mesh, thickness_mm: f32) -> Result<(Mesh, AdvancedRepairReport)> {
    if !thickness_mm.is_finite() || thickness_mm <= 0.0 {
        return Err(Error::Invalid(
            "coating thickness must be finite and greater than zero".into(),
        ));
    }
    let manifold = to_manifold(mesh)?;
    let coated = manifold.minkowski_sum(&Manifold::sphere(f64::from(thickness_mm), 32));
    let coated = from_manifold(&coated, "coating")?;
    to_manifold(&coated)
        .map_err(|error| Error::Invalid(format!("coating validation failed: {error}")))?;
    Ok(AdvancedRepairReport::new(
        AdvancedRepairAction::Coating,
        mesh,
        coated,
    ))
}

pub fn outer_wrap(mesh: &Mesh, resolution: u32) -> Result<(Mesh, AdvancedRepairReport)> {
    let wrapped = crate::wrap::outer_shell(mesh, resolution)?;
    to_manifold(&wrapped)
        .map_err(|error| Error::Invalid(format!("outer wrapping validation failed: {error}")))?;
    Ok(AdvancedRepairReport::new(
        AdvancedRepairAction::OuterWrapping,
        mesh,
        wrapped,
    ))
}

pub fn detect_sharp_triangles(mesh: &Mesh, minimum_angle_deg: f32) -> Result<Vec<SharpTriangle>> {
    if !minimum_angle_deg.is_finite() || !(0.0..90.0).contains(&minimum_angle_deg) {
        return Err(Error::Invalid(
            "sharp-triangle angle must be finite and between 0 and 90 degrees".into(),
        ));
    }
    let mut sharp = Vec::new();
    for (triangle_index, triangle) in mesh.tris.iter().enumerate() {
        if !triangle
            .iter()
            .flatten()
            .all(|coordinate| coordinate.is_finite())
        {
            continue;
        }
        let lengths = [
            distance(triangle[1], triangle[2]),
            distance(triangle[0], triangle[2]),
            distance(triangle[0], triangle[1]),
        ];
        let minimum_angle = if lengths.iter().any(|length| *length <= 1e-12) {
            0.0
        } else {
            (0..3)
                .map(|corner| {
                    let a = lengths[(corner + 1) % 3];
                    let b = lengths[(corner + 2) % 3];
                    let c = lengths[corner];
                    ((a * a + b * b - c * c) / (2.0 * a * b))
                        .clamp(-1.0, 1.0)
                        .acos()
                        .to_degrees()
                })
                .fold(f64::INFINITY, f64::min)
        };
        let marker_angle_deg = minimum_angle as f32;
        if !marker_angle_deg.is_finite() {
            continue;
        }
        if minimum_angle < f64::from(minimum_angle_deg) {
            let position = [
                (triangle[0][0] + triangle[1][0] + triangle[2][0]) / 3.0,
                (triangle[0][1] + triangle[1][1] + triangle[2][1]) / 3.0,
                (triangle[0][2] + triangle[1][2] + triangle[2][2]) / 3.0,
            ];
            sharp.push(SharpTriangle {
                triangle_index,
                position,
                minimum_angle_deg: marker_angle_deg,
            });
        }
    }
    Ok(sharp)
}

pub fn remove_sharp_triangles(
    mesh: &Mesh,
    minimum_angle_deg: f32,
) -> Result<(Mesh, AdvancedRepairReport)> {
    to_manifold(mesh)?;
    let sharp = detect_sharp_triangles(mesh, minimum_angle_deg)?;
    if sharp.is_empty() {
        return Err(Error::Invalid("no sharp triangles were detected".into()));
    }
    let removed: BTreeSet<usize> = sharp.iter().map(|marker| marker.triangle_index).collect();
    let mut index = 0;
    let filtered = Mesh {
        tris: mesh
            .tris
            .iter()
            .filter(|_| {
                let keep = !removed.contains(&index);
                index += 1;
                keep
            })
            .copied()
            .collect(),
    };
    let (repaired, _) = repair_mesh(&filtered, RepairOptions::default()).map_err(|error| {
        Error::Invalid(format!(
            "sharp-triangle removal left an invalid mesh: {error}"
        ))
    })?;
    to_manifold(&repaired).map_err(|error| {
        Error::Invalid(format!(
            "sharp-triangle removal failed manifold validation: {error}"
        ))
    })?;
    if repaired.tris == mesh.tris {
        return Err(Error::Invalid(
            "sharp-triangle removal did not change the mesh".into(),
        ));
    }
    let (repaired, mut report) =
        AdvancedRepairReport::new(AdvancedRepairAction::SharpTriangleRemoval, mesh, repaired);
    report.removed_triangle_count = sharp.len();
    Ok((repaired, report))
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f64 {
    (0..3)
        .map(|axis| {
            let delta = f64::from(a[axis] - b[axis]);
            delta * delta
        })
        .sum::<f64>()
        .sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operations::{boolean, BooleanOperation};

    fn cube(size: f32, offset: [f32; 3]) -> Mesh {
        let mut mesh = Mesh {
            tris: vec![
                [[0.0, 0.0, 0.0], [1.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
                [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]],
                [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [1.0, 1.0, 1.0]],
                [[0.0, 0.0, 1.0], [1.0, 1.0, 1.0], [0.0, 1.0, 1.0]],
                [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0]],
                [[0.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]],
                [[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [1.0, 1.0, 1.0]],
                [[1.0, 0.0, 0.0], [1.0, 1.0, 1.0], [1.0, 0.0, 1.0]],
                [[1.0, 1.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 1.0]],
                [[1.0, 1.0, 0.0], [0.0, 1.0, 1.0], [1.0, 1.0, 1.0]],
                [[0.0, 1.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
                [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 1.0]],
            ],
        };
        for vertex in mesh.tris.iter_mut().flatten() {
            for axis in 0..3 {
                vertex[axis] = vertex[axis] * size + offset[axis];
            }
        }
        mesh
    }

    #[test]
    fn shells_can_be_extracted_and_selected_by_volume() {
        let two = Mesh {
            tris: [cube(2.0, [0.0; 3]).tris, cube(4.0, [5.0; 3]).tris].concat(),
        };
        let shells = extract_shells(&two).unwrap();
        assert_eq!(shells.len(), 2);
        let selected = select_shell(&shells, 1).unwrap();
        assert!((to_manifold(&selected).unwrap().volume() - 64.0).abs() < 0.001);
        assert!(select_shell(&shells, 2).is_err());
    }

    #[test]
    fn coating_increases_volume_and_reports_valid_mesh() {
        let original = cube(2.0, [0.0; 3]);
        let (coated, report) = coat(&original, 0.2).unwrap();
        assert!(to_manifold(&coated).unwrap().volume() > 8.0);
        assert_eq!(report.action, AdvancedRepairAction::Coating);
        assert_eq!(report.after.boundary_edge_count, 0);
    }

    #[test]
    fn sharp_triangle_detection_reports_indices_and_locations() {
        let mesh = Mesh {
            tris: vec![[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [9.9, 0.1, 0.0]]],
        };
        let markers = detect_sharp_triangles(&mesh, 2.0).unwrap();
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].triangle_index, 0);
        assert!(markers[0].position.iter().all(|value| value.is_finite()));
        assert!(markers[0].minimum_angle_deg < 2.0);
    }

    #[test]
    fn sharp_triangle_removal_closes_a_planar_sliver_and_validates() {
        let mut mesh = cube(2.0, [0.0; 3]);
        let top = mesh.tris.remove(2);
        let interior = [1.0, 0.01, 2.0];
        mesh.tris.extend([
            [top[0], top[1], interior],
            [top[1], top[2], interior],
            [top[2], top[0], interior],
        ]);
        assert!(!detect_sharp_triangles(&mesh, 2.0).unwrap().is_empty());
        let (repaired, report) = remove_sharp_triangles(&mesh, 2.0).unwrap();
        to_manifold(&repaired).unwrap();
        assert_eq!(report.action, AdvancedRepairAction::SharpTriangleRemoval);
        assert_eq!(report.after.self_intersection_count, 0);
        assert!(report.removed_triangle_count > 0);
    }

    #[test]
    fn failed_sharp_removal_and_open_shells_do_not_return_success() {
        let mut open = cube(2.0, [0.0; 3]);
        open.tris.pop();
        assert!(extract_shells(&open).is_err());
        assert!(coat(&open, 0.2).is_err());
        assert!(remove_sharp_triangles(&open, 20.0).is_err());
        let closed = cube(2.0, [0.0; 3]);
        assert!(remove_sharp_triangles(&closed, 50.0).is_err());
        assert!(coat(&closed, 0.0).is_err());
    }

    #[test]
    fn outer_wrap_closes_broken_meshes_at_the_requested_resolution() {
        let mut open = cube(2.0, [0.0; 3]);
        open.tris.pop();
        assert!(analyze_mesh(&open).boundary_edge_count > 0);
        let (wrapped, report) = outer_wrap(&open, 16).unwrap();
        assert_eq!(report.action, AdvancedRepairAction::OuterWrapping);
        assert_eq!(report.after.boundary_edge_count, 0);
        assert_eq!(report.after.non_manifold_edge_count, 0);
        assert!(to_manifold(&wrapped).is_ok());
        assert!(report.after.signed_volume_mm3 > 0.0);
        let (coarse, _) = outer_wrap(&open, 8).unwrap();
        assert!(coarse.bounds().1[0] >= wrapped.bounds().1[0]);
        assert!(outer_wrap(&open, 7).is_err());
    }

    #[test]
    fn repair_of_open_input_is_validated() {
        let mut open = cube(2.0, [0.0; 3]);
        open.tris.pop();
        let (mesh, report) = repair(&open).unwrap();
        to_manifold(&mesh).unwrap();
        assert_eq!(report.after.boundary_edge_count, 0);
        let intersecting = boolean(
            &cube(2.0, [0.0; 3]),
            &cube(2.0, [1.0; 3]),
            BooleanOperation::Union,
        )
        .unwrap();
        assert_eq!(report.after.self_intersection_count, 0);
        to_manifold(&intersecting).unwrap();
    }
}
