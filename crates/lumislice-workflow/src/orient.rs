//! Automatic print orientation.
//!
//! Candidate "up" directions are scored by what makes a resin print harder:
//! downward-facing area that needs supports, printed height (layer count and
//! time) and the largest cross-section (peel force on every layer). The
//! candidates are an even sample of the sphere, the common 30° and 45° tilts,
//! and every large flat face laid on the plate.

use lumislice_slice::{Mesh, Vec3};

/// Faces closer to the plate than this rest on it and need no supports.
const PLATE_CONTACT_MM: f32 = 0.1;
const SPHERE_SAMPLES: usize = 160;
const SECTION_BINS: usize = 128;
/// A new orientation must beat the current one by this fraction, so models
/// that are already well placed are left alone.
const KEEP_CURRENT_MARGIN: f32 = 0.03;

const OVERHANG_WEIGHT: f32 = 1.0;
const HEIGHT_WEIGHT: f32 = 0.05;
const SECTION_WEIGHT: f32 = 0.03;

#[derive(Clone, Copy, Debug)]
pub struct OrientOptions {
    /// Faces pointing down within this angle of straight down need supports.
    pub overhang_angle_degrees: f32,
    /// Orientations taller than this are not considered.
    pub max_height_mm: Option<f32>,
    /// Orientations whose footprint does not fit this plate area (X, Y) are
    /// not considered.
    pub plate_mm: Option<[f32; 2]>,
    /// The model's rotation about Z, kept as it is; needed for the footprint.
    pub yaw_deg: f32,
}

impl Default for OrientOptions {
    fn default() -> Self {
        Self {
            // Faces within 60° of straight down count as needing supports.
            // Stricter than the support generator on purpose: a tilt that
            // just slips past the generator's angle still prints rough
            // downward faces and leaves the lowest corner as an island.
            overhang_angle_degrees: 60.0,
            max_height_mm: None,
            plate_mm: None,
            yaw_deg: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orientation {
    /// Rotation about X then Y, in degrees, in the convention of
    /// [`crate::scene::Transform::rotation_deg`] (Z rotation stays as it is).
    pub rotation_deg: [f32; 2],
    pub height_mm: f32,
    /// Downward-facing area that needs supports, weighted by steepness.
    pub overhang_area_mm2: f32,
    pub max_section_mm2: f32,
    pub score: f32,
}

/// Score, height, overhang area and largest cross-section.
type Scores = (f32, f32, f32, f32);

struct Faces {
    normals: Vec<Vec3>,
    areas: Vec<f32>,
    centroids: Vec<Vec3>,
    vertices: Vec<Vec3>,
    total_area: f32,
}

impl Faces {
    fn new(mesh: &Mesh) -> Self {
        let mut faces = Faces {
            normals: Vec::with_capacity(mesh.tris.len()),
            areas: Vec::with_capacity(mesh.tris.len()),
            centroids: Vec::with_capacity(mesh.tris.len()),
            vertices: Vec::with_capacity(mesh.tris.len() * 3),
            total_area: 0.0,
        };
        for tri in &mesh.tris {
            if !tri.iter().flatten().all(|value| value.is_finite()) {
                continue;
            }
            faces.vertices.extend_from_slice(tri);
            let normal = cross(sub(tri[1], tri[0]), sub(tri[2], tri[0]));
            let double_area = dot(normal, normal).sqrt();
            if double_area <= f32::EPSILON {
                continue;
            }
            faces.normals.push(scale(normal, 1.0 / double_area));
            faces.areas.push(double_area * 0.5);
            faces
                .centroids
                .push(scale(add(add(tri[0], tri[1]), tri[2]), 1.0 / 3.0));
            faces.total_area += double_area * 0.5;
        }
        faces
    }
}

/// Scores the model turned by `rotation_deg` (about X, then Y).
fn score_direction(
    faces: &Faces,
    rotation_deg: [f32; 2],
    options: &OrientOptions,
) -> Option<Scores> {
    let up = up_vector(rotation_deg);
    if let Some(plate) = options.plate_mm {
        let [x_axis, y_axis] = plate_axes(rotation_deg, options.yaw_deg);
        let extent = |axis: Vec3| {
            let (low, high) = faces
                .vertices
                .iter()
                .map(|vertex| dot(*vertex, axis))
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
                    (lo.min(v), hi.max(v))
                });
            high - low
        };
        if extent(x_axis) > plate[0] || extent(y_axis) > plate[1] {
            return None;
        }
    }
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    for vertex in &faces.vertices {
        let height = dot(*vertex, up);
        low = low.min(height);
        high = high.max(height);
    }
    let height = high - low;
    if !height.is_finite() || faces.total_area <= 0.0 {
        return None;
    }
    if options.max_height_mm.is_some_and(|max| height > max) {
        return None;
    }
    let overhang_cos = options
        .overhang_angle_degrees
        .clamp(0.0, 89.0)
        .to_radians()
        .cos();
    let mut overhang = 0.0_f32;
    let mut bins = [0.0_f32; SECTION_BINS];
    let bin_scale = SECTION_BINS as f32 / height.max(1e-3);
    for ((normal, area), centroid) in faces.normals.iter().zip(&faces.areas).zip(&faces.centroids) {
        let facing = dot(*normal, up);
        let above = dot(*centroid, up) - low;
        if facing < -overhang_cos && above > PLATE_CONTACT_MM {
            overhang += area * -facing;
        }
        // Divergence theorem: the cross-section at height h equals the
        // downward projected area of the surface below h.
        let bin = ((above * bin_scale) as usize).min(SECTION_BINS - 1);
        bins[bin] -= area * facing;
    }
    let mut section = 0.0_f32;
    let mut max_section = 0.0_f32;
    for value in bins {
        section += value;
        max_section = max_section.max(section);
    }
    let size = faces.total_area.sqrt();
    let score = OVERHANG_WEIGHT * overhang / faces.total_area
        + HEIGHT_WEIGHT * height / size
        + SECTION_WEIGHT * max_section / faces.total_area;
    Some((score, height, overhang, max_section))
}

/// The build direction (model coordinates) produced by a rotation.
pub fn up_vector(rotation_deg: [f32; 2]) -> Vec3 {
    let up = rotate_y([0.0, 0.0, 1.0], -rotation_deg[1].to_radians());
    rotate_x(up, -rotation_deg[0].to_radians())
}

/// The model-space directions that end up along the plate's X and Y.
fn plate_axes(rotation_deg: [f32; 2], yaw_deg: f32) -> [Vec3; 2] {
    let back = |axis: Vec3| {
        let axis = rotate_z(axis, -yaw_deg.to_radians());
        let axis = rotate_y(axis, -rotation_deg[1].to_radians());
        rotate_x(axis, -rotation_deg[0].to_radians())
    };
    [back([1.0, 0.0, 0.0]), back([0.0, 1.0, 0.0])]
}

/// A rotation (about X, then Y) that turns `up` into +Z.
fn rotation_for(up: Vec3) -> [f32; 2] {
    let a = up[1].atan2(up[2]);
    let r = (up[1] * up[1] + up[2] * up[2]).sqrt();
    let b = (-up[0]).atan2(r);
    let candidates =
        [[a, b], [-a, b], [a, -b], [-a, -b]].map(|[a, b]| [a.to_degrees(), b.to_degrees()]);
    candidates
        .into_iter()
        .max_by(|x, y| dot(up_vector(*x), up).total_cmp(&dot(up_vector(*y), up)))
        .unwrap_or([0.0, 0.0])
}

fn candidate_directions(faces: &Faces) -> Vec<Vec3> {
    let mut directions = Vec::with_capacity(SPHERE_SAMPLES + 32);
    // Fibonacci sphere.
    let golden = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    for i in 0..SPHERE_SAMPLES {
        let z = 1.0 - 2.0 * (i as f32 + 0.5) / SPHERE_SAMPLES as f32;
        let r = (1.0 - z * z).max(0.0).sqrt();
        let theta = golden * i as f32;
        directions.push([r * theta.cos(), r * theta.sin(), z]);
    }
    // Common tilts away from the current orientation.
    for angle in [30.0_f32, 45.0, -30.0, -45.0] {
        directions.push(up_vector([angle, 0.0]));
        directions.push(up_vector([0.0, angle]));
    }
    // Large flat faces laid on the plate: group normals and take the biggest.
    let mut groups: std::collections::HashMap<[i32; 3], (f32, Vec3)> = Default::default();
    for (normal, area) in faces.normals.iter().zip(&faces.areas) {
        let key = normal.map(|value| (value * 20.0).round() as i32);
        let entry = groups.entry(key).or_insert((0.0, [0.0; 3]));
        entry.0 += area;
        entry.1 = add(entry.1, scale(*normal, *area));
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    groups.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (area, sum) in groups.into_iter().take(12) {
        if area < faces.total_area * 0.01 {
            break;
        }
        let length = dot(sum, sum).sqrt();
        if length > 0.0 {
            directions.push(scale(sum, -1.0 / length));
        }
    }
    directions
}

/// Scores one rotation; `None` when it does not fit `max_height_mm`.
#[cfg(test)]
pub fn evaluate(
    mesh: &Mesh,
    rotation_deg: [f32; 2],
    options: &OrientOptions,
) -> Option<Orientation> {
    let faces = Faces::new(mesh);
    score_direction(&faces, rotation_deg, options).map(
        |(score, height_mm, overhang_area_mm2, max_section_mm2)| Orientation {
            rotation_deg,
            height_mm,
            overhang_area_mm2,
            max_section_mm2,
            score,
        },
    )
}

/// The best orientation for `mesh` (given without rotation). Returns `None`
/// for an empty mesh or when nothing fits the height limit.
pub fn best_orientation(mesh: &Mesh, options: &OrientOptions) -> Option<Orientation> {
    let faces = Faces::new(mesh);
    if faces.areas.is_empty() {
        return None;
    }
    let rotations: Vec<[f32; 2]> = candidate_directions(&faces)
        .into_iter()
        .map(rotation_for)
        .collect();
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(rotations.len())
        .max(1);
    let chunk = rotations.len().div_ceil(threads);
    let faces = &faces;
    let scored: Vec<([f32; 2], Option<Scores>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = rotations
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .map(|rotation| (*rotation, score_direction(faces, *rotation, options)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    });
    let current = score_direction(faces, [0.0, 0.0], options);
    let best = scored
        .into_iter()
        .filter_map(|(rotation, score)| score.map(|score| (rotation, score)))
        .min_by(|a, b| a.1 .0.total_cmp(&b.1 .0));
    let (rotation_deg, (score, height_mm, overhang_area_mm2, max_section_mm2)) =
        match (best, current) {
            (Some(best), Some(current)) if best.1 .0 < current.0 * (1.0 - KEEP_CURRENT_MARGIN) => {
                best
            }
            (_, Some(current)) => ([0.0, 0.0], current),
            (Some(best), None) => best,
            (None, None) => return None,
        };
    Some(Orientation {
        rotation_deg,
        height_mm,
        overhang_area_mm2,
        max_section_mm2,
        score,
    })
}

fn rotate_x(point: Vec3, angle: f32) -> Vec3 {
    let (sin, cos) = angle.sin_cos();
    [
        point[0],
        point[1] * cos - point[2] * sin,
        point[1] * sin + point[2] * cos,
    ]
}

fn rotate_z(point: Vec3, angle: f32) -> Vec3 {
    let (sin, cos) = angle.sin_cos();
    [
        point[0] * cos - point[1] * sin,
        point[0] * sin + point[1] * cos,
        point[2],
    ]
}

fn rotate_y(point: Vec3, angle: f32) -> Vec3 {
    let (sin, cos) = angle.sin_cos();
    [
        point[0] * cos + point[2] * sin,
        point[1],
        -point[0] * sin + point[2] * cos,
    ]
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: Vec3, factor: f32) -> Vec3 {
    [a[0] * factor, a[1] * factor, a[2] * factor]
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_slice::Tri;

    fn box_mesh(size: Vec3) -> Mesh {
        let [x, y, z] = size;
        let v = [
            [0.0, 0.0, 0.0],
            [x, 0.0, 0.0],
            [x, y, 0.0],
            [0.0, y, 0.0],
            [0.0, 0.0, z],
            [x, 0.0, z],
            [x, y, z],
            [0.0, y, z],
        ];
        let faces = [
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [1, 2, 6],
            [1, 6, 5],
            [2, 3, 7],
            [2, 7, 6],
            [3, 0, 4],
            [3, 4, 7],
        ];
        Mesh {
            tris: faces
                .iter()
                .map(|f| [v[f[0]], v[f[1]], v[f[2]]])
                .collect::<Vec<Tri>>(),
        }
    }

    fn rotated(mesh: &Mesh, rotation_deg: [f32; 2]) -> Mesh {
        Mesh {
            tris: mesh
                .tris
                .iter()
                .map(|tri| {
                    tri.map(|v| {
                        rotate_y(
                            rotate_x(v, rotation_deg[0].to_radians()),
                            rotation_deg[1].to_radians(),
                        )
                    })
                })
                .collect(),
        }
    }

    #[test]
    fn rotation_for_turns_direction_up() {
        for up in [
            [1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.6, 0.0, -0.8],
            [0.48, 0.6, 0.64],
            [0.0, 0.0, -1.0],
        ] {
            let rotation = rotation_for(up);
            assert!(
                dot(up_vector(rotation), up) > 0.9999,
                "{up:?} -> {rotation:?}"
            );
        }
    }

    #[test]
    fn upright_box_stays_put() {
        let mesh = box_mesh([20.0, 20.0, 5.0]);
        let best = best_orientation(&mesh, &OrientOptions::default()).unwrap();
        assert_eq!(best.rotation_deg, [0.0, 0.0]);
    }

    #[test]
    fn tilted_box_is_laid_flat_on_its_largest_face() {
        let mesh = rotated(&box_mesh([30.0, 20.0, 4.0]), [37.0, -21.0]);
        let options = OrientOptions::default();
        let before = evaluate(&mesh, [0.0, 0.0], &options).unwrap();
        let best = best_orientation(&mesh, &options).unwrap();
        assert!(best.score < before.score);
        assert!(best.overhang_area_mm2 < 1e-3, "{best:?}");
        assert!((best.height_mm - 4.0).abs() < 0.01, "{best:?}");
    }

    #[test]
    fn upside_down_mushroom_is_turned_over() {
        // A wide cap on a thin stem, cap down: the stem sticks up and the cap
        // rests on the plate; flipped, the cap overhangs. The best choice puts
        // the cap on the plate.
        let mut mesh = box_mesh([30.0, 30.0, 3.0]);
        let stem = box_mesh([4.0, 4.0, 20.0]);
        mesh.tris.extend(
            stem.tris
                .iter()
                .map(|t| t.map(|v| [v[0] + 13.0, v[1] + 13.0, v[2] + 3.0])),
        );
        let flipped = rotated(&mesh, [180.0, 0.0]);
        let best = best_orientation(&flipped, &OrientOptions::default()).unwrap();
        let up = up_vector(best.rotation_deg);
        assert!(up[2] < -0.99, "{best:?}");
        // Only the stem's hidden bottom face (4 x 4 mm, inside the cap) faces down.
        assert!(best.overhang_area_mm2 < 16.01, "{best:?}");
    }

    #[test]
    fn plate_limit_rules_out_wide_orientations() {
        // Lying flat would be best, but a 50 mm part does not fit a 30 mm plate.
        let mesh = rotated(&box_mesh([5.0, 5.0, 50.0]), [90.0, 0.0]);
        let options = OrientOptions {
            plate_mm: Some([30.0, 30.0]),
            ..OrientOptions::default()
        };
        let best = best_orientation(&mesh, &options).unwrap();
        assert!(best.height_mm > 30.0, "{best:?}");
    }

    #[test]
    fn height_limit_rules_out_tall_orientations() {
        let mesh = box_mesh([5.0, 5.0, 50.0]);
        let options = OrientOptions {
            max_height_mm: Some(20.0),
            ..OrientOptions::default()
        };
        let best = best_orientation(&mesh, &options).unwrap();
        assert!(best.height_mm <= 20.0, "{best:?}");
    }
}
