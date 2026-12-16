//! Automatic print orientation.
//!
//! Candidate "up" directions are first constrained by their estimated support
//! count. Candidates near the minimum then compete on largest cross-section
//! (peel force), printed height and remaining overhang area. The candidates
//! are an even sample within 45° of the current direction, the common 30° and
//! 45° tilts, and every large flat face laid on the plate.

use lumislice_slice::{Mesh, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OrientationObjective {
    #[default]
    Balanced,
    SupportArea,
    MinimumHeight,
    MinimumCrossSection,
    ProtectedFace,
    Weighted,
}

impl OrientationObjective {
    pub const ALL: [Self; 6] = [
        Self::Balanced,
        Self::SupportArea,
        Self::MinimumHeight,
        Self::MinimumCrossSection,
        Self::ProtectedFace,
        Self::Weighted,
    ];
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct OrientationSettings {
    pub objective: OrientationObjective,
    pub protected_face_normal: Vec3,
    pub support_weight: f32,
    pub height_weight: f32,
    pub section_weight: f32,
}

impl Default for OrientationSettings {
    fn default() -> Self {
        Self {
            objective: OrientationObjective::Balanced,
            protected_face_normal: [0.0, 0.0, 1.0],
            support_weight: OVERHANG_WEIGHT,
            height_weight: HEIGHT_WEIGHT,
            section_weight: SECTION_WEIGHT,
        }
    }
}

impl OrientationSettings {
    pub fn validate(self) -> Result<(), String> {
        if !self
            .protected_face_normal
            .iter()
            .chain([
                &self.support_weight,
                &self.height_weight,
                &self.section_weight,
            ])
            .all(|value| value.is_finite())
            || [self.support_weight, self.height_weight, self.section_weight]
                .iter()
                .any(|weight| *weight < 0.0)
        {
            return Err(
                "Orientation weights and protected-face values must be finite and nonnegative"
                    .into(),
            );
        }
        Ok(())
    }
}

/// Faces closer to the plate than this rest on it and need no supports.
const PLATE_CONTACT_MM: f32 = 0.1;
const SPHERE_SAMPLES: usize = 160;
const SECTION_BINS: usize = 128;
const SUPPORT_COUNT_LIMIT: f32 = 1.15;
const SUPPORT_SPACING_MM: f32 = 3.0;
const MAX_ORGANIC_TILT_DEGREES: f32 = 45.0;
const MECHANICAL_FACE_AREA_FRACTION: f32 = 0.2;
const MECHANICAL_FACE_MAX_AREA_FRACTION: f32 = 0.5;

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
    pub settings: OrientationSettings,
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
            settings: OrientationSettings::default(),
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
    /// Estimated contacts at the Medium profile's 3.0 mm XY spacing.
    pub support_count: u32,
    pub max_section_mm2: f32,
    /// Legacy normalized diagnostic score; selection uses the staged ordering.
    pub score: f32,
}

#[derive(Clone, Copy, Debug)]
struct Scores {
    height_mm: f32,
    overhang_area_mm2: f32,
    support_count: u32,
    max_section_mm2: f32,
    score: f32,
}

impl Scores {
    fn orientation(self, rotation_deg: [f32; 2]) -> Orientation {
        Orientation {
            rotation_deg,
            height_mm: self.height_mm,
            overhang_area_mm2: self.overhang_area_mm2,
            support_count: self.support_count,
            max_section_mm2: self.max_section_mm2,
            score: self.score,
        }
    }
}

#[derive(Clone, Copy)]
struct Candidate {
    rotation_deg: [f32; 2],
    mechanical_flat_face: bool,
}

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
    let support_cos = 45.0_f32.to_radians().cos();
    let mut overhang = 0.0_f32;
    let mut support_area = 0.0_f32;
    let mut bins = [0.0_f32; SECTION_BINS];
    let bin_scale = SECTION_BINS as f32 / height.max(1e-3);
    for ((normal, area), centroid) in faces.normals.iter().zip(&faces.areas).zip(&faces.centroids) {
        let facing = dot(*normal, up);
        let above = dot(*centroid, up) - low;
        if above > PLATE_CONTACT_MM {
            if facing < -overhang_cos {
                overhang += area * -facing;
            }
            if facing < -support_cos {
                support_area += area * -facing;
            }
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
    let support_count = (support_area / (SUPPORT_SPACING_MM * SUPPORT_SPACING_MM))
        .ceil()
        .min(u32::MAX as f32) as u32;
    Some(Scores {
        height_mm: height,
        overhang_area_mm2: overhang,
        support_count,
        max_section_mm2: max_section,
        score,
    })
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

fn candidate_directions(faces: &Faces) -> Vec<Candidate> {
    let mut directions = Vec::with_capacity(SPHERE_SAMPLES + 32);
    // Fibonacci sphere.
    let golden = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    for i in 0..SPHERE_SAMPLES {
        let z = 1.0 - 2.0 * (i as f32 + 0.5) / SPHERE_SAMPLES as f32;
        let r = (1.0 - z * z).max(0.0).sqrt();
        if z >= MAX_ORGANIC_TILT_DEGREES.to_radians().cos() {
            let theta = golden * i as f32;
            directions.push(Candidate {
                rotation_deg: rotation_for([r * theta.cos(), r * theta.sin(), z]),
                mechanical_flat_face: false,
            });
        }
    }
    // Common tilts away from the current orientation.
    for angle in [30.0_f32, 45.0, -30.0, -45.0] {
        for rotation_deg in [[angle, 0.0], [0.0, angle]] {
            directions.push(Candidate {
                rotation_deg,
                mechanical_flat_face: false,
            });
        }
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
            directions.push(Candidate {
                rotation_deg: rotation_for(scale(sum, -1.0 / length)),
                mechanical_flat_face: (area >= faces.total_area * MECHANICAL_FACE_AREA_FRACTION)
                    && (area <= faces.total_area * MECHANICAL_FACE_MAX_AREA_FRACTION),
            });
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
    score_direction(&faces, rotation_deg, options).map(|scores| scores.orientation(rotation_deg))
}

/// The best orientation for `mesh` (given without rotation). Returns `None`
/// for an empty mesh or when nothing fits the height limit.
pub fn best_orientation(mesh: &Mesh, options: &OrientOptions) -> Option<Orientation> {
    options.settings.validate().ok()?;
    let faces = Faces::new(mesh);
    if faces.areas.is_empty() {
        return None;
    }
    let mut candidates = candidate_directions(&faces);
    candidates.push(Candidate {
        rotation_deg: [0.0, 0.0],
        mechanical_flat_face: false,
    });
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(candidates.len())
        .max(1);
    let chunk = candidates.len().div_ceil(threads);
    let faces = &faces;
    let scored: Vec<(Candidate, Option<Scores>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = candidates
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .map(|candidate| {
                            (
                                *candidate,
                                score_direction(faces, candidate.rotation_deg, options),
                            )
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    });
    let scored: Vec<(Candidate, Scores)> = scored
        .into_iter()
        .filter_map(|(candidate, scores)| scores.map(|scores| (candidate, scores)))
        .collect();
    let best = select_candidate(&scored, options)?;
    Some(best.1.orientation(best.0.rotation_deg))
}

fn select_candidate(
    scored: &[(Candidate, Scores)],
    options: &OrientOptions,
) -> Option<(Candidate, Scores)> {
    let minimum_supports = scored.iter().map(|entry| entry.1.support_count).min()?;
    let support_limit = minimum_supports as f32 * SUPPORT_COUNT_LIMIT;
    let eligible: Vec<(Candidate, Scores)> = scored
        .iter()
        .copied()
        .filter(|entry| entry.1.support_count as f32 <= support_limit)
        .collect();

    let best = match options.settings.objective {
        OrientationObjective::Balanced => {
            // Broad planar faces are the reliable contact choice for mechanical parts.
            // Keep that established behavior; organic figures rarely have one face
            // covering this fraction of their total surface.
            let mechanical = scored
                .iter()
                .filter(|entry| entry.0.mechanical_flat_face)
                .min_by(|a, b| a.1.score.total_cmp(&b.1.score));
            mechanical.or_else(|| {
                eligible.iter().min_by(|a, b| {
                    a.1.max_section_mm2
                        .total_cmp(&b.1.max_section_mm2)
                        .then_with(|| a.1.height_mm.total_cmp(&b.1.height_mm))
                        .then_with(|| a.1.overhang_area_mm2.total_cmp(&b.1.overhang_area_mm2))
                })
            })?
        }
        OrientationObjective::SupportArea => scored.iter().min_by(|a, b| {
            a.1.support_count
                .cmp(&b.1.support_count)
                .then_with(|| a.1.overhang_area_mm2.total_cmp(&b.1.overhang_area_mm2))
                .then_with(|| a.1.height_mm.total_cmp(&b.1.height_mm))
        })?,
        OrientationObjective::MinimumHeight => scored.iter().min_by(|a, b| {
            a.1.height_mm
                .total_cmp(&b.1.height_mm)
                .then_with(|| a.1.support_count.cmp(&b.1.support_count))
                .then_with(|| a.1.max_section_mm2.total_cmp(&b.1.max_section_mm2))
        })?,
        OrientationObjective::MinimumCrossSection => scored.iter().min_by(|a, b| {
            a.1.max_section_mm2
                .total_cmp(&b.1.max_section_mm2)
                .then_with(|| a.1.support_count.cmp(&b.1.support_count))
                .then_with(|| a.1.height_mm.total_cmp(&b.1.height_mm))
        })?,
        OrientationObjective::ProtectedFace => scored.iter().max_by(|a, b| {
            protected_alignment(a.0.rotation_deg, options)
                .total_cmp(&protected_alignment(b.0.rotation_deg, options))
                .then_with(|| b.1.support_count.cmp(&a.1.support_count))
                .then_with(|| b.1.height_mm.total_cmp(&a.1.height_mm))
        })?,
        OrientationObjective::Weighted => scored.iter().min_by(|a, b| {
            weighted_score(a.1, scored, options.settings).total_cmp(&weighted_score(
                b.1,
                scored,
                options.settings,
            ))
        })?,
    };
    Some(*best)
}

fn protected_alignment(rotation_deg: [f32; 2], options: &OrientOptions) -> f32 {
    let normal = options.settings.protected_face_normal;
    let length = dot(normal, normal).sqrt();
    if length <= f32::EPSILON {
        return 0.0;
    }
    dot(scale(normal, 1.0 / length), up_vector(rotation_deg))
}

fn weighted_score(
    scores: Scores,
    all: &[(Candidate, Scores)],
    settings: OrientationSettings,
) -> f32 {
    let normalize = |value: f32, metric: fn(Scores) -> f32| {
        let maximum = all
            .iter()
            .map(|entry| metric(entry.1))
            .fold(0.0_f32, f32::max);
        if maximum > f32::EPSILON {
            value / maximum
        } else {
            0.0
        }
    };
    settings.support_weight * normalize(scores.overhang_area_mm2, |scores| scores.overhang_area_mm2)
        + settings.height_weight * normalize(scores.height_mm, |scores| scores.height_mm)
        + settings.section_weight
            * normalize(scores.max_section_mm2, |scores| scores.max_section_mm2)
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

    fn load_bonus_figure() -> Mesh {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/scorpion-girl-1to20.stl");
        let mut file = std::fs::File::open(path).unwrap();
        let stl = stl_io::read_stl(&mut file).unwrap();
        Mesh {
            tris: stl
                .faces
                .into_iter()
                .map(|face| {
                    face.vertices.map(|index| {
                        let vertex = stl.vertices[index];
                        [vertex[0], vertex[1], vertex[2]]
                    })
                })
                .collect(),
        }
    }

    #[test]
    fn bonus_figure_uses_support_constrained_low_peel_pose() {
        let mesh = load_bonus_figure();
        let options = OrientOptions::default();
        let upright = evaluate(&mesh, [0.0, 0.0], &options).unwrap();
        let best = best_orientation(&mesh, &options).unwrap();
        let tilt = up_vector(best.rotation_deg)[2].acos().to_degrees();
        assert!((30.0..=45.0).contains(&tilt), "{best:?}, tilt {tilt}");
        assert!(
            best.max_section_mm2 < upright.max_section_mm2 * 0.5,
            "upright {upright:?}, best {best:?}"
        );
        assert!(
            best.support_count as f32 <= upright.support_count as f32 * SUPPORT_COUNT_LIMIT,
            "upright {upright:?}, best {best:?}"
        );
    }

    #[test]
    fn two_stage_objective_filters_supports_then_orders_peel_height_area() {
        let candidate =
            |id, support_count, max_section_mm2, height_mm, overhang_area_mm2, score| {
                (
                    Candidate {
                        rotation_deg: [id, 0.0],
                        mechanical_flat_face: false,
                    },
                    Scores {
                        height_mm,
                        overhang_area_mm2,
                        support_count,
                        max_section_mm2,
                        score,
                    },
                )
            };
        let scored = [
            candidate(0.0, 100, 400.0, 5.0, 0.0, 0.0),
            candidate(1.0, 114, 200.0, 20.0, 10.0, 0.1),
            // Lower peel, but outside 1.15x the 100-contact minimum.
            candidate(2.0, 116, 100.0, 1.0, 0.0, 0.0),
            candidate(3.0, 114, 200.0, 15.0, 10.0, 0.2),
            // An arbitrary diagnostic score must not override the new ordering.
            candidate(4.0, 115, 200.0, 15.0, 5.0, 999.0),
        ];
        let best = select_candidate(&scored, &OrientOptions::default()).unwrap();
        assert_eq!(best.0.rotation_deg, [4.0, 0.0]);
        assert_eq!(best.1.support_count, 115);
        assert_eq!(best.1.max_section_mm2, 200.0);
        assert_eq!(best.1.height_mm, 15.0);
        assert_eq!(best.1.overhang_area_mm2, 5.0);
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
    fn selectable_objectives_height_protected_face_and_weights_are_respected() {
        let mesh = box_mesh([5.0, 5.0, 50.0]);
        let height_options = OrientOptions {
            settings: OrientationSettings {
                objective: OrientationObjective::MinimumHeight,
                ..OrientationSettings::default()
            },
            ..OrientOptions::default()
        };
        let shortest = best_orientation(&mesh, &height_options).unwrap();
        assert!((shortest.height_mm - 5.0).abs() < 0.01, "{shortest:?}");

        let protected_options = OrientOptions {
            settings: OrientationSettings {
                objective: OrientationObjective::ProtectedFace,
                protected_face_normal: [0.0, 0.0, 1.0],
                ..OrientationSettings::default()
            },
            ..OrientOptions::default()
        };
        let protected = best_orientation(&mesh, &protected_options).unwrap();
        assert!(dot(up_vector(protected.rotation_deg), [0.0, 0.0, 1.0]) > 0.999);
        assert!((protected.height_mm - 50.0).abs() < 0.01);

        let weighted_options = OrientOptions {
            settings: OrientationSettings {
                objective: OrientationObjective::Weighted,
                support_weight: 0.0,
                height_weight: 1.0,
                section_weight: 0.0,
                ..OrientationSettings::default()
            },
            ..OrientOptions::default()
        };
        let weighted = best_orientation(&mesh, &weighted_options).unwrap();
        assert!((weighted.height_mm - 5.0).abs() < 0.01);
        let mut invalid = weighted_options;
        invalid.settings.height_weight = f32::NAN;
        assert!(best_orientation(&mesh, &invalid).is_none());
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
        assert_eq!(best.support_count, 0, "{best:?}");
        assert!((best.height_mm - 4.0).abs() < 0.01, "{best:?}");
        assert!((best.max_section_mm2 - 600.0).abs() < 0.01, "{best:?}");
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
