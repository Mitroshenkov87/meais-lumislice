use lumislice_core::{Error, Result};
use lumislice_slice::{Mesh, Tri};
use manifold_rust::{linalg::Vec3, manifold::Manifold, types::Error as ManifoldError};

mod infill;

pub use infill::{hollow_with_options, HollowingOptions};

pub const DEFAULT_WALL_THICKNESS_MM: f32 = 2.0;
pub const DEFAULT_DRAIN_HOLE_DIAMETER_MM: f32 = 5.0;
pub const DEFAULT_INFILL_DENSITY_PERCENT: f32 = 30.0;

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
    let original = to_manifold(mesh)?;
    let inner = original.minkowski_difference(&Manifold::sphere(f64::from(wall_thickness_mm), 32));
    check_manifold(&inner, "inner offset")?;
    let shell = original.difference(&inner);
    from_manifold(&shell, "hollowing")
}

pub fn drain_holes(mesh: &Mesh, diameter_mm: f32, holes: &[DrainHole]) -> Result<Mesh> {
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
    drain_holes_directed(mesh, diameter_mm, &directed)
}

pub fn drain_holes_directed(
    mesh: &Mesh,
    diameter_mm: f32,
    holes: &[DirectedDrainHole],
) -> Result<Mesh> {
    validate_drain_diameter(diameter_mm)?;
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
    if has_enclosed_cavity(&drained) {
        return Err(Error::Invalid(
            "drain holes left an enclosed cavity; enlarge the hole or move it through the cavity wall"
                .into(),
        ));
    }
    Ok(drained)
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
    if mesh.tris.is_empty() {
        return Err(Error::Invalid("the input mesh has no triangles".into()));
    }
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
    Ok(Mesh { tris })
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
