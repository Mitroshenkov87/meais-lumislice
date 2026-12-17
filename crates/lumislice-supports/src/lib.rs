use lumislice_core::{Error, Result};
use lumislice_mesh_ops::check_manifold;
#[cfg(test)]
use lumislice_mesh_ops::{from_manifold, to_manifold};
use lumislice_slice::{Mesh, Tri};
use manifold_rust::{csg_tree::CsgNode, linalg::Vec3, manifold::Manifold, types::OpType};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::str::FromStr;

mod advanced;
mod authoring;
mod estimate;
mod islands;

pub use advanced::{
    add_advanced_supports_on_platform, add_advanced_supports_with_profile, build_support_network,
    build_support_network_with_profile, AdvancedSupportOptions, SupportNetwork, SupportSegment,
    SupportSegmentKind, SupportStructure,
};
pub use authoring::{contacts_in_contour, mirrored_positions, resample_stroke, SymmetryAxis};
pub use estimate::{estimate_supports, estimate_supports_for_faces, SupportEstimate};
pub use islands::{
    detect_layer_islands, detect_layer_islands_with_control, LayerIsland,
    SUPPORT_GENERATION_CANCELLED,
};

const PROFILE_DATA: &str = include_str!("../../lumislice-core/data/supports/profiles.toml");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupportLevel {
    Light,
    Medium,
    Heavy,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NamedSupportPreset {
    pub name: &'static str,
    pub profile: SupportProfile,
}

pub fn named_presets() -> [NamedSupportPreset; 3] {
    [SupportLevel::Light, SupportLevel::Medium, SupportLevel::Heavy].map(|level| {
        NamedSupportPreset {
            name: level.profile_name(),
            profile: SupportProfile::load(level).expect("embedded support preset"),
        }
    })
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

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct SupportProfile {
    pub contact_diameter_mm: f32,
    pub contact_depth_mm: f32,
    pub contact_tip_diameter_mm: f32,
    pub contact_tip_length_mm: f32,
    pub pillar_diameter_mm: f32,
    pub overhang_angle_degrees: f32,
    pub density_percent: f32,
    pub xy_contact_spacing_mm: f32,
    pub raft_area_ratio_percent: f32,
    pub raft_thickness_mm: f32,
    pub raft_height_mm: f32,
    pub structure: SupportStructure,
    pub crosslinks: bool,
    pub model_clearance_mm: f32,
    pub branch_spacing_mm: f32,
    pub branch_diameter_mm: f32,
    pub branch_angle_degrees: f32,
}

impl Default for SupportProfile {
    fn default() -> Self {
        Self::load(SupportLevel::Medium).expect("embedded medium support profile")
    }
}

impl SupportProfile {
    pub fn advanced_options(self) -> AdvancedSupportOptions {
        AdvancedSupportOptions {
            structure: self.structure,
            crosslinks: self.crosslinks,
            model_clearance_mm: self.model_clearance_mm,
            branch_spacing_mm: self.branch_spacing_mm,
            branch_diameter_mm: self.branch_diameter_mm,
            branch_angle_degrees: self.branch_angle_degrees,
        }
    }

    pub fn validate(&self) -> Result<()> {
        let positive = [
            self.contact_diameter_mm,
            self.contact_tip_diameter_mm,
            self.contact_tip_length_mm,
            self.pillar_diameter_mm,
            self.xy_contact_spacing_mm,
            self.branch_spacing_mm,
            self.branch_diameter_mm,
        ];
        if positive
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
            || !self.contact_depth_mm.is_finite()
            || self.contact_depth_mm < 0.0
            || !self.overhang_angle_degrees.is_finite()
            || !(0.0..90.0).contains(&self.overhang_angle_degrees)
            || !self.density_percent.is_finite()
            || !(0.0..=100.0).contains(&self.density_percent)
            || !self.raft_area_ratio_percent.is_finite()
            || self.raft_area_ratio_percent < 0.0
            || !self.raft_thickness_mm.is_finite()
            || self.raft_thickness_mm < 0.0
            || !self.raft_height_mm.is_finite()
            || self.raft_height_mm < 0.0
            || !self.model_clearance_mm.is_finite()
            || self.model_clearance_mm < 0.0
            || !self.branch_angle_degrees.is_finite()
            || !(5.0..=85.0).contains(&self.branch_angle_degrees)
        {
            return Err(Error::Invalid(
                "support parameters are outside their valid ranges".into(),
            ));
        }
        Ok(())
    }

    pub fn load_named(name: &str) -> Result<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "light" => Self::load(SupportLevel::Light),
            "medium" | "middle" => Self::load(SupportLevel::Medium),
            "heavy" => Self::load(SupportLevel::Heavy),
            _ => Err(Error::Invalid(format!(
                "unknown support preset {name:?}; expected Light, Medium, or Heavy"
            ))),
        }
    }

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
        let pillar_diameter_mm = number(7)?;
        Ok(Self {
            contact_diameter_mm: number(70)?,
            contact_depth_mm: 0.5,
            contact_tip_diameter_mm: pillar_diameter_mm,
            contact_tip_length_mm: number(66)?,
            pillar_diameter_mm,
            overhang_angle_degrees: number(28)?,
            density_percent: number(53)?,
            xy_contact_spacing_mm: match level {
                SupportLevel::Light => 3.5,
                SupportLevel::Medium => 3.0,
                SupportLevel::Heavy => 2.0,
            },
            raft_area_ratio_percent: number(20)?,
            raft_thickness_mm: number(25)?,
            raft_height_mm: number(23)?,
            structure: SupportStructure::Branches,
            crosslinks: true,
            model_clearance_mm: 0.4,
            branch_spacing_mm: 8.0,
            branch_diameter_mm: 0.85,
            branch_angle_degrees: 45.0,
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
        .par_iter()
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
    if !layer_height_mm.is_finite() || layer_height_mm <= 0.0 {
        return Vec::new();
    }
    islands_from_components(&connected_components(mesh), layer_height_mm)
}

fn islands_from_components(components: &[Component], layer_height_mm: f32) -> Vec<ContactPoint> {
    if !layer_height_mm.is_finite() || layer_height_mm <= 0.0 {
        return Vec::new();
    }
    let platform_z = components
        .iter()
        .map(|component| component.min_z)
        .fold(f32::INFINITY, f32::min);
    components
        .iter()
        .filter(|component| component.min_z > platform_z + layer_height_mm)
        .map(|component| ContactPoint {
            position: component.contact,
            kind: ContactKind::Island,
        })
        .collect()
}

fn is_island(component: &Component, platform_z: f32, layer_height_mm: f32) -> bool {
    layer_height_mm.is_finite()
        && layer_height_mm > 0.0
        && component.min_z > platform_z + layer_height_mm
}

fn connected_overhang_patches(
    mesh: &Mesh,
    overhang_angle_degrees: f32,
    excluded: &HashSet<usize>,
) -> Vec<Vec<usize>> {
    if !overhang_angle_degrees.is_finite() || !(0.0..90.0).contains(&overhang_angle_degrees) {
        return Vec::new();
    }
    let threshold = -overhang_angle_degrees.to_radians().cos();
    let platform_z = mesh.bounds().0[2] + 0.05;
    let qualifying: Vec<bool> = mesh
        .tris
        .par_iter()
        .enumerate()
        .map(|(index, triangle)| {
            !excluded.contains(&index)
                && triangle_normal(triangle).is_some_and(|normal| normal[2] < threshold)
                && triangle_centroid(triangle)[2] > platform_z
        })
        .collect();
    let mut parent: Vec<usize> = (0..mesh.tris.len()).collect();
    let mut edges = HashMap::new();
    for (index, triangle) in mesh.tris.iter().enumerate() {
        if !qualifying[index] {
            continue;
        }
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            let edge = welded_edge(triangle[a], triangle[b]);
            if let Some(&other) = edges.get(&edge) {
                union_sets(&mut parent, index, other);
            } else {
                edges.insert(edge, index);
            }
        }
    }
    let mut patch_of_root: HashMap<usize, usize> = HashMap::new();
    let mut patches: Vec<Vec<usize>> = Vec::new();
    for (index, is_qualifying) in qualifying.into_iter().enumerate() {
        if !is_qualifying {
            continue;
        }
        let root = find_set(&mut parent, index);
        let patch = *patch_of_root.entry(root).or_insert_with(|| {
            patches.push(Vec::new());
            patches.len() - 1
        });
        patches[patch].push(index);
    }
    patches
}

fn welded_edge(a: [f32; 3], b: [f32; 3]) -> ([u32; 3], [u32; 3]) {
    let a = a.map(f32::to_bits);
    let b = b.map(f32::to_bits);
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

fn sample_patch_xy(mesh: &Mesh, patch: &[usize], spacing_mm: f32) -> Vec<ContactPoint> {
    let downward = patch
        .iter()
        .filter_map(|&index| triangle_normal(&mesh.tris[index]))
        .map(|normal| -normal[2])
        .sum::<f32>()
        / patch.len() as f32;
    let downward = (downward * 1000.0).round() / 1000.0;
    let spacing = f64::from(spacing_mm * (1.0 + downward * 0.5));
    let mut cells: HashMap<[i64; 2], Vec<usize>> = HashMap::new();
    for &index in patch {
        let triangle = &mesh.tris[index];
        let (lo, hi) = triangle_bounds_xy(triangle);
        let min_x = (f64::from(lo[0]) / spacing).floor() as i64;
        let max_x = (f64::from(hi[0]) / spacing).floor() as i64;
        let min_y = (f64::from(lo[1]) / spacing).floor() as i64;
        let max_y = (f64::from(hi[1]) / spacing).floor() as i64;
        let count_x = max_x.saturating_sub(min_x).saturating_add(1);
        let count_y = max_y.saturating_sub(min_y).saturating_add(1);
        if count_x > 1024 || count_y > 1024 {
            continue;
        }
        for x in min_x..=max_x {
            for y in min_y..=max_y {
                cells.entry([x, y]).or_default().push(index);
            }
        }
    }
    let mut samples: Vec<_> = cells
        .into_iter()
        .filter_map(|([x, y], indices)| {
            let px = (x as f64 + 0.5) * spacing;
            let py = (y as f64 + 0.5) * spacing;
            let z = indices
                .into_iter()
                .filter_map(|index| z_on_triangle_xy(&mesh.tris[index], [px as f32, py as f32]))
                .min_by(f32::total_cmp)?;
            Some(ContactPoint {
                position: [px as f32, py as f32, z],
                kind: ContactKind::Overhang,
            })
        })
        .collect();
    if samples.is_empty() {
        if let Some(&index) = patch.first() {
            samples.push(ContactPoint {
                position: triangle_centroid(&mesh.tris[index]),
                kind: ContactKind::Overhang,
            });
        }
    }
    samples.sort_by(|left, right| {
        left.position[0]
            .total_cmp(&right.position[0])
            .then_with(|| left.position[1].total_cmp(&right.position[1]))
            .then_with(|| left.position[2].total_cmp(&right.position[2]))
    });
    samples
}

fn triangle_bounds_xy(triangle: &Tri) -> ([f32; 2], [f32; 2]) {
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    for vertex in triangle {
        for axis in 0..2 {
            lo[axis] = lo[axis].min(vertex[axis]);
            hi[axis] = hi[axis].max(vertex[axis]);
        }
    }
    (lo, hi)
}

fn z_on_triangle_xy(triangle: &Tri, point: [f32; 2]) -> Option<f32> {
    let a = triangle[0];
    let b = triangle[1];
    let c = triangle[2];
    let v0 = [b[0] - a[0], b[1] - a[1]];
    let v1 = [c[0] - a[0], c[1] - a[1]];
    let v2 = [point[0] - a[0], point[1] - a[1]];
    let denominator = v0[0] * v1[1] - v0[1] * v1[0];
    if denominator.abs() <= f32::EPSILON {
        return None;
    }
    let b_weight = (v2[0] * v1[1] - v2[1] * v1[0]) / denominator;
    let c_weight = (v0[0] * v2[1] - v0[1] * v2[0]) / denominator;
    let a_weight = 1.0 - b_weight - c_weight;
    let tolerance = -1.0e-5;
    (a_weight >= tolerance && b_weight >= tolerance && c_weight >= tolerance)
        .then(|| a_weight * a[2] + b_weight * b[2] + c_weight * c[2])
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SupportPoint {
    pub position: [f32; 3],
    pub level: SupportLevel,
    pub parameters: Option<SupportProfile>,
    pub link_to: Option<usize>,
}

impl SupportPoint {
    pub fn new(position: [f32; 3], level: SupportLevel) -> Self {
        Self {
            position,
            level,
            parameters: None,
            link_to: None,
        }
    }

    pub fn profile(self, global: Option<&SupportProfile>) -> Result<SupportProfile> {
        match (self.parameters, global) {
            (Some(profile), _) => Ok(profile),
            (None, Some(profile)) => Ok(*profile),
            (None, None) => SupportProfile::load(self.level),
        }
    }
}

pub fn auto_support_points(
    mesh: &Mesh,
    level: SupportLevel,
    layer_height_mm: f32,
) -> Result<Vec<ContactPoint>> {
    auto_support_points_with_profile(mesh, SupportProfile::load(level)?, layer_height_mm)
}

pub fn auto_support_points_with_profile(
    mesh: &Mesh,
    profile: SupportProfile,
    layer_height_mm: f32,
) -> Result<Vec<ContactPoint>> {
    profile.validate()?;
    let components = connected_components(mesh);
    let platform_z = components
        .iter()
        .map(|component| component.min_z)
        .fold(f32::INFINITY, f32::min);
    let islands = islands_from_components(&components, layer_height_mm);
    let island_bottoms: HashSet<usize> = components
        .iter()
        .filter(|component| is_island(component, platform_z, layer_height_mm))
        .flat_map(|component| component.bottom.iter().copied())
        .collect();
    let density_scale = if profile.density_percent <= 0.0 {
        f32::INFINITY
    } else {
        (50.0 / profile.density_percent).sqrt()
    };
    let spacing = profile.xy_contact_spacing_mm * density_scale;
    let patches = connected_overhang_patches(mesh, profile.overhang_angle_degrees, &island_bottoms);
    let mut contacts: Vec<_> = if profile.density_percent <= 0.0 {
        Vec::new()
    } else {
        patches
            .par_iter()
            .flat_map_iter(|patch| sample_patch_xy(mesh, patch, spacing).into_iter())
            .collect()
    };
    contacts.sort_by(|left, right| {
        left.position[0]
            .total_cmp(&right.position[0])
            .then_with(|| left.position[1].total_cmp(&right.position[1]))
            .then_with(|| left.position[2].total_cmp(&right.position[2]))
    });
    let supported = SupportedGeometryIndex::new(mesh, profile.overhang_angle_degrees, spacing);
    contacts = contacts
        .into_par_iter()
        .filter(|contact| !supported.is_bridged(contact.position, layer_height_mm))
        .collect();
    let mut selected = select_spaced(islands, contacts, spacing);
    let index = VerticalTriangleIndex::new(mesh);
    let build_plate_z = mesh.bounds().0[2];
    selected = selected
        .into_par_iter()
        .filter(|contact| {
            contact.kind == ContactKind::Island
                || index.column_is_clear(mesh, build_plate_z, contact.position)
        })
        .collect();
    Ok(selected)
}

pub fn auto_support_points_with_profile_and_machine(
    mesh: &Mesh,
    profile: SupportProfile,
    machine: &lumislice_core::MachineProfile,
    layer_height_mm: f32,
) -> Result<Vec<ContactPoint>> {
    auto_support_points_with_profile_and_machine_control(
        mesh,
        profile,
        machine,
        layer_height_mm,
        |_, _| {},
        || false,
    )
}

pub fn auto_support_points_with_profile_and_machine_control(
    mesh: &Mesh,
    profile: SupportProfile,
    machine: &lumislice_core::MachineProfile,
    layer_height_mm: f32,
    progress: impl Fn(u32, u32) + Sync,
    cancelled: impl Fn() -> bool + Sync,
) -> Result<Vec<ContactPoint>> {
    profile.validate()?;
    if cancelled() {
        return Err(Error::Invalid(SUPPORT_GENERATION_CANCELLED.into()));
    }
    let existing = auto_support_points_with_profile(mesh, profile, layer_height_mm)?;
    let layer_islands = detect_layer_islands_with_control(
        mesh,
        machine,
        layer_height_mm,
        1,
        progress,
        &cancelled,
    )?;
    if cancelled() {
        return Err(Error::Invalid(SUPPORT_GENERATION_CANCELLED.into()));
    }
    let density_scale = if profile.density_percent <= 0.0 {
        f32::INFINITY
    } else {
        (50.0 / profile.density_percent).sqrt()
    };
    let spacing = profile.xy_contact_spacing_mm * density_scale;
    let mut islands = consolidate_layer_islands(
        layer_islands,
        spacing,
        profile.contact_tip_length_mm,
        layer_height_mm,
    );
    let (component_islands, overhangs): (Vec<_>, Vec<_>) = existing
        .into_iter()
        .partition(|contact| contact.kind == ContactKind::Island);
    islands.extend(component_islands);
    Ok(select_spaced(islands, overhangs, spacing))
}

/// Thins repeated layer-island sightings without leaving an island uncovered.
/// A retained contact covers an earlier sighting only within the profile's XY
/// spacing and a bounded Z window, so vertically separated bodies stay supported.
fn consolidate_layer_islands(
    mut islands: Vec<LayerIsland>,
    spacing: f32,
    tip_length_mm: f32,
    layer_height_mm: f32,
) -> Vec<ContactPoint> {
    if !spacing.is_finite() || spacing <= 0.0 {
        return islands.into_iter().map(|island| island.contact).collect();
    }
    islands.sort_by(|left, right| {
        left.contact.position[2]
            .total_cmp(&right.contact.position[2])
            .then_with(|| left.contact.position[0].total_cmp(&right.contact.position[0]))
            .then_with(|| left.contact.position[1].total_cmp(&right.contact.position[1]))
            .then_with(|| left.layer.cmp(&right.layer))
    });
    let cell = f64::from(spacing);
    let merge_z = tip_length_mm.min(1.0).max(layer_height_mm);
    let key = |position: [f32; 3]| {
        [
            (f64::from(position[0]) / cell).floor() as i64,
            (f64::from(position[1]) / cell).floor() as i64,
        ]
    };
    let mut cells = HashMap::<[i64; 2], Vec<usize>>::new();
    let mut selected = Vec::<ContactPoint>::new();
    for island in islands {
        let candidate = island.contact;
        let [x, y] = key(candidate.position);
        let mut covered = false;
        'cells: for kx in x - 1..=x + 1 {
            for ky in y - 1..=y + 1 {
                if let Some(existing) = cells.get(&[kx, ky]) {
                    for &index in existing {
                        let other = selected[index].position;
                        let dz = (candidate.position[2] - other[2]).abs();
                        if dz <= merge_z
                            && !far_enough(other, candidate.position, spacing)
                        {
                            covered = true;
                            break 'cells;
                        }
                    }
                }
            }
        }
        if !covered {
            cells.entry([x, y]).or_default().push(selected.len());
            selected.push(candidate);
        }
    }
    selected
}

/// Keeps every island contact, then greedily accepts each overhang contact (in
/// order) whose XY distance to every selected point is at least `spacing`.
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
    dx * dx + dy * dy >= spacing * spacing
}

/// Uniform XY hash grid used to answer "is any selected point closer than
/// `spacing`" without scanning every selected point. Cells are slightly larger
/// than `spacing`, so every point that the f32 distance test can reject lies in
/// the 3x3 block of cells around the candidate. Within a cell, points keep
/// their selection order.
struct SpacingGrid {
    cell: f64,
    spacing: f32,
    cells: HashMap<[i64; 2], Vec<[f32; 3]>>,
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

    fn key(&self, position: [f32; 3]) -> [i64; 2] {
        [
            (f64::from(position[0]) / self.cell).floor() as i64,
            (f64::from(position[1]) / self.cell).floor() as i64,
        ]
    }

    fn insert(&mut self, position: [f32; 3]) {
        let key = self.key(position);
        self.cells.entry(key).or_default().push(position);
    }

    fn is_clear(&self, position: [f32; 3]) -> bool {
        let [x, y] = self.key(position);
        for kx in x - 1..=x + 1 {
            for ky in y - 1..=y + 1 {
                if let Some(points) = self.cells.get(&[kx, ky]) {
                    if !points
                        .iter()
                        .all(|existing| far_enough(*existing, position, self.spacing))
                    {
                        return false;
                    }
                }
            }
        }
        true
    }
}

struct SupportedGeometryIndex {
    distance: f32,
    cell: f64,
    cells: HashMap<[i64; 2], Vec<[f32; 3]>>,
}

impl SupportedGeometryIndex {
    fn new(mesh: &Mesh, overhang_angle_degrees: f32, spacing: f32) -> Self {
        let threshold = -overhang_angle_degrees.to_radians().cos();
        let distance = (spacing * 0.5).clamp(0.5, 2.0);
        let cell = f64::from(distance);
        let supported: Vec<_> = mesh
            .tris
            .par_iter()
            .filter_map(|triangle| {
                let normal = triangle_normal(triangle)?;
                (normal[2] >= threshold).then(|| triangle_centroid(triangle))
            })
            .collect();
        let mut cells = HashMap::<[i64; 2], Vec<[f32; 3]>>::new();
        for position in supported {
            let key = [
                (f64::from(position[0]) / cell).floor() as i64,
                (f64::from(position[1]) / cell).floor() as i64,
            ];
            cells.entry(key).or_default().push(position);
        }
        Self {
            distance,
            cell,
            cells,
        }
    }

    fn is_bridged(&self, position: [f32; 3], layer_height_mm: f32) -> bool {
        let vertical_tolerance = (layer_height_mm * 2.0).max(0.2);
        let x = (f64::from(position[0]) / self.cell).floor() as i64;
        let y = (f64::from(position[1]) / self.cell).floor() as i64;
        for kx in x - 1..=x + 1 {
            for ky in y - 1..=y + 1 {
                if let Some(supported) = self.cells.get(&[kx, ky]) {
                    for &other in supported {
                        let dz = (position[2] - other[2]).abs();
                        if dz <= vertical_tolerance
                            && !far_enough(other, position, self.distance)
                        {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

struct VerticalTriangleIndex {
    cells: HashMap<[i64; 2], Vec<usize>>,
    large_triangles: Vec<usize>,
}

impl VerticalTriangleIndex {
    const CELL_MM: f64 = 1.0;

    fn new(mesh: &Mesh) -> Self {
        let mut index = Self {
            cells: HashMap::new(),
            large_triangles: Vec::new(),
        };
        for (triangle_index, triangle) in mesh.tris.iter().enumerate() {
            let (lo, hi) = triangle_bounds_xy(triangle);
            if !lo.iter().chain(hi.iter()).all(|value| value.is_finite()) {
                continue;
            }
            let min_x = (f64::from(lo[0]) / Self::CELL_MM).floor() as i64;
            let max_x = (f64::from(hi[0]) / Self::CELL_MM).floor() as i64;
            let min_y = (f64::from(lo[1]) / Self::CELL_MM).floor() as i64;
            let max_y = (f64::from(hi[1]) / Self::CELL_MM).floor() as i64;
            let count_x = max_x.saturating_sub(min_x).saturating_add(1);
            let count_y = max_y.saturating_sub(min_y).saturating_add(1);
            if count_x > 64 || count_y > 64 {
                index.large_triangles.push(triangle_index);
                continue;
            }
            for x in min_x..=max_x {
                for y in min_y..=max_y {
                    index.cells.entry([x, y]).or_default().push(triangle_index);
                }
            }
        }
        index
    }

    fn column_is_clear(&self, mesh: &Mesh, platform_z: f32, contact: [f32; 3]) -> bool {
        if !platform_z.is_finite() || !contact.iter().all(|value| value.is_finite()) {
            return false;
        }
        let bottom = platform_z + 1.0e-3;
        let top = contact[2] - 1.0e-3;
        if top <= bottom {
            return true;
        }
        let key = [
            (f64::from(contact[0]) / Self::CELL_MM).floor() as i64,
            (f64::from(contact[1]) / Self::CELL_MM).floor() as i64,
        ];
        let local = self.cells.get(&key).map_or(&[][..], Vec::as_slice);
        for &index in local.iter().chain(&self.large_triangles) {
            let triangle = &mesh.tris[index];
            let Some((min_z, max_z)) =
                vertical_triangle_z_range(triangle, [contact[0], contact[1]])
            else {
                continue;
            };
            if max_z >= bottom && min_z <= top {
                return false;
            }
        }
        true
    }
}

fn vertical_triangle_z_range(triangle: &Tri, point: [f32; 2]) -> Option<(f32, f32)> {
    if let Some(z) = z_on_triangle_xy(triangle, point) {
        return Some((z, z));
    }
    let on_vertical_edge = [(0, 1), (1, 2), (2, 0)]
        .into_iter()
        .any(|(a, b)| point_on_segment_xy(point, triangle[a], triangle[b]));
    if !on_vertical_edge {
        return None;
    }
    let min_z = triangle
        .iter()
        .map(|vertex| vertex[2])
        .fold(f32::INFINITY, f32::min);
    let max_z = triangle
        .iter()
        .map(|vertex| vertex[2])
        .fold(f32::NEG_INFINITY, f32::max);
    Some((min_z, max_z))
}

fn point_on_segment_xy(point: [f32; 2], a: [f32; 3], b: [f32; 3]) -> bool {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let ap = [point[0] - a[0], point[1] - a[1]];
    let length_squared = ab[0] * ab[0] + ab[1] * ab[1];
    if length_squared <= f32::EPSILON {
        return ap[0].abs() <= 1.0e-5 && ap[1].abs() <= 1.0e-5;
    }
    let t = (ap[0] * ab[0] + ap[1] * ab[1]) / length_squared;
    if !(0.0..=1.0).contains(&t) {
        return false;
    }
    let closest = [a[0] + t * ab[0], a[1] + t * ab[1]];
    let dx = point[0] - closest[0];
    let dy = point[1] - closest[1];
    dx * dx + dy * dy <= 1.0e-10
}

fn support_columns_are_disjoint(
    points: &[SupportPoint],
    profiles: &[SupportProfile],
    profile_of_point: &[usize],
) -> bool {
    let radii: Vec<f32> = profiles
        .iter()
        .map(|profile| {
            let pillar_radius = profile.pillar_diameter_mm * 0.5;
            let raft_radius = pillar_radius * profile.raft_area_ratio_percent / 100.0;
            pillar_radius
                .max(profile.contact_diameter_mm * 0.5)
                .max(profile.contact_tip_diameter_mm * 0.5)
                .max(raft_radius)
        })
        .collect();
    let cell = f64::from(radii.iter().copied().fold(0.0_f32, f32::max) * 2.0);
    if !cell.is_finite() || cell <= 0.0 {
        return false;
    }
    let key = |position: [f32; 3]| {
        [
            (f64::from(position[0]) / cell).floor() as i64,
            (f64::from(position[1]) / cell).floor() as i64,
        ]
    };
    let mut cells = HashMap::<[i64; 2], Vec<usize>>::new();
    for (index, point) in points.iter().enumerate() {
        let [x, y] = key(point.position);
        let radius = radii[profile_of_point[index]];
        for kx in x - 1..=x + 1 {
            for ky in y - 1..=y + 1 {
                if let Some(existing) = cells.get(&[kx, ky]) {
                    for &other in existing {
                        let dx = f64::from(point.position[0] - points[other].position[0]);
                        let dy = f64::from(point.position[1] - points[other].position[1]);
                        let combined = f64::from(radius + radii[profile_of_point[other]]);
                        if dx * dx + dy * dy <= combined * combined {
                            return false;
                        }
                    }
                }
            }
        }
        cells.entry([x, y]).or_default().push(index);
    }
    true
}

pub fn add_support_points(mesh: &Mesh, points: &[SupportPoint]) -> Result<Mesh> {
    add_support_points_on_platform(mesh, points, mesh.bounds().0[2])
}

pub fn add_support_points_on_platform(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
) -> Result<Mesh> {
    add_support_points_impl(mesh, points, platform_z, None)
}

pub fn add_support_points_with_profile(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
    profile: SupportProfile,
) -> Result<Mesh> {
    profile.validate()?;
    add_support_points_impl(mesh, points, platform_z, Some(profile))
}

fn add_support_points_impl(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
    global_profile: Option<SupportProfile>,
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
    let mut profiles: Vec<SupportProfile> = Vec::new();
    let mut profile_of_point = Vec::with_capacity(points.len());
    for point in points {
        let profile = point.profile(global_profile.as_ref())?;
        profile.validate()?;
        let index = match profiles.iter().position(|candidate| *candidate == profile) {
            Some(index) => index,
            None => {
                profiles.push(profile);
                profiles.len() - 1
            }
        };
        profile_of_point.push(index);
    }
    let mesh = to_manifold_accelerated(mesh)?;

    let disjoint = support_columns_are_disjoint(points, &profiles, &profile_of_point);
    let mut order: Vec<usize> = (0..points.len()).collect();
    order.sort_by(|&left, &right| {
        points[left].position[0]
            .total_cmp(&points[right].position[0])
            .then(left.cmp(&right))
    });
    let workers = 16.min(points.len());
    let chunk = points.len().div_ceil(workers);
    let profiles = &profiles;
    let profile_of_point = &profile_of_point;
    let slabs: Vec<Result<Vec<Manifold>>> = std::thread::scope(|scope| {
        let handles: Vec<_> = order
            .chunks(chunk)
            .map(|indices| {
                scope.spawn(move || -> Result<Vec<Manifold>> {
                    let mut builder = ColumnBuilder::default();
                    let mut columns = Vec::with_capacity(indices.len());
                    for &index in indices {
                        let profile_index = profile_of_point[index];
                        let column = builder.column(
                            profile_index,
                            &profiles[profile_index],
                            platform_z,
                            points[index].position,
                        );
                        check_manifold(&column, "support column")?;
                        columns.push(column);
                    }
                    Ok(columns)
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
    let mut columns = Vec::with_capacity(points.len());
    for slab in slabs {
        columns.extend(slab?);
    }
    let mut leaves = if disjoint {
        vec![CsgNode::leaf(Manifold::compose(&columns).into_impl())]
    } else {
        columns
            .into_iter()
            .map(|column| CsgNode::leaf(column.into_impl()))
            .collect()
    };
    leaves.push(CsgNode::leaf(mesh.into_impl()));
    let result = Manifold::from_impl(CsgNode::op_n(OpType::Add, leaves).evaluate());
    check_manifold(&result, "support union")?;
    let mut mesh = from_manifold_accelerated(&result, "support union")?;
    canonicalize_mesh(&mut mesh);
    Ok(mesh)
}

fn from_manifold_accelerated(manifold: &Manifold, operation: &str) -> Result<Mesh> {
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
            let mut triangle = [[0.0; 3]; 3];
            for (corner, index) in indices.iter().enumerate() {
                triangle[corner] = mesh_gl.get_vert_pos(*index as usize);
            }
            triangle
        })
        .collect();
    Ok(Mesh { tris })
}

fn to_manifold_accelerated(mesh: &Mesh) -> Result<Manifold> {
    if mesh.tris.is_empty() {
        return Err(Error::Invalid("the input mesh has no triangles".into()));
    }
    let mut vertices = Vec::with_capacity(mesh.tris.len() * 2);
    let mut tri_verts = Vec::with_capacity(mesh.tris.len() * 3);
    let mut welded = HashMap::<[u32; 3], u32>::with_capacity(mesh.tris.len());
    let mut edges = HashMap::<(u32, u32), (usize, i32)>::with_capacity(mesh.tris.len() * 3 / 2);
    let mut faces = HashSet::with_capacity(mesh.tris.len());
    let mut boundary_edge_count = 0_usize;
    let mut non_manifold_edge_count = 0_usize;
    let mut inconsistent_edge_count = 0_usize;
    let mut degenerate_face_count = 0_usize;
    let mut duplicate_face_count = 0_usize;
    let mut non_finite_vertex_count = 0_usize;
    for triangle in &mesh.tris {
        let mut face = [0_u32; 3];
        for (corner, vertex) in triangle.iter().enumerate() {
            if !vertex.iter().all(|value| value.is_finite()) {
                non_finite_vertex_count += 1;
            }
            let key = vertex.map(f32::to_bits);
            face[corner] = *welded.entry(key).or_insert_with(|| {
                let index = vertices.len() as u32;
                vertices.push(*vertex);
                index
            });
        }
        tri_verts.extend_from_slice(&face);
        let mut sorted = face;
        sorted.sort_unstable();
        if !faces.insert(sorted) {
            duplicate_face_count += 1;
        }
        if face[0] == face[1]
            || face[1] == face[2]
            || face[2] == face[0]
            || cross(
                sub(triangle[1], triangle[0]),
                sub(triangle[2], triangle[0]),
            )
            .iter()
            .map(|value| value * value)
            .sum::<f32>()
            .sqrt()
                <= 1.0e-20
        {
            degenerate_face_count += 1;
        }
        for corner in 0..3 {
            let a = face[corner];
            let b = face[(corner + 1) % 3];
            let edge = (a.min(b), a.max(b));
            let entry = edges.entry(edge).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += if a < b { 1 } else { -1 };
        }
    }
    for (count, direction) in edges.values() {
        match count {
            1 => boundary_edge_count += 1,
            2 if *direction != 0 => inconsistent_edge_count += 1,
            _ if *count > 2 => non_manifold_edge_count += 1,
            _ => {}
        }
    }
    if non_finite_vertex_count > 0 {
        return Err(Error::Invalid(format!(
            "mesh validation rejected non-finite geometry: non-finite vertices={non_finite_vertex_count}"
        )));
    }
    if boundary_edge_count != 0
        || non_manifold_edge_count != 0
        || inconsistent_edge_count != 0
        || degenerate_face_count != 0
        || duplicate_face_count != 0
    {
        return Err(Error::Invalid(format!(
            "mesh validation failed: boundary edges={boundary_edge_count}, non-manifold edges={non_manifold_edge_count}, inconsistent edges={inconsistent_edge_count}, degenerate faces={degenerate_face_count}, duplicate faces={duplicate_face_count}"
        )));
    }
    let mut vert_properties = Vec::with_capacity(vertices.len() * 3);
    for vertex in vertices {
        vert_properties.extend_from_slice(&vertex);
    }
    let mesh_gl = manifold_rust::types::MeshGLP {
        num_prop: 3,
        vert_properties,
        tri_verts,
        ..Default::default()
    };
    let manifold = Manifold::from_mesh_glp(&mesh_gl);
    check_manifold(&manifold, "mesh import")?;
    if manifold.has_self_intersections() {
        return Err(Error::Invalid(
            "mesh validation failed: self-intersections detected".into(),
        ));
    }
    Ok(manifold)
}

fn canonicalize_mesh(mesh: &mut Mesh) {
    mesh.tris.sort_by(|left, right| {
        for (left_vertex, right_vertex) in left.iter().zip(right) {
            for axis in 0..3 {
                let ordering = left_vertex[axis].total_cmp(&right_vertex[axis]);
                if ordering != std::cmp::Ordering::Equal {
                    return ordering;
                }
            }
        }
        std::cmp::Ordering::Equal
    });
}

pub fn add_supports(mesh: &Mesh, level: SupportLevel) -> Result<Mesh> {
    let points: Vec<_> = auto_support_points(mesh, level, 0.05)?
        .into_iter()
        .map(|contact| SupportPoint::new(contact.position, level))
        .collect();
    add_support_points(mesh, &points)
}

#[derive(Debug)]
struct Component {
    min_z: f32,
    contact: [f32; 3],
    /// Downward-facing triangle indices lying on the bottom plane of this component.
    bottom: Vec<usize>,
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
        .par_iter()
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
            bottom.push(index);
        }
    }
    if let Some(&index) = bottom.first() {
        contact = triangle_centroid(&mesh.tris[index]);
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
        let pillar_radius = profile.pillar_diameter_mm * 0.5;
        let tip_radius = profile.contact_tip_diameter_mm * 0.5;
        let contact_radius = profile.contact_diameter_mm * 0.5;
        let tip_end = contact[2] + profile.contact_depth_mm;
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
                    f64::from(tip_radius),
                    f64::from(contact_radius),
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
        assert_eq!(profile.contact_diameter_mm, 0.8);
        assert_eq!(profile.contact_tip_diameter_mm, 1.2);
        assert_eq!(profile.pillar_diameter_mm, 1.2);
        assert_eq!(profile.overhang_angle_degrees, 45.0);
        assert_eq!(profile.density_percent, 50.0);
        assert_eq!(profile.xy_contact_spacing_mm, 3.0);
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

    fn translated(mut mesh: Mesh, offset: [f32; 3]) -> Mesh {
        for triangle in &mut mesh.tris {
            for vertex in triangle {
                for axis in 0..3 {
                    vertex[axis] += offset[axis];
                }
            }
        }
        mesh
    }

    fn sloped_sheet(divisions_x: usize, divisions_y: usize) -> Mesh {
        let vertex = |x: usize, y: usize| {
            let x = x as f32 * 12.0 / divisions_x as f32;
            let y = y as f32 * 8.0 / divisions_y as f32;
            [x, y, 1.0 + 0.2 * x]
        };
        let mut tris = Vec::new();
        for y in 0..divisions_y {
            for x in 0..divisions_x {
                let a = vertex(x, y);
                let b = vertex(x + 1, y);
                let c = vertex(x + 1, y + 1);
                let d = vertex(x, y + 1);
                tris.push([a, c, b]);
                tris.push([a, d, c]);
            }
        }
        Mesh { tris }
    }

    #[test]
    fn coarse_and_fine_tessellation_have_the_same_density() {
        let coarse = auto_support_points(&sloped_sheet(1, 1), SupportLevel::Medium, 0.05).unwrap();
        let fine = auto_support_points(&sloped_sheet(24, 16), SupportLevel::Medium, 0.05).unwrap();
        assert_eq!(coarse.len(), fine.len());
        // Angle-scaled sparse sampling may place fewer contacts, but tessellation
        // of the same surface must not change its density.
        assert!(coarse.len() >= 2);
        for (coarse, fine) in coarse.iter().zip(&fine) {
            assert_eq!(coarse.position[..2], fine.position[..2]);
            assert!((coarse.position[2] - fine.position[2]).abs() < 1.0e-5);
        }
    }

    #[test]
    fn nearby_island_contacts_are_mandatory_and_bottom_faces_are_filtered() {
        let mut mesh = cube(4.0, 0.0);
        mesh.tris
            .extend(translated(cube(1.0, 6.0), [8.0, 0.0, 0.0]).tris);
        mesh.tris
            .extend(translated(cube(1.0, 6.0), [8.5, 0.0, 0.0]).tris);
        let contacts = auto_support_points(&mesh, SupportLevel::Medium, 0.05).unwrap();
        let islands: Vec<_> = contacts
            .iter()
            .filter(|contact| contact.kind == ContactKind::Island)
            .collect();
        assert_eq!(islands.len(), 2);
        assert_eq!(contacts.len(), 2);
        assert!(islands.iter().all(|contact| contact.position[2] == 6.0));
    }

    #[test]
    fn overhang_patches_require_a_welded_edge() {
        let a = [[0.0, 0.0, 2.0], [2.0, 2.0, 2.2], [2.0, 0.0, 2.2]];
        let b = [[2.0, 0.0, 2.2], [2.0, 2.0, 2.2], [4.0, 0.0, 2.4]];
        let c = [[0.0, 0.0, 2.0], [-2.0, 0.0, 2.2], [0.0, 2.0, 2.2]];
        let mesh = Mesh {
            tris: vec![a, b, c],
        };
        let patches = connected_overhang_patches(&mesh, 45.0, &HashSet::new());
        assert_eq!(patches.len(), 2);
        assert!(patches.iter().any(|patch| patch.len() == 2));
        assert!(patches.iter().any(|patch| patch.len() == 1));
    }

    #[test]
    fn model_columns_are_culled_without_culling_clear_columns() {
        let mesh = cube(4.0, 0.0);
        let index = VerticalTriangleIndex::new(&mesh);
        assert!(!index.column_is_clear(&mesh, 0.0, [2.0, 2.0, 6.0]));
        assert!(index.column_is_clear(&mesh, 0.0, [5.0, 5.0, 6.0]));
    }

    #[test]
    fn spacing_is_measured_in_xy_only() {
        let points = vec![
            ContactPoint {
                position: [1.0, 1.0, 2.0],
                kind: ContactKind::Overhang,
            },
            ContactPoint {
                position: [1.0, 1.0, 8.0],
                kind: ContactKind::Overhang,
            },
        ];
        assert_eq!(select_spaced(Vec::new(), points, 3.0).len(), 1);
    }

    #[test]
    fn bonus_model_medium_contacts_fit_initial_budget() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/scorpion-girl-1to20.stl");
        let mesh = lumislice_slice::stl::load_stl(path).unwrap();
        let contacts = auto_support_points(&mesh, SupportLevel::Medium, 0.05).unwrap();
        assert!(contacts.len() <= 350, "{} Medium contacts", contacts.len());
    }

    #[test]
    fn edited_contact_tip_pillar_and_raft_values_change_geometry() {
        let radius_at = |mesh: &Mesh, contact: [f32; 3], z: f32| {
            mesh.tris
                .iter()
                .flatten()
                .filter(|vertex| (vertex[2] - z).abs() < 0.0001)
                .map(|vertex| (vertex[0] - contact[0]).hypot(vertex[1] - contact[1]))
                .fold(0.0_f32, f32::max)
        };
        let mesh_at = |profile: SupportProfile, contact| {
            from_manifold(&support_column(&profile, 0.0, contact), "profile geometry").unwrap()
        };
        let contact = [20.0, 20.0, 8.0];
        let mut base = SupportProfile::load(SupportLevel::Medium).unwrap();
        base.raft_height_mm = 0.0;
        let base_mesh = mesh_at(base, contact);
        let mut changed = base;
        changed.contact_diameter_mm = base.contact_diameter_mm * 2.0;
        changed.contact_depth_mm = 0.9;
        let changed_mesh = mesh_at(changed, contact);
        assert!((changed_mesh.bounds().1[2] - 8.9).abs() < 0.0001);
        assert!(radius_at(&changed_mesh, contact, 8.9) > radius_at(&base_mesh, contact, 8.5));

        changed = base;
        changed.contact_tip_length_mm = base.contact_tip_length_mm + 1.0;
        changed.contact_tip_diameter_mm = base.contact_tip_diameter_mm * 1.5;
        changed.pillar_diameter_mm = base.pillar_diameter_mm * 2.0;
        let changed_mesh = mesh_at(changed, contact);
        let base_tip_start = contact[2] - base.contact_tip_length_mm;
        let changed_tip_start = contact[2] - changed.contact_tip_length_mm;
        assert!(changed_tip_start < base_tip_start);
        assert!(
            radius_at(&changed_mesh, contact, changed_tip_start)
                > radius_at(&base_mesh, contact, base_tip_start)
        );
        assert!(radius_at(&changed_mesh, contact, 0.0) > radius_at(&base_mesh, contact, 0.0));

        changed = base;
        changed.raft_area_ratio_percent = 180.0;
        changed.raft_thickness_mm = 0.3;
        changed.raft_height_mm = 1.0;
        let raft = mesh_at(changed, contact);
        assert!(radius_at(&raft, contact, 0.0) > base.pillar_diameter_mm * 0.5);
        assert!((raft.bounds().0[2]).abs() < 0.0001);
    }

    #[test]
    fn slope_threshold_skips_self_supporting_faces() {
        let self_supporting = [[0.0, 0.0, 3.0], [0.0, 2.0, 23.0], [2.0, 0.0, 23.0]];
        let needs_support = [[4.0, 0.0, 3.0], [4.0, 2.0, 2.0], [6.0, 0.0, 2.0]];
        let mesh = Mesh {
            tris: vec![self_supporting, needs_support],
        };
        let contacts = detect_overhangs(&mesh, 45.0);
        assert_eq!(contacts.len(), 1);
        assert_eq!(contacts[0].position, triangle_centroid(&needs_support));
        assert_eq!(detect_overhangs(&mesh, 89.0).len(), 2);
    }

    #[test]
    fn bridging_index_rejects_only_nearby_same_height_geometry() {
        let mesh = Mesh {
            tris: vec![[[0.0, 0.0, 2.0], [2.0, 0.0, 2.0], [0.0, 2.0, 2.0]]],
        };
        let index = SupportedGeometryIndex::new(&mesh, 45.0, 3.0);
        assert!(index.is_bridged([0.2, 0.2, 2.05], 0.05));
        assert!(!index.is_bridged([4.0, 4.0, 2.05], 0.05));
        assert!(!index.is_bridged([0.2, 0.2, 2.5], 0.05));
    }

    #[test]
    fn tiny_area_next_to_an_existing_contact_is_covered() {
        let island = ContactPoint {
            position: [0.0, 0.0, 5.0],
            kind: ContactKind::Island,
        };
        let tiny = ContactPoint {
            position: [0.3, 0.0, 5.0],
            kind: ContactKind::Overhang,
        };
        let distant = ContactPoint {
            position: [5.0, 0.0, 5.0],
            kind: ContactKind::Overhang,
        };
        let selected = select_spaced(vec![island], vec![tiny, distant], 3.0);
        assert_eq!(selected.len(), 2);
        assert!(selected.contains(&distant));
    }

    #[test]
    fn layer_island_consolidation_is_sparse_and_covers_every_island() {
        let island = |x, y, z, layer| LayerIsland {
            layer,
            bounds_px: [0, 0, 1, 1],
            area_px: 1,
            contact: ContactPoint {
                position: [x, y, z],
                kind: ContactKind::Island,
            },
        };
        let input = vec![
            island(0.0, 0.0, 5.0, 1),
            island(0.3, 0.0, 5.05, 2),
            island(0.0, 0.0, 8.0, 60),
            island(4.0, 0.0, 5.1, 3),
        ];
        let selected = consolidate_layer_islands(input.clone(), 3.0, 2.5, 0.05);
        assert_eq!(selected.len(), 3);
        assert!(selected.iter().all(|contact| contact.kind == ContactKind::Island));
        for original in input {
            assert!(selected.iter().any(|kept| {
                (original.contact.position[2] - kept.position[2]).abs() <= 1.0
                    && !far_enough(original.contact.position, kept.position, 3.0)
            }));
        }
        let mut reversed = consolidate_layer_islands(
            vec![
                island(4.0, 0.0, 5.1, 3),
                island(0.0, 0.0, 8.0, 60),
                island(0.3, 0.0, 5.05, 2),
                island(0.0, 0.0, 5.0, 1),
            ],
            3.0,
            2.5,
            0.05,
        );
        let mut expected = selected;
        let order = |contacts: &mut Vec<ContactPoint>| {
            contacts.sort_by(|left, right| {
                left.position[0]
                    .total_cmp(&right.position[0])
                    .then_with(|| left.position[1].total_cmp(&right.position[1]))
                    .then_with(|| left.position[2].total_cmp(&right.position[2]))
            })
        };
        order(&mut reversed);
        order(&mut expected);
        assert_eq!(reversed, expected);
    }

    #[test]
    fn flatter_overhangs_use_wider_sampling_than_steep_ones() {
        let flat = Mesh {
            tris: vec![
                [[0.0, 0.0, 4.0], [0.0, 8.0, 4.0], [12.0, 0.0, 4.0]],
                [[12.0, 0.0, 4.0], [0.0, 8.0, 4.0], [12.0, 8.0, 4.0]],
            ],
        };
        let steep = Mesh {
            tris: vec![
                [[0.0, 0.0, 16.0], [0.0, 8.0, 8.0], [12.0, 0.0, 16.0]],
                [[12.0, 0.0, 16.0], [0.0, 8.0, 8.0], [12.0, 8.0, 8.0]],
            ],
        };
        let flat_samples = sample_patch_xy(&flat, &[0, 1], 1.0);
        let steep_samples = sample_patch_xy(&steep, &[0, 1], 1.0);
        assert!(steep_samples.len() > flat_samples.len());
    }

    #[test]
    fn density_spacing_and_overhang_angle_change_auto_contacts() {
        let mesh = sloped_sheet(12, 8);
        let base = SupportProfile::load(SupportLevel::Medium).unwrap();
        let baseline = auto_support_points_with_profile(&mesh, base, 0.05).unwrap();
        let mut dense = base;
        dense.density_percent = 100.0;
        dense.xy_contact_spacing_mm = 2.0;
        let denser = auto_support_points_with_profile(&mesh, dense, 0.05).unwrap();
        assert!(denser.len() > baseline.len());
        let mut sparse = base;
        sparse.density_percent = 20.0;
        sparse.xy_contact_spacing_mm = 4.0;
        assert!(
            auto_support_points_with_profile(&mesh, sparse, 0.05)
                .unwrap()
                .len()
                < baseline.len()
        );
        let mut shallow = base;
        shallow.overhang_angle_degrees = 5.0;
        assert!(
            auto_support_points_with_profile(&mesh, shallow, 0.05)
                .unwrap()
                .len()
                < baseline.len()
        );
    }

    #[test]
    fn accelerated_import_validates_topology_and_self_intersections() {
        assert!(to_manifold_accelerated(&cube(4.0, 0.0)).is_ok());
        let mut open = cube(4.0, 0.0);
        open.tris.pop();
        assert!(to_manifold_accelerated(&open).is_err());
        let mut intersecting = cube(4.0, 0.0);
        intersecting
            .tris
            .extend(translated(cube(4.0, 0.0), [1.0, 0.0, 0.0]).tris);
        let error = match to_manifold_accelerated(&intersecting) {
            Err(error) => error,
            Ok(_) => panic!("self-intersecting mesh passed validation"),
        };
        assert!(error.to_string().contains("self-intersections"));
    }

    #[test]
    fn disjoint_column_detection_retains_the_overlapping_fallback() {
        let profiles = vec![SupportProfile::default()];
        let profile_of_point = vec![0, 0];
        let separate = [
            SupportPoint::new([0.0, 0.0, 5.0], SupportLevel::Medium),
            SupportPoint::new([5.0, 0.0, 5.0], SupportLevel::Medium),
        ];
        assert!(support_columns_are_disjoint(
            &separate,
            &profiles,
            &profile_of_point
        ));
        let overlapping = [
            SupportPoint::new([0.0, 0.0, 5.0], SupportLevel::Medium),
            SupportPoint::new([0.5, 0.0, 5.0], SupportLevel::Medium),
        ];
        assert!(!support_columns_are_disjoint(
            &overlapping,
            &profiles,
            &profile_of_point
        ));
    }

    #[test]
    fn automatic_contacts_are_identical_across_thread_counts() {
        let mesh = noisy_mesh(19, 24);
        let detect = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| auto_support_points(&mesh, SupportLevel::Medium, 0.05).unwrap())
        };
        assert_eq!(detect(1), detect(4));
    }

    #[test]
    fn support_geometry_is_identical_across_thread_counts() {
        let mesh = cube(4.0, 0.0);
        let points = [
            SupportPoint::new([5.0, 5.0, 6.0], SupportLevel::Medium),
            SupportPoint::new([8.0, 2.0, 4.0], SupportLevel::Light),
            SupportPoint::new([-2.0, 1.0, 5.0], SupportLevel::Heavy),
        ];
        let generate = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| add_support_points(&mesh, &points).unwrap())
        };
        assert_eq!(generate(1).tris, generate(4).tris);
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

#[cfg(test)]
mod preset_tests {
    use super::*;

    #[test]
    fn named_presets_expose_the_complete_validated_property_surface() {
        let presets = named_presets();
        assert_eq!(
            presets.map(|preset| preset.name),
            ["Light", "Middle", "Heavy"]
        );
        for preset in &presets {
            preset.profile.validate().unwrap();
            assert_eq!(SupportProfile::load_named(preset.name).unwrap(), preset.profile);
        }
        assert_eq!(
            SupportProfile::load_named("medium").unwrap(),
            SupportProfile::load(SupportLevel::Medium).unwrap()
        );
        assert!(SupportProfile::load_named("unknown").is_err());
        assert!(presets[0].profile.xy_contact_spacing_mm
            > presets[2].profile.xy_contact_spacing_mm);
    }
}
