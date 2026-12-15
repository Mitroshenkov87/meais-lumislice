use lumislice_core::{Error, Result};
use lumislice_mesh_ops::{check_manifold, from_manifold, to_manifold};
use lumislice_slice::{Mesh, Tri};
use manifold_rust::{csg_tree::CsgNode, linalg::Vec3, manifold::Manifold, types::OpType};
use std::collections::HashMap;
use std::str::FromStr;

mod advanced;

pub use advanced::{
    add_advanced_supports_on_platform, build_support_network, AdvancedSupportOptions,
    SupportNetwork, SupportSegment, SupportSegmentKind, SupportStructure,
};

const PROFILE_DATA: &str = include_str!("../../lumislice-core/data/supports/profiles.toml");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupportLevel {
    Light,
    Medium,
    Heavy,
}

impl SupportLevel {
    fn profile_name(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Medium => "Middle",
            Self::Heavy => "Heavy",
        }
    }
}

impl FromStr for SupportLevel {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value.to_ascii_lowercase().as_str() {
            "light" => Ok(Self::Light),
            "medium" | "middle" => Ok(Self::Medium),
            "heavy" => Ok(Self::Heavy),
            _ => Err(Error::Invalid(format!(
                "unsupported support level: {value}; expected light, medium, or heavy"
            ))),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SupportProfile {
    pub contact_tip_diameter_mm: f32,
    pub contact_tip_length_mm: f32,
    pub pillar_diameter_mm: f32,
    pub overhang_angle_degrees: f32,
    pub density_percent: f32,
    pub raft_area_ratio_percent: f32,
    pub raft_thickness_mm: f32,
    pub raft_height_mm: f32,
}

impl SupportProfile {
    pub fn load(level: SupportLevel) -> Result<Self> {
        let document = PROFILE_DATA.parse::<toml::Value>().map_err(|error| {
            Error::Invalid(format!("failed to parse support profiles: {error}"))
        })?;
        let entries = document
            .get("support_profile")
            .and_then(toml::Value::as_array)
            .ok_or_else(|| Error::Invalid("support_profile array is missing".into()))?;
        let entry = entries
            .iter()
            .find(|entry| {
                entry.get("name").and_then(toml::Value::as_str) == Some(level.profile_name())
            })
            .ok_or_else(|| {
                Error::Invalid(format!("missing {} support profile", level.profile_name()))
            })?;
        let values = entry
            .get("values")
            .and_then(toml::Value::as_array)
            .ok_or_else(|| Error::Invalid("support profile has no values".into()))?;
        let number = |index: usize| -> Result<f32> {
            values
                .get(index)
                .and_then(|value| {
                    value
                        .as_float()
                        .or_else(|| value.as_integer().map(|integer| integer as f64))
                })
                .map(|value| value as f32)
                .ok_or_else(|| Error::Invalid(format!("support profile value {index} is invalid")))
        };
        Ok(Self {
            contact_tip_diameter_mm: number(70)?,
            contact_tip_length_mm: number(66)?,
            pillar_diameter_mm: number(7)?,
            overhang_angle_degrees: number(28)?,
            density_percent: number(53)?,
            raft_area_ratio_percent: number(20)?,
            raft_thickness_mm: number(25)?,
            raft_height_mm: number(23)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactKind {
    Overhang,
    Island,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactPoint {
    pub position: [f32; 3],
    pub kind: ContactKind,
}

pub fn detect_overhangs(mesh: &Mesh, overhang_angle_degrees: f32) -> Vec<ContactPoint> {
    if !overhang_angle_degrees.is_finite() || !(0.0..90.0).contains(&overhang_angle_degrees) {
        return Vec::new();
    }
    let threshold = -overhang_angle_degrees.to_radians().cos();
    let platform_z = mesh.bounds().0[2] + 0.05;
    mesh.tris
        .iter()
        .filter_map(|triangle| {
            let normal = triangle_normal(triangle)?;
            if normal[2] >= threshold || triangle_centroid(triangle)[2] <= platform_z {
                return None;
            }
            Some(ContactPoint {
                position: triangle_centroid(triangle),
                kind: ContactKind::Overhang,
            })
        })
        .collect()
}

pub fn detect_islands(mesh: &Mesh, layer_height_mm: f32) -> Vec<ContactPoint> {
    detect_islands_with_spacing(mesh, layer_height_mm, None)
}

fn detect_islands_with_spacing(
    mesh: &Mesh,
    layer_height_mm: f32,
    spacing_mm: Option<f32>,
) -> Vec<ContactPoint> {
    if !layer_height_mm.is_finite() || layer_height_mm <= 0.0 {
        return Vec::new();
    }
    islands_from_components(&connected_components(mesh), layer_height_mm, spacing_mm)
}

fn islands_from_components(
    components: &[Component],
    layer_height_mm: f32,
    spacing_mm: Option<f32>,
) -> Vec<ContactPoint> {
    let platform_z = components
        .iter()
        .map(|component| component.min_z)
        .fold(f32::INFINITY, f32::min);
    let mut points = Vec::new();
    for component in components
        .iter()
        .filter(|component| component.min_z > platform_z + layer_height_mm)
    {
        let samples = spacing_mm
            .map(|spacing| sample_bottom(&component.bottom, spacing))
            .unwrap_or_default();
        if samples.is_empty() {
            points.push(ContactPoint {
                position: component.contact,
                kind: ContactKind::Island,
            });
        } else {
            points.extend(samples.into_iter().map(|position| ContactPoint {
                position,
                kind: ContactKind::Island,
            }));
        }
    }
    points
}

/// Grid-samples the downward bottom faces of an island so that every part of the
/// bottom is within `spacing / sqrt(2)` of a contact point.
fn sample_bottom(bottom: &[Tri], spacing_mm: f32) -> Vec<[f32; 3]> {
    if bottom.is_empty() || !spacing_mm.is_finite() || spacing_mm <= 0.0 {
        return Vec::new();
    }
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for triangle in bottom {
        for vertex in triangle {
            for axis in 0..3 {
                lo[axis] = lo[axis].min(vertex[axis]);
                hi[axis] = hi[axis].max(vertex[axis]);
            }
        }
    }
    let z = lo[2];
    let cells = |extent: f32| ((extent / spacing_mm).ceil() as usize).max(1);
    let nx = cells(hi[0] - lo[0]);
    let ny = cells(hi[1] - lo[1]);
    if nx.saturating_mul(ny) > 4096 {
        return Vec::new();
    }
    let step_x = (hi[0] - lo[0]) / nx as f32;
    let step_y = (hi[1] - lo[1]) / ny as f32;
    let mut samples = Vec::new();
    for ix in 0..nx {
        for iy in 0..ny {
            let x = lo[0] + (ix as f32 + 0.5) * step_x;
            let y = lo[1] + (iy as f32 + 0.5) * step_y;
            if bottom
                .iter()
                .any(|triangle| point_in_triangle_xy([x, y], triangle))
            {
                samples.push([x, y, z]);
            }
        }
    }
    samples
}

fn point_in_triangle_xy(point: [f32; 2], triangle: &Tri) -> bool {
    let sign = |a: [f32; 3], b: [f32; 3]| {
        (point[0] - b[0]) * (a[1] - b[1]) - (a[0] - b[0]) * (point[1] - b[1])
    };
    let d1 = sign(triangle[0], triangle[1]);
    let d2 = sign(triangle[1], triangle[2]);
    let d3 = sign(triangle[2], triangle[0]);
    let has_negative = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_positive = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_negative && has_positive)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SupportPoint {
    pub position: [f32; 3],
    pub level: SupportLevel,
}

pub fn auto_support_points(
    mesh: &Mesh,
    level: SupportLevel,
    layer_height_mm: f32,
) -> Result<Vec<ContactPoint>> {
    let profile = SupportProfile::load(level)?;
    // Island contacts are re-sampled below, so only overhangs take part in the
    // spacing filter. The sort is stable and total, so sorting the overhangs
    // alone yields the same order as sorting them together with the islands
    // and removing the islands afterwards.
    let mut contacts = detect_overhangs(mesh, profile.overhang_angle_degrees);
    contacts.sort_by(|left, right| {
        left.position[2]
            .total_cmp(&right.position[2])
            .then_with(|| left.position[0].total_cmp(&right.position[0]))
            .then_with(|| left.position[1].total_cmp(&right.position[1]))
    });
    let spacing = profile.pillar_diameter_mm * (100.0 / profile.density_percent).max(1.2);
    // Islands are re-sampled densely enough that the contact tips cover their bottom face.
    let island_spacing = profile.contact_tip_diameter_mm.max(0.3);
    let islands = detect_islands_with_spacing(mesh, layer_height_mm, Some(island_spacing));
    Ok(select_spaced(islands, contacts, spacing))
}

/// Keeps every island contact, then greedily accepts each overhang contact (in
/// order) whose distance to every already selected point is at least `spacing`.
fn select_spaced(
    islands: Vec<ContactPoint>,
    contacts: Vec<ContactPoint>,
    spacing: f32,
) -> Vec<ContactPoint> {
    let mut selected = islands;
    let Some(mut grid) = SpacingGrid::new(&selected, &contacts, spacing) else {
        return select_spaced_naive(selected, contacts, spacing);
    };
    for contact in &selected {
        grid.insert(contact.position);
    }
    for contact in contacts {
        if grid.is_clear(contact.position) {
            grid.insert(contact.position);
            selected.push(contact);
        }
    }
    selected
}

fn select_spaced_naive(
    mut selected: Vec<ContactPoint>,
    contacts: Vec<ContactPoint>,
    spacing: f32,
) -> Vec<ContactPoint> {
    for contact in contacts {
        if selected
            .iter()
            .all(|existing| far_enough(existing.position, contact.position, spacing))
        {
            selected.push(contact);
        }
    }
    selected
}

fn far_enough(existing: [f32; 3], candidate: [f32; 3], spacing: f32) -> bool {
    let dx = existing[0] - candidate[0];
    let dy = existing[1] - candidate[1];
    let dz = existing[2] - candidate[2];
    dx * dx + dy * dy + dz * dz >= spacing * spacing
}

/// Uniform hash grid used to answer "is any selected point closer than
/// `spacing`" without scanning every selected point. Cells are slightly larger
/// than `spacing`, so every point that the f32 distance test can reject lies in
/// the 3x3x3 block of cells around the candidate. Within a cell, points keep
/// their selection order.
struct SpacingGrid {
    cell: f64,
    spacing: f32,
    cells: HashMap<[i64; 3], Vec<[f32; 3]>>,
}

impl SpacingGrid {
    /// Returns `None` when the inputs are outside the range where the grid is
    /// provably equivalent to the exhaustive scan (non-finite values, a
    /// non-positive spacing, or astronomically large coordinates); the caller
    /// then uses the exhaustive scan.
    fn new(selected: &[ContactPoint], contacts: &[ContactPoint], spacing: f32) -> Option<Self> {
        if !spacing.is_finite() || spacing <= 0.0 || !(spacing * spacing).is_finite() {
            return None;
        }
        let cell = f64::from(spacing) * (1.0 + 1.0e-3);
        let limit = cell * 1.0e9;
        let in_range = selected.iter().chain(contacts).all(|contact| {
            contact
                .position
                .iter()
                .all(|value| value.is_finite() && f64::from(value.abs()) < limit)
        });
        in_range.then(|| Self {
            cell,
            spacing,
            cells: HashMap::new(),
        })
    }

    fn key(&self, position: [f32; 3]) -> [i64; 3] {
        position.map(|value| (f64::from(value) / self.cell).floor() as i64)
    }

    fn insert(&mut self, position: [f32; 3]) {
        let key = self.key(position);
        self.cells.entry(key).or_default().push(position);
    }

    fn is_clear(&self, position: [f32; 3]) -> bool {
        let [x, y, z] = self.key(position);
        for kx in x - 1..=x + 1 {
            for ky in y - 1..=y + 1 {
                for kz in z - 1..=z + 1 {
                    if let Some(points) = self.cells.get(&[kx, ky, kz]) {
                        if !points
                            .iter()
                            .all(|existing| far_enough(*existing, position, self.spacing))
                        {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }
}

pub fn add_support_points(mesh: &Mesh, points: &[SupportPoint]) -> Result<Mesh> {
    add_support_points_on_platform(mesh, points, mesh.bounds().0[2])
}

pub fn add_support_points_on_platform(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
) -> Result<Mesh> {
    if points.is_empty() {
        return Ok(mesh.clone());
    }
    if points
        .iter()
        .any(|point| !point.position.iter().all(|value| value.is_finite()))
    {
        return Err(Error::Invalid("support position must be finite".into()));
    }
    let mut profiles: Vec<(SupportLevel, SupportProfile)> = Vec::new();
    let mut profile_of_point = Vec::with_capacity(points.len());
    for point in points {
        let index = match profiles.iter().position(|(level, _)| *level == point.level) {
            Some(index) => index,
            None => {
                profiles.push((point.level, SupportProfile::load(point.level)?));
                profiles.len() - 1
            }
        };
        profile_of_point.push(index);
    }
    let mesh = to_manifold(mesh)?;

    // Columns are built and batch-unioned in parallel, one slab of the plate
    // (sorted along X) per worker, so each worker's columns are spatially
    // close. The slab order is fixed, which keeps the output deterministic.
    let mut order: Vec<usize> = (0..points.len()).collect();
    order.sort_by(|&left, &right| {
        points[left].position[0]
            .total_cmp(&points[right].position[0])
            .then(left.cmp(&right))
    });
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .clamp(1, 16)
        .min(points.len());
    let chunk = points.len().div_ceil(workers);
    let profiles = &profiles;
    let profile_of_point = &profile_of_point;
    let slabs: Vec<Result<Manifold>> = std::thread::scope(|scope| {
        let handles: Vec<_> = order
            .chunks(chunk)
            .map(|indices| {
                scope.spawn(move || -> Result<Manifold> {
                    let mut builder = ColumnBuilder::default();
                    let mut leaves = Vec::with_capacity(indices.len());
                    for &index in indices {
                        let profile_index = profile_of_point[index];
                        let column = builder.column(
                            profile_index,
                            &profiles[profile_index].1,
                            platform_z,
                            points[index].position,
                        );
                        check_manifold(&column, "support column")?;
                        leaves.push(CsgNode::leaf(column.into_impl()));
                    }
                    let slab = Manifold::from_impl(CsgNode::op_n(OpType::Add, leaves).evaluate());
                    check_manifold(&slab, "support union")?;
                    Ok(slab)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err(Error::Invalid("support union worker panicked".into())))
            })
            .collect()
    });
    let mut leaves = Vec::with_capacity(slabs.len());
    for slab in slabs {
        leaves.push(CsgNode::leaf(slab?.into_impl()));
    }
    let supports = Manifold::from_impl(CsgNode::op_n(OpType::Add, leaves).evaluate());
    check_manifold(&supports, "support union")?;
    let result = mesh.union(&supports);
    check_manifold(&result, "support union")?;
    from_manifold(&result, "support union")
}

pub fn add_supports(mesh: &Mesh, level: SupportLevel) -> Result<Mesh> {
    let points: Vec<_> = auto_support_points(mesh, level, 0.05)?
        .into_iter()
        .map(|contact| SupportPoint {
            position: contact.position,
            level,
        })
        .collect();
    add_support_points(mesh, &points)
}

#[derive(Debug)]
struct Component {
    min_z: f32,
    contact: [f32; 3],
    /// Downward-facing triangles lying on the bottom plane of this component.
    bottom: Vec<Tri>,
}

/// Groups triangles that share a bit-identical vertex. Components are ordered by
/// their lowest triangle index and list their triangles in ascending index
/// order, matching a flood fill started from each unvisited triangle in turn.
fn connected_components(mesh: &Mesh) -> Vec<Component> {
    let count = mesh.tris.len();
    let mut parent: Vec<usize> = (0..count).collect();
    let mut first_triangle: HashMap<[u32; 3], usize> = HashMap::with_capacity(count / 2 + 1);
    for (index, triangle) in mesh.tris.iter().enumerate() {
        for vertex in triangle {
            let key = vertex.map(f32::to_bits);
            let other = *first_triangle.entry(key).or_insert(index);
            union_sets(&mut parent, index, other);
        }
    }
    let mut component_of_root: HashMap<usize, usize> = HashMap::new();
    let mut members: Vec<Vec<usize>> = Vec::new();
    for index in 0..count {
        let root = find_set(&mut parent, index);
        let component = *component_of_root.entry(root).or_insert_with(|| {
            members.push(Vec::new());
            members.len() - 1
        });
        members[component].push(index);
    }
    members
        .iter()
        .map(|indices| component_from(mesh, indices))
        .collect()
}

fn find_set(parent: &mut [usize], mut index: usize) -> usize {
    let mut root = index;
    while parent[root] != root {
        root = parent[root];
    }
    while parent[index] != root {
        let next = parent[index];
        parent[index] = root;
        index = next;
    }
    root
}

fn union_sets(parent: &mut [usize], left: usize, right: usize) {
    let left = find_set(parent, left);
    let right = find_set(parent, right);
    if left != right {
        // Keep the smaller index as root; any deterministic choice works.
        let (low, high) = if left < right {
            (left, right)
        } else {
            (right, left)
        };
        parent[high] = low;
    }
}

fn component_from(mesh: &Mesh, indices: &[usize]) -> Component {
    let mut min_z = f32::INFINITY;
    let mut contact = [0.0; 3];
    let mut vertex_min_z = f32::INFINITY;
    for &index in indices {
        let triangle = mesh.tris[index];
        let z = triangle_centroid(&triangle)[2];
        if z < min_z {
            min_z = z;
            contact = triangle_centroid(&triangle);
        }
        for vertex in triangle {
            vertex_min_z = vertex_min_z.min(vertex[2]);
        }
    }
    let mut bottom = Vec::new();
    for &index in indices {
        let triangle = mesh.tris[index];
        let downward = triangle_normal(&triangle).is_some_and(|normal| normal[2] < -0.5);
        let on_bottom = triangle
            .iter()
            .all(|vertex| vertex[2] <= vertex_min_z + 1.0e-3);
        if downward && on_bottom {
            bottom.push(triangle);
        }
    }
    Component {
        min_z,
        contact,
        bottom,
    }
}

fn triangle_normal(triangle: &Tri) -> Option<[f32; 3]> {
    let a = sub(triangle[1], triangle[0]);
    let b = sub(triangle[2], triangle[0]);
    let normal = cross(a, b);
    let length = dot(normal, normal).sqrt();
    if length <= f32::EPSILON || !length.is_finite() {
        return None;
    }
    Some([normal[0] / length, normal[1] / length, normal[2] / length])
}

fn triangle_centroid(triangle: &Tri) -> [f32; 3] {
    [
        (triangle[0][0] + triangle[1][0] + triangle[2][0]) / 3.0,
        (triangle[0][1] + triangle[1][1] + triangle[2][1]) / 3.0,
        (triangle[0][2] + triangle[1][2] + triangle[2][2]) / 3.0,
    ]
}

fn sub(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    [left[0] - right[0], left[1] - right[1], left[2] - right[2]]
}

fn cross(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ]
}

fn dot(left: [f32; 3], right: [f32; 3]) -> f32 {
    left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
}

#[cfg(test)]
fn support_column(profile: &SupportProfile, platform_z: f32, contact: [f32; 3]) -> Manifold {
    ColumnBuilder::default().column(0, profile, platform_z, contact)
}

/// Builds support columns. The tip cone and the raft ring depend only on the
/// profile (and the tip height), so they are built once and translated into
/// place instead of being rebuilt for every column.
#[derive(Default)]
struct ColumnBuilder {
    tips: HashMap<(usize, u32), Manifold>,
    rafts: HashMap<usize, Option<Manifold>>,
}

impl ColumnBuilder {
    /// `profile_key` identifies `profile` within this builder's caches.
    fn column(
        &mut self,
        profile_key: usize,
        profile: &SupportProfile,
        platform_z: f32,
        contact: [f32; 3],
    ) -> Manifold {
        const CONTACT_EMBED_MM: f32 = 0.5;

        let pillar_radius = profile.pillar_diameter_mm * 0.5;
        let tip_radius = profile.contact_tip_diameter_mm * 0.5;
        let tip_end = contact[2] + CONTACT_EMBED_MM;
        // A contact closer to the platform than the tip length must not push
        // the cone through the build plate.
        let tip_start = contact[2] - profile.contact_tip_length_mm;
        let tip_start = if tip_start < platform_z && tip_end > platform_z {
            platform_z
        } else {
            tip_start
        };
        let body_start = platform_z + profile.raft_height_mm;
        let tip_height = tip_end - tip_start;
        let tip = self
            .tips
            .entry((profile_key, tip_height.to_bits()))
            .or_insert_with(|| {
                Manifold::cylinder_centered(
                    f64::from(tip_height),
                    f64::from(pillar_radius),
                    f64::from(tip_radius),
                    64,
                    true,
                )
            });
        let mut support = tip.translate(Vec3::new(
            f64::from(contact[0]),
            f64::from(contact[1]),
            f64::from((tip_start + tip_end) * 0.5),
        ));
        if tip_start > body_start {
            let body = Manifold::cylinder_centered(
                f64::from(tip_start - body_start),
                f64::from(pillar_radius),
                f64::from(pillar_radius),
                64,
                true,
            )
            .translate(Vec3::new(
                f64::from(contact[0]),
                f64::from(contact[1]),
                f64::from(body_start + (tip_start - body_start) * 0.5),
            ));
            support = support.union(&body);
        }

        let raft = self
            .rafts
            .entry(profile_key)
            .or_insert_with(|| raft_ring(profile));
        if let Some(raft) = raft {
            support = support.union(&raft.translate(Vec3::new(
                f64::from(contact[0]),
                f64::from(contact[1]),
                f64::from(platform_z + profile.raft_height_mm * 0.5),
            )));
        }
        support
    }
}

/// The raft ring centred on the origin, or `None` when the profile has no raft.
fn raft_ring(profile: &SupportProfile) -> Option<Manifold> {
    let pillar_radius = profile.pillar_diameter_mm * 0.5;
    let raft_radius = pillar_radius * profile.raft_area_ratio_percent / 100.0;
    let inner_radius = raft_radius - profile.raft_thickness_mm;
    if !(raft_radius > 0.0 && inner_radius > 0.0 && profile.raft_height_mm > 0.0) {
        return None;
    }
    let outer = Manifold::cylinder_centered(
        f64::from(profile.raft_height_mm),
        f64::from(raft_radius),
        f64::from(raft_radius),
        64,
        true,
    );
    let inner = Manifold::cylinder_centered(
        f64::from(profile.raft_height_mm),
        f64::from(inner_radius),
        f64::from(inner_radius),
        64,
        true,
    );
    Some(outer.difference(&inner))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(size: f32, z: f32) -> Mesh {
        let a = [0.0, 0.0, z];
        let b = [size, 0.0, z];
        let c = [size, size, z];
        let d = [0.0, size, z];
        let e = [0.0, 0.0, z + size];
        let f = [size, 0.0, z + size];
        let g = [size, size, z + size];
        let h = [0.0, size, z + size];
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
    fn medium_profile_comes_from_embedded_data() {
        let profile = SupportProfile::load(SupportLevel::Medium).unwrap();
        assert_eq!(profile.contact_tip_diameter_mm, 0.8);
        assert_eq!(profile.pillar_diameter_mm, 1.2);
        assert_eq!(profile.overhang_angle_degrees, 45.0);
        assert_eq!(profile.density_percent, 50.0);
        assert_eq!(profile.raft_area_ratio_percent, 110.0);
        assert_eq!(profile.raft_thickness_mm, 0.2);
        assert_eq!(profile.raft_height_mm, 0.5);
    }

    #[test]
    fn overhang_detection_finds_downward_faces() {
        let mesh = Mesh {
            tris: vec![[[0.0, 0.0, 2.5], [0.0, 2.0, 2.0], [2.0, 0.0, 2.0]]],
        };
        let contacts = detect_overhangs(&mesh, 45.0);
        assert_eq!(contacts.len(), 1);
        assert_eq!(contacts[0].kind, ContactKind::Overhang);
        assert!(detect_overhangs(&cube(2.0, 0.0), 45.0).is_empty());
    }

    #[test]
    fn island_detection_finds_new_disconnected_body() {
        let mut mesh = cube(4.0, 0.0);
        mesh.tris.extend(cube(1.0, 6.0).tris);
        let contacts = detect_islands(&mesh, 0.05);
        assert_eq!(contacts.len(), 1);
        assert_eq!(contacts[0].kind, ContactKind::Island);
        assert_eq!(contacts[0].position[2], 6.0);
        assert!(detect_islands(&cube(4.0, 0.0), 0.05).is_empty());
    }

    #[test]
    fn low_contact_tip_stays_above_the_platform() {
        let profile = SupportProfile::load(SupportLevel::Medium).unwrap();
        assert!(profile.contact_tip_length_mm > 0.3);
        let support = support_column(&profile, 0.0, [2.0, 3.0, 0.3]);
        check_manifold(&support, "low support").unwrap();
        let mesh = from_manifold(&support, "low support").unwrap();
        let (lo, hi) = mesh.bounds();
        assert!(lo[2] >= 0.0, "{lo:?}");
        assert!((hi[2] - 0.8).abs() < 0.0001);
    }

    #[test]
    fn support_tip_embeds_into_the_contact_surface() {
        let profile = SupportProfile::load(SupportLevel::Medium).unwrap();
        let support = support_column(&profile, 0.0, [2.0, 3.0, 6.0]);
        let mesh = from_manifold(&support, "test support").unwrap();
        let (lo, hi) = mesh.bounds();
        assert!(lo[2] >= 0.0);
        assert!((hi[2] - 6.5).abs() < 0.0001);
    }

    /// The original flood fill (quadratic), kept as the reference for the
    /// union-find version.
    fn reference_components(mesh: &Mesh) -> Vec<Component> {
        use std::collections::BTreeSet;
        let shares_vertex = |left: Tri, right: Tri| {
            left.iter().any(|left_vertex| {
                right.iter().any(|right_vertex| {
                    left_vertex
                        .iter()
                        .zip(right_vertex.iter())
                        .all(|(left, right)| left.to_bits() == right.to_bits())
                })
            })
        };
        let mut visited = BTreeSet::new();
        let mut components = Vec::new();
        for start in 0..mesh.tris.len() {
            if visited.contains(&start) {
                continue;
            }
            let mut stack = vec![start];
            let mut indices = BTreeSet::new();
            while let Some(index) = stack.pop() {
                if !visited.insert(index) {
                    continue;
                }
                indices.insert(index);
                for (other, triangle) in mesh.tris.iter().enumerate() {
                    if !visited.contains(&other) && shares_vertex(mesh.tris[index], *triangle) {
                        stack.push(other);
                    }
                }
            }
            let indices: Vec<usize> = indices.into_iter().collect();
            components.push(component_from(mesh, &indices));
        }
        components
    }

    /// The original selection: islands first, then the exhaustive spacing scan.
    fn reference_points(
        mesh: &Mesh,
        level: SupportLevel,
        layer_height_mm: f32,
    ) -> Vec<ContactPoint> {
        let profile = SupportProfile::load(level).unwrap();
        let components = reference_components(mesh);
        let mut contacts = detect_overhangs(mesh, profile.overhang_angle_degrees);
        contacts.extend(islands_from_components(&components, layer_height_mm, None));
        contacts.sort_by(|left, right| {
            left.position[2]
                .total_cmp(&right.position[2])
                .then_with(|| left.position[0].total_cmp(&right.position[0]))
                .then_with(|| left.position[1].total_cmp(&right.position[1]))
        });
        let spacing = profile.pillar_diameter_mm * (100.0 / profile.density_percent).max(1.2);
        let island_spacing = profile.contact_tip_diameter_mm.max(0.3);
        contacts.retain(|contact| contact.kind != ContactKind::Island);
        let islands = islands_from_components(&components, layer_height_mm, Some(island_spacing));
        select_spaced_naive(islands, contacts, spacing)
    }

    fn assert_components_match(mesh: &Mesh) {
        let fast = connected_components(mesh);
        let reference = reference_components(mesh);
        assert_eq!(fast.len(), reference.len());
        for (left, right) in fast.iter().zip(&reference) {
            assert_eq!(left.min_z.to_bits(), right.min_z.to_bits());
            assert_eq!(
                left.contact.map(f32::to_bits),
                right.contact.map(f32::to_bits)
            );
            assert_eq!(left.bottom, right.bottom);
        }
    }

    fn assert_points_match(mesh: &Mesh) {
        for level in [
            SupportLevel::Light,
            SupportLevel::Medium,
            SupportLevel::Heavy,
        ] {
            let fast = auto_support_points(mesh, level, 0.05).unwrap();
            let reference = reference_points(mesh, level, 0.05);
            assert_eq!(fast, reference, "{level:?}");
        }
    }

    /// Deterministic pseudo-random "triangle soup" with welded vertices: a
    /// height-field sheet with bumps and floating shards, many overhangs.
    fn noisy_mesh(seed: u64, size: usize) -> Mesh {
        let mut state = seed;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 33) as f32) / (1u64 << 31) as f32
        };
        let mut heights = vec![0.0_f32; (size + 1) * (size + 1)];
        for height in &mut heights {
            *height = 2.0 + next() * 6.0;
        }
        let vertex = |x: usize, y: usize, heights: &[f32]| {
            [x as f32 * 0.7, y as f32 * 0.7, heights[y * (size + 1) + x]]
        };
        let mut tris = Vec::new();
        for y in 0..size {
            for x in 0..size {
                let a = vertex(x, y, &heights);
                let b = vertex(x + 1, y, &heights);
                let c = vertex(x + 1, y + 1, &heights);
                let d = vertex(x, y + 1, &heights);
                // Mixed winding so some faces point downwards.
                if next() < 0.5 {
                    tris.push([a, c, b]);
                    tris.push([a, d, c]);
                } else {
                    tris.push([a, b, c]);
                    tris.push([a, c, d]);
                }
            }
        }
        for _ in 0..size {
            let origin = [
                next() * size as f32,
                next() * size as f32,
                1.0 + next() * 10.0,
            ];
            let tri = [
                origin,
                [origin[0] + next(), origin[1], origin[2] + next() * 0.1],
                [origin[0], origin[1] + next(), origin[2] + next() * 0.1],
            ];
            tris.push(tri);
        }
        let mut mesh = Mesh { tris };
        mesh.tris.extend(cube(4.0, 0.0).tris);
        mesh.tris.extend(cube(1.0, 6.0).tris);
        mesh.tris.extend(cube(1.5, 9.0).tris);
        mesh
    }

    #[test]
    fn fast_components_match_the_reference_flood_fill() {
        let mut two = cube(4.0, 0.0);
        two.tris.extend(cube(1.0, 6.0).tris);
        assert_components_match(&cube(2.0, 0.0));
        assert_components_match(&two);
        for seed in 1..4 {
            assert_components_match(&noisy_mesh(seed, 24));
        }
    }

    #[test]
    fn fast_support_points_match_the_reference_selection() {
        let mut two = cube(4.0, 0.0);
        two.tris.extend(cube(1.0, 6.0).tris);
        assert_points_match(&cube(2.0, 0.0));
        assert_points_match(&two);
        for seed in 1..4 {
            assert_points_match(&noisy_mesh(seed, 20));
        }
    }

    #[test]
    fn spacing_grid_matches_exhaustive_scan_on_dense_points() {
        let mut state = 7_u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 33) as f32) / (1u64 << 31) as f32
        };
        let point = |position| ContactPoint {
            position,
            kind: ContactKind::Overhang,
        };
        let spacing = 1.0;
        let mut contacts: Vec<_> = (0..4000)
            .map(|_| point([next() * 20.0 - 10.0, next() * 20.0 - 10.0, next() * 5.0]))
            .collect();
        // Points exactly `spacing` apart along an axis and across cell borders.
        contacts.extend((0..50).map(|i| point([i as f32 * spacing, 0.0, -1.0])));
        contacts.extend((0..50).map(|i| point([i as f32 * spacing - 0.5, 3.0, -1.0])));
        let islands = vec![point([0.25, 0.25, 0.25]), point([-3.0, 4.0, 1.0])];
        assert_eq!(
            select_spaced(islands.clone(), contacts.clone(), spacing),
            select_spaced_naive(islands, contacts, spacing)
        );
    }

    /// Set LUMISLICE_SUPPORTS_REFERENCE_STL to an STL path to compare against the
    /// reference implementation on a real model (slow: the reference is quadratic).
    #[test]
    #[ignore]
    fn fast_support_points_match_the_reference_on_a_real_model() {
        let path = std::env::var("LUMISLICE_SUPPORTS_REFERENCE_STL").unwrap();
        let mesh = lumislice_slice::stl::load_stl(std::path::Path::new(&path)).unwrap();
        let fast = auto_support_points(&mesh, SupportLevel::Medium, 0.05).unwrap();
        let reference = reference_points(&mesh, SupportLevel::Medium, 0.05);
        eprintln!(
            "{} triangles, {} support points",
            mesh.tris.len(),
            fast.len()
        );
        assert_eq!(fast, reference);
    }

    #[test]
    fn supports_add_manifold_volume() {
        let mut mesh = cube(4.0, 0.0);
        mesh.tris.extend(cube(1.0, 6.0).tris);
        let original_volume = to_manifold(&mesh).unwrap().volume();
        let supported = add_supports(&mesh, SupportLevel::Medium).unwrap();
        let manifold = to_manifold(&supported).unwrap();
        assert!(manifold.volume() > original_volume);
        check_manifold(&manifold, "test supports").unwrap();
    }
}
