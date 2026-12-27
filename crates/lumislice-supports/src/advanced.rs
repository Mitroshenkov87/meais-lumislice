use crate::{SupportPoint, SupportProfile};
use lumislice_core::{Error, Result};
use lumislice_mesh_ops::check_manifold;
#[cfg(test)]
use lumislice_mesh_ops::to_manifold;
use lumislice_slice::{Mesh, Tri};
use manifold_rust::{linalg::Vec3, manifold::Manifold, types::OpType};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::str::FromStr;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SupportStructure {
    Pillars,
    #[default]
    Branches,
    Tree,
}

impl FromStr for SupportStructure {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value.to_ascii_lowercase().as_str() {
            "pillars" | "pillars-only" => Ok(Self::Pillars),
            "branches" | "branching" => Ok(Self::Branches),
            "tree" => Ok(Self::Tree),
            _ => Err(Error::Invalid(format!(
                "unsupported support structure: {value}; expected pillars, branches, or tree"
            ))),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct AdvancedSupportOptions {
    pub structure: SupportStructure,
    pub crosslinks: bool,
    pub model_clearance_mm: f32,
    pub branch_spacing_mm: f32,
    pub branch_diameter_mm: f32,
    pub branch_angle_degrees: f32,
}

impl Default for AdvancedSupportOptions {
    fn default() -> Self {
        Self {
            structure: SupportStructure::Branches,
            crosslinks: true,
            model_clearance_mm: 0.4,
            branch_spacing_mm: 8.0,
            branch_diameter_mm: 0.85,
            branch_angle_degrees: 45.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SupportSegmentKind {
    Tip,
    Trunk,
    Branch,
    Crosslink,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SupportSegment {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub start_radius_mm: f32,
    pub end_radius_mm: f32,
    pub kind: SupportSegmentKind,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SupportNetwork {
    pub segments: Vec<SupportSegment>,
    pub rejected_contacts: Vec<usize>,
}

impl SupportNetwork {
    pub fn is_fully_connected(&self) -> bool {
        if self.segments.is_empty() {
            return true;
        }
        let mut nodes = Vec::<[f32; 3]>::new();
        let mut node_indices = HashMap::<[i64; 3], usize>::new();
        let mut edges = Vec::<[usize; 2]>::new();
        for segment in &self.segments {
            let a = node_index(segment.start, &mut nodes, &mut node_indices);
            let b = node_index(segment.end, &mut nodes, &mut node_indices);
            edges.push([a, b]);
        }
        for crosslink in self
            .segments
            .iter()
            .filter(|segment| segment.kind == SupportSegmentKind::Crosslink)
        {
            for segment in self
                .segments
                .iter()
                .filter(|segment| segment.kind != SupportSegmentKind::Crosslink)
            {
                for endpoint in [crosslink.start, crosslink.end] {
                    if point_segment_distance_squared(endpoint, segment.start, segment.end) < 1.0e-8
                    {
                        let endpoint = node_indices[&node_key(endpoint)];
                        let segment_start = node_indices[&node_key(segment.start)];
                        let segment_end = node_indices[&node_key(segment.end)];
                        edges.push([endpoint, segment_start]);
                        edges.push([endpoint, segment_end]);
                    }
                }
            }
        }
        let Some(start_z) = nodes.iter().map(|node| node[2]).min_by(f32::total_cmp) else {
            return true;
        };
        let mut adjacency = vec![Vec::new(); nodes.len()];
        for &[a, b] in &edges {
            adjacency[a].push(b);
            adjacency[b].push(a);
        }
        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        for (index, node) in nodes.iter().enumerate() {
            if (node[2] - start_z).abs() < 1.0e-4 {
                visited.insert(index);
                queue.push_back(index);
            }
        }
        while let Some(index) = queue.pop_front() {
            for &next in &adjacency[index] {
                if visited.insert(next) {
                    queue.push_back(next);
                }
            }
        }
        visited.len() == nodes.len()
    }
}

fn node_key(point: [f32; 3]) -> [i64; 3] {
    point.map(|value| (value * 10_000.0).round() as i64)
}

fn point_segment_distance_squared(point: [f32; 3], start: [f32; 3], end: [f32; 3]) -> f64 {
    let direction = sub64(end.map(f64::from), start.map(f64::from));
    let length_squared = length_squared64(direction);
    if length_squared <= f64::EPSILON {
        return length_squared64(sub64(point.map(f64::from), start.map(f64::from)));
    }
    let t = (dot64(sub64(point.map(f64::from), start.map(f64::from)), direction) / length_squared)
        .clamp(0.0, 1.0);
    let closest = add64(start.map(f64::from), scale64(direction, t));
    length_squared64(sub64(point.map(f64::from), closest))
}

fn node_index(
    point: [f32; 3],
    nodes: &mut Vec<[f32; 3]>,
    indices: &mut HashMap<[i64; 3], usize>,
) -> usize {
    let key = node_key(point);
    *indices.entry(key).or_insert_with(|| {
        nodes.push(point);
        nodes.len() - 1
    })
}

pub fn build_support_network(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
    options: AdvancedSupportOptions,
) -> Result<SupportNetwork> {
    build_support_network_impl(mesh, points, platform_z, options, None)
}

pub fn build_support_network_with_profile(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
    profile: SupportProfile,
) -> Result<SupportNetwork> {
    profile.validate()?;
    build_support_network_impl(
        mesh,
        points,
        platform_z,
        profile.advanced_options(),
        Some(profile),
    )
}

fn build_support_network_impl(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
    options: AdvancedSupportOptions,
    global_profile: Option<SupportProfile>,
) -> Result<SupportNetwork> {
    if points.is_empty() {
        return Ok(SupportNetwork::default());
    }
    if !platform_z.is_finite()
        || !options.model_clearance_mm.is_finite()
        || options.model_clearance_mm < 0.0
        || !options.branch_spacing_mm.is_finite()
        || options.branch_spacing_mm <= 0.0
        || !options.branch_diameter_mm.is_finite()
        || options.branch_diameter_mm <= 0.0
        || !options.branch_angle_degrees.is_finite()
        || !(5.0..=85.0).contains(&options.branch_angle_degrees)
        || points
            .iter()
            .any(|point| !point.position.iter().all(|value| value.is_finite()))
    {
        return Err(Error::Invalid(
            "support network parameters and contact positions must be finite".into(),
        ));
    }
    if options.structure == SupportStructure::Pillars
        && points.iter().all(|point| {
            point
                .parameters
                .is_none_or(|profile| profile.structure == SupportStructure::Pillars)
        })
    {
        let mut network = pillar_network(points, platform_z, global_profile)?;
        add_two_point_links(points, global_profile, &mut network)?;
        return Ok(network);
    }

    let avoidance = ModelAvoidance::new(mesh);
    let mut groups = BTreeMap::<(u8, u32, i64, i64), Vec<usize>>::new();
    let mut order: Vec<usize> = (0..points.len()).collect();
    order.sort_by(|&left, &right| {
        cmp_vec3(points[left].position, points[right].position).then(left.cmp(&right))
    });
    for index in order {
        let point = points[index];
        let position = point.position;
        let point_options = point
            .parameters
            .map_or(options, |profile| profile.advanced_options());
        let key = (
            match point_options.structure {
                SupportStructure::Pillars => 0,
                SupportStructure::Branches => 1,
                SupportStructure::Tree => 2,
            },
            point_options.branch_spacing_mm.to_bits(),
            (position[0] / point_options.branch_spacing_mm).floor() as i64,
            (position[1] / point_options.branch_spacing_mm).floor() as i64,
        );
        groups.entry(key).or_default().push(index);
    }

    let routed: Vec<Result<SupportNetwork>> = groups
        .into_iter()
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(|(_, indices)| {
            let group_options = points[indices[0]]
                .parameters
                .map_or(options, |profile| profile.advanced_options());
            if group_options.structure == SupportStructure::Pillars {
                let group_points: Vec<_> = indices.iter().map(|&index| points[index]).collect();
                return pillar_network(&group_points, platform_z, global_profile);
            }
            let mut group = SupportNetwork::default();
            add_group(
                &avoidance,
                points,
                &indices,
                platform_z,
                options,
                global_profile,
                &mut group,
            );
            Ok(group)
        })
        .collect();
    let mut network = SupportNetwork::default();
    let mut trunks = Vec::<usize>::new();
    for group in routed {
        let group = group?;
        let before = network.segments.len();
        let added = !group.segments.is_empty();
        network.segments.extend(group.segments);
        network.rejected_contacts.extend(group.rejected_contacts);
        if added {
            trunks.extend(
                (before..network.segments.len())
                    .filter(|&index| network.segments[index].kind == SupportSegmentKind::Trunk),
            );
        }
    }

    if options.crosslinks {
        add_crosslinks(&avoidance, &trunks, platform_z, options, &mut network);
    }
    add_two_point_links(points, global_profile, &mut network)?;
    network.segments.sort_by(segment_order);
    Ok(network)
}

fn pillar_network(
    points: &[SupportPoint],
    platform_z: f32,
    global_profile: Option<SupportProfile>,
) -> Result<SupportNetwork> {
    let mut network = SupportNetwork::default();
    for point in points {
        let profile = point.profile(global_profile.as_ref())?;
        push_pillar_segments(point, platform_z, &profile, &mut network.segments);
    }
    Ok(network)
}

fn push_pillar_segments(
    point: &SupportPoint,
    platform_z: f32,
    profile: &SupportProfile,
    segments: &mut Vec<SupportSegment>,
) {
    let radius = profile.pillar_diameter_mm * 0.5;
    let lower = [
        point.position[0],
        point.position[1],
        (point.position[2] - profile.contact_tip_length_mm).max(platform_z),
    ];
    segments.push(SupportSegment {
        start: lower,
        end: [
            point.position[0],
            point.position[1],
            point.position[2] + profile.contact_depth_mm,
        ],
        start_radius_mm: profile.contact_tip_diameter_mm * 0.5,
        end_radius_mm: profile.contact_diameter_mm * 0.5,
        kind: SupportSegmentKind::Tip,
    });
    if lower[2] > platform_z {
        segments.push(SupportSegment {
            start: [point.position[0], point.position[1], platform_z],
            end: lower,
            start_radius_mm: radius,
            end_radius_mm: radius,
            kind: SupportSegmentKind::Trunk,
        });
    }
}

fn add_group(
    avoidance: &ModelAvoidance,
    points: &[SupportPoint],
    indices: &[usize],
    platform_z: f32,
    options: AdvancedSupportOptions,
    global_profile: Option<SupportProfile>,
    network: &mut SupportNetwork,
) -> bool {
    let options = points[indices[0]]
        .parameters
        .map_or(options, |profile| profile.advanced_options());
    let mut center = [0.0_f32; 2];
    let mut min_z = f32::INFINITY;
    let mut pillar_radius = 0.0_f32;
    let mut tip_length = 0.0_f32;
    for &index in indices {
        let point = points[index];
        let Ok(profile) = point.profile(global_profile.as_ref()) else {
            continue;
        };
        center[0] += point.position[0];
        center[1] += point.position[1];
        min_z = min_z.min(point.position[2]);
        pillar_radius = pillar_radius.max(profile.pillar_diameter_mm * 0.5);
        tip_length = tip_length.max(profile.contact_tip_length_mm);
    }
    center = center.map(|value| value / indices.len() as f32);
    let reach = indices
        .iter()
        .map(|&index| {
            let position = points[index].position;
            (position[0] - center[0]).hypot(position[1] - center[1])
        })
        .fold(0.0_f32, f32::max);
    let branch_rise = (reach / options.branch_angle_degrees.to_radians().tan()).max(1.5);
    let junction_z = (min_z - tip_length - branch_rise).max(platform_z + 1.0);
    let branch_radius = options.branch_diameter_mm * 0.5;
    let clearance = pillar_radius + options.model_clearance_mm;
    let mut candidates = vec![[0.0_f32, 0.0]];
    for ring in 1..=5 {
        for direction in 0..8 {
            let angle = direction as f32 * std::f32::consts::FRAC_PI_4;
            candidates.push([
                angle.cos() * clearance * ring as f32,
                angle.sin() * clearance * ring as f32,
            ]);
        }
    }
    for offset in candidates {
        let xy = [center[0] + offset[0], center[1] + offset[1]];
        let base = [xy[0], xy[1], platform_z];
        let junction = [xy[0], xy[1], junction_z];
        let mut segments = Vec::new();
        let mut safe = true;
        if options.structure == SupportStructure::Tree {
            let fork = [xy[0], xy[1], platform_z + (junction_z - platform_z) * 0.5];
            safe &= push_avoided(
                avoidance,
                base,
                fork,
                pillar_radius,
                pillar_radius,
                options.model_clearance_mm,
                SupportSegmentKind::Trunk,
                &mut segments,
            );
            safe &= push_avoided(
                avoidance,
                fork,
                junction,
                pillar_radius,
                branch_radius,
                options.model_clearance_mm,
                SupportSegmentKind::Branch,
                &mut segments,
            );
        } else {
            safe &= push_avoided(
                avoidance,
                base,
                junction,
                pillar_radius,
                branch_radius,
                options.model_clearance_mm,
                SupportSegmentKind::Trunk,
                &mut segments,
            );
        }
        for &index in indices {
            let point = points[index];
            let Ok(profile) = point.profile(global_profile.as_ref()) else {
                safe = false;
                break;
            };
            let lower = [
                point.position[0],
                point.position[1],
                point.position[2] - profile.contact_tip_length_mm,
            ];
            let point_branch_radius = if point.parameters.is_some() || global_profile.is_some() {
                profile.branch_diameter_mm * 0.5
            } else {
                options.branch_diameter_mm * 0.5
            };
            safe &= push_avoided(
                avoidance,
                junction,
                lower,
                point_branch_radius,
                profile.pillar_diameter_mm * 0.5,
                options.model_clearance_mm,
                SupportSegmentKind::Branch,
                &mut segments,
            );
            segments.push(SupportSegment {
                start: lower,
                end: [
                    point.position[0],
                    point.position[1],
                    point.position[2] + profile.contact_depth_mm,
                ],
                start_radius_mm: profile.contact_tip_diameter_mm * 0.5,
                end_radius_mm: profile.contact_diameter_mm * 0.5,
                kind: SupportSegmentKind::Tip,
            });
        }
        if safe {
            network.segments.extend(segments);
            return true;
        }
    }

    let mut added = false;
    for &index in indices {
        let point = &points[index];
        let Ok(profile) = point.profile(global_profile.as_ref()) else {
            network.rejected_contacts.push(index);
            continue;
        };
        push_pillar_segments(point, platform_z, &profile, &mut network.segments);
        added = true;
    }
    added
}

#[allow(clippy::too_many_arguments)]
fn push_avoided(
    avoidance: &ModelAvoidance,
    start: [f32; 3],
    end: [f32; 3],
    start_radius: f32,
    end_radius: f32,
    model_clearance_mm: f32,
    kind: SupportSegmentKind,
    segments: &mut Vec<SupportSegment>,
) -> bool {
    let clearance = start_radius.max(end_radius) + model_clearance_mm;
    if avoidance.segment_hits(start, end, clearance) {
        return false;
    }
    segments.push(SupportSegment {
        start,
        end,
        start_radius_mm: start_radius,
        end_radius_mm: end_radius,
        kind,
    });
    true
}

fn add_two_point_links(
    points: &[SupportPoint],
    global_profile: Option<SupportProfile>,
    network: &mut SupportNetwork,
) -> Result<()> {
    for (index, point) in points.iter().copied().enumerate() {
        let Some(target) = point.link_to else {
            continue;
        };
        if target >= points.len() || target == index {
            return Err(Error::Invalid("support link target is invalid".into()));
        }
        if index < target && points[target].link_to == Some(index) {
            continue;
        }
        let profile = point.profile(global_profile.as_ref())?;
        let radius = profile.branch_diameter_mm * 0.5;
        network.segments.push(SupportSegment {
            start: point.position,
            end: points[target].position,
            start_radius_mm: radius,
            end_radius_mm: points[target]
                .profile(global_profile.as_ref())?
                .branch_diameter_mm
                * 0.5,
            kind: SupportSegmentKind::Crosslink,
        });
    }
    Ok(())
}

fn add_crosslinks(
    avoidance: &ModelAvoidance,
    trunks: &[usize],
    platform_z: f32,
    options: AdvancedSupportOptions,
    network: &mut SupportNetwork,
) {
    let maximum_distance = options.branch_spacing_mm * 1.5;
    let cell = f64::from(maximum_distance);
    let key = |position: [f32; 3]| {
        [
            (f64::from(position[0]) / cell).floor() as i64,
            (f64::from(position[1]) / cell).floor() as i64,
        ]
    };
    let mut cells = HashMap::<[i64; 2], Vec<usize>>::new();
    for (index, &trunk) in trunks.iter().enumerate() {
        cells
            .entry(key(network.segments[trunk].start))
            .or_default()
            .push(index);
    }
    let links: Vec<Vec<SupportSegment>> = (0..trunks.len())
        .into_par_iter()
        .map(|left| {
            let a = network.segments[trunks[left]];
            let [x, y] = key(a.start);
            let mut candidates = Vec::new();
            for kx in x - 1..=x + 1 {
                for ky in y - 1..=y + 1 {
                    if let Some(found) = cells.get(&[kx, ky]) {
                        candidates.extend(found.iter().copied().filter(|&right| right > left));
                    }
                }
            }
            candidates.sort_unstable();
            let mut links = Vec::new();
            for right in candidates {
                let b = network.segments[trunks[right]];
                let xy_distance =
                    ((a.start[0] - b.start[0]).powi(2) + (a.start[1] - b.start[1]).powi(2)).sqrt();
                if xy_distance <= f32::EPSILON || xy_distance > maximum_distance {
                    continue;
                }
                let z = platform_z + (a.end[2].min(b.end[2]) - platform_z) * 0.45;
                if z <= platform_z + 0.2 {
                    continue;
                }
                let start = point_on_vertical(a, z);
                let end = point_on_vertical(b, z);
                let radius = a.start_radius_mm.min(b.start_radius_mm) * 0.65;
                if avoidance.segment_hits(start, end, radius + options.model_clearance_mm) {
                    continue;
                }
                links.push(SupportSegment {
                    start,
                    end,
                    start_radius_mm: radius,
                    end_radius_mm: radius,
                    kind: SupportSegmentKind::Crosslink,
                });
            }
            links
        })
        .collect();
    network.segments.extend(links.into_iter().flatten());
}

fn point_on_vertical(segment: SupportSegment, z: f32) -> [f32; 3] {
    let height = segment.end[2] - segment.start[2];
    let t = if height.abs() <= f32::EPSILON {
        0.0
    } else {
        ((z - segment.start[2]) / height).clamp(0.0, 1.0)
    };
    (0..3)
        .map(|axis| segment.start[axis] + (segment.end[axis] - segment.start[axis]) * t)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or(segment.start)
}

fn segment_order(left: &SupportSegment, right: &SupportSegment) -> std::cmp::Ordering {
    cmp_vec3(left.start, right.start)
        .then_with(|| cmp_vec3(left.end, right.end))
        .then_with(|| left.kind.cmp(&right.kind))
}

fn cmp_vec3(left: [f32; 3], right: [f32; 3]) -> std::cmp::Ordering {
    left[0]
        .total_cmp(&right[0])
        .then_with(|| left[1].total_cmp(&right[1]))
        .then_with(|| left[2].total_cmp(&right[2]))
}

pub fn add_advanced_supports_on_platform(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
    options: AdvancedSupportOptions,
) -> Result<Mesh> {
    add_advanced_supports_impl(mesh, points, platform_z, options, None)
}

pub fn add_advanced_supports_with_profile(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
    profile: SupportProfile,
) -> Result<Mesh> {
    profile.validate()?;
    add_advanced_supports_impl(
        mesh,
        points,
        platform_z,
        profile.advanced_options(),
        Some(profile),
    )
}

fn add_advanced_supports_impl(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
    options: AdvancedSupportOptions,
    global_profile: Option<SupportProfile>,
) -> Result<Mesh> {
    let network = build_support_network_impl(mesh, points, platform_z, options, global_profile)?;
    if !network.rejected_contacts.is_empty() {
        return Err(Error::Invalid(format!(
            "{} support contacts have no collision-free route to the platform; move them or use pillars",
            network.rejected_contacts.len()
        )));
    }
    if network.segments.is_empty() {
        return Ok(mesh.clone());
    }
    let mut solids = Vec::with_capacity(network.segments.len() + points.len());
    for point in points {
        let profile = point.profile(global_profile.as_ref())?;
        if let Some(raft) = crate::raft_ring(&profile) {
            solids.push(raft.translate(Vec3::new(
                f64::from(point.position[0]),
                f64::from(point.position[1]),
                f64::from(platform_z + profile.raft_height_mm * 0.5),
            )));
        }
    }
    for segment in network.segments {
        let length_squared = (0..3)
            .map(|axis| (segment.end[axis] - segment.start[axis]).powi(2))
            .sum::<f32>();
        if length_squared > 1.0e-8 {
            solids.push(segment_solid(segment));
        }
    }
    if solids.is_empty() {
        return Ok(mesh.clone());
    }
    let supports = Manifold::batch_boolean(&solids, OpType::Add);
    check_manifold(&supports, "advanced support union")?;
    let result = crate::to_manifold_accelerated(mesh)?.union(&supports);
    check_manifold(&result, "model and advanced support union")?;
    let mut mesh = crate::from_manifold_accelerated(&result, "advanced supports")?;
    for vertex in mesh.tris.iter_mut().flatten() {
        if (vertex[2] - platform_z).abs() <= 0.1 {
            vertex[2] = platform_z;
        }
    }
    crate::canonicalize_mesh(&mut mesh);
    Ok(mesh)
}

pub fn advanced_support_shells_on_platform(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
    options: AdvancedSupportOptions,
) -> Result<Mesh> {
    advanced_support_shells_impl(mesh, points, platform_z, options, None)
}

pub fn advanced_support_shells_with_profile(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
    profile: SupportProfile,
) -> Result<Mesh> {
    profile.validate()?;
    advanced_support_shells_impl(
        mesh,
        points,
        platform_z,
        profile.advanced_options(),
        Some(profile),
    )
}

/// Support geometry as concatenated outward-oriented closed shells, without
/// boolean-unioning the overlapping segment solids or the model. Pair with a
/// nonzero-winding rasterizer when slicing the combined mesh.
fn advanced_support_shells_impl(
    mesh: &Mesh,
    points: &[SupportPoint],
    platform_z: f32,
    options: AdvancedSupportOptions,
    global_profile: Option<SupportProfile>,
) -> Result<Mesh> {
    let network = build_support_network_impl(mesh, points, platform_z, options, global_profile)?;
    if !network.rejected_contacts.is_empty() {
        return Err(Error::Invalid(format!(
            "{} support contacts have no collision-free route to the platform; move them or use pillars",
            network.rejected_contacts.len()
        )));
    }
    if network.segments.is_empty() {
        return Ok(Mesh::default());
    }
    let mut solids = Vec::with_capacity(network.segments.len() + points.len());
    for point in points {
        let profile = point.profile(global_profile.as_ref())?;
        if let Some(raft) = crate::raft_ring(&profile) {
            solids.push(raft.translate(Vec3::new(
                f64::from(point.position[0]),
                f64::from(point.position[1]),
                f64::from(platform_z + profile.raft_height_mm * 0.5),
            )));
        }
    }
    for segment in network.segments {
        let length_squared = (0..3)
            .map(|axis| (segment.end[axis] - segment.start[axis]).powi(2))
            .sum::<f32>();
        if length_squared > 1.0e-8 {
            solids.push(segment_solid(segment));
        }
    }
    let parts: Vec<Result<Mesh>> = solids
        .into_par_iter()
        .map(|solid| crate::from_manifold_accelerated(&solid, "advanced support shell"))
        .collect();
    let mut tris = Vec::new();
    for part in parts {
        for mut triangle in part?.tris {
            for vertex in triangle.iter_mut() {
                if (vertex[2] - platform_z).abs() <= 0.1 {
                    vertex[2] = platform_z;
                }
            }
            tris.push(triangle);
        }
    }
    Ok(Mesh { tris })
}

fn segment_solid(segment: SupportSegment) -> Manifold {
    let delta = [
        segment.end[0] - segment.start[0],
        segment.end[1] - segment.start[1],
        segment.end[2] - segment.start[2],
    ];
    let length = delta.iter().map(|value| value * value).sum::<f32>().sqrt();
    let direction = delta.map(f64::from);
    let yaw = direction[1].atan2(direction[0]).to_degrees();
    let pitch = (direction[2] / f64::from(length))
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees();
    Manifold::cylinder_centered(
        f64::from(length),
        f64::from(segment.start_radius_mm),
        f64::from(segment.end_radius_mm),
        32,
        true,
    )
    .rotate(0.0, pitch, yaw)
    .translate(Vec3::new(
        f64::from((segment.start[0] + segment.end[0]) * 0.5),
        f64::from((segment.start[1] + segment.end[1]) * 0.5),
        f64::from((segment.start[2] + segment.end[2]) * 0.5),
    ))
}

struct AvoidanceTriangle {
    triangle: Tri,
    lo: [f32; 3],
    hi: [f32; 3],
}

struct ModelAvoidance {
    triangles: Vec<AvoidanceTriangle>,
    order: Vec<usize>,
    nodes: Vec<AvoidanceNode>,
}

struct AvoidanceNode {
    lo: [f32; 3],
    hi: [f32; 3],
    left: usize,
    right: usize,
    start: usize,
    len: usize,
}

impl ModelAvoidance {
    const LEAF_SIZE: usize = 12;

    fn new(mesh: &Mesh) -> Self {
        let triangles: Vec<_> = mesh
            .tris
            .par_iter()
            .filter(|triangle| triangle.iter().flatten().all(|value| value.is_finite()))
            .map(|&triangle| {
                let mut lo = [f32::INFINITY; 3];
                let mut hi = [f32::NEG_INFINITY; 3];
                for vertex in triangle {
                    for axis in 0..3 {
                        lo[axis] = lo[axis].min(vertex[axis]);
                        hi[axis] = hi[axis].max(vertex[axis]);
                    }
                }
                AvoidanceTriangle { triangle, lo, hi }
            })
            .collect();
        let mut order: Vec<usize> = (0..triangles.len()).collect();
        let mut nodes = Vec::new();
        if !order.is_empty() {
            Self::build_node(&triangles, &mut order, 0, &mut nodes);
        }
        Self {
            triangles,
            order,
            nodes,
        }
    }

    fn build_node(
        triangles: &[AvoidanceTriangle],
        order: &mut [usize],
        start: usize,
        nodes: &mut Vec<AvoidanceNode>,
    ) -> usize {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for &index in order.iter() {
            for axis in 0..3 {
                lo[axis] = lo[axis].min(triangles[index].lo[axis]);
                hi[axis] = hi[axis].max(triangles[index].hi[axis]);
            }
        }
        let node_index = nodes.len();
        nodes.push(AvoidanceNode {
            lo,
            hi,
            left: usize::MAX,
            right: usize::MAX,
            start,
            len: order.len(),
        });
        if order.len() <= Self::LEAF_SIZE {
            return node_index;
        }
        let axis = (0..3)
            .max_by(|&left, &right| (hi[left] - lo[left]).total_cmp(&(hi[right] - lo[right])))
            .unwrap_or(0);
        order.sort_by(|&left, &right| {
            let left_center = triangles[left].lo[axis] + triangles[left].hi[axis];
            let right_center = triangles[right].lo[axis] + triangles[right].hi[axis];
            left_center
                .total_cmp(&right_center)
                .then_with(|| left.cmp(&right))
        });
        let middle = order.len() / 2;
        let (left_order, right_order) = order.split_at_mut(middle);
        let left = Self::build_node(triangles, left_order, start, nodes);
        let right = Self::build_node(triangles, right_order, start + middle, nodes);
        nodes[node_index].left = left;
        nodes[node_index].right = right;
        nodes[node_index].len = 0;
        node_index
    }

    fn segment_hits(&self, start: [f32; 3], end: [f32; 3], radius: f32) -> bool {
        let segment_lo = (0..3)
            .map(|axis| start[axis].min(end[axis]) - radius)
            .collect::<Vec<_>>();
        let segment_hi = (0..3)
            .map(|axis| start[axis].max(end[axis]) + radius)
            .collect::<Vec<_>>();
        let mut stack = Vec::new();
        if !self.nodes.is_empty() {
            stack.push(0);
        }
        while let Some(index) = stack.pop() {
            let node = &self.nodes[index];
            if !(0..3)
                .all(|axis| segment_lo[axis] <= node.hi[axis] && segment_hi[axis] >= node.lo[axis])
            {
                continue;
            }
            if node.len > 0 {
                for &triangle_index in &self.order[node.start..node.start + node.len] {
                    let triangle = &self.triangles[triangle_index];
                    if (0..3).all(|axis| {
                        segment_lo[axis] <= triangle.hi[axis]
                            && segment_hi[axis] >= triangle.lo[axis]
                    }) && capsule_intersects_triangle(start, end, radius, triangle.triangle)
                    {
                        return true;
                    }
                }
            } else {
                stack.push(node.right);
                stack.push(node.left);
            }
        }
        false
    }
}

fn capsule_intersects_triangle(start: [f32; 3], end: [f32; 3], radius: f32, tri: Tri) -> bool {
    if segment_intersects_triangle(start, end, tri) {
        return true;
    }
    let radius_squared = f64::from(radius * radius);
    if point_triangle_distance_squared(start, tri) <= radius_squared
        || point_triangle_distance_squared(end, tri) <= radius_squared
    {
        return true;
    }
    (0..3).any(|edge| {
        segment_segment_distance_squared(start, end, tri[edge], tri[(edge + 1) % 3])
            <= radius_squared
    })
}

fn segment_intersects_triangle(start: [f32; 3], end: [f32; 3], tri: Tri) -> bool {
    let direction = sub(end, start);
    let edge1 = sub(tri[1], tri[0]);
    let edge2 = sub(tri[2], tri[0]);
    let p = cross(direction, edge2);
    let determinant = dot(p, edge1);
    if determinant.abs() <= 1.0e-7 {
        return false;
    }
    let inverse = 1.0 / determinant;
    let t = sub(start, tri[0]);
    let u = dot(t, p) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let q = cross(t, edge1);
    let v = dot(direction, q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    let distance = dot(edge2, q) * inverse;
    (0.0..=1.0).contains(&distance)
}

fn point_triangle_distance_squared(point: [f32; 3], tri: Tri) -> f64 {
    let a = tri[0].map(f64::from);
    let b = tri[1].map(f64::from);
    let c = tri[2].map(f64::from);
    let p = point.map(f64::from);
    let ab = sub64(b, a);
    let ac = sub64(c, a);
    let ap = sub64(p, a);
    let d1 = dot64(ab, ap);
    let d2 = dot64(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return length_squared64(ap);
    }
    let bp = sub64(p, b);
    let d3 = dot64(ab, bp);
    let d4 = dot64(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return length_squared64(bp);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return length_squared64(sub64(p, add64(a, scale64(ab, v))));
    }
    let cp = sub64(p, c);
    let d5 = dot64(ab, cp);
    let d6 = dot64(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return length_squared64(cp);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return length_squared64(sub64(p, add64(a, scale64(ac, w))));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return length_squared64(sub64(p, add64(b, scale64(sub64(c, b), w))));
    }
    let normal = cross64(ab, ac);
    let normal_length = length_squared64(normal).sqrt();
    if normal_length <= f64::EPSILON {
        return length_squared64(ap);
    }
    let distance = dot64(ap, normal) / normal_length;
    distance * distance
}

fn segment_segment_distance_squared(p1: [f32; 3], q1: [f32; 3], p2: [f32; 3], q2: [f32; 3]) -> f64 {
    let d1 = sub64(q1.map(f64::from), p1.map(f64::from));
    let d2 = sub64(q2.map(f64::from), p2.map(f64::from));
    let r = sub64(p1.map(f64::from), p2.map(f64::from));
    let a = length_squared64(d1);
    let e = length_squared64(d2);
    let f = dot64(d2, r);
    let (mut s, mut t);
    if a <= f64::EPSILON && e <= f64::EPSILON {
        return length_squared64(r);
    }
    if a <= f64::EPSILON {
        s = 0.0;
        t = (f / e).clamp(0.0, 1.0);
    } else {
        let c = dot64(d1, r);
        if e <= f64::EPSILON {
            t = 0.0;
            s = (-c / a).clamp(0.0, 1.0);
        } else {
            let b = dot64(d1, d2);
            let denominator = a * e - b * b;
            s = if denominator.abs() > f64::EPSILON {
                ((b * f - c * e) / denominator).clamp(0.0, 1.0)
            } else {
                0.0
            };
            t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            }
        }
    }
    let closest1 = add64(p1.map(f64::from), scale64(d1, s));
    let closest2 = add64(p2.map(f64::from), scale64(d2, t));
    length_squared64(sub64(closest1, closest2))
}

fn sub(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    (0..3)
        .map(|axis| left[axis] - right[axis])
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or([0.0; 3])
}

fn cross(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ]
}

fn dot(left: [f32; 3], right: [f32; 3]) -> f32 {
    (0..3).map(|axis| left[axis] * right[axis]).sum()
}

fn sub64(left: [f64; 3], right: [f64; 3]) -> [f64; 3] {
    [left[0] - right[0], left[1] - right[1], left[2] - right[2]]
}

fn add64(left: [f64; 3], right: [f64; 3]) -> [f64; 3] {
    [left[0] + right[0], left[1] + right[1], left[2] + right[2]]
}

fn scale64(vector: [f64; 3], scale: f64) -> [f64; 3] {
    vector.map(|value| value * scale)
}

fn cross64(left: [f64; 3], right: [f64; 3]) -> [f64; 3] {
    [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ]
}

fn dot64(left: [f64; 3], right: [f64; 3]) -> f64 {
    left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
}

fn length_squared64(vector: [f64; 3]) -> f64 {
    dot64(vector, vector)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SupportLevel;

    fn cube_at(center: [f32; 3], size: f32) -> Mesh {
        let h = size * 0.5;
        let v = [
            [center[0] - h, center[1] - h, center[2] - h],
            [center[0] + h, center[1] - h, center[2] - h],
            [center[0] + h, center[1] + h, center[2] - h],
            [center[0] - h, center[1] + h, center[2] - h],
            [center[0] - h, center[1] - h, center[2] + h],
            [center[0] + h, center[1] - h, center[2] + h],
            [center[0] + h, center[1] + h, center[2] + h],
            [center[0] - h, center[1] + h, center[2] + h],
        ];
        let quad =
            |a: usize, b: usize, c: usize, d: usize| vec![[v[a], v[b], v[c]], [v[a], v[c], v[d]]];
        let mut tris = Vec::new();
        tris.extend(quad(0, 3, 2, 1));
        tris.extend(quad(4, 5, 6, 7));
        tris.extend(quad(0, 1, 5, 4));
        tris.extend(quad(1, 2, 6, 5));
        tris.extend(quad(2, 3, 7, 6));
        tris.extend(quad(3, 0, 4, 7));
        Mesh { tris }
    }

    fn point(x: f32, z: f32) -> SupportPoint {
        SupportPoint::new([x, 0.0, z], SupportLevel::Medium)
    }

    #[test]
    fn branches_and_tree_are_deterministic_and_connected() {
        let mesh = cube_at([0.0, 0.0, 8.0], 1.0);
        let points = [point(-0.3, 7.5), point(0.3, 7.5)];
        for structure in [SupportStructure::Branches, SupportStructure::Tree] {
            let options = AdvancedSupportOptions {
                structure,
                crosslinks: true,
                ..AdvancedSupportOptions::default()
            };
            let first = build_support_network(&mesh, &points, 0.0, options).unwrap();
            let second = build_support_network(&mesh, &points, 0.0, options).unwrap();
            assert_eq!(first, second);
            assert!(first.is_fully_connected(), "{:#?}", first.segments);
            assert!(first.rejected_contacts.is_empty());
            assert_eq!(
                first
                    .segments
                    .iter()
                    .filter(|segment| segment.kind == SupportSegmentKind::Tip)
                    .count(),
                2
            );
            assert!(first
                .segments
                .iter()
                .any(|segment| segment.kind == SupportSegmentKind::Branch));
        }
    }

    #[test]
    fn branches_fall_back_to_pillars_when_model_blocks_vertical_routes() {
        let cuboid = |lo: [f32; 3], hi: [f32; 3]| {
            let v = [
                [lo[0], lo[1], lo[2]],
                [hi[0], lo[1], lo[2]],
                [hi[0], hi[1], lo[2]],
                [lo[0], hi[1], lo[2]],
                [lo[0], lo[1], hi[2]],
                [hi[0], lo[1], hi[2]],
                [hi[0], hi[1], hi[2]],
                [lo[0], hi[1], hi[2]],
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
        };
        let mut mesh = cuboid([-12.0, -12.0, 3.0], [12.0, 12.0, 5.0]);
        mesh.tris
            .extend(cuboid([-10.0, -10.0, 10.0], [10.0, 10.0, 12.0]).tris);
        let mut profile = SupportProfile::load(SupportLevel::Medium).unwrap();
        profile.structure = SupportStructure::Branches;
        profile.crosslinks = false;
        let points = [point(0.0, 10.0)];
        let network = build_support_network_with_profile(&mesh, &points, 0.0, profile).unwrap();
        assert!(network.rejected_contacts.is_empty());
        assert!(network.segments.iter().any(|segment| {
            segment.kind == SupportSegmentKind::Trunk && segment.start[2].abs() < 1.0e-4
        }));
        let solid = add_advanced_supports_with_profile(&mesh, &points, 0.0, profile).unwrap();
        let solid_manifold = to_manifold(&solid).unwrap();
        check_manifold(&solid_manifold, "fallback supports").unwrap();
        assert!(solid_manifold.volume() > to_manifold(&mesh).unwrap().volume());
        let min_z = solid
            .tris
            .iter()
            .flat_map(|triangle| triangle.iter().map(|vertex| vertex[2]))
            .fold(f32::INFINITY, f32::min);
        assert!(
            min_z.abs() <= 0.001,
            "supports must reach platform, min z {min_z}"
        );
    }

    #[test]
    fn branches_route_around_the_model() {
        let mesh = cube_at([0.0, 0.0, 4.0], 4.0);
        let points = [point(-4.0, 8.0), point(4.0, 8.0)];
        let network = build_support_network(
            &mesh,
            &points,
            0.0,
            AdvancedSupportOptions {
                crosslinks: false,
                ..AdvancedSupportOptions::default()
            },
        )
        .unwrap();
        assert!(network.rejected_contacts.is_empty());
        assert!(network.is_fully_connected());
        let avoidance = ModelAvoidance::new(&mesh);
        for segment in network
            .segments
            .iter()
            .filter(|segment| segment.kind != SupportSegmentKind::Tip)
        {
            assert!(
                !avoidance.segment_hits(
                    segment.start,
                    segment.end,
                    segment.start_radius_mm.max(segment.end_radius_mm)
                ),
                "colliding segment: {segment:?}"
            );
        }
    }

    #[test]
    fn crosslinks_join_neighboring_trunks_without_model_collisions() {
        let mesh = Mesh {
            tris: cube_at([-4.5, 0.0, 8.0], 1.0)
                .tris
                .into_iter()
                .chain(cube_at([4.5, 0.0, 8.0], 1.0).tris)
                .collect(),
        };
        let points = [point(-4.5, 7.5), point(4.5, 7.5)];
        let network =
            build_support_network(&mesh, &points, 0.0, AdvancedSupportOptions::default()).unwrap();
        assert!(network
            .segments
            .iter()
            .any(|segment| segment.kind == SupportSegmentKind::Crosslink));
        assert!(network.is_fully_connected(), "{:#?}", network.segments);
    }

    #[test]
    fn detected_island_contacts_survive_avoidance_and_stay_connected() {
        let mesh = Mesh {
            tris: cube_at([0.0, 0.0, 1.0], 2.0)
                .tris
                .into_iter()
                .chain(cube_at([0.0, 0.0, 8.0], 1.0).tris)
                .collect(),
        };
        let contacts = crate::auto_support_points(&mesh, SupportLevel::Medium, 0.05).unwrap();
        assert!(!contacts.is_empty());
        assert!(contacts
            .iter()
            .all(|contact| contact.kind == crate::ContactKind::Island));
        let points: Vec<_> = contacts
            .iter()
            .map(|contact| SupportPoint::new(contact.position, SupportLevel::Medium))
            .collect();
        let network =
            build_support_network(&mesh, &points, 0.0, AdvancedSupportOptions::default()).unwrap();
        assert!(network.rejected_contacts.is_empty());
        assert!(network.is_fully_connected());
        for contact in contacts {
            let expected_tip = [
                contact.position[0],
                contact.position[1],
                contact.position[2] + 0.5,
            ];
            assert!(network.segments.iter().any(|segment| {
                segment.kind == SupportSegmentKind::Tip && segment.end == expected_tip
            }));
        }
    }

    #[test]
    fn selected_contact_overrides_are_isolated_and_branch_values_affect_segments() {
        let mesh = cube_at([0.0, 0.0, 8.0], 1.0);
        let mut global = SupportProfile::load(SupportLevel::Medium).unwrap();
        global.structure = SupportStructure::Pillars;
        global.pillar_diameter_mm = 1.4;
        let mut custom = global;
        custom.pillar_diameter_mm = 2.8;
        custom.contact_diameter_mm = 1.1;
        custom.contact_tip_diameter_mm = 1.7;
        custom.contact_tip_length_mm = global.contact_tip_length_mm + 1.0;
        custom.contact_depth_mm = 0.8;
        let mut points = [point(-4.0, 7.5), point(4.0, 7.5)];
        points[1].parameters = Some(custom);
        let network = build_support_network_with_profile(&mesh, &points, 0.0, global).unwrap();
        let first_tip = network
            .segments
            .iter()
            .find(|segment| segment.end[0] == -4.0)
            .unwrap();
        let second_tip = network
            .segments
            .iter()
            .find(|segment| segment.end[0] == 4.0)
            .unwrap();
        assert_eq!(
            first_tip.start_radius_mm,
            global.contact_tip_diameter_mm * 0.5
        );
        assert_eq!(first_tip.end_radius_mm, global.contact_diameter_mm * 0.5);
        assert_eq!(
            second_tip.start_radius_mm,
            custom.contact_tip_diameter_mm * 0.5
        );
        assert_eq!(second_tip.end_radius_mm, custom.contact_diameter_mm * 0.5);
        assert_eq!(second_tip.end[2], 8.3);
        assert!(second_tip.start[2] < first_tip.start[2]);

        global.structure = SupportStructure::Branches;
        custom.structure = SupportStructure::Branches;
        custom.branch_diameter_mm = 2.2;
        custom.branch_angle_degrees = 25.0;
        custom.branch_spacing_mm = 3.0;
        points[1].parameters = Some(custom);
        let branched = build_support_network_with_profile(&mesh, &points, 0.0, global).unwrap();
        assert!(branched.segments.iter().any(|segment| {
            segment.kind == SupportSegmentKind::Branch
                && (segment.start_radius_mm - 1.1).abs() < 0.0001
        }));
        global.structure = SupportStructure::Pillars;
        points[1].parameters = Some(custom);
        let mixed = build_support_network_with_profile(&mesh, &points, 0.0, global).unwrap();
        assert!(mixed
            .segments
            .iter()
            .any(|segment| segment.kind == SupportSegmentKind::Branch));
        assert!(mixed.segments.iter().any(|segment| {
            segment.kind == SupportSegmentKind::Tip && segment.end[0] == points[0].position[0]
        }));
        assert_eq!(points[0].parameters, None);
    }

    #[test]
    fn two_point_links_create_geometry_between_both_contacts() {
        let mesh = cube_at([0.0, 0.0, 8.0], 1.0);
        let mut points = [point(-4.0, 7.5), point(4.0, 7.5)];
        points[1].link_to = Some(0);
        let network =
            build_support_network(&mesh, &points, 0.0, AdvancedSupportOptions::default()).unwrap();
        assert!(network.segments.iter().any(|segment| {
            segment.kind == SupportSegmentKind::Crosslink
                && segment.start == points[1].position
                && segment.end == points[0].position
        }));
        let solid = add_advanced_supports_on_platform(
            &mesh,
            &points,
            0.0,
            AdvancedSupportOptions::default(),
        )
        .unwrap();
        assert!(to_manifold(&solid).unwrap().volume() > to_manifold(&mesh).unwrap().volume());
        let mut pillars = SupportProfile::load(SupportLevel::Medium).unwrap();
        pillars.structure = SupportStructure::Pillars;
        pillars.crosslinks = false;
        let pillar_network =
            build_support_network_with_profile(&mesh, &points, 0.0, pillars).unwrap();
        assert!(pillar_network.is_fully_connected());
        assert!(pillar_network.segments.iter().any(|segment| {
            segment.kind == SupportSegmentKind::Crosslink
                && segment.start == points[1].position
                && segment.end == points[0].position
        }));
    }

    #[test]
    fn bvh_collision_queries_match_the_exhaustive_scan() {
        let mut mesh = Mesh { tris: Vec::new() };
        for index in 0..36 {
            mesh.tris.extend(
                cube_at(
                    [
                        (index % 6) as f32 * 3.0,
                        (index / 6) as f32 * 2.0,
                        4.0 + (index % 3) as f32,
                    ],
                    1.0 + (index % 2) as f32 * 0.25,
                )
                .tris,
            );
        }
        let avoidance = ModelAvoidance::new(&mesh);
        for index in 0..120 {
            let start = [
                (index * 37 % 190) as f32 * 0.1 - 2.0,
                (index * 53 % 130) as f32 * 0.1 - 2.0,
                (index * 29 % 80) as f32 * 0.1,
            ];
            let end = [
                (index * 71 % 190) as f32 * 0.1 - 2.0,
                (index * 17 % 130) as f32 * 0.1 - 2.0,
                (index * 43 % 80) as f32 * 0.1,
            ];
            let radius = 0.05 + (index % 5) as f32 * 0.1;
            let reference = mesh
                .tris
                .iter()
                .any(|&triangle| capsule_intersects_triangle(start, end, radius, triangle));
            assert_eq!(avoidance.segment_hits(start, end, radius), reference);
        }
    }

    #[test]
    fn routing_is_identical_across_thread_counts() {
        let mesh = Mesh { tris: Vec::new() };
        let points: Vec<_> = (0..32)
            .map(|index| {
                SupportPoint::new(
                    [
                        (index % 8) as f32 * 2.0,
                        (index / 8) as f32 * 3.0,
                        8.0 + (index % 3) as f32,
                    ],
                    SupportLevel::Medium,
                )
            })
            .collect();
        let route = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| {
                    build_support_network(
                        &mesh,
                        &points,
                        0.0,
                        AdvancedSupportOptions {
                            structure: SupportStructure::Tree,
                            crosslinks: true,
                            ..AdvancedSupportOptions::default()
                        },
                    )
                    .unwrap()
                })
        };
        assert_eq!(route(1), route(4));
    }

    #[test]
    fn advanced_support_geometry_is_manifold_and_keeps_contacts() {
        let mesh = cube_at([0.0, 0.0, 8.0], 1.0);
        let result = add_advanced_supports_on_platform(
            &mesh,
            &[point(-0.25, 7.5), point(0.25, 7.5)],
            0.0,
            AdvancedSupportOptions::default(),
        )
        .unwrap();
        check_manifold(&to_manifold(&result).unwrap(), "test advanced supports").unwrap();
        assert!(to_manifold(&result).unwrap().volume() > to_manifold(&mesh).unwrap().volume());
    }

    #[test]
    fn support_shells_nonzero_slices_match_union_even_odd() {
        use lumislice_slice::{rasterize, rasterize_nonzero, slice_at_z, slice_at_z_oriented};

        let model = Mesh {
            tris: cube_at([-4.5, 0.0, 8.0], 4.0)
                .tris
                .into_iter()
                .chain(cube_at([4.5, 0.5, 9.0], 4.0).tris)
                .collect(),
        };
        let points = [
            point(-5.2, 6.5),
            point(-3.8, 6.5),
            point(3.8, 7.5),
            point(5.2, 7.5),
        ];
        let mut profile = SupportProfile::load(SupportLevel::Medium).unwrap();
        profile.structure = SupportStructure::Branches;
        profile.crosslinks = true;

        let shells = advanced_support_shells_with_profile(&model, &points, 0.0, profile).unwrap();
        assert!(!shells.tris.is_empty());
        assert!(shells
            .tris
            .iter()
            .flatten()
            .all(|vertex| { (vertex[2] - 0.0).abs() > 0.1 || vertex[2] == 0.0 }));
        assert!(shells
            .tris
            .iter()
            .flatten()
            .all(|vertex| vertex[2] >= -1.0e-4));

        let unioned = add_advanced_supports_with_profile(&model, &points, 0.0, profile).unwrap();
        let mut combined = model.tris.clone();
        combined.extend_from_slice(&shells.tris);

        let combined_mesh = Mesh { tris: combined };
        for z in [0.5_f32, 2.5, 4.5, 6.2, 7.6] {
            let reference = rasterize(
                &slice_at_z(&unioned, z),
                160,
                160,
                [-8.0, -8.0],
                [10.0, 10.0],
            );
            let actual = rasterize_nonzero(
                &slice_at_z_oriented(&combined_mesh, z),
                160,
                160,
                [-8.0, -8.0],
                [10.0, 10.0],
            );
            let differing = reference
                .pixels
                .as_raw()
                .unwrap()
                .iter()
                .zip(actual.pixels.as_raw().unwrap())
                .filter(|(left, right)| left != right)
                .count();
            let reference_pixels = reference.nonzero();
            println!(
                "z={z}: differing pixels={differing}, reference pixels={reference_pixels}, candidate pixels={}",
                actual.nonzero()
            );
            assert!(reference_pixels > 50);
            assert!(
                differing <= 16,
                "too many differing pixels at z={z}: {differing}"
            );
        }
    }
}
