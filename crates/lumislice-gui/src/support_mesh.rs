use crate::scene::{ModelId, SceneModel, SceneSupport, Transform};
use crate::viewport::SupportSelection;
use eframe::egui;
use lumislice_supports::{
    SupportPoint, SupportProfile, SupportSegment, SupportSegmentKind, SupportStructure,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) struct SupportTriangle {
    pub positions: [[f32; 3]; 3],
    pub normal: [f32; 3],
    pub selection: Option<SupportSelection>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SupportMesh {
    pub triangles: Vec<SupportTriangle>,
}

#[derive(Clone, PartialEq)]
struct CacheKey {
    mesh: usize,
    transform: Transform,
    supports: Vec<SceneSupport>,
    profile: SupportProfile,
}

impl CacheKey {
    fn new(model: &SceneModel, profile: SupportProfile) -> Self {
        Self {
            mesh: Arc::as_ptr(&model.mesh) as usize,
            transform: model.transform,
            supports: model.supports.clone(),
            profile,
        }
    }

    fn matches(&self, model: &SceneModel, profile: SupportProfile) -> bool {
        self.mesh == Arc::as_ptr(&model.mesh) as usize
            && self.transform == model.transform
            && self.supports == model.supports
            && self.profile == profile
    }
}

struct CacheEntry {
    key: CacheKey,
    mesh: Arc<SupportMesh>,
    complete: bool,
}

struct CompletedBuild {
    model_id: ModelId,
    key: CacheKey,
    mesh: SupportMesh,
}

pub struct SupportMeshCache {
    entries: HashMap<ModelId, CacheEntry>,
    pending: HashSet<ModelId>,
    sender: Sender<CompletedBuild>,
    receiver: Receiver<CompletedBuild>,
}

impl Default for SupportMeshCache {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            entries: HashMap::new(),
            pending: HashSet::new(),
            sender,
            receiver,
        }
    }
}

impl SupportMeshCache {
    pub(crate) fn meshes_for(
        &mut self,
        models: &[SceneModel],
        profile: SupportProfile,
        ctx: &egui::Context,
    ) -> HashMap<ModelId, Arc<SupportMesh>> {
        while let Ok(completed) = self.receiver.try_recv() {
            self.pending.remove(&completed.model_id);
            if self
                .entries
                .get(&completed.model_id)
                .is_some_and(|entry| entry.key == completed.key)
            {
                self.entries.insert(
                    completed.model_id,
                    CacheEntry {
                        key: completed.key,
                        mesh: Arc::new(completed.mesh),
                        complete: true,
                    },
                );
            }
        }

        let visible: HashSet<ModelId> = models
            .iter()
            .filter(|model| !model.hidden)
            .map(|model| model.id)
            .collect();
        self.entries.retain(|id, _| visible.contains(id));

        for model in models.iter().filter(|model| !model.hidden) {
            let matches = self
                .entries
                .get(&model.id)
                .is_some_and(|entry| entry.key.matches(model, profile));
            if !matches {
                let key = CacheKey::new(model, profile);
                let complete = can_serve_without_network(model, profile);
                self.entries.insert(
                    model.id,
                    CacheEntry {
                        key,
                        mesh: Arc::new(fast_support_mesh(model, profile)),
                        complete,
                    },
                );
            }
            let needs_build = self
                .entries
                .get(&model.id)
                .is_some_and(|entry| !entry.complete)
                && !self.pending.contains(&model.id);
            if needs_build {
                let key = self.entries[&model.id].key.clone();
                let model = model.clone();
                let sender = self.sender.clone();
                let ctx = ctx.clone();
                self.pending.insert(model.id);
                std::thread::spawn(move || {
                    let model_id = model.id;
                    let mesh = exact_support_mesh(&model, profile);
                    let _ = sender.send(CompletedBuild {
                        model_id,
                        key,
                        mesh,
                    });
                    ctx.request_repaint();
                });
            }
        }

        models
            .iter()
            .filter(|model| !model.hidden)
            .filter_map(|model| {
                self.entries
                    .get(&model.id)
                    .map(|entry| (model.id, Arc::clone(&entry.mesh)))
            })
            .collect()
    }
}

const EXACT_NETWORK_TRIANGLE_LIMIT: usize = 20_000;

fn can_serve_without_network(model: &SceneModel, profile: SupportProfile) -> bool {
    model.mesh.tris.len() > EXACT_NETWORK_TRIANGLE_LIMIT
        || (profile.structure == SupportStructure::Pillars
            && !profile.crosslinks
            && model.supports.iter().all(|support| {
                support.link_to.is_none()
                    && support
                        .parameters
                        .is_none_or(|profile| profile.structure == SupportStructure::Pillars)
            }))
}

fn fast_support_mesh(model: &SceneModel, profile: SupportProfile) -> SupportMesh {
    let supports = model.world_supports();
    let indices: HashMap<_, _> = supports
        .iter()
        .enumerate()
        .map(|(index, support)| (support.id, index))
        .collect();
    let mut groups = BTreeMap::<(u8, u32, i64, i64), Vec<usize>>::new();
    for (index, support) in supports.iter().enumerate() {
        let point_profile = support.parameters.unwrap_or(profile);
        let kind = match point_profile.structure {
            SupportStructure::Pillars => 0,
            SupportStructure::Branches => 1,
            SupportStructure::Tree => 2,
        };
        let spacing = point_profile.branch_spacing_mm.max(0.001);
        groups
            .entry((
                kind,
                spacing.to_bits(),
                (support.position[0] / spacing).floor() as i64,
                (support.position[1] / spacing).floor() as i64,
            ))
            .or_default()
            .push(index);
    }

    let mut mesh = SupportMesh::default();
    let mut trunks = Vec::new();
    for indices_in_group in groups.values() {
        let first = supports[indices_in_group[0]];
        let group_profile = first.parameters.unwrap_or(profile);
        if group_profile.structure == SupportStructure::Pillars {
            for &index in indices_in_group {
                let support = supports[index];
                let point_profile = support.parameters.unwrap_or(profile);
                let lower = [
                    support.position[0],
                    support.position[1],
                    (support.position[2] - point_profile.contact_tip_length_mm).max(0.0),
                ];
                let radius = point_profile.pillar_diameter_mm * 0.5;
                trunks.push(SupportSegment {
                    start: [support.position[0], support.position[1], 0.0],
                    end: lower,
                    start_radius_mm: radius,
                    end_radius_mm: radius,
                    kind: SupportSegmentKind::Trunk,
                });
                push_pillar(&mut mesh, model.id, &support, profile);
            }
            continue;
        }

        let mut center = [0.0_f32; 2];
        let mut minimum_z = f32::INFINITY;
        let mut pillar_radius = 0.0_f32;
        let mut tip_length = 0.0_f32;
        for &index in indices_in_group {
            let support = supports[index];
            let point_profile = support.parameters.unwrap_or(profile);
            center[0] += support.position[0];
            center[1] += support.position[1];
            minimum_z = minimum_z.min(support.position[2]);
            pillar_radius = pillar_radius.max(point_profile.pillar_diameter_mm * 0.5);
            tip_length = tip_length.max(point_profile.contact_tip_length_mm);
        }
        center = center.map(|value| value / indices_in_group.len() as f32);
        let reach = indices_in_group
            .iter()
            .map(|&index| {
                let position = supports[index].position;
                (position[0] - center[0]).hypot(position[1] - center[1])
            })
            .fold(0.0_f32, f32::max);
        let branch_rise = (reach / group_profile.branch_angle_degrees.to_radians().tan()).max(1.5);
        let junction = [
            center[0],
            center[1],
            (minimum_z - tip_length - branch_rise).max(1.0),
        ];
        let base = [center[0], center[1], 0.0];
        let branch_radius = group_profile.branch_diameter_mm * 0.5;
        if group_profile.structure == SupportStructure::Tree {
            let fork = [center[0], center[1], junction[2] * 0.5];
            let trunk = SupportSegment {
                start: base,
                end: fork,
                start_radius_mm: pillar_radius,
                end_radius_mm: pillar_radius,
                kind: SupportSegmentKind::Trunk,
            };
            trunks.push(trunk);
            push_segment(&mut mesh, trunk, None);
            push_segment(
                &mut mesh,
                SupportSegment {
                    start: fork,
                    end: junction,
                    start_radius_mm: pillar_radius,
                    end_radius_mm: branch_radius,
                    kind: SupportSegmentKind::Branch,
                },
                None,
            );
        } else {
            let trunk = SupportSegment {
                start: base,
                end: junction,
                start_radius_mm: pillar_radius,
                end_radius_mm: branch_radius,
                kind: SupportSegmentKind::Trunk,
            };
            trunks.push(trunk);
            push_segment(&mut mesh, trunk, None);
        }

        for &index in indices_in_group {
            let support = supports[index];
            let point_profile = support.parameters.unwrap_or(profile);
            let lower = [
                support.position[0],
                support.position[1],
                (support.position[2] - point_profile.contact_tip_length_mm).max(0.0),
            ];
            let selection = Some(SupportSelection {
                model_id: model.id,
                support_id: support.id,
            });
            push_segment(
                &mut mesh,
                SupportSegment {
                    start: junction,
                    end: lower,
                    start_radius_mm: point_profile.branch_diameter_mm * 0.5,
                    end_radius_mm: point_profile.pillar_diameter_mm * 0.5,
                    kind: SupportSegmentKind::Branch,
                },
                selection,
            );
            push_segment(
                &mut mesh,
                SupportSegment {
                    start: lower,
                    end: [
                        support.position[0],
                        support.position[1],
                        support.position[2] + point_profile.contact_depth_mm,
                    ],
                    start_radius_mm: point_profile.contact_tip_diameter_mm * 0.5,
                    end_radius_mm: point_profile.contact_diameter_mm * 0.5,
                    kind: SupportSegmentKind::Tip,
                },
                selection,
            );
        }
    }

    if profile.crosslinks {
        for left in 0..trunks.len() {
            for right in left + 1..trunks.len() {
                let a = trunks[left];
                let b = trunks[right];
                let xy_distance = (a.start[0] - b.start[0]).hypot(a.start[1] - b.start[1]);
                if xy_distance <= f32::EPSILON || xy_distance > profile.branch_spacing_mm * 1.5 {
                    continue;
                }
                let z = a.end[2].min(b.end[2]) * 0.45;
                if z <= 0.2 {
                    continue;
                }
                let radius = a.start_radius_mm.min(b.start_radius_mm) * 0.65;
                push_segment(
                    &mut mesh,
                    SupportSegment {
                        start: point_at_z(a, z),
                        end: point_at_z(b, z),
                        start_radius_mm: radius,
                        end_radius_mm: radius,
                        kind: SupportSegmentKind::Crosslink,
                    },
                    None,
                );
            }
        }
    }

    for (index, support) in supports.iter().enumerate() {
        let Some(target) = support.link_to.and_then(|id| indices.get(&id).copied()) else {
            continue;
        };
        if target == index || (index > target && supports[target].link_to == Some(support.id)) {
            continue;
        }
        let point_profile = support.parameters.unwrap_or(profile);
        let target_profile = supports[target].parameters.unwrap_or(profile);
        push_segment(
            &mut mesh,
            SupportSegment {
                start: support.position,
                end: supports[target].position,
                start_radius_mm: point_profile.branch_diameter_mm * 0.5,
                end_radius_mm: target_profile.branch_diameter_mm * 0.5,
                kind: SupportSegmentKind::Crosslink,
            },
            None,
        );
    }
    mesh
}

fn point_at_z(segment: SupportSegment, z: f32) -> [f32; 3] {
    let height = segment.end[2] - segment.start[2];
    let fraction = if height.abs() <= f32::EPSILON {
        0.0
    } else {
        ((z - segment.start[2]) / height).clamp(0.0, 1.0)
    };
    std::array::from_fn(|axis| {
        segment.start[axis] + (segment.end[axis] - segment.start[axis]) * fraction
    })
}

fn exact_support_mesh(model: &SceneModel, profile: SupportProfile) -> SupportMesh {
    let supports = model.world_supports();
    if supports.is_empty() {
        return SupportMesh::default();
    }
    let indices: HashMap<_, _> = supports
        .iter()
        .enumerate()
        .map(|(index, support)| (support.id, index))
        .collect();
    let points: Vec<_> = supports
        .iter()
        .map(|support| SupportPoint {
            position: support.position,
            level: support.level,
            parameters: support.parameters,
            link_to: support
                .link_to
                .and_then(|target| indices.get(&target).copied()),
        })
        .collect();
    let network = lumislice_supports::build_support_network_with_profile(
        &model.world_mesh(),
        &points,
        0.0,
        profile,
    );
    let Ok(network) = network else {
        return fast_support_mesh(model, profile);
    };
    if network.segments.is_empty() {
        return fast_support_mesh(model, profile);
    }

    let mut mesh = SupportMesh::default();
    for segment in network.segments {
        let selection = (segment.kind == SupportSegmentKind::Tip)
            .then(|| {
                supports
                    .iter()
                    .find(|support| segment_ends_at_contact(segment, support, profile))
                    .map(|support| SupportSelection {
                        model_id: model.id,
                        support_id: support.id,
                    })
            })
            .flatten();
        push_segment(&mut mesh, segment, selection);
    }
    let rejected: HashSet<_> = network.rejected_contacts.into_iter().collect();
    for (index, support) in supports.iter().enumerate() {
        if rejected.contains(&index) {
            push_pillar(&mut mesh, model.id, support, profile);
        }
    }
    mesh
}

fn segment_ends_at_contact(
    segment: SupportSegment,
    support: &SceneSupport,
    global_profile: SupportProfile,
) -> bool {
    let profile = support.parameters.unwrap_or(global_profile);
    let expected = [
        support.position[0],
        support.position[1],
        support.position[2] + profile.contact_depth_mm,
    ];
    (0..3).all(|axis| (segment.end[axis] - expected[axis]).abs() <= 0.001)
}

fn push_pillar(
    mesh: &mut SupportMesh,
    model_id: ModelId,
    support: &SceneSupport,
    global_profile: SupportProfile,
) {
    let profile = support.parameters.unwrap_or(global_profile);
    let selection = Some(SupportSelection {
        model_id,
        support_id: support.id,
    });
    let lower = [
        support.position[0],
        support.position[1],
        (support.position[2] - profile.contact_tip_length_mm).max(0.0),
    ];
    let tip = [
        support.position[0],
        support.position[1],
        support.position[2] + profile.contact_depth_mm,
    ];
    let radius = profile.pillar_diameter_mm * 0.5;
    push_segment(
        mesh,
        SupportSegment {
            start: [support.position[0], support.position[1], 0.0],
            end: lower,
            start_radius_mm: radius,
            end_radius_mm: radius,
            kind: SupportSegmentKind::Trunk,
        },
        selection,
    );
    push_segment(
        mesh,
        SupportSegment {
            start: lower,
            end: tip,
            start_radius_mm: profile.contact_tip_diameter_mm * 0.5,
            end_radius_mm: profile.contact_diameter_mm * 0.5,
            kind: SupportSegmentKind::Tip,
        },
        selection,
    );
}

fn push_segment(
    mesh: &mut SupportMesh,
    segment: SupportSegment,
    selection: Option<SupportSelection>,
) {
    let delta = sub(segment.end, segment.start);
    if dot(delta, delta) <= 1.0e-8 {
        return;
    }
    let direction = normalize(delta);
    let helper = if direction[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let u = normalize(cross(direction, helper));
    let v = normalize(cross(direction, u));
    const SIDES: usize = 12;
    for index in 0..SIDES {
        let angle_a = index as f32 / SIDES as f32 * std::f32::consts::TAU;
        let angle_b = (index + 1) as f32 / SIDES as f32 * std::f32::consts::TAU;
        let point = |center: [f32; 3], radius: f32, angle: f32| {
            add(
                center,
                add(
                    scale(u, radius * angle.cos()),
                    scale(v, radius * angle.sin()),
                ),
            )
        };
        let a = point(segment.start, segment.start_radius_mm, angle_a);
        let b = point(segment.start, segment.start_radius_mm, angle_b);
        let c = point(segment.end, segment.end_radius_mm, angle_b);
        let d = point(segment.end, segment.end_radius_mm, angle_a);
        push_triangle(mesh, [a, b, c], selection);
        push_triangle(mesh, [a, c, d], selection);
        push_triangle(mesh, [segment.start, b, a], selection);
        push_triangle(mesh, [segment.end, d, c], selection);
    }
}

fn push_triangle(
    mesh: &mut SupportMesh,
    positions: [[f32; 3]; 3],
    selection: Option<SupportSelection>,
) {
    let normal = normalize(cross(
        sub(positions[1], positions[0]),
        sub(positions[2], positions[0]),
    ));
    mesh.triangles.push(SupportTriangle {
        positions,
        normal,
        selection,
    });
}

fn add(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| left[axis] + right[axis])
}

fn sub(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| left[axis] - right[axis])
}

fn scale(value: [f32; 3], factor: f32) -> [f32; 3] {
    value.map(|component| component * factor)
}

fn dot(left: [f32; 3], right: [f32; 3]) -> f32 {
    (0..3).map(|axis| left[axis] * right[axis]).sum()
}

fn cross(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ]
}

fn normalize(value: [f32; 3]) -> [f32; 3] {
    let length = dot(value, value).sqrt();
    if length <= f32::EPSILON {
        [0.0, 0.0, 1.0]
    } else {
        scale(value, 1.0 / length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::SupportOrigin;
    use lumislice_slice::Mesh;
    use lumislice_supports::SupportLevel;

    fn model(position: [f32; 3]) -> SceneModel {
        let mesh = Arc::new(Mesh {
            tris: vec![[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]],
        });
        SceneModel {
            id: 7,
            name: "Support test".into(),
            source: None,
            label_base_mesh: Arc::clone(&mesh),
            preparation_base_mesh: Arc::clone(&mesh),
            hollowing_recipe: None,
            mesh,
            labels: Vec::new(),
            transform: Transform::default(),
            supports: vec![SceneSupport {
                id: 11,
                position,
                level: SupportLevel::Medium,
                origin: SupportOrigin::Auto,
                parameters: None,
                link_to: None,
            }],
            support_regions: Vec::new(),
            hidden: false,
            stack_spacer: false,
        }
    }

    fn assert_plate_to_contact(mesh: &SupportMesh, contact: [f32; 3]) {
        assert!(!mesh.triangles.is_empty());
        let lowest = mesh
            .triangles
            .iter()
            .flat_map(|triangle| triangle.positions)
            .map(|position| position[2])
            .fold(f32::INFINITY, f32::min);
        let highest = mesh
            .triangles
            .iter()
            .flat_map(|triangle| triangle.positions)
            .map(|position| position[2])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(lowest.abs() <= 0.001, "lowest vertex: {lowest}");
        assert!(highest >= contact[2], "highest vertex: {highest}");
    }

    #[test]
    fn rendered_support_geometry_covers_each_structure_from_contact_to_plate() {
        for structure in [
            SupportStructure::Pillars,
            SupportStructure::Branches,
            SupportStructure::Tree,
        ] {
            let contact = [20.0, 20.0, 20.0];
            let model = model(contact);
            let profile = SupportProfile {
                structure,
                crosslinks: false,
                ..SupportProfile::default()
            };
            assert_plate_to_contact(&fast_support_mesh(&model, profile), contact);
        }
    }

    #[test]
    fn collision_rejected_contacts_get_a_complete_fallback_shaft() {
        let contact = [0.25, 0.25, 10.0];
        let model = model(contact);
        let profile = SupportProfile {
            structure: SupportStructure::Branches,
            ..SupportProfile::default()
        };
        assert_plate_to_contact(&exact_support_mesh(&model, profile), contact);
    }

    #[test]
    fn dense_models_use_complete_preview_without_exact_routing() {
        let mut model = model([20.0, 20.0, 20.0]);
        model.mesh = Arc::new(Mesh {
            tris: vec![
                [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
                EXACT_NETWORK_TRIANGLE_LIMIT + 1
            ],
        });
        let profile = SupportProfile {
            structure: SupportStructure::Branches,
            ..SupportProfile::default()
        };
        assert!(can_serve_without_network(&model, profile));
        assert_plate_to_contact(&fast_support_mesh(&model, profile), [20.0, 20.0, 20.0]);
    }

    #[test]
    fn cache_reuses_meshes_until_supports_change() {
        let mut model = model([20.0, 20.0, 20.0]);
        let profile = SupportProfile {
            structure: SupportStructure::Pillars,
            crosslinks: false,
            ..SupportProfile::default()
        };
        let ctx = egui::Context::default();
        let mut cache = SupportMeshCache::default();
        let first =
            cache.meshes_for(std::slice::from_ref(&model), profile, &ctx)[&model.id].clone();
        let second =
            cache.meshes_for(std::slice::from_ref(&model), profile, &ctx)[&model.id].clone();
        assert!(Arc::ptr_eq(&first, &second));

        model.supports[0].position[2] += 2.0;
        let changed =
            cache.meshes_for(std::slice::from_ref(&model), profile, &ctx)[&model.id].clone();
        assert!(!Arc::ptr_eq(&first, &changed));
    }
}
