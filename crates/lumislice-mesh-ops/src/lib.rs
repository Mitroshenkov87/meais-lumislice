mod advanced;
mod intersections;
mod operations;
mod prepare;
mod thickness;
mod topology;
mod wrap;

pub use advanced::{
    coat, detect_sharp_triangles, extract_shells, outer_wrap, remove_sharp_triangles, repair,
    select_shell, shell_selection_report, AdvancedRepairAction, AdvancedRepairReport, MeshShell,
    SharpTriangle,
};
pub use intersections::MeshIntersection;
pub use operations::{
    boolean, cut, split, split_with_connectors, BooleanOperation, ConnectedParts, ConnectorKind,
    ConnectorOptions, Plane, SplitMesh,
};
pub use prepare::{
    auto_orient, prepare_generated_mesh, scale_to_height, HollowOptions, OrientationReport,
    PrepOptions, PrepReport,
};
pub use thickness::{check_wall_thickness, ThicknessOptions, ThicknessReport, ThicknessViolation};
pub use topology::{
    analyze_mesh, repair_mesh, MeshBounds, MeshReport, RepairAction, RepairOptions, RepairReport,
};

use lumislice_core::{Error, Result};
use lumislice_slice::{Mesh, Tri};
use manifold_rust::{linalg::Vec3, manifold::Manifold, types::Error as ManifoldError};
use std::collections::BTreeMap;

mod infill;

pub use infill::{hollow_with_options, HollowingOptions};

pub const DEFAULT_WALL_THICKNESS_MM: f32 = 2.0;
pub const DEFAULT_DRAIN_HOLE_DIAMETER_MM: f32 = 5.0;
pub const DEFAULT_INFILL_DENSITY_PERCENT: f32 = 30.0;

#[derive(Clone, Debug)]
pub(crate) struct IndexedMesh {
    pub vertices: Vec<[f32; 3]>,
    pub faces: Vec<[u32; 3]>,
}

impl IndexedMesh {
    pub fn from_mesh(mesh: &Mesh, tolerance: f32) -> Self {
        let mut indexed = Self {
            vertices: Vec::new(),
            faces: Vec::with_capacity(mesh.tris.len()),
        };
        let mut exact = BTreeMap::<[u32; 3], u32>::new();
        let mut cells = BTreeMap::<[i64; 3], Vec<u32>>::new();
        for triangle in &mesh.tris {
            let mut face = [0_u32; 3];
            for (corner, vertex) in triangle.iter().enumerate() {
                let key = vertex.map(f32::to_bits);
                let index = if let Some(index) = exact.get(&key) {
                    *index
                } else {
                    let mut found = None;
                    if tolerance > 0.0 && vertex.iter().all(|value| value.is_finite()) {
                        let cell = vertex.map(|value| (value / tolerance).floor() as i64);
                        let mut best = (f64::from(tolerance) * f64::from(tolerance), u32::MAX);
                        for x in cell[0] - 1..=cell[0] + 1 {
                            for y in cell[1] - 1..=cell[1] + 1 {
                                for z in cell[2] - 1..=cell[2] + 1 {
                                    if let Some(candidates) = cells.get(&[x, y, z]) {
                                        for &candidate in candidates {
                                            let other = indexed.vertices[candidate as usize];
                                            let distance = (0..3)
                                                .map(|axis| {
                                                    let delta =
                                                        f64::from(vertex[axis] - other[axis]);
                                                    delta * delta
                                                })
                                                .sum::<f64>();
                                            if distance <= best.0
                                                && (distance < best.0 || candidate < best.1)
                                            {
                                                best = (distance, candidate);
                                                found = Some(candidate);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(index) = found {
                        exact.insert(key, index);
                        index
                    } else {
                        let index = indexed.vertices.len() as u32;
                        indexed.vertices.push(*vertex);
                        exact.insert(key, index);
                        if tolerance > 0.0 && vertex.iter().all(|value| value.is_finite()) {
                            let cell = vertex.map(|value| (value / tolerance).floor() as i64);
                            cells.entry(cell).or_default().push(index);
                        }
                        index
                    }
                };
                face[corner] = index;
            }
            indexed.faces.push(face);
        }
        indexed
    }

    pub fn to_mesh(&self) -> Mesh {
        Mesh {
            tris: self
                .faces
                .iter()
                .map(|face| face.map(|index| self.vertices[index as usize]))
                .collect(),
        }
    }

    pub fn remove_unused_vertices(&mut self) {
        let mut remap = vec![u32::MAX; self.vertices.len()];
        let mut vertices = Vec::new();
        for face in &mut self.faces {
            for index in face {
                if remap[*index as usize] == u32::MAX {
                    remap[*index as usize] = vertices.len() as u32;
                    vertices.push(self.vertices[*index as usize]);
                }
                *index = remap[*index as usize];
            }
        }
        self.vertices = vertices;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrainHole {
    pub center_xy: [f32; 2],
    pub z_min: f32,
    pub z_max: f32,
}

impl DrainHole {
    pub fn new(center_xy: [f32; 2], z_min: f32, z_max: f32) -> Self {
        Self {
            center_xy,
            z_min,
            z_max,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectedDrainHole {
    pub center: [f32; 3],
    pub direction: [f32; 3],
    pub length_mm: f32,
}

impl DirectedDrainHole {
    pub fn new(center: [f32; 3], direction: [f32; 3], length_mm: f32) -> Self {
        Self {
            center,
            direction,
            length_mm,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cavity {
    pub triangle_indices: Vec<usize>,
    pub lowest_point: [f32; 3],
    pub volume_ml: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SuctionAnalysis {
    pub sealed_cavities: Vec<Cavity>,
}

impl SuctionAnalysis {
    pub fn has_suction_risk(&self) -> bool {
        !self.sealed_cavities.is_empty()
    }
}

#[derive(Debug)]
struct SurfaceComponent {
    signed_volume: f64,
    lowest: [f32; 3],
    triangle_indices: Vec<usize>,
    closed: bool,
}

fn surface_components(mesh: &Mesh) -> Vec<SurfaceComponent> {
    let mut vertices = Vec::<[f32; 3]>::new();
    let mut triangles = Vec::<[u32; 3]>::new();
    let mut welded = std::collections::BTreeMap::new();
    for triangle in &mesh.tris {
        let mut indices = [0; 3];
        for (corner, vertex) in triangle.iter().enumerate() {
            let key = [
                vertex[0].to_bits(),
                vertex[1].to_bits(),
                vertex[2].to_bits(),
            ];
            indices[corner] = *welded.entry(key).or_insert_with(|| {
                vertices.push(*vertex);
                vertices.len() as u32 - 1
            });
        }
        triangles.push(indices);
    }

    let mut vertex_triangles = vec![Vec::<usize>::new(); vertices.len()];
    for (triangle_index, triangle) in triangles.iter().enumerate() {
        for vertex in triangle {
            vertex_triangles[*vertex as usize].push(triangle_index);
        }
    }

    let mut visited = vec![false; triangles.len()];
    let mut components = Vec::new();
    for start in 0..triangles.len() {
        if visited[start] {
            continue;
        }
        let mut queue = std::collections::VecDeque::from([start]);
        visited[start] = true;
        let mut signed_volume = 0.0;
        let mut lowest = [f32::INFINITY; 3];
        let mut triangle_indices = Vec::new();
        while let Some(triangle_index) = queue.pop_front() {
            triangle_indices.push(triangle_index);
            let triangle = triangles[triangle_index];
            let [a, b, c] = triangle.map(|index| vertices[index as usize].map(f64::from));
            signed_volume += (a[0] * (b[1] * c[2] - b[2] * c[1])
                - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                / 6.0;
            for vertex_index in triangle {
                let vertex = vertices[vertex_index as usize];
                if vertex[2] < lowest[2] {
                    lowest = vertex;
                }
                for adjacent in &vertex_triangles[vertex_index as usize] {
                    if !visited[*adjacent] {
                        visited[*adjacent] = true;
                        queue.push_back(*adjacent);
                    }
                }
            }
        }
        let mut edges = std::collections::BTreeMap::<[u32; 2], usize>::new();
        for &triangle_index in &triangle_indices {
            let triangle = triangles[triangle_index];
            for corner in 0..3 {
                let a = triangle[corner];
                let b = triangle[(corner + 1) % 3];
                *edges
                    .entry(if a < b { [a, b] } else { [b, a] })
                    .or_default() += 1;
            }
        }
        let closed = edges.values().all(|count| *count == 2);
        components.push(SurfaceComponent {
            signed_volume,
            lowest,
            triangle_indices,
            closed,
        });
    }
    components
}

fn enclosed_cavities(mesh: &Mesh) -> Vec<SurfaceComponent> {
    let closed_input = to_manifold(mesh).is_ok();
    surface_components(mesh)
        .into_iter()
        .filter(|component| (closed_input || component.closed) && component.signed_volume < -1e-8)
        .collect()
}

pub fn has_enclosed_cavity(mesh: &Mesh) -> bool {
    !enclosed_cavities(mesh).is_empty()
}

pub(crate) fn enclosed_cavity_count(mesh: &Mesh) -> usize {
    enclosed_cavities(mesh).len()
}

pub fn analyze_suction(mesh: &Mesh) -> SuctionAnalysis {
    SuctionAnalysis {
        sealed_cavities: enclosed_cavities(mesh)
            .into_iter()
            .map(|cavity| Cavity {
                triangle_indices: cavity.triangle_indices,
                lowest_point: cavity.lowest,
                volume_ml: -cavity.signed_volume / 1000.0,
            })
            .collect(),
    }
}

pub(crate) fn automatic_drain_holes(mesh: &Mesh, diameter_mm: f32) -> Vec<DrainHole> {
    let (mesh_lo, _) = mesh.bounds();
    enclosed_cavities(mesh)
        .iter()
        .map(|cavity| {
            DrainHole::new(
                [cavity.lowest[0], cavity.lowest[1]],
                mesh_lo[2] - diameter_mm.max(1.0),
                cavity.lowest[2] + diameter_mm,
            )
        })
        .collect()
}

pub fn hollow(mesh: &Mesh, wall_thickness_mm: f32) -> Result<Mesh> {
    if !wall_thickness_mm.is_finite() || wall_thickness_mm <= 0.0 {
        return Err(Error::Invalid(
            "wall thickness must be a finite number greater than zero".into(),
        ));
    }
    let report = analyze_mesh(mesh);
    topology::validate_closed(&report)?;
    let bounds = report
        .bounds
        .ok_or_else(|| Error::Invalid("cannot hollow an empty mesh".into()))?;
    let extent = bounds.size().into_iter().fold(0.0_f32, f32::max);
    if extent <= 0.0 {
        return Err(Error::Invalid("cannot hollow a zero-sized mesh".into()));
    }
    match hollow_at_scale(mesh, wall_thickness_mm, 1.0) {
        Ok(shell) => Ok(shell),
        Err(original_error) if (extent - 10.0).abs() > f32::EPSILON => {
            hollow_at_scale(mesh, wall_thickness_mm, 10.0 / extent).map_err(|_| original_error)
        }
        Err(error) => Err(error),
    }
}

fn hollow_at_scale(mesh: &Mesh, wall_thickness_mm: f32, scale: f32) -> Result<Mesh> {
    let scaled = Mesh {
        tris: mesh
            .tris
            .iter()
            .map(|triangle| triangle.map(|vertex| vertex.map(|value| value * scale)))
            .collect(),
    };
    let original = to_manifold(&scaled)?;
    let inner =
        original.minkowski_difference(&Manifold::sphere(f64::from(wall_thickness_mm * scale), 32));
    check_manifold(&inner, "inner offset")?;
    let shell = original.difference(&inner);
    let shell = from_manifold(&shell, "hollowing")?;
    let inverse = 1.0 / scale;
    Ok(Mesh {
        tris: shell
            .tris
            .iter()
            .map(|triangle| triangle.map(|vertex| vertex.map(|value| value * inverse)))
            .collect(),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrainReport {
    pub requested_count: usize,
    pub subtracted_count: usize,
    pub cavities_before: usize,
    pub cavities_after: usize,
}

pub fn drain_holes(mesh: &Mesh, diameter_mm: f32, holes: &[DrainHole]) -> Result<Mesh> {
    drain_holes_with_report(mesh, diameter_mm, holes).map(|(mesh, _)| mesh)
}

pub fn drain_holes_with_report(
    mesh: &Mesh,
    diameter_mm: f32,
    holes: &[DrainHole],
) -> Result<(Mesh, DrainReport)> {
    let holes = if holes.is_empty() {
        automatic_drain_holes(mesh, diameter_mm)
    } else {
        holes.to_vec()
    };
    let directed: Vec<_> = holes
        .iter()
        .map(|hole| {
            DirectedDrainHole::new(
                [
                    hole.center_xy[0],
                    hole.center_xy[1],
                    (hole.z_min + hole.z_max) * 0.5,
                ],
                [0.0, 0.0, 1.0],
                hole.z_max - hole.z_min,
            )
        })
        .collect();
    drain_holes_directed_with_report(mesh, diameter_mm, &directed)
}

pub fn drain_holes_directed(
    mesh: &Mesh,
    diameter_mm: f32,
    holes: &[DirectedDrainHole],
) -> Result<Mesh> {
    drain_holes_directed_with_report(mesh, diameter_mm, holes).map(|(mesh, _)| mesh)
}

fn drain_holes_directed_with_report(
    mesh: &Mesh,
    diameter_mm: f32,
    holes: &[DirectedDrainHole],
) -> Result<(Mesh, DrainReport)> {
    validate_drain_diameter(diameter_mm)?;
    let cavities_before = enclosed_cavity_count(mesh);
    let requested_count = holes.len();
    let mut result = to_manifold(mesh)?;
    let original_volume = result.volume();
    for hole in holes {
        let cylinder = directed_drain_cylinder(hole, diameter_mm)?;
        result = result.difference(&cylinder);
        check_manifold(&result, "drain-hole subtraction")?;
    }
    if !holes.is_empty() && (original_volume - result.volume()).abs() < 1e-9 {
        return Err(Error::Invalid(
            "drain-hole cylinders do not intersect the mesh".into(),
        ));
    }
    let drained = from_manifold(&result, "drain holes")?;
    let cavities_after = enclosed_cavity_count(&drained);
    if cavities_after > 0 {
        return Err(Error::Invalid(format!(
            "drain holes left enclosed cavities: cavities={cavities_after}, requested drains={requested_count}; enlarge the hole or move it through the cavity wall"
        )));
    }
    Ok((
        drained,
        DrainReport {
            requested_count,
            subtracted_count: requested_count,
            cavities_before,
            cavities_after,
        },
    ))
}

fn validate_drain_diameter(diameter_mm: f32) -> Result<()> {
    if !diameter_mm.is_finite() || diameter_mm <= 0.0 {
        return Err(Error::Invalid(
            "drain-hole diameter must be a finite number greater than zero".into(),
        ));
    }
    Ok(())
}

pub(crate) fn directed_drain_cylinder(
    hole: &DirectedDrainHole,
    diameter_mm: f32,
) -> Result<Manifold> {
    validate_drain_diameter(diameter_mm)?;
    if !hole.center.iter().all(|value| value.is_finite())
        || !hole.direction.iter().all(|value| value.is_finite())
        || !hole.length_mm.is_finite()
        || hole.length_mm <= 0.0
    {
        return Err(Error::Invalid(
            "drain center, direction and positive length must be finite".into(),
        ));
    }
    let length_squared = hole
        .direction
        .iter()
        .map(|value| value * value)
        .sum::<f32>();
    if length_squared <= f32::EPSILON {
        return Err(Error::Invalid(
            "drain direction must not be the zero vector".into(),
        ));
    }
    let direction = hole
        .direction
        .map(|value| f64::from(value) / f64::from(length_squared.sqrt()));
    let yaw = direction[1].atan2(direction[0]).to_degrees();
    let pitch = direction[2].clamp(-1.0, 1.0).acos().to_degrees();
    Ok(Manifold::cylinder_centered(
        f64::from(hole.length_mm),
        f64::from(diameter_mm) * 0.5,
        f64::from(diameter_mm) * 0.5,
        64,
        true,
    )
    .rotate(0.0, pitch, yaw)
    .translate(Vec3::new(
        f64::from(hole.center[0]),
        f64::from(hole.center[1]),
        f64::from(hole.center[2]),
    )))
}

pub fn to_manifold(mesh: &Mesh) -> Result<Manifold> {
    let report = analyze_mesh(mesh);
    topology::validate_closed(&report)?;
    let mut vert_properties = Vec::with_capacity(mesh.tris.len() * 9);
    let mut tri_verts = Vec::with_capacity(mesh.tris.len() * 3);
    let mut welded = std::collections::BTreeMap::new();
    for triangle in &mesh.tris {
        for vertex in triangle {
            if !vertex.iter().all(|value| value.is_finite()) {
                return Err(Error::Invalid(
                    "the input mesh contains a non-finite vertex".into(),
                ));
            }
            let key = [
                vertex[0].to_bits(),
                vertex[1].to_bits(),
                vertex[2].to_bits(),
            ];
            let index = *welded.entry(key).or_insert_with(|| {
                let index = vert_properties.len() as u32 / 3;
                vert_properties.extend_from_slice(vertex);
                index
            });
            tri_verts.push(index);
        }
    }
    let mesh_gl = manifold_rust::types::MeshGLP {
        num_prop: 3,
        vert_properties,
        tri_verts,
        ..Default::default()
    };
    let manifold = Manifold::from_mesh_glp(&mesh_gl);
    check_manifold(&manifold, "mesh import")?;
    Ok(manifold)
}

pub fn from_manifold(manifold: &Manifold, operation: &str) -> Result<Mesh> {
    check_manifold(manifold, operation)?;
    if manifold.is_empty() {
        return Err(Error::Invalid(format!(
            "{operation} produced an empty mesh"
        )));
    }
    let mesh_gl = manifold.get_mesh_glp::<f32, u32>(-1);
    let tris = mesh_gl
        .tri_verts
        .chunks_exact(3)
        .map(|indices| {
            let mut triangle: Tri = [[0.0; 3]; 3];
            for (corner, index) in indices.iter().enumerate() {
                let position = mesh_gl.get_vert_pos(*index as usize);
                triangle[corner] = position;
            }
            triangle
        })
        .collect();
    Ok(topology::clean_kernel_mesh(Mesh { tris }))
}

pub fn check_manifold(manifold: &Manifold, operation: &str) -> Result<()> {
    if manifold.status() != ManifoldError::NoError {
        return Err(Error::Invalid(format!(
            "{operation} failed with manifold status {:?}",
            manifold.status()
        )));
    }
    if !manifold.as_impl().is_manifold() || !manifold.matches_tri_normals() {
        return Err(Error::Invalid(format!(
            "{operation} did not produce an oriented manifold mesh"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(size: f32) -> Mesh {
        let a = [0.0, 0.0, 0.0];
        let b = [size, 0.0, 0.0];
        let c = [size, size, 0.0];
        let d = [0.0, size, 0.0];
        let e = [0.0, 0.0, size];
        let f = [size, 0.0, size];
        let g = [size, size, size];
        let h = [0.0, size, size];
        Mesh {
            tris: vec![
                [a, c, b],
                [a, d, c],
                [e, f, g],
                [e, g, h],
                [a, b, f],
                [a, f, e],
                [b, c, g],
                [b, g, f],
                [c, d, h],
                [c, h, g],
                [d, a, e],
                [d, e, h],
            ],
        }
    }

    #[test]
    fn hollow_reduces_volume_and_preserves_manifold_shell() {
        let original = cube(10.0);
        let shell = hollow(&original, 2.0).unwrap();
        let original_volume = to_manifold(&original).unwrap().volume();
        let shell_volume = to_manifold(&shell).unwrap().volume();
        assert!(shell_volume > 0.0);
        assert!(shell_volume < original_volume);
        check_manifold(&to_manifold(&shell).unwrap(), "test shell").unwrap();
    }

    #[test]
    fn drain_hole_passes_through_shell_wall() {
        let shell = hollow(&cube(10.0), 2.0).unwrap();
        assert!(has_enclosed_cavity(&shell));
        let before = to_manifold(&shell).unwrap();
        let holed = drain_holes(&shell, 5.0, &[]).unwrap();
        let after = to_manifold(&holed).unwrap();
        assert!(after.volume() < before.volume());
        assert!(after.genus() > before.genus());
        assert!(!has_enclosed_cavity(&holed));
        check_manifold(&after, "test drain hole").unwrap();
    }

    #[test]
    fn automatic_drain_uses_the_lowest_cavity_vertex() {
        let sphere = from_manifold(&Manifold::sphere(12.0, 64), "test sphere").unwrap();
        let shell = hollow(&sphere, 2.0).unwrap();
        assert!(has_enclosed_cavity(&shell));
        let drained = drain_holes(&shell, 5.0, &[]).unwrap();
        assert!(!has_enclosed_cavity(&drained));
        assert!(to_manifold(&drained).unwrap().volume() < to_manifold(&shell).unwrap().volume());
    }

    #[test]
    fn automatic_drain_opens_every_cavity() {
        let shell = hollow(&cube(10.0), 2.0).unwrap();
        let mut tris = shell.tris.clone();
        tris.extend(
            shell
                .tris
                .iter()
                .map(|triangle| triangle.map(|vertex| [vertex[0] + 20.0, vertex[1], vertex[2]])),
        );
        let two_shells = Mesh { tris };
        assert_eq!(enclosed_cavities(&two_shells).len(), 2);
        let drained = drain_holes(&two_shells, 5.0, &[]).unwrap();
        assert!(!has_enclosed_cavity(&drained));
        check_manifold(&to_manifold(&drained).unwrap(), "two drained shells").unwrap();
    }

    #[test]
    fn solid_mesh_has_no_enclosed_cavity() {
        let solid = cube(10.0);
        assert!(!has_enclosed_cavity(&solid));
        let drained = drain_holes(&solid, 5.0, &[]).unwrap();
        assert!(!has_enclosed_cavity(&drained));
        assert_eq!(
            to_manifold(&solid).unwrap().volume(),
            to_manifold(&drained).unwrap().volume()
        );
    }

    #[test]
    fn invalid_parameters_are_rejected() {
        assert!(hollow(&cube(10.0), 0.0).is_err());
        assert!(drain_holes(&cube(10.0), 0.0, &[]).is_err());
    }
}

#[cfg(test)]
mod m2_tests {
    use super::*;

    fn box_mesh(size: [f32; 3]) -> Mesh {
        let [x, y, z] = size;
        let a = [0.0, 0.0, 0.0];
        let b = [x, 0.0, 0.0];
        let c = [x, y, 0.0];
        let d = [0.0, y, 0.0];
        let e = [0.0, 0.0, z];
        let f = [x, 0.0, z];
        let g = [x, y, z];
        let h = [0.0, y, z];
        Mesh {
            tris: vec![
                [a, c, b],
                [a, d, c],
                [e, f, g],
                [e, g, h],
                [a, b, f],
                [a, f, e],
                [b, c, g],
                [b, g, f],
                [c, d, h],
                [c, h, g],
                [d, a, e],
                [d, e, h],
            ],
        }
    }

    #[test]
    fn repair_welds_removes_bad_faces_and_fills_a_bounded_loop_deterministically() {
        let mut malformed = box_mesh([10.0, 10.0, 10.0]);
        malformed.tris.remove(3);
        malformed.tris.remove(2);
        malformed.tris.push(malformed.tris[0]);
        malformed.tris.push([[1.0, 1.0, 1.0]; 3]);
        let triangle = malformed
            .tris
            .iter_mut()
            .rev()
            .find(|triangle| triangle.contains(&[10.0, 0.0, 10.0]))
            .unwrap();
        let vertex = triangle
            .iter_mut()
            .find(|vertex| **vertex == [10.0, 0.0, 10.0])
            .unwrap();
        *vertex = [10.0 + 0.000001, 0.0, 10.0];
        let (first, first_report) = repair_mesh(&malformed, RepairOptions::default()).unwrap();
        let (second, second_report) = repair_mesh(&malformed, RepairOptions::default()).unwrap();
        assert_eq!(first.tris, second.tris);
        assert_eq!(first_report, second_report);
        assert_eq!(first_report.before.boundary_edge_count, 6);
        assert_eq!(first_report.before.degenerate_face_count, 1);
        assert_eq!(first_report.before.duplicate_face_count, 1);
        assert_eq!(first_report.after.boundary_edge_count, 0);
        assert_eq!(first_report.after.non_manifold_edge_count, 0);
        assert_eq!(first_report.after.degenerate_face_count, 0);
        assert!(first_report
            .actions
            .contains(&RepairAction::VerticesWelded(27)));
        assert!(first_report
            .actions
            .contains(&RepairAction::DegenerateFacesRemoved(1)));
        assert!(first_report
            .actions
            .contains(&RepairAction::DuplicateFacesRemoved(1)));
        assert!(first_report
            .actions
            .contains(&RepairAction::BoundaryLoopsFilled {
                loops: 1,
                triangles: 4,
            }));
        assert_eq!(
            first_report.actions.last(),
            Some(&RepairAction::ManifoldValidated)
        );
        to_manifold(&first).unwrap();
    }

    #[test]
    fn repair_reports_each_face_winding_correction() {
        let mut reversed = box_mesh([2.0; 3]);
        reversed.tris[2].swap(1, 2);
        let (_, report) = repair_mesh(&reversed, RepairOptions::default()).unwrap();
        assert!(report.actions.contains(&RepairAction::FacesReoriented(1)));
        assert!(report.after.consistent_normals);
    }

    #[test]
    fn self_intersections_are_diagnostics_not_hollowing_inputs() {
        let mut intersecting = box_mesh([2.0; 3]);
        intersecting.tris.extend(
            box_mesh([2.0; 3])
                .tris
                .iter()
                .map(|triangle| triangle.map(|vertex| vertex.map(|value| value + 1.0))),
        );
        let report = analyze_mesh(&intersecting);
        assert!(report.self_intersection_count > 0);
        assert_eq!(
            report.self_intersection_locations.len(),
            report.self_intersection_count
        );
        assert!(report
            .self_intersection_locations
            .iter()
            .all(|marker| marker.position.iter().all(|value| value.is_finite())));
        let error = repair_mesh(&intersecting, RepairOptions::default()).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "invalid data: mesh validation failed: self-intersections={}",
                report.self_intersection_count
            )
        );
    }

    #[test]
    fn repair_fills_independent_boundary_loops() {
        let mut open = box_mesh([4.0; 3]);
        for index in [3, 2, 1, 0] {
            open.tris.remove(index);
        }
        let (repaired, report) = repair_mesh(&open, RepairOptions::default()).unwrap();
        assert_eq!(repaired.tris.len(), 16);
        assert_eq!(report.after.boundary_edge_count, 0);
        assert!(report.actions.contains(&RepairAction::BoundaryLoopsFilled {
            loops: 2,
            triangles: 8,
        }));
    }

    #[test]
    fn repair_splits_unambiguous_vertex_fans() {
        let mut touching = box_mesh([1.0; 3]);
        touching.tris.extend(
            box_mesh([1.0; 3])
                .tris
                .iter()
                .map(|triangle| triangle.map(|vertex| vertex.map(|value| value - 1.0))),
        );
        assert_eq!(analyze_mesh(&touching).component_count, 1);
        let (_, report) = repair_mesh(&touching, RepairOptions::default()).unwrap();
        assert_eq!(report.after.component_count, 2);
        assert!(report
            .actions
            .contains(&RepairAction::NonManifoldFansSplit(1)));
        assert_eq!(report.after.non_manifold_edge_count, 0);
    }

    #[test]
    fn malformed_inputs_fail_with_exact_counts_before_manifold_conversion() {
        let mut non_finite = box_mesh([1.0; 3]);
        non_finite.tris[0][0][0] = f32::NAN;
        let error = repair_mesh(&non_finite, RepairOptions::default()).unwrap_err();
        assert_eq!(
            error.to_string(),
            "invalid data: mesh repair rejected non-finite geometry: non-finite vertices=1, triangles=12"
        );

        let mut open = box_mesh([1.0; 3]);
        open.tris.remove(3);
        open.tris.remove(2);
        let error = match to_manifold(&open) {
            Err(error) => error,
            Ok(_) => panic!("open mesh unexpectedly passed manifold validation"),
        };
        assert_eq!(
            error.to_string(),
            "invalid data: mesh validation failed: boundary edges=4, non-manifold edges=0, inconsistent edges=0, degenerate faces=0, duplicate faces=0"
        );

        let mut non_manifold = box_mesh([1.0; 3]);
        non_manifold
            .tris
            .push([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.5, -1.0, 0.0]]);
        let error = repair_mesh(&non_manifold, RepairOptions::default()).unwrap_err();
        assert_eq!(
            error.to_string(),
            "invalid data: mesh validation failed: boundary edges=2, non-manifold edges=1, inconsistent edges=0, degenerate faces=0, duplicate faces=0"
        );
    }

    #[test]
    fn tiny_component_removal_is_explicit_and_counted() {
        let mut mesh = box_mesh([10.0; 3]);
        mesh.tris
            .push([[20.0, 0.0, 0.0], [21.0, 0.0, 0.0], [20.0, 1.0, 0.0]]);
        let (repaired, report) = repair_mesh(
            &mesh,
            RepairOptions {
                min_component_triangles: 2,
                ..RepairOptions::default()
            },
        )
        .unwrap();
        assert_eq!(repaired.tris.len(), 12);
        assert_eq!(report.after.component_count, 1);
        assert!(report
            .actions
            .contains(&RepairAction::TinyComponentsRemoved {
                components: 1,
                triangles: 1,
            }));
    }

    #[test]
    fn two_mm_shell_passes_at_its_nominal_wall() {
        let shell = hollow(&box_mesh([20.0; 3]), 2.0).unwrap();
        let options = ThicknessOptions {
            minimum_thickness_mm: 2.0,
            sample_spacing_mm: 4.0,
            max_samples: 5000,
            ..ThicknessOptions::default()
        };
        let first = check_wall_thickness(&shell, options).unwrap();
        let second = check_wall_thickness(&shell, options).unwrap();
        assert_eq!(first, second);
        assert!(
            first.passes(),
            "min={:?}, unhit={}, violations={}",
            first.minimum_mm,
            first.unhit_sample_count,
            first.violation_count
        );
        assert!((first.minimum_mm.unwrap() - 2.0).abs() < 0.001);
    }

    #[test]
    fn half_mm_rib_fails_one_mm_at_the_sample_marker() {
        let rib = box_mesh([10.0, 10.0, 0.5]);
        let report = check_wall_thickness(
            &rib,
            ThicknessOptions {
                minimum_thickness_mm: 1.0,
                sample_spacing_mm: 4.0,
                max_samples: 1000,
                ..ThicknessOptions::default()
            },
        )
        .unwrap();
        assert!(!report.passes());
        assert_eq!(report.sample_count, 48);
        assert_eq!(report.violation_count, 16);
        assert!((report.minimum_mm.unwrap() - 0.5).abs() < 0.0001);
        let top = rib.tris[2];
        let expected = [
            (top[0][0] + top[1][0] + top[2][0]) / 3.0,
            (top[0][1] + top[1][1] + top[2][1]) / 3.0,
            0.5,
        ];
        let marker = report
            .violations
            .iter()
            .find(|marker| marker.triangle_index == 2)
            .unwrap();
        assert_eq!(marker.position, expected);
        assert!((marker.thickness_mm - 0.5).abs() < 0.0001);
    }

    #[test]
    fn auto_orientation_then_scaling_produces_world_z_height_100() {
        let (oriented, _) = auto_orient(&box_mesh([10.0, 20.0, 50.0])).unwrap();
        let (scaled, factor) = scale_to_height(&oriented, 100.0).unwrap();
        let bounds = analyze_mesh(&scaled).bounds.unwrap();
        assert!((bounds.max[2] - bounds.min[2] - 100.0).abs() < 0.0001);
        assert!(
            (factor - 100.0 / (oriented.bounds().1[2] - oriented.bounds().0[2])).abs() < 0.0001
        );
        assert!(bounds.min[2].abs() < 0.0001);
    }

    #[test]
    fn preparation_drains_every_cavity_and_is_deterministic() {
        let cube = box_mesh([15.0; 3]);
        let options = PrepOptions {
            target_height_mm: 100.0,
            hollow: Some(HollowOptions::default()),
            thickness: ThicknessOptions {
                minimum_thickness_mm: 1.0,
                sample_spacing_mm: 5.0,
                max_samples: 2000,
                ..ThicknessOptions::default()
            },
            ..PrepOptions::default()
        };
        let (first, first_report) = prepare_generated_mesh(&cube, options).unwrap();
        let (second, second_report) = prepare_generated_mesh(&cube, options).unwrap();
        assert_eq!(first.tris, second.tris);
        assert_eq!(first_report, second_report);
        assert_eq!(first_report.drain_count, 1);
        assert_eq!(first_report.enclosed_cavity_count, 0);
        assert!(!has_enclosed_cavity(&first));
        assert_eq!(first_report.drain.as_ref().unwrap().cavities_before, 1);
        assert_eq!(first_report.drain.as_ref().unwrap().cavities_after, 0);
        assert!((first.bounds().1[2] - first.bounds().0[2] - 100.0).abs() < 0.001);
    }
}
