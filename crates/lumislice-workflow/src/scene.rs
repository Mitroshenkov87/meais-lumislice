use crate::labels::{self, LabelOptions, ModelLabel};
use lumislice_slice::{Mesh, Vec3};
use lumislice_supports::{ContactPoint, SupportLevel, SupportProfile};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

pub type ModelId = u64;
pub type SupportId = u64;
pub type LabelId = u64;

const LAYOUT_MARGIN_MM: f32 = 2.0;
const LAYOUT_GAP_MM: f32 = 2.0;
const BOUNDS_EPSILON_MM: f32 = 0.0001;

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ArrangeOptions {
    pub spacing_mm: f32,
    /// Zero preserves every model's Z rotation; otherwise 360 must be divisible by this step.
    pub rotation_step_degrees: u32,
}

impl Default for ArrangeOptions {
    fn default() -> Self {
        Self {
            spacing_mm: LAYOUT_GAP_MM,
            rotation_step_degrees: 90,
        }
    }
}

impl ArrangeOptions {
    pub fn validate(self) -> Result<(), String> {
        if !self.spacing_mm.is_finite() || self.spacing_mm < 0.0 {
            return Err("Arrange spacing must be finite and nonnegative".into());
        }
        if self.rotation_step_degrees != 0
            && (!(15..=180).contains(&self.rotation_step_degrees)
                || 360 % self.rotation_step_degrees != 0)
        {
            return Err(
                "Arrange rotation step must be zero or a divisor of 360 from 15 to 180".into(),
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Alignment {
    Left,
    Right,
    Front,
    Back,
    Center,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DistributionAxis {
    X,
    Y,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArrayOptions {
    pub count_x: u32,
    pub count_y: u32,
    pub gap_x_mm: f32,
    pub gap_y_mm: f32,
}

impl Default for ArrayOptions {
    fn default() -> Self {
        Self {
            count_x: 2,
            count_y: 1,
            gap_x_mm: 2.0,
            gap_y_mm: 2.0,
        }
    }
}

impl ArrayOptions {
    pub fn validate(self) -> Result<(), String> {
        if self.count_x == 0
            || self.count_y == 0
            || self.count_x > 32
            || self.count_y > 32
            || self.count_x * self.count_y > 1024
        {
            return Err("Array counts must be from 1 to 32 with at most 1024 cells".into());
        }
        if !self.gap_x_mm.is_finite()
            || !self.gap_y_mm.is_finite()
            || self.gap_x_mm < 0.0
            || self.gap_y_mm < 0.0
        {
            return Err("Array gaps must be finite and nonnegative".into());
        }
        Ok(())
    }
}

type PlacementCandidate = (f32, f32, f32, Transform, Vec<[f32; 2]>);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub position: Vec3,
    pub rotation_deg: Vec3,
    pub scale_percent: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            rotation_deg: [0.0; 3],
            scale_percent: [100.0; 3],
        }
    }
}

impl Transform {
    pub fn validate(self) -> Result<(), String> {
        if !self
            .position
            .iter()
            .chain(self.rotation_deg.iter())
            .chain(self.scale_percent.iter())
            .all(|value| value.is_finite())
        {
            return Err("Transform values must be finite".into());
        }
        if self.scale_percent.iter().any(|value| *value == 0.0) {
            return Err("Scale must be nonzero; a negative axis mirrors the model".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupportOrigin {
    Auto,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneSupport {
    pub id: SupportId,
    pub position: Vec3,
    pub level: SupportLevel,
    pub origin: SupportOrigin,
    pub parameters: Option<SupportProfile>,
    pub link_to: Option<SupportId>,
}

#[derive(Clone, Debug)]
pub struct SceneModel {
    pub id: ModelId,
    pub name: String,
    pub source: Option<PathBuf>,
    pub mesh: Arc<Mesh>,
    pub label_base_mesh: Arc<Mesh>,
    pub preparation_base_mesh: Arc<Mesh>,
    pub hollowing_recipe: Option<crate::project::HollowingRecipe>,
    pub labels: Vec<ModelLabel>,
    pub transform: Transform,
    pub supports: Vec<SceneSupport>,
    pub support_regions: Vec<crate::support_regions::SupportRegion>,
    pub hidden: bool,
    pub stack_spacer: bool,
}

impl SceneModel {
    pub fn world_mesh(&self) -> Mesh {
        transform_mesh(&self.mesh, self.transform)
    }

    pub fn world_bounds(&self) -> (Vec3, Vec3) {
        bounds_for_transform(&self.mesh, self.transform)
    }

    pub fn world_supports(&self) -> Vec<SceneSupport> {
        // The pivot needs a pass over the whole mesh; compute it once, not per support.
        let pivot = self.pivot();
        self.supports
            .iter()
            .map(|support| SceneSupport {
                position: transform_point(support.position, pivot, self.transform),
                ..*support
            })
            .collect()
    }

    pub fn world_point(&self, point: Vec3) -> Vec3 {
        transform_point(point, self.pivot(), self.transform)
    }

    fn pivot(&self) -> Vec3 {
        let (lo, hi) = self.mesh.bounds();
        [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]]
    }

    pub fn local_point(&self, point: Vec3) -> Vec3 {
        let (lo, hi) = self.mesh.bounds();
        let pivot = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]];
        inverse_transform_point(point, pivot, self.transform)
    }
}

#[derive(Clone, Debug)]
struct ModelGeometry {
    mesh: Arc<Mesh>,
    label_base_mesh: Arc<Mesh>,
    preparation_base_mesh: Arc<Mesh>,
    hollowing_recipe: Option<crate::project::HollowingRecipe>,
    labels: Vec<ModelLabel>,
    support_regions: Vec<crate::support_regions::SupportRegion>,
    source: Option<PathBuf>,
}

#[derive(Clone, Debug)]
enum Action {
    Add {
        model: SceneModel,
        index: usize,
    },
    SetModels {
        before: Vec<SceneModel>,
        after: Vec<SceneModel>,
    },
    SetGeometry {
        id: ModelId,
        before: ModelGeometry,
        after: ModelGeometry,
    },
    SetTransform {
        id: ModelId,
        before: Transform,
        after: Transform,
    },
    SetTransforms {
        before: Vec<(ModelId, Transform)>,
        after: Vec<(ModelId, Transform)>,
    },
    GroupTransform {
        active_id: ModelId,
        before: Vec<(ModelId, Transform)>,
        after: Vec<(ModelId, Transform)>,
    },
    SetSupports {
        id: ModelId,
        before: Vec<SceneSupport>,
        after: Vec<SceneSupport>,
        moved_support: Option<SupportId>,
    },
    SetSupportRegions {
        id: ModelId,
        before: Vec<crate::support_regions::SupportRegion>,
        after: Vec<crate::support_regions::SupportRegion>,
    },
    ReplaceModels {
        before: Vec<SceneModel>,
        after: Vec<SceneModel>,
        selected: ModelId,
    },
    SetSupportProfile {
        before: SupportProfile,
        after: SupportProfile,
    },
}

#[derive(Clone, Debug, Default)]
struct SelectionSnapshot {
    active: Option<ModelId>,
    ids: BTreeSet<ModelId>,
}

#[derive(Clone, Debug)]
struct HistoryEntry {
    action: Action,
    selection_before: SelectionSnapshot,
    selection_after: SelectionSnapshot,
}

#[derive(Clone, Debug)]
pub struct WorldGeometryEdit {
    pub primary: ModelId,
    pub parts: Vec<(String, Mesh)>,
    pub consumed: Vec<ModelId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GeometryEditReport {
    pub models_removed: usize,
    pub models_added: usize,
    pub supports_preserved: usize,
    pub supports_removed: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Scene {
    models: Vec<SceneModel>,
    selected: Option<ModelId>,
    selected_ids: BTreeSet<ModelId>,
    selection_anchor: Option<ModelId>,
    next_id: ModelId,
    next_support_id: SupportId,
    next_label_id: LabelId,
    next_region_id: crate::support_regions::SupportRegionId,
    support_profile: SupportProfile,
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
}

impl Scene {
    pub fn with_support_profile(support_profile: SupportProfile) -> Self {
        Self {
            support_profile,
            ..Self::default()
        }
    }

    pub fn support_profile(&self) -> SupportProfile {
        self.support_profile
    }

    pub fn set_support_profile(&mut self, profile: SupportProfile) -> bool {
        if self.support_profile == profile || profile.validate().is_err() {
            return false;
        }
        let before = std::mem::replace(&mut self.support_profile, profile);
        if let Some(entry) = self.undo.last_mut() {
            if let Action::SetSupportProfile { after, .. } = &mut entry.action {
                *after = profile;
                self.redo.clear();
                return true;
            }
        }
        let selection = self.selection_snapshot();
        self.undo.push(HistoryEntry {
            action: Action::SetSupportProfile {
                before,
                after: profile,
            },
            selection_before: selection.clone(),
            selection_after: selection,
        });
        self.redo.clear();
        true
    }

    pub(crate) fn replace_support_profile(&mut self, profile: SupportProfile) {
        self.support_profile = profile;
    }

    pub fn models(&self) -> &[SceneModel] {
        &self.models
    }

    pub fn selected(&self) -> Option<ModelId> {
        self.selected
    }

    pub fn selected_ids(&self) -> &BTreeSet<ModelId> {
        &self.selected_ids
    }

    pub fn selected_count(&self) -> usize {
        self.selected_ids.len()
    }

    pub fn is_selected(&self, id: ModelId) -> bool {
        self.selected_ids.contains(&id)
    }

    pub fn selected_model(&self) -> Option<&SceneModel> {
        self.model(self.selected?).filter(|model| !model.hidden)
    }

    pub fn selected_models(&self) -> impl Iterator<Item = &SceneModel> {
        self.models
            .iter()
            .filter(|model| !model.hidden && self.selected_ids.contains(&model.id))
    }

    pub fn select_all(&mut self) -> bool {
        self.selected_ids = self
            .models
            .iter()
            .filter(|model| !model.hidden)
            .map(|model| model.id)
            .collect();
        self.selected = self.selected_ids.last().copied();
        self.selection_anchor = self.selected;
        !self.selected_ids.is_empty()
    }

    pub fn hide_selected(&mut self) -> bool {
        let selected = self.selected_ids.clone();
        let mut changed = false;
        for model in &mut self.models {
            if selected.contains(&model.id) && !model.hidden {
                model.hidden = true;
                changed = true;
            }
        }
        if changed {
            self.selected_ids.clear();
            self.selected = self
                .models
                .iter()
                .rev()
                .find(|model| !model.hidden)
                .map(|model| model.id);
            self.selected_ids = self.selected.into_iter().collect();
            self.selection_anchor = self.selected;
        }
        changed
    }

    pub fn unhide_all(&mut self) -> bool {
        let mut changed = false;
        for model in &mut self.models {
            changed |= std::mem::take(&mut model.hidden);
        }
        changed
    }

    pub fn has_hidden(&self) -> bool {
        self.models.iter().any(|model| model.hidden)
    }

    pub fn out_of_bounds_model_ids(&self, build_volume_mm: [f32; 3]) -> Vec<ModelId> {
        self.models
            .iter()
            .filter(|model| {
                let (lo, hi) = model.world_bounds();
                (0..3).any(|axis| {
                    !lo[axis].is_finite()
                        || !hi[axis].is_finite()
                        || lo[axis] < -BOUNDS_EPSILON_MM
                        || hi[axis] > build_volume_mm[axis] + BOUNDS_EPSILON_MM
                })
            })
            .map(|model| model.id)
            .collect()
    }

    pub fn model(&self, id: ModelId) -> Option<&SceneModel> {
        self.models.iter().find(|model| model.id == id)
    }

    pub fn select(&mut self, id: ModelId) -> bool {
        if self.model(id).is_none() {
            return false;
        }
        self.selected = Some(id);
        self.selected_ids.clear();
        self.selected_ids.insert(id);
        self.selection_anchor = Some(id);
        true
    }

    pub fn toggle_selected(&mut self, id: ModelId) -> bool {
        if self.model(id).is_none() {
            return false;
        }
        if !self.selected_ids.insert(id) {
            self.selected_ids.remove(&id);
        }
        self.selected = if self.selected_ids.contains(&id) {
            Some(id)
        } else {
            self.models
                .iter()
                .rev()
                .find(|model| self.selected_ids.contains(&model.id))
                .map(|model| model.id)
        };
        self.selection_anchor = Some(id);
        true
    }

    pub fn select_range(&mut self, id: ModelId, additive: bool) -> bool {
        let Some(end) = self.models.iter().position(|model| model.id == id) else {
            return false;
        };
        let start = self
            .selection_anchor
            .and_then(|anchor| self.models.iter().position(|model| model.id == anchor))
            .unwrap_or(end);
        if !additive {
            self.selected_ids.clear();
        }
        for model in &self.models[start.min(end)..=start.max(end)] {
            self.selected_ids.insert(model.id);
        }
        self.selected = Some(id);
        true
    }

    pub fn select_with_modifiers(&mut self, id: ModelId, ctrl: bool, shift: bool) -> bool {
        if shift {
            self.select_range(id, ctrl)
        } else if ctrl {
            self.toggle_selected(id)
        } else {
            self.select(id)
        }
    }

    pub fn activate_selected(&mut self, id: ModelId) -> bool {
        if !self.selected_ids.contains(&id) {
            return false;
        }
        self.selected = Some(id);
        self.selection_anchor = Some(id);
        true
    }

    fn selection_snapshot(&self) -> SelectionSnapshot {
        SelectionSnapshot {
            active: self.selected,
            ids: self.selected_ids.clone(),
        }
    }

    fn restore_selection(&mut self, selection: SelectionSnapshot) {
        self.selected_ids = selection
            .ids
            .into_iter()
            .filter(|id| self.model(*id).is_some())
            .collect();
        self.selected = selection
            .active
            .filter(|id| self.selected_ids.contains(id))
            .or_else(|| self.selected_ids.last().copied());
        self.selection_anchor = self.selected;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn add_model(
        &mut self,
        name: String,
        source: Option<PathBuf>,
        mesh: Arc<Mesh>,
        plate: [f32; 2],
    ) -> ModelId {
        let id = self.allocate_id();
        let model = SceneModel {
            id,
            name,
            source,
            label_base_mesh: Arc::clone(&mesh),
            preparation_base_mesh: Arc::clone(&mesh),
            hollowing_recipe: None,
            mesh,
            labels: Vec::new(),
            transform: Transform {
                position: [plate[0] * 0.5, plate[1] * 0.5, 0.0],
                ..Transform::default()
            },
            supports: Vec::new(),
            support_regions: Vec::new(),
            hidden: false,
            stack_spacer: false,
        };
        let index = self.models.len();
        self.execute(Action::Add { model, index });
        id
    }

    pub fn duplicate_selected(&mut self) -> Option<ModelId> {
        self.duplicate_selection().last().copied()
    }

    pub fn duplicate_selection(&mut self) -> Vec<ModelId> {
        let selected = self.selected_ids.clone();
        if selected.is_empty() {
            return Vec::new();
        }
        let mut duplicates = Vec::new();
        let mut duplicate_ids = BTreeSet::new();
        let sources: Vec<_> = self
            .models
            .iter()
            .filter(|model| selected.contains(&model.id))
            .cloned()
            .collect();
        for source in sources {
            let id = self.allocate_id();
            let mut model = source;
            model.id = id;
            model.name = format!("{} #{}", model.name, id);
            model.transform.position[0] += 10.0;
            model.transform.position[1] += 10.0;
            let mut support_ids = std::collections::HashMap::new();
            for support in &mut model.supports {
                let old_id = support.id;
                support.id = self.allocate_support_id();
                support_ids.insert(old_id, support.id);
            }
            for support in &mut model.supports {
                support.link_to = support.link_to.and_then(|id| support_ids.get(&id).copied());
            }
            for label in &mut model.labels {
                label.id = self.allocate_label_id();
            }
            for region in &mut model.support_regions {
                self.next_region_id += 1;
                region.id = self.next_region_id;
            }
            duplicate_ids.insert(id);
            duplicates.push(model);
        }
        if duplicates.is_empty() {
            return Vec::new();
        }
        let ids: Vec<_> = duplicates.iter().map(|model| model.id).collect();
        let mut after = self.models.clone();
        after.extend(duplicates);
        let selection = SelectionSnapshot {
            active: ids.last().copied(),
            ids: duplicate_ids,
        };
        self.execute_models(after, selection);
        ids
    }

    pub fn align_models(
        &mut self,
        alignment: Alignment,
        model_ids: Option<&[ModelId]>,
    ) -> Result<usize, String> {
        let sources = self.editing_models(model_ids, 1, "Align")?;
        let mut selection_lo = [f32::INFINITY; 3];
        let mut selection_hi = [f32::NEG_INFINITY; 3];
        for (_, lo, hi) in &sources {
            for axis in 0..3 {
                selection_lo[axis] = selection_lo[axis].min(lo[axis]);
                selection_hi[axis] = selection_hi[axis].max(hi[axis]);
            }
        }
        let before: Vec<_> = sources
            .iter()
            .map(|(id, _, _)| (*id, self.model(*id).unwrap().transform))
            .collect();
        let mut after = before.clone();
        for ((id, lo, hi), (_, transform)) in sources.iter().zip(after.iter_mut()) {
            let delta = match alignment {
                Alignment::Left => [selection_lo[0] - lo[0], 0.0, 0.0],
                Alignment::Right => [selection_hi[0] - hi[0], 0.0, 0.0],
                Alignment::Front => [0.0, selection_lo[1] - lo[1], 0.0],
                Alignment::Back => [0.0, selection_hi[1] - hi[1], 0.0],
                Alignment::Center => [
                    (selection_lo[0] + selection_hi[0] - lo[0] - hi[0]) * 0.5,
                    (selection_lo[1] + selection_hi[1] - lo[1] - hi[1]) * 0.5,
                    0.0,
                ],
                Alignment::Bottom => [0.0, 0.0, selection_lo[2] - lo[2]],
            };
            for axis in 0..3 {
                transform.position[axis] += delta[axis];
            }
            debug_assert!(self.model(*id).is_some());
        }
        let changed = before
            .iter()
            .zip(&after)
            .filter(|(before, after)| before != after)
            .count();
        if changed > 0 {
            self.execute(Action::SetTransforms { before, after });
        }
        Ok(changed)
    }

    pub fn distribute_models(
        &mut self,
        distribution_axis: DistributionAxis,
        model_ids: Option<&[ModelId]>,
    ) -> Result<usize, String> {
        let axis = match distribution_axis {
            DistributionAxis::X => 0,
            DistributionAxis::Y => 1,
        };
        let mut sources = self.editing_models(model_ids, 3, "Distribute")?;
        sources.sort_by(|left, right| {
            ((left.1[axis] + left.2[axis]) * 0.5)
                .total_cmp(&((right.1[axis] + right.2[axis]) * 0.5))
                .then_with(|| left.0.cmp(&right.0))
        });
        let start = sources.first().unwrap().1[axis];
        let end = sources.last().unwrap().2[axis];
        let total_size: f32 = sources.iter().map(|(_, lo, hi)| hi[axis] - lo[axis]).sum();
        let gap = (end - start - total_size) / (sources.len() - 1) as f32;
        let mut cursor = start;
        let before: Vec<_> = sources
            .iter()
            .map(|(id, _, _)| (*id, self.model(*id).unwrap().transform))
            .collect();
        let mut after = before.clone();
        for ((_, lo, hi), (_, transform)) in sources.iter().zip(after.iter_mut()) {
            transform.position[axis] += cursor - lo[axis];
            cursor += hi[axis] - lo[axis] + gap;
        }
        let changed = before
            .iter()
            .zip(&after)
            .filter(|(before, after)| before != after)
            .count();
        if changed > 0 {
            self.execute(Action::SetTransforms { before, after });
        }
        Ok(changed)
    }

    fn editing_models(
        &self,
        model_ids: Option<&[ModelId]>,
        minimum: usize,
        operation: &str,
    ) -> Result<Vec<(ModelId, Vec3, Vec3)>, String> {
        let ids: BTreeSet<_> = model_ids
            .map(|ids| ids.iter().copied().collect())
            .unwrap_or_else(|| self.selected_ids.clone());
        let mut sources = Vec::with_capacity(ids.len());
        for id in ids {
            let model = self
                .model(id)
                .ok_or_else(|| format!("Model {id} no longer exists"))?;
            if !model.hidden {
                let (lo, hi) = model.world_bounds();
                sources.push((id, lo, hi));
            }
        }
        if sources.len() < minimum {
            return Err(format!(
                "{operation} requires at least {minimum} visible selected model(s)"
            ));
        }
        Ok(sources)
    }

    pub fn array_models(
        &mut self,
        options: ArrayOptions,
        model_ids: Option<&[ModelId]>,
    ) -> Result<Vec<ModelId>, String> {
        options.validate()?;
        if options.count_x == 1 && options.count_y == 1 {
            return Ok(Vec::new());
        }
        let sources: Vec<_> = self
            .editing_models(model_ids, 1, "Array copy")?
            .into_iter()
            .map(|(id, _, _)| self.model(id).unwrap().clone())
            .collect();
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        for model in &sources {
            let (model_lo, model_hi) = model.world_bounds();
            for axis in 0..2 {
                lo[axis] = lo[axis].min(model_lo[axis]);
                hi[axis] = hi[axis].max(model_hi[axis]);
            }
        }
        let steps = [
            hi[0] - lo[0] + options.gap_x_mm,
            hi[1] - lo[1] + options.gap_y_mm,
        ];
        let mut copies = Vec::new();
        let mut copy_ids = BTreeSet::new();
        for y in 0..options.count_y {
            for x in 0..options.count_x {
                if x == 0 && y == 0 {
                    continue;
                }
                for source in &sources {
                    let id = self.allocate_id();
                    let mut model = source.clone();
                    model.id = id;
                    model.name = format!("{} X{} Y{}", source.name, x + 1, y + 1);
                    model.transform.position[0] += x as f32 * steps[0];
                    model.transform.position[1] += y as f32 * steps[1];
                    let mut support_ids = std::collections::HashMap::new();
                    for support in &mut model.supports {
                        let old_id = support.id;
                        support.id = self.allocate_support_id();
                        support_ids.insert(old_id, support.id);
                    }
                    for support in &mut model.supports {
                        support.link_to =
                            support.link_to.and_then(|id| support_ids.get(&id).copied());
                    }
                    for label in &mut model.labels {
                        label.id = self.allocate_label_id();
                    }
                    for region in &mut model.support_regions {
                        self.next_region_id += 1;
                        region.id = self.next_region_id;
                    }
                    copy_ids.insert(id);
                    copies.push(model);
                }
            }
        }
        let ids = copies.iter().map(|model| model.id).collect();
        let mut after = self.models.clone();
        after.extend(copies);
        self.execute_models(
            after,
            SelectionSnapshot {
                active: copy_ids.last().copied(),
                ids: copy_ids,
            },
        );
        Ok(ids)
    }

    pub fn remove_selected(&mut self) -> bool {
        self.remove_selection()
    }

    pub fn remove_selection(&mut self) -> bool {
        if self.selected_ids.is_empty() {
            return false;
        }
        let active_index = self
            .selected
            .and_then(|id| self.models.iter().position(|model| model.id == id));
        let after: Vec<_> = self
            .models
            .iter()
            .filter(|model| !self.selected_ids.contains(&model.id))
            .cloned()
            .collect();
        if after.len() == self.models.len() {
            return false;
        }
        let next = active_index.and_then(|index| {
            after
                .get(index)
                .or_else(|| after.last())
                .map(|model| model.id)
        });
        let selection = SelectionSnapshot {
            active: next,
            ids: next.into_iter().collect(),
        };
        self.execute_models(after, selection);
        true
    }

    pub fn add_label(&mut self, id: ModelId, options: LabelOptions) -> Result<LabelId, String> {
        let Some(model) = self.model(id) else {
            return Err("The selected model no longer exists".into());
        };
        let label = ModelLabel::new(self.next_label_id + 1, options, &model.label_base_mesh)?;
        let mut after = Self::geometry(model);
        after.mesh = Arc::new(labels::apply_label(&model.mesh, &label)?);
        after.labels.push(label);
        self.next_label_id += 1;
        self.execute_geometry(id, after);
        Ok(self.next_label_id)
    }

    pub fn remove_label(&mut self, id: ModelId, label_id: LabelId) -> Result<bool, String> {
        let Some(model) = self.model(id) else {
            return Ok(false);
        };
        if !model.labels.iter().any(|label| label.id == label_id) {
            return Ok(false);
        }
        let mut after = Self::geometry(model);
        after.labels.retain(|label| label.id != label_id);
        after.mesh = Arc::new(labels::rebuild_labels(
            &after.label_base_mesh,
            &after.labels,
        )?);
        self.execute_geometry(id, after);
        Ok(true)
    }

    pub fn replace_mesh(&mut self, id: ModelId, mesh: Arc<Mesh>) -> bool {
        let Some(model) = self.model(id) else {
            return false;
        };
        let mut after = Self::geometry(model);
        after.label_base_mesh = Arc::clone(&mesh);
        after.preparation_base_mesh = Arc::clone(&mesh);
        after.hollowing_recipe = None;
        after.support_regions.clear();
        after.source = None;
        if after.labels.is_empty() {
            after.mesh = mesh;
            self.execute_geometry(id, after);
            return true;
        }
        let Ok(rebased_labels) = after
            .labels
            .iter()
            .map(|label| ModelLabel::new(label.id, label.options.clone(), &after.label_base_mesh))
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        after.labels = rebased_labels;
        let Ok(rebuilt) = labels::rebuild_labels(&after.label_base_mesh, &after.labels) else {
            return false;
        };
        after.mesh = Arc::new(rebuilt);
        self.execute_geometry(id, after);
        true
    }

    pub fn apply_hollowing(
        &mut self,
        id: ModelId,
        mesh: Arc<Mesh>,
        recipe: crate::project::HollowingRecipe,
    ) -> bool {
        self.set_hollowing_geometry(id, mesh, Some(recipe))
    }

    pub fn clear_hollowing(&mut self, id: ModelId) -> bool {
        let Some(model) = self.model(id) else {
            return false;
        };
        if model.hollowing_recipe.is_none() {
            return false;
        }
        let mesh = model.preparation_base_mesh.clone();
        self.set_hollowing_geometry(id, mesh, None)
    }

    pub fn update_hollowing_recipe(
        &mut self,
        id: ModelId,
        recipe: crate::project::HollowingRecipe,
    ) -> Result<bool, String> {
        crate::project::validate_recipe(&recipe)?;
        let Some(model) = self.model(id) else {
            return Ok(false);
        };
        let mesh = crate::engine::evaluate_hollowing_recipe(&model.preparation_base_mesh, &recipe)?;
        Ok(self.apply_hollowing(id, Arc::new(mesh), recipe))
    }

    pub fn add_recipe_drain(
        &mut self,
        id: ModelId,
        drain: crate::project::DrainRecipe,
    ) -> Result<usize, String> {
        let mut recipe = self
            .model(id)
            .and_then(|model| model.hollowing_recipe.clone())
            .ok_or("The model has no hollowing recipe")?;
        let index = recipe.drains.len();
        recipe.drains.push(drain);
        self.update_hollowing_recipe(id, recipe)?;
        Ok(index)
    }

    pub fn update_recipe_drain(
        &mut self,
        id: ModelId,
        drain_index: usize,
        drain: crate::project::DrainRecipe,
    ) -> Result<bool, String> {
        let mut recipe = self
            .model(id)
            .and_then(|model| model.hollowing_recipe.clone())
            .ok_or("The model has no hollowing recipe")?;
        let Some(existing) = recipe.drains.get_mut(drain_index) else {
            return Ok(false);
        };
        *existing = drain;
        self.update_hollowing_recipe(id, recipe)
    }

    pub fn delete_recipe_drain(&mut self, id: ModelId, drain_index: usize) -> Result<bool, String> {
        let mut recipe = self
            .model(id)
            .and_then(|model| model.hollowing_recipe.clone())
            .ok_or("The model has no hollowing recipe")?;
        if drain_index >= recipe.drains.len() {
            return Ok(false);
        }
        recipe.drains.remove(drain_index);
        self.update_hollowing_recipe(id, recipe)
    }

    fn set_hollowing_geometry(
        &mut self,
        id: ModelId,
        mesh: Arc<Mesh>,
        recipe: Option<crate::project::HollowingRecipe>,
    ) -> bool {
        let Some(model) = self.model(id) else {
            return false;
        };
        let mut after = Self::geometry(model);
        after.label_base_mesh = Arc::clone(&mesh);
        after.hollowing_recipe = recipe;
        if after.labels.is_empty() {
            after.mesh = mesh;
            self.execute_geometry(id, after);
            return true;
        }
        let Ok(rebased_labels) = after
            .labels
            .iter()
            .map(|label| ModelLabel::new(label.id, label.options.clone(), &after.label_base_mesh))
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        after.labels = rebased_labels;
        let Ok(rebuilt) = labels::rebuild_labels(&after.label_base_mesh, &after.labels) else {
            return false;
        };
        after.mesh = Arc::new(rebuilt);
        self.execute_geometry(id, after);
        true
    }

    pub fn replace_models_undoable(
        &mut self,
        models: Vec<SceneModel>,
        selected: Option<ModelId>,
    ) -> Result<(), String> {
        let selected = selected
            .filter(|id| models.iter().any(|model| model.id == *id))
            .or_else(|| models.first().map(|model| model.id))
            .ok_or_else(|| "A scene edit must leave at least one model".to_owned())?;
        let before = self.models.clone();
        self.execute(Action::ReplaceModels {
            before,
            after: models,
            selected,
        });
        Ok(())
    }

    pub fn replace_world_geometry(
        &mut self,
        primary: ModelId,
        parts: Vec<(String, Mesh)>,
        consumed: &[ModelId],
    ) -> Result<GeometryEditReport, String> {
        if parts.is_empty() {
            return Err("A geometry operation produced no parts".into());
        }
        let primary_index = self
            .models
            .iter()
            .position(|model| model.id == primary)
            .ok_or_else(|| "The selected model no longer exists".to_owned())?;
        let mut consumed = consumed.to_vec();
        if !consumed.contains(&primary) {
            consumed.push(primary);
        }
        consumed.sort_unstable();
        consumed.dedup();
        let mut consumed_models = Vec::new();
        for id in &consumed {
            consumed_models.push(
                self.model(*id)
                    .cloned()
                    .ok_or_else(|| "A geometry operand no longer exists".to_owned())?,
            );
        }
        for (_, mesh) in &parts {
            if mesh.tris.is_empty()
                || mesh
                    .tris
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|coordinate| !coordinate.is_finite())
            {
                return Err("A geometry operation produced invalid mesh data".into());
            }
        }
        let primary_supports = self.models[primary_index].world_supports();
        let total_supports: usize = consumed_models
            .iter()
            .map(|model| model.supports.len())
            .sum();
        let mut remaining_supports = primary_supports;
        let mut replacements = Vec::new();
        for (index, (name, mesh)) in parts.into_iter().enumerate() {
            let (lo, hi) = mesh.bounds();
            let mut supports = Vec::new();
            remaining_supports.retain(|support| {
                let inside = (0..3).all(|axis| {
                    support.position[axis] >= lo[axis] - 0.001
                        && support.position[axis] <= hi[axis] + 0.001
                });
                if inside {
                    supports.push(SceneSupport {
                        position: support.position,
                        ..*support
                    });
                }
                !inside
            });
            let id = if index == 0 {
                primary
            } else {
                self.allocate_id()
            };
            replacements.push(SceneModel {
                id,
                name,
                source: None,
                label_base_mesh: Arc::new(mesh.clone()),
                preparation_base_mesh: Arc::new(mesh.clone()),
                hollowing_recipe: None,
                mesh: Arc::new(mesh),
                labels: Vec::new(),
                transform: Transform {
                    position: [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]],
                    ..Transform::default()
                },
                supports,
                support_regions: Vec::new(),
                hidden: false,
                stack_spacer: false,
            });
        }
        let supports_preserved: usize = replacements.iter().map(|model| model.supports.len()).sum();
        let report = GeometryEditReport {
            models_removed: consumed.len(),
            models_added: replacements.len(),
            supports_preserved,
            supports_removed: total_supports.saturating_sub(supports_preserved),
        };
        let mut models: Vec<_> = self
            .models
            .iter()
            .filter(|model| !consumed.contains(&model.id))
            .cloned()
            .collect();
        let insertion = self.models[..primary_index]
            .iter()
            .filter(|model| !consumed.contains(&model.id))
            .count();
        models.splice(insertion..insertion, replacements);
        self.replace_models_undoable(models, Some(primary))?;
        Ok(report)
    }

    pub fn replace_world_geometry_batch(
        &mut self,
        edits: Vec<WorldGeometryEdit>,
    ) -> Result<GeometryEditReport, String> {
        if edits.is_empty() {
            return Err("A geometry operation produced no edits".into());
        }
        let selected = edits[0].primary;
        let mut working = self.clone();
        let mut combined = GeometryEditReport::default();
        for edit in edits {
            let report =
                working.replace_world_geometry(edit.primary, edit.parts, &edit.consumed)?;
            combined.models_removed += report.models_removed;
            combined.models_added += report.models_added;
            combined.supports_preserved += report.supports_preserved;
            combined.supports_removed += report.supports_removed;
        }
        self.next_id = working.next_id;
        self.next_support_id = working.next_support_id;
        self.next_label_id = working.next_label_id;
        self.next_region_id = working.next_region_id;
        self.replace_models_undoable(working.models, Some(selected))?;
        Ok(combined)
    }

    fn geometry(model: &SceneModel) -> ModelGeometry {
        ModelGeometry {
            mesh: Arc::clone(&model.mesh),
            label_base_mesh: Arc::clone(&model.label_base_mesh),
            preparation_base_mesh: Arc::clone(&model.preparation_base_mesh),
            hollowing_recipe: model.hollowing_recipe.clone(),
            labels: model.labels.clone(),
            support_regions: model.support_regions.clone(),
            source: model.source.clone(),
        }
    }

    fn execute_geometry(&mut self, id: ModelId, after: ModelGeometry) {
        let Some(model) = self.model(id) else {
            return;
        };
        let before = Self::geometry(model);
        let selection = self.selection_snapshot();
        self.apply_geometry(id, &after);
        self.undo.push(HistoryEntry {
            action: Action::SetGeometry { id, before, after },
            selection_before: selection.clone(),
            selection_after: selection,
        });
        self.redo.clear();
    }

    fn apply_geometry(&mut self, id: ModelId, geometry: &ModelGeometry) {
        if let Some(model) = self.models.iter_mut().find(|model| model.id == id) {
            model.mesh = Arc::clone(&geometry.mesh);
            model.label_base_mesh = Arc::clone(&geometry.label_base_mesh);
            model.preparation_base_mesh = Arc::clone(&geometry.preparation_base_mesh);
            model.hollowing_recipe = geometry.hollowing_recipe.clone();
            model.labels = geometry.labels.clone();
            model.support_regions = geometry.support_regions.clone();
            model.source = geometry.source.clone();
        }
    }

    fn execute_models(&mut self, after: Vec<SceneModel>, selection: SelectionSnapshot) {
        let before = std::mem::replace(&mut self.models, after.clone());
        let selection_before = self.selection_snapshot();
        self.restore_selection(selection.clone());
        self.undo.push(HistoryEntry {
            action: Action::SetModels { before, after },
            selection_before,
            selection_after: selection,
        });
        self.redo.clear();
    }

    pub fn add_support(
        &mut self,
        id: ModelId,
        position: Vec3,
        level: SupportLevel,
    ) -> Option<SupportId> {
        self.add_support_batch(id, &[position], level, &[])
            .first()
            .copied()
    }

    pub fn add_support_batch(
        &mut self,
        id: ModelId,
        positions: &[Vec3],
        level: SupportLevel,
        links: &[(usize, usize)],
    ) -> Vec<SupportId> {
        self.add_support_batch_with_external(id, positions, level, links, &[])
    }

    pub fn add_support_batch_with_external(
        &mut self,
        id: ModelId,
        positions: &[Vec3],
        level: SupportLevel,
        links: &[(usize, usize)],
        external_links: &[(usize, SupportId)],
    ) -> Vec<SupportId> {
        if positions.is_empty()
            || positions.iter().flatten().any(|value| !value.is_finite())
            || links
                .iter()
                .any(|&(from, to)| from >= positions.len() || to >= positions.len() || from == to)
            || external_links.iter().any(|(from, target)| {
                *from >= positions.len()
                    || self.model(id).is_none_or(|model| {
                        !model.supports.iter().any(|support| support.id == *target)
                    })
            })
            || self.model(id).is_none()
        {
            return Vec::new();
        }
        let mut supports = self
            .model(id)
            .map_or_else(Vec::new, |model| model.supports.clone());
        let first_index = supports.len();
        let ids: Vec<_> = positions
            .iter()
            .map(|_| self.allocate_support_id())
            .collect();
        supports.extend(
            positions
                .iter()
                .zip(&ids)
                .map(|(position, support_id)| SceneSupport {
                    id: *support_id,
                    position: *position,
                    level,
                    origin: SupportOrigin::Manual,
                    parameters: None,
                    link_to: None,
                }),
        );
        for &(from, to) in links {
            supports[first_index + from].link_to = Some(ids[to]);
        }
        for &(from, target) in external_links {
            supports[first_index + from].link_to = Some(target);
        }
        self.set_supports(id, supports, None);
        ids
    }

    pub fn set_support_parameters(
        &mut self,
        id: ModelId,
        support_id: SupportId,
        parameters: Option<SupportProfile>,
    ) -> bool {
        if parameters
            .as_ref()
            .is_some_and(|profile| profile.validate().is_err())
        {
            return false;
        }
        let Some(model) = self.model(id) else {
            return false;
        };
        let mut supports = model.supports.clone();
        let Some(support) = supports.iter_mut().find(|support| support.id == support_id) else {
            return false;
        };
        if support.parameters == parameters {
            return true;
        }
        support.parameters = parameters;
        self.set_supports(id, supports, Some(support_id));
        true
    }

    pub fn link_supports(
        &mut self,
        id: ModelId,
        support_id: SupportId,
        target_id: SupportId,
    ) -> bool {
        self.link_support_pairs(id, &[(support_id, target_id)])
    }

    pub fn link_support_pairs(&mut self, id: ModelId, links: &[(SupportId, SupportId)]) -> bool {
        if links.is_empty() || links.iter().any(|(from, to)| from == to) {
            return false;
        }
        let Some(model) = self.model(id) else {
            return false;
        };
        if links.iter().any(|(from, to)| {
            !model.supports.iter().any(|support| support.id == *from)
                || !model.supports.iter().any(|support| support.id == *to)
        }) {
            return false;
        }
        let mut supports = model.supports.clone();
        let mut changed = false;
        for &(from, to) in links {
            let support = supports
                .iter_mut()
                .find(|support| support.id == from)
                .expect("support checked above");
            if support.link_to != Some(to) {
                support.link_to = Some(to);
                changed = true;
            }
        }
        if changed {
            self.set_supports(id, supports, None);
        }
        true
    }

    pub fn remove_support(&mut self, id: ModelId, support_id: SupportId) -> bool {
        let Some(model) = self.model(id) else {
            return false;
        };
        let mut supports = model.supports.clone();
        let previous_len = supports.len();
        supports.retain(|support| support.id != support_id);
        for support in &mut supports {
            if support.link_to == Some(support_id) {
                support.link_to = None;
            }
        }
        if supports.len() == previous_len {
            return false;
        }
        self.set_supports(id, supports, None);
        true
    }

    pub fn move_support(&mut self, id: ModelId, support_id: SupportId, position: Vec3) -> bool {
        if !position.iter().all(|value| value.is_finite()) {
            return false;
        }
        let Some(model) = self.model(id) else {
            return false;
        };
        let mut supports = model.supports.clone();
        let Some(support) = supports.iter_mut().find(|support| support.id == support_id) else {
            return false;
        };
        if support.position == position {
            return true;
        }
        support.position = position;
        self.set_supports(id, supports, Some(support_id));
        true
    }

    /// Like [`Scene::regenerate_auto_supports`], for contacts found on the
    /// model's world mesh (as placed and rotated on the plate). Overhangs
    /// depend on the orientation, so automatic supports are generated in
    /// world space and stored in model space.
    pub fn regenerate_auto_supports_from_world(
        &mut self,
        id: ModelId,
        contacts: Vec<ContactPoint>,
        level: SupportLevel,
    ) -> bool {
        let Some(model) = self.model(id) else {
            return false;
        };
        let (lo, hi) = model.mesh.bounds();
        let pivot = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]];
        let transform = model.transform;
        let contacts = contacts
            .into_iter()
            .map(|contact| ContactPoint {
                position: inverse_transform_point(contact.position, pivot, transform),
                ..contact
            })
            .collect();
        self.regenerate_auto_supports(id, contacts, level)
    }

    pub fn regenerate_auto_supports(
        &mut self,
        id: ModelId,
        contacts: Vec<ContactPoint>,
        level: SupportLevel,
    ) -> bool {
        let Some(model) = self.model(id) else {
            return false;
        };
        let mut supports: Vec<_> = model
            .supports
            .iter()
            .copied()
            .filter(|support| support.origin == SupportOrigin::Manual)
            .collect();
        for contact in contacts {
            supports.push(SceneSupport {
                id: self.allocate_support_id(),
                position: contact.position,
                level,
                origin: SupportOrigin::Auto,
                parameters: None,
                link_to: None,
            });
        }
        self.set_supports(id, supports, None);
        true
    }

    pub fn clear_supports(&mut self, id: ModelId) -> bool {
        let Some(model) = self.model(id) else {
            return false;
        };
        if model.supports.is_empty() {
            return true;
        }
        self.set_supports(id, Vec::new(), None);
        true
    }

    fn set_supports(
        &mut self,
        id: ModelId,
        after: Vec<SceneSupport>,
        moved_support: Option<SupportId>,
    ) {
        let Some(model) = self.models.iter_mut().find(|model| model.id == id) else {
            return;
        };
        let before = std::mem::replace(&mut model.supports, after.clone());
        if before == after {
            return;
        }
        if let Some(support_id) = moved_support {
            if let Some(entry) = self.undo.last_mut() {
                if let Action::SetSupports {
                    id: previous_id,
                    after: previous_after,
                    moved_support: previous_support,
                    ..
                } = &mut entry.action
                {
                    if *previous_id == id && *previous_support == Some(support_id) {
                        *previous_after = after;
                        self.redo.clear();
                        return;
                    }
                }
            }
        }
        let selection = self.selection_snapshot();
        self.undo.push(HistoryEntry {
            action: Action::SetSupports {
                id,
                before,
                after,
                moved_support,
            },
            selection_before: selection.clone(),
            selection_after: selection,
        });
        self.redo.clear();
    }

    pub fn paint_support_region(
        &mut self,
        model_id: ModelId,
        mut region: crate::support_regions::SupportRegion,
        triangles: &[u32],
        erase: bool,
    ) -> Result<crate::support_regions::SupportRegionId, String> {
        let Some(model) = self.model(model_id) else {
            return Err("Unknown model_id".into());
        };
        let triangle_count = model.mesh.tris.len();
        let mut regions = model.support_regions.clone();
        if region.id == 0 {
            if erase {
                return Err("Select a support region before erasing".into());
            }
            self.next_region_id += 1;
            region.id = self.next_region_id;
            let mut triangles = triangles.to_vec();
            triangles.sort_unstable();
            triangles.dedup();
            region.triangles = triangles;
            region.validate(triangle_count)?;
            regions.push(region.clone());
        } else {
            let existing = regions
                .iter_mut()
                .find(|existing| existing.id == region.id)
                .ok_or("Unknown support region ID")?;
            let mut updated = region.clone();
            if erase {
                updated.triangles.retain(|index| !triangles.contains(index));
            } else {
                updated.triangles.extend_from_slice(triangles);
            }
            updated.triangles.sort_unstable();
            updated.triangles.dedup();
            updated.validate(triangle_count)?;
            *existing = updated;
            if !erase {
                for other in regions
                    .iter_mut()
                    .filter(|other| other.id != region.id && other.kind != region.kind)
                {
                    other.triangles.retain(|index| !triangles.contains(index));
                }
            }
        }
        self.set_support_regions(model_id, regions)?;
        Ok(region.id)
    }

    pub fn update_support_region(
        &mut self,
        model_id: ModelId,
        region: crate::support_regions::SupportRegion,
    ) -> Result<bool, String> {
        let Some(model) = self.model(model_id) else {
            return Ok(false);
        };
        let mut regions = model.support_regions.clone();
        let Some(existing) = regions.iter_mut().find(|existing| existing.id == region.id) else {
            return Ok(false);
        };
        region.validate(model.mesh.tris.len())?;
        *existing = region;
        self.set_support_regions(model_id, regions)
    }

    pub fn delete_support_region(
        &mut self,
        model_id: ModelId,
        region_id: crate::support_regions::SupportRegionId,
    ) -> Result<bool, String> {
        let Some(model) = self.model(model_id) else {
            return Ok(false);
        };
        let mut regions = model.support_regions.clone();
        let before = regions.len();
        regions.retain(|region| region.id != region_id);
        if regions.len() == before {
            return Ok(false);
        }
        self.set_support_regions(model_id, regions)
    }

    pub fn set_support_regions(
        &mut self,
        model_id: ModelId,
        after: Vec<crate::support_regions::SupportRegion>,
    ) -> Result<bool, String> {
        let Some(model) = self.models.iter().find(|model| model.id == model_id) else {
            return Ok(false);
        };
        let mut ids = BTreeSet::new();
        for region in &after {
            region.validate(model.mesh.tris.len())?;
            if !ids.insert(region.id) {
                return Err("Support region IDs must be unique within a model".into());
            }
        }
        let before = model.support_regions.clone();
        if before == after {
            return Ok(false);
        }
        let selection = self.selection_snapshot();
        self.models
            .iter_mut()
            .find(|model| model.id == model_id)
            .unwrap()
            .support_regions = after.clone();
        self.undo.push(HistoryEntry {
            action: Action::SetSupportRegions {
                id: model_id,
                before,
                after,
            },
            selection_before: selection.clone(),
            selection_after: selection,
        });
        self.redo.clear();
        Ok(true)
    }

    pub fn regenerate_auto_supports_with_regions_from_world(
        &mut self,
        id: ModelId,
        contacts: Vec<crate::support_regions::RegionalContact>,
        level: SupportLevel,
    ) -> bool {
        let Some(model) = self.model(id) else {
            return false;
        };
        let pivot = {
            let (lo, hi) = model.mesh.bounds();
            [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]]
        };
        let transform = model.transform;
        let mut supports: Vec<_> = model
            .supports
            .iter()
            .copied()
            .filter(|support| support.origin == SupportOrigin::Manual)
            .collect();
        for regional in contacts {
            supports.push(SceneSupport {
                id: self.allocate_support_id(),
                position: inverse_transform_point(regional.contact.position, pivot, transform),
                level,
                origin: SupportOrigin::Auto,
                parameters: regional.parameters,
                link_to: None,
            });
        }
        self.set_supports(id, supports, None);
        true
    }

    pub fn set_transform(&mut self, id: ModelId, transform: Transform) -> Result<(), String> {
        self.set_transform_impl(id, transform, false)
    }

    pub fn set_transform_coalesced(
        &mut self,
        id: ModelId,
        transform: Transform,
    ) -> Result<(), String> {
        self.set_transform_impl(id, transform, true)
    }

    fn set_transform_impl(
        &mut self,
        id: ModelId,
        transform: Transform,
        coalesce: bool,
    ) -> Result<(), String> {
        transform.validate()?;
        let Some(model) = self.models.iter_mut().find(|model| model.id == id) else {
            return Err("The selected model no longer exists".into());
        };
        if model.transform == transform {
            return Ok(());
        }
        let before = model.transform;
        model.transform = transform;
        self.redo.clear();
        if coalesce {
            let current_selection = self.selection_snapshot();
            if let Some(entry) = self.undo.last_mut() {
                if let Action::SetTransform {
                    id: previous_id,
                    after,
                    ..
                } = &mut entry.action
                {
                    if *previous_id == id {
                        *after = transform;
                        entry.selection_after = current_selection;
                        return Ok(());
                    }
                }
            }
        }
        let selection = self.selection_snapshot();
        self.undo.push(HistoryEntry {
            action: Action::SetTransform {
                id,
                before,
                after: transform,
            },
            selection_before: selection.clone(),
            selection_after: selection,
        });
        Ok(())
    }

    pub fn set_active_transform(
        &mut self,
        id: ModelId,
        transform: Transform,
    ) -> Result<(), String> {
        self.set_active_transform_impl(id, transform, false)
    }

    pub fn set_active_transform_coalesced(
        &mut self,
        id: ModelId,
        transform: Transform,
    ) -> Result<(), String> {
        self.set_active_transform_impl(id, transform, true)
    }

    fn set_active_transform_impl(
        &mut self,
        id: ModelId,
        transform: Transform,
        coalesce: bool,
    ) -> Result<(), String> {
        transform.validate()?;
        if self.selected_count() == 1 && self.selected == Some(id) {
            return self.set_transform_impl(id, transform, coalesce);
        }
        if self.selected != Some(id) || !self.selected_ids.contains(&id) {
            return Err("The active model is not part of the current selection".into());
        }
        let Some(active) = self.model(id) else {
            return Err("The selected model no longer exists".into());
        };
        let original = active.transform;
        let translation: Vec3 =
            std::array::from_fn(|axis| transform.position[axis] - original.position[axis]);
        let rotation: Vec3 =
            std::array::from_fn(|axis| transform.rotation_deg[axis] - original.rotation_deg[axis]);
        let scale: Vec3 = std::array::from_fn(|axis| {
            transform.scale_percent[axis] / original.scale_percent[axis]
        });
        let pivot = self.selection_pivot();
        let before: Vec<_> = self
            .selected_models()
            .map(|model| (model.id, model.transform))
            .collect();
        let mut after = Vec::with_capacity(before.len());
        for (model_id, old) in &before {
            let mut new = *old;
            let mut relative = std::array::from_fn(|axis| old.position[axis] - pivot[axis]);
            for axis in 0..3 {
                relative[axis] *= scale[axis];
                new.scale_percent[axis] *= scale[axis];
                new.rotation_deg[axis] += rotation[axis];
            }
            relative = rotate_x(relative, rotation[0].to_radians());
            relative = rotate_y(relative, rotation[1].to_radians());
            relative = rotate_z(relative, rotation[2].to_radians());
            for axis in 0..3 {
                new.position[axis] = pivot[axis] + relative[axis] + translation[axis];
            }
            new.validate()?;
            after.push((*model_id, new));
        }
        if before == after {
            return Ok(());
        }
        if coalesce {
            let can_coalesce = self.undo.last().is_some_and(|entry| {
                entry.selection_after.ids == self.selected_ids
                    && matches!(
                        &entry.action,
                        Action::GroupTransform { active_id, .. } if *active_id == id
                    )
            });
            if can_coalesce {
                self.apply_transforms(&after);
                let current_selection = self.selection_snapshot();
                if let Some(entry) = self.undo.last_mut() {
                    if let Action::GroupTransform {
                        after: previous_after,
                        ..
                    } = &mut entry.action
                    {
                        *previous_after = after;
                    }
                    entry.selection_after = current_selection;
                }
                self.redo.clear();
                return Ok(());
            }
        }
        let selection = self.selection_snapshot();
        self.apply_transforms(&after);
        self.undo.push(HistoryEntry {
            action: Action::GroupTransform {
                active_id: id,
                before,
                after,
            },
            selection_before: selection.clone(),
            selection_after: selection,
        });
        self.redo.clear();
        Ok(())
    }

    fn selection_pivot(&self) -> Vec3 {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for model in self.selected_models() {
            let (model_lo, model_hi) = model.world_bounds();
            for axis in 0..3 {
                lo[axis] = lo[axis].min(model_lo[axis]);
                hi[axis] = hi[axis].max(model_hi[axis]);
            }
        }
        [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]]
    }

    pub fn drop_selected_on_plate(&mut self) -> Result<bool, String> {
        let Some(model) = self.selected_model() else {
            return Ok(false);
        };
        let id = model.id;
        let (lo, _) = model.world_bounds();
        let mut transform = model.transform;
        transform.position[2] -= lo[2];
        self.set_transform(id, transform)?;
        Ok(true)
    }

    pub fn place_face_on_plate(
        &mut self,
        id: ModelId,
        triangle_index: usize,
    ) -> Result<bool, String> {
        let Some(model) = self.model(id) else {
            return Err("The selected model no longer exists".into());
        };
        let mut transform = model.transform;
        let (lo, hi) = model.mesh.bounds();
        let pivot = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]];
        let local_triangle = *model
            .mesh
            .tris
            .get(triangle_index)
            .ok_or("The selected face no longer exists")?;
        let world_triangle = local_triangle.map(|point| transform_point(point, pivot, transform));
        let edge_a = vector_sub(world_triangle[1], world_triangle[0]);
        let edge_b = vector_sub(world_triangle[2], world_triangle[0]);
        let normal = vector_cross(edge_a, edge_b);
        let length = vector_dot(normal, normal).sqrt();
        if !length.is_finite() || length <= f32::EPSILON {
            return Err("The selected face is degenerate".into());
        }
        let normal = vector_scale(normal, 1.0 / length);
        let alignment = alignment_rotation(normal, [0.0, 0.0, -1.0]);
        let rotation = matrix_multiply(alignment, rotation_matrix(transform.rotation_deg));
        transform.rotation_deg = euler_from_matrix(rotation);
        let old_center = centroid(world_triangle);
        let new_triangle = local_triangle.map(|point| transform_point(point, pivot, transform));
        let new_center = centroid(new_triangle);
        transform.position[0] += old_center[0] - new_center[0];
        transform.position[1] += old_center[1] - new_center[1];
        transform.position[2] -= new_center[2];
        let changed = transform != model.transform;
        if changed {
            self.set_transform(id, transform)?;
        }
        Ok(changed)
    }

    pub fn rotate_selected_90(&mut self, axis: usize) -> Result<bool, String> {
        if axis >= 3 {
            return Err("Invalid rotation axis".into());
        }
        let Some(model) = self.selected_model() else {
            return Ok(false);
        };
        let id = model.id;
        let mut transform = model.transform;
        transform.rotation_deg[axis] += 90.0;
        self.set_active_transform(id, transform)?;
        Ok(true)
    }

    pub fn mirror_selected(&mut self, axis: usize) -> Result<bool, String> {
        if axis >= 3 {
            return Err("Invalid mirror axis".into());
        }
        let Some(model) = self.selected_model() else {
            return Ok(false);
        };
        let id = model.id;
        let mut transform = model.transform;
        transform.scale_percent[axis] = -transform.scale_percent[axis];
        self.set_active_transform(id, transform)?;
        Ok(true)
    }

    /// Turns the selected model to the best print orientation (see
    /// [`crate::orient`]), keeps it centred where it was and drops it on the
    /// plate. Returns the chosen orientation, or `None` without a selection.
    pub fn auto_orient_selected(
        &mut self,
        build_volume_mm: Option<[f32; 3]>,
    ) -> Result<Option<crate::orient::Orientation>, String> {
        self.auto_orient_selected_with_settings(
            build_volume_mm,
            crate::orient::OrientationSettings::default(),
        )
    }

    pub fn auto_orient_selected_with_settings(
        &mut self,
        build_volume_mm: Option<[f32; 3]>,
        settings: crate::orient::OrientationSettings,
    ) -> Result<Option<crate::orient::Orientation>, String> {
        self.auto_orient_selected_with_progress(build_volume_mm, settings, |_, _| {})
    }

    pub fn auto_orient_selected_with_progress<F>(
        &mut self,
        build_volume_mm: Option<[f32; 3]>,
        settings: crate::orient::OrientationSettings,
        progress: F,
    ) -> Result<Option<crate::orient::Orientation>, String>
    where
        F: Fn(usize, usize) + Sync,
    {
        settings.validate()?;
        let Some(model) = self.selected_model() else {
            return Ok(None);
        };
        let id = model.id;
        let mut transform = model.transform;
        let (old_lo, old_hi) = model.world_bounds();
        let scaled = transform_mesh(
            &model.mesh,
            Transform {
                scale_percent: transform.scale_percent,
                ..Transform::default()
            },
        );
        let options = crate::orient::OrientOptions {
            max_height_mm: build_volume_mm.map(|volume| volume[2]),
            plate_mm: build_volume_mm.map(|volume| [volume[0], volume[1]]),
            yaw_deg: transform.rotation_deg[2],
            settings,
            ..crate::orient::OrientOptions::default()
        };
        let Some(orientation) =
            crate::orient::best_orientation_with_progress(&scaled, &options, progress)
        else {
            return Ok(None);
        };
        transform.rotation_deg[0] = orientation.rotation_deg[0];
        transform.rotation_deg[1] = orientation.rotation_deg[1];
        let (lo, hi) = bounds_for_transform(&model.mesh, transform);
        transform.position[0] += (old_lo[0] + old_hi[0]) * 0.5 - (lo[0] + hi[0]) * 0.5;
        transform.position[1] += (old_lo[1] + old_hi[1]) * 0.5 - (lo[1] + hi[1]) * 0.5;
        transform.position[2] -= lo[2];
        if transform != model.transform {
            self.set_transform(id, transform)?;
        }
        Ok(Some(orientation))
    }

    pub fn fit_selected_to_plate(&mut self, build_volume_mm: [f32; 3]) -> Result<bool, String> {
        let Some(model) = self.selected_model() else {
            return Ok(false);
        };
        let id = model.id;
        let transform = fit_to_plate(&model.mesh, model.transform, build_volume_mm)?;
        self.set_transform(id, transform)?;
        Ok(true)
    }

    pub fn reposition_for_plate(
        &mut self,
        old_plate: [f32; 2],
        new_plate: [f32; 2],
    ) -> Result<(), String> {
        if !old_plate
            .iter()
            .chain(new_plate.iter())
            .all(|dimension| dimension.is_finite() && *dimension > 0.0)
        {
            return Err("Build plate dimensions must be finite and greater than zero".into());
        }
        // Centre the whole arrangement (the union of the model bounds) on the new plate and
        // keep the model size and the relative placement. Only shrink the arrangement when it
        // no longer fits on the new plate.
        let _ = old_plate;
        if self.models.is_empty() {
            return Ok(());
        }
        let mut bounds_lo = [f32::INFINITY; 3];
        let mut bounds_hi = [f32::NEG_INFINITY; 3];
        for model in &self.models {
            let (lo, hi) = model.world_bounds();
            for axis in 0..3 {
                bounds_lo[axis] = bounds_lo[axis].min(lo[axis]);
                bounds_hi[axis] = bounds_hi[axis].max(hi[axis]);
            }
        }
        let mut scale = 1.0_f32;
        for axis in 0..2 {
            let extent = bounds_hi[axis] - bounds_lo[axis];
            if extent > new_plate[axis] {
                scale = scale.min(new_plate[axis] / extent);
            }
        }
        let group_center = [
            (bounds_lo[0] + bounds_hi[0]) * 0.5,
            (bounds_lo[1] + bounds_hi[1]) * 0.5,
        ];
        let mut placements = Vec::with_capacity(self.models.len());
        for model in &self.models {
            let mut transform = model.transform;
            for axis in 0..3 {
                transform.scale_percent[axis] *= scale;
            }
            for axis in 0..2 {
                transform.position[axis] =
                    new_plate[axis] * 0.5 + (transform.position[axis] - group_center[axis]) * scale;
            }
            transform.validate()?;
            let (lo, _) = bounds_for_transform(&model.mesh, transform);
            transform.position[2] -= lo[2];
            placements.push((model.id, transform));
        }
        let before: Vec<_> = self
            .models
            .iter()
            .map(|model| (model.id, model.transform))
            .collect();
        if before != placements {
            self.execute(Action::SetTransforms {
                before,
                after: placements,
            });
        }
        Ok(())
    }

    pub fn replace_models(
        &mut self,
        models: Vec<SceneModel>,
        selected: Option<ModelId>,
        selected_ids: Vec<ModelId>,
    ) -> Result<(), String> {
        let mut model_ids = std::collections::HashSet::new();
        let mut support_ids = std::collections::HashSet::new();
        let mut label_ids = std::collections::HashSet::new();
        let mut region_ids = std::collections::HashSet::new();
        let mut next_id = 0;
        let mut next_support_id = 0;
        let mut next_label_id = 0;
        let mut next_region_id = 0;
        for model in &models {
            if model.id == 0 || !model_ids.insert(model.id) {
                return Err("Project model IDs must be unique and greater than zero".into());
            }
            model.transform.validate()?;
            for mesh in [
                &model.mesh,
                &model.label_base_mesh,
                &model.preparation_base_mesh,
            ] {
                if mesh.tris.is_empty()
                    || mesh
                        .tris
                        .iter()
                        .flatten()
                        .flatten()
                        .any(|coordinate| !coordinate.is_finite())
                {
                    return Err(format!("{} has invalid mesh data", model.name));
                }
            }
            for label in &model.labels {
                label.validate()?;
                if !label_ids.insert(label.id) {
                    return Err("Project label IDs must be unique".into());
                }
                next_label_id = next_label_id.max(label.id);
            }
            for support in &model.supports {
                if support.id == 0
                    || !support_ids.insert(support.id)
                    || !support.position.iter().all(|value| value.is_finite())
                    || support
                        .parameters
                        .as_ref()
                        .is_some_and(|profile| profile.validate().is_err())
                    || support.link_to.is_some_and(|target| {
                        target == support.id
                            || !model
                                .supports
                                .iter()
                                .any(|candidate| candidate.id == target)
                    })
                {
                    return Err(
                        "Project support IDs, positions, links, or parameters are invalid".into(),
                    );
                }
                next_support_id = next_support_id.max(support.id);
            }
            for region in &model.support_regions {
                region.validate(model.mesh.tris.len())?;
                if !region_ids.insert(region.id) {
                    return Err("Project support region IDs must be unique".into());
                }
                next_region_id = next_region_id.max(region.id);
            }
            next_id = next_id.max(model.id);
        }
        if selected.is_some_and(|id| !model_ids.contains(&id))
            || selected_ids.iter().any(|id| !model_ids.contains(id))
        {
            return Err("A selected project model does not exist".into());
        }
        let mut selection: BTreeSet<_> = selected_ids.into_iter().collect();
        if let Some(selected) = selected {
            selection.insert(selected);
        }
        if selection.is_empty() {
            if let Some(selected) = selected.or_else(|| models.first().map(|model| model.id)) {
                selection.insert(selected);
            }
        }
        self.selected = selected
            .or_else(|| selection.last().copied())
            .filter(|id| selection.contains(id));
        self.selected_ids = selection;
        self.selection_anchor = self.selected;
        self.models = models;
        self.next_id = next_id;
        self.next_support_id = next_support_id;
        self.next_label_id = next_label_id;
        self.next_region_id = next_region_id;
        self.undo.clear();
        self.redo.clear();
        Ok(())
    }

    pub fn auto_arrange(&mut self, plate: [f32; 2]) -> Result<(), String> {
        self.auto_arrange_with_options(plate, ArrangeOptions::default())
    }

    pub fn auto_arrange_with_options(
        &mut self,
        plate: [f32; 2],
        options: ArrangeOptions,
    ) -> Result<(), String> {
        options.validate()?;
        if !plate
            .iter()
            .all(|dimension| dimension.is_finite() && *dimension > LAYOUT_MARGIN_MM * 2.0)
        {
            return Err("The build plate is too small for automatic layout".into());
        }
        let angles: Vec<f32> = 360_u32
            .checked_div(options.rotation_step_degrees)
            .map_or_else(
                || vec![0.0],
                |count| {
                    (0..count)
                        .map(|index| (index * options.rotation_step_degrees) as f32)
                        .collect()
                },
            );
        let mut order: Vec<usize> = (0..self.models.len())
            .filter(|index| !self.models[*index].stack_spacer)
            .collect();
        order.sort_by(|left, right| {
            let area = |index: usize| {
                let (lo, hi) = self.models[index].world_bounds();
                (hi[0] - lo[0]) * (hi[1] - lo[1])
            };
            area(*right)
                .total_cmp(&area(*left))
                .then_with(|| self.models[*left].id.cmp(&self.models[*right].id))
        });
        let mut placed: Vec<Vec<[f32; 2]>> = Vec::with_capacity(self.models.len());
        let mut placements = Vec::with_capacity(self.models.len());
        for index in order {
            let model = &self.models[index];
            let mut best: Option<PlacementCandidate> = None;
            for angle in &angles {
                let mut transform = model.transform;
                transform.rotation_deg[2] += *angle;
                let Some(hull) = model_footprint(model, transform, self.support_profile) else {
                    return Err(format!("{} has invalid bounds", model.name));
                };
                let (lo, hi) = hull_bounds(&hull);
                let width = hi[0] - lo[0];
                let height = hi[1] - lo[1];
                if width + LAYOUT_MARGIN_MM * 2.0 > plate[0] + BOUNDS_EPSILON_MM
                    || height + LAYOUT_MARGIN_MM * 2.0 > plate[1] + BOUNDS_EPSILON_MM
                {
                    continue;
                }
                let mut xs = vec![LAYOUT_MARGIN_MM];
                let mut ys = vec![LAYOUT_MARGIN_MM];
                for other in &placed {
                    let (other_lo, other_hi) = hull_bounds(other);
                    xs.extend([
                        other_lo[0],
                        other_hi[0] + options.spacing_mm,
                        other_lo[0] - width - options.spacing_mm,
                    ]);
                    ys.extend([
                        other_lo[1],
                        other_hi[1] + options.spacing_mm,
                        other_lo[1] - height - options.spacing_mm,
                    ]);
                }
                sort_dedup(&mut xs);
                sort_dedup(&mut ys);
                for y in &ys {
                    for x in &xs {
                        if *x < LAYOUT_MARGIN_MM - BOUNDS_EPSILON_MM
                            || *y < LAYOUT_MARGIN_MM - BOUNDS_EPSILON_MM
                            || *x + width > plate[0] - LAYOUT_MARGIN_MM + BOUNDS_EPSILON_MM
                            || *y + height > plate[1] - LAYOUT_MARGIN_MM + BOUNDS_EPSILON_MM
                        {
                            continue;
                        }
                        let offset = [*x - lo[0], *y - lo[1]];
                        let candidate: Vec<_> = hull
                            .iter()
                            .map(|point| [point[0] + offset[0], point[1] + offset[1]])
                            .collect();
                        if placed
                            .iter()
                            .any(|other| hulls_collide(&candidate, other, options.spacing_mm))
                        {
                            continue;
                        }
                        let mut candidate_transform = transform;
                        let (world_lo, _) = bounds_for_transform(&model.mesh, transform);
                        candidate_transform.position[0] += offset[0];
                        candidate_transform.position[1] += offset[1];
                        candidate_transform.position[2] -= world_lo[2];
                        let score = (*y + height, *x, *y);
                        if best.as_ref().is_none_or(|best| {
                            score
                                .0
                                .total_cmp(&best.0)
                                .then_with(|| score.1.total_cmp(&best.1))
                                .then_with(|| score.2.total_cmp(&best.2))
                                .is_lt()
                        }) {
                            best = Some((score.0, *x, score.2, candidate_transform, candidate));
                        }
                    }
                }
            }
            let Some((_, _, _, transform, hull)) = best else {
                return Err(format!(
                    "{} does not fit in the remaining build area",
                    model.name
                ));
            };
            placements.push((model.id, transform));
            placed.push(hull);
        }
        let before: Vec<_> = self
            .models
            .iter()
            .map(|model| (model.id, model.transform))
            .collect();
        let placements: Vec<_> = before
            .iter()
            .map(|(id, transform)| {
                if self.model(*id).is_some_and(|model| model.stack_spacer) {
                    return (*id, *transform);
                }
                placements
                    .iter()
                    .find(|(candidate, _)| candidate == id)
                    .cloned()
                    .unwrap()
            })
            .collect();
        if before == placements {
            return Ok(());
        }
        self.execute(Action::SetTransforms {
            before,
            after: placements,
        });
        Ok(())
    }

    pub fn auto_pack_3d(
        &mut self,
        plate: [f32; 2],
        build_height_mm: f32,
        options: crate::packing::StackOptions,
    ) -> Result<crate::packing::StackReport, String> {
        options.validate()?;
        if !build_height_mm.is_finite() || build_height_mm <= 0.0 {
            return Err("Build height must be finite and positive".into());
        }
        let source: Vec<_> = self
            .models
            .iter()
            .filter(|model| !model.stack_spacer)
            .cloned()
            .collect();
        if source.is_empty() {
            return Err("There are no models to pack".into());
        }
        let packed_scene = |models: Vec<SceneModel>| -> Result<Scene, String> {
            let selected = models.first().map(|model| model.id);
            let selected_ids = selected.into_iter().collect();
            let mut scene = Scene::with_support_profile(self.support_profile);
            scene.replace_models(models, selected, selected_ids)?;
            scene.auto_arrange_with_options(plate, options.arrange)?;
            Ok(scene)
        };
        if let Ok(flat) = packed_scene(source.clone()) {
            let report = crate::packing::StackReport {
                floor_count: 1,
                spacer_count: 0,
                models: flat
                    .models
                    .iter()
                    .map(|model| crate::packing::StackedModel {
                        model_id: model.id,
                        floor: 0,
                        bottom_z_mm: model.world_bounds().0[2],
                    })
                    .collect(),
            };
            let selection = self.selection_snapshot();
            self.execute_models(flat.models.clone(), selection);
            return Ok(report);
        }

        let mut order = source.clone();
        order.sort_by(|left, right| {
            let area = |model: &SceneModel| {
                let (lo, hi) = model.world_bounds();
                (hi[0] - lo[0]) * (hi[1] - lo[1])
            };
            area(right)
                .total_cmp(&area(left))
                .then_with(|| left.id.cmp(&right.id))
        });
        let mut floors: Vec<Scene> = Vec::new();
        for model in order {
            let mut inserted = false;
            for floor in &mut floors {
                let mut models = floor.models.clone();
                models.push(model.clone());
                if let Ok(candidate) = packed_scene(models) {
                    *floor = candidate;
                    inserted = true;
                    break;
                }
            }
            if !inserted {
                if floors.len() >= options.max_floors as usize {
                    return Err(format!(
                        "{} needs more than the allowed {} floors",
                        model.name, options.max_floors
                    ));
                }
                floors.push(
                    packed_scene(vec![model.clone()])
                        .map_err(|_| format!("{} does not fit on the build plate", model.name))?,
                );
            }
        }

        let selection = self.selection_snapshot();
        let mut after = Vec::with_capacity(source.len());
        let mut report = crate::packing::StackReport {
            floor_count: floors.len() as u32,
            ..crate::packing::StackReport::default()
        };
        let mut floor_bottom = 0.0;
        for (floor_index, floor) in floors.iter().enumerate() {
            let floor_height = floor
                .models
                .iter()
                .map(|model| model.world_bounds().1[2])
                .fold(0.0_f32, f32::max);
            if floor_bottom + floor_height > build_height_mm + BOUNDS_EPSILON_MM {
                return Err(format!(
                    "Stacked models exceed the build height at floor {}",
                    floor_index + 1
                ));
            }
            for source_model in &floor.models {
                let mut model = source_model.clone();
                model.transform.position[2] += floor_bottom;
                let (lo, hi) = model.world_bounds();
                report.models.push(crate::packing::StackedModel {
                    model_id: model.id,
                    floor: floor_index as u32,
                    bottom_z_mm: lo[2],
                });
                if floor_index > 0 {
                    let center = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
                    let mut mesh = crate::packing::spacer_mesh(
                        &model.name,
                        hi[0] - lo[0],
                        hi[1] - lo[1],
                        floor_bottom,
                        options.spacer_diameter_mm,
                    )?;
                    for vertex in mesh.tris.iter_mut().flatten() {
                        vertex[0] += center[0];
                        vertex[1] += center[1];
                    }
                    let spacer_id = self.allocate_id();
                    after.push(SceneModel {
                        id: spacer_id,
                        name: format!("Stack spacer for {}", model.name),
                        source: None,
                        label_base_mesh: Arc::new(mesh.clone()),
                        preparation_base_mesh: Arc::new(mesh.clone()),
                        hollowing_recipe: None,
                        mesh: Arc::new(mesh),
                        labels: Vec::new(),
                        transform: Transform {
                            position: [center[0], center[1], 0.0],
                            ..Transform::default()
                        },
                        supports: Vec::new(),
                        support_regions: Vec::new(),
                        hidden: false,
                        stack_spacer: true,
                    });
                    report.spacer_count += 1;
                }
                after.push(model);
            }
            floor_bottom += floor_height + options.floor_gap_mm;
        }
        self.execute_models(after, selection);
        Ok(report)
    }

    pub fn undo(&mut self) -> bool {
        let Some(entry) = self.undo.pop() else {
            return false;
        };
        match &entry.action {
            Action::Add { model, .. } => {
                self.models.retain(|candidate| candidate.id != model.id);
            }
            Action::SetModels { before, .. } => self.models = before.clone(),
            Action::SetGeometry { id, before, .. } => self.apply_geometry(*id, before),
            Action::SetTransform { id, before, .. } => {
                if let Some(model) = self.models.iter_mut().find(|model| model.id == *id) {
                    model.transform = *before;
                }
            }
            Action::SetTransforms { before, .. } | Action::GroupTransform { before, .. } => {
                self.apply_transforms(before)
            }
            Action::SetSupports { id, before, .. } => self.apply_supports(*id, before),
            Action::SetSupportRegions { id, before, .. } => {
                if let Some(model) = self.models.iter_mut().find(|model| model.id == *id) {
                    model.support_regions = before.clone();
                }
            }
            Action::ReplaceModels { before, .. } => self.models = before.clone(),
            Action::SetSupportProfile { before, .. } => self.support_profile = *before,
        }
        self.restore_selection(entry.selection_before.clone());
        self.redo.push(entry);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(entry) = self.redo.pop() else {
            return false;
        };
        match &entry.action {
            Action::Add { model, index } => {
                self.models
                    .insert((*index).min(self.models.len()), model.clone());
            }
            Action::SetModels { after, .. } => self.models = after.clone(),
            Action::SetGeometry { id, after, .. } => self.apply_geometry(*id, after),
            Action::SetTransform { id, after, .. } => {
                if let Some(model) = self.models.iter_mut().find(|model| model.id == *id) {
                    model.transform = *after;
                }
            }
            Action::SetTransforms { after, .. } | Action::GroupTransform { after, .. } => {
                self.apply_transforms(after)
            }
            Action::SetSupports { id, after, .. } => self.apply_supports(*id, after),
            Action::SetSupportRegions { id, after, .. } => {
                if let Some(model) = self.models.iter_mut().find(|model| model.id == *id) {
                    model.support_regions = after.clone();
                }
            }
            Action::ReplaceModels { after, .. } => self.models = after.clone(),
            Action::SetSupportProfile { after, .. } => self.support_profile = *after,
        }
        self.restore_selection(entry.selection_after.clone());
        self.undo.push(entry);
        true
    }

    fn apply_transforms(&mut self, transforms: &[(ModelId, Transform)]) {
        for (id, transform) in transforms {
            if let Some(model) = self.models.iter_mut().find(|model| model.id == *id) {
                model.transform = *transform;
            }
        }
    }

    fn apply_supports(&mut self, id: ModelId, supports: &[SceneSupport]) {
        if let Some(model) = self.models.iter_mut().find(|model| model.id == id) {
            model.supports = supports.to_vec();
        }
    }

    fn execute(&mut self, action: Action) {
        let selection_before = self.selection_snapshot();
        match &action {
            Action::Add { model, index } => {
                self.models
                    .insert((*index).min(self.models.len()), model.clone());
                self.select(model.id);
            }
            Action::SetTransforms { after, .. } => self.apply_transforms(after),
            Action::ReplaceModels {
                after, selected, ..
            } => {
                self.models = after.clone();
                self.select(*selected);
            }
            Action::SetModels { .. }
            | Action::SetGeometry { .. }
            | Action::SetTransform { .. }
            | Action::GroupTransform { .. }
            | Action::SetSupports { .. }
            | Action::SetSupportRegions { .. }
            | Action::SetSupportProfile { .. } => unreachable!(),
        }
        self.undo.push(HistoryEntry {
            action,
            selection_before,
            selection_after: self.selection_snapshot(),
        });
        self.redo.clear();
    }

    fn allocate_id(&mut self) -> ModelId {
        self.next_id += 1;
        self.next_id
    }

    fn allocate_support_id(&mut self) -> SupportId {
        self.next_support_id += 1;
        self.next_support_id
    }

    fn allocate_label_id(&mut self) -> LabelId {
        self.next_label_id += 1;
        self.next_label_id
    }
}

fn fit_to_plate(
    mesh: &Mesh,
    original: Transform,
    build_volume_mm: [f32; 3],
) -> Result<Transform, String> {
    if !build_volume_mm
        .iter()
        .all(|dimension| dimension.is_finite() && *dimension > LAYOUT_MARGIN_MM * 2.0)
    {
        return Err("The build volume is too small".into());
    }
    let (lo, hi) = bounds_for_transform(mesh, original);
    let size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    if !size
        .iter()
        .all(|dimension| dimension.is_finite() && *dimension >= 0.0)
    {
        return Err("The model has invalid bounds".into());
    }
    let available = [
        build_volume_mm[0] - LAYOUT_MARGIN_MM * 2.0,
        build_volume_mm[1] - LAYOUT_MARGIN_MM * 2.0,
        build_volume_mm[2],
    ];
    let scale_factor = (0..3)
        .filter(|axis| size[*axis] > BOUNDS_EPSILON_MM)
        .map(|axis| available[axis] / size[axis])
        .fold(f32::INFINITY, f32::min);
    let scale_factor = if scale_factor.is_finite() {
        scale_factor
    } else {
        1.0
    };
    let mut transform = original;
    for scale in &mut transform.scale_percent {
        *scale *= scale_factor;
    }
    transform.validate()?;
    let (fitted_lo, fitted_hi) = bounds_for_transform(mesh, transform);
    transform.position[0] += build_volume_mm[0] * 0.5 - (fitted_lo[0] + fitted_hi[0]) * 0.5;
    transform.position[1] += build_volume_mm[1] * 0.5 - (fitted_lo[1] + fitted_hi[1]) * 0.5;
    transform.position[2] -= fitted_lo[2];
    Ok(transform)
}

fn model_footprint(
    model: &SceneModel,
    transform: Transform,
    default_profile: SupportProfile,
) -> Option<Vec<[f32; 2]>> {
    let (lo, hi) = model.mesh.bounds();
    let pivot = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]];
    let mut points = Vec::with_capacity(model.mesh.tris.len() * 3 + model.supports.len() * 4);
    for triangle in &model.mesh.tris {
        for vertex in triangle {
            let point = transform_point(*vertex, pivot, transform);
            if !point[0].is_finite() || !point[1].is_finite() {
                return None;
            }
            points.push([point[0], point[1]]);
        }
    }
    for support in &model.supports {
        let profile = support.parameters.unwrap_or(default_profile);
        let radius = profile.pillar_diameter_mm.max(profile.branch_diameter_mm) * 0.5
            + profile.model_clearance_mm;
        let point = transform_point(support.position, pivot, transform);
        for sx in [-1.0, 1.0] {
            for sy in [-1.0, 1.0] {
                points.push([point[0] + sx * radius, point[1] + sy * radius]);
            }
        }
    }
    convex_hull(points)
}

fn convex_hull(mut points: Vec<[f32; 2]>) -> Option<Vec<[f32; 2]>> {
    if points.is_empty() {
        return None;
    }
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    points.dedup();
    if points.len() <= 2 {
        return Some(points);
    }
    let cross = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let mut lower = Vec::new();
    for point in &points {
        while lower.len() >= 2
            && cross(lower[lower.len() - 2], lower[lower.len() - 1], *point) <= BOUNDS_EPSILON_MM
        {
            lower.pop();
        }
        lower.push(*point);
    }
    let mut upper = Vec::new();
    for point in points.iter().rev() {
        while upper.len() >= 2
            && cross(upper[upper.len() - 2], upper[upper.len() - 1], *point) <= BOUNDS_EPSILON_MM
        {
            upper.pop();
        }
        upper.push(*point);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    Some(lower)
}

fn hull_bounds(hull: &[[f32; 2]]) -> ([f32; 2], [f32; 2]) {
    hull.iter().fold(
        ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]),
        |(mut lo, mut hi), point| {
            for axis in 0..2 {
                lo[axis] = lo[axis].min(point[axis]);
                hi[axis] = hi[axis].max(point[axis]);
            }
            (lo, hi)
        },
    )
}

fn hulls_collide(a: &[[f32; 2]], b: &[[f32; 2]], gap: f32) -> bool {
    for polygon in [a, b] {
        for index in 0..polygon.len() {
            let next = polygon[(index + 1) % polygon.len()];
            let edge = [next[0] - polygon[index][0], next[1] - polygon[index][1]];
            let length = (edge[0] * edge[0] + edge[1] * edge[1]).sqrt();
            if length <= BOUNDS_EPSILON_MM {
                continue;
            }
            let axis = [-edge[1] / length, edge[0] / length];
            let project = |point: [f32; 2]| point[0] * axis[0] + point[1] * axis[1];
            let (mut min_a, mut max_a) = (f32::INFINITY, f32::NEG_INFINITY);
            let (mut min_b, mut max_b) = (f32::INFINITY, f32::NEG_INFINITY);
            for point in a {
                let value = project(*point);
                min_a = min_a.min(value);
                max_a = max_a.max(value);
            }
            for point in b {
                let value = project(*point);
                min_b = min_b.min(value);
                max_b = max_b.max(value);
            }
            if max_a + gap <= min_b + BOUNDS_EPSILON_MM || max_b + gap <= min_a + BOUNDS_EPSILON_MM
            {
                return false;
            }
        }
    }
    true
}

fn sort_dedup(values: &mut Vec<f32>) {
    values.sort_by(f32::total_cmp);
    values.dedup_by(|a, b| (*a - *b).abs() <= BOUNDS_EPSILON_MM);
}

pub fn transform_mesh(mesh: &Mesh, transform: Transform) -> Mesh {
    let (lo, hi) = mesh.bounds();
    let pivot = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]];
    let mirrored = transform
        .scale_percent
        .iter()
        .filter(|scale| **scale < 0.0)
        .count()
        % 2
        == 1;
    Mesh {
        tris: mesh
            .tris
            .iter()
            .map(|triangle| {
                let mut triangle = triangle.map(|vertex| transform_point(vertex, pivot, transform));
                if mirrored {
                    triangle.swap(0, 1);
                }
                triangle
            })
            .collect(),
    }
}

fn bounds_for_transform(mesh: &Mesh, transform: Transform) -> (Vec3, Vec3) {
    let transformed = transform_mesh(mesh, transform);
    transformed.bounds()
}

fn centroid(triangle: [Vec3; 3]) -> Vec3 {
    vector_scale(
        vector_add(vector_add(triangle[0], triangle[1]), triangle[2]),
        1.0 / 3.0,
    )
}

fn vector_add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn vector_sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn vector_scale(value: Vec3, factor: f32) -> Vec3 {
    value.map(|component| component * factor)
}

fn vector_dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn vector_cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn rotation_matrix(rotation_deg: Vec3) -> [[f32; 3]; 3] {
    let (sx, cx) = rotation_deg[0].to_radians().sin_cos();
    let (sy, cy) = rotation_deg[1].to_radians().sin_cos();
    let (sz, cz) = rotation_deg[2].to_radians().sin_cos();
    [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ]
}

fn matrix_multiply(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| (0..3).map(|index| a[row][index] * b[index][column]).sum())
    })
}

fn alignment_rotation(from: Vec3, to: Vec3) -> [[f32; 3]; 3] {
    let cross = vector_cross(from, to);
    let sine = vector_dot(cross, cross).sqrt();
    let cosine = vector_dot(from, to).clamp(-1.0, 1.0);
    if sine <= f32::EPSILON {
        if cosine > 0.0 {
            return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        }
        let helper = if from[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let axis = vector_cross(from, helper);
        let axis = vector_scale(axis, 1.0 / vector_dot(axis, axis).sqrt());
        return [
            [
                2.0 * axis[0] * axis[0] - 1.0,
                2.0 * axis[0] * axis[1],
                2.0 * axis[0] * axis[2],
            ],
            [
                2.0 * axis[0] * axis[1],
                2.0 * axis[1] * axis[1] - 1.0,
                2.0 * axis[1] * axis[2],
            ],
            [
                2.0 * axis[0] * axis[2],
                2.0 * axis[1] * axis[2],
                2.0 * axis[2] * axis[2] - 1.0,
            ],
        ];
    }
    let factor = (1.0 - cosine) / (sine * sine);
    let skew = [
        [0.0, -cross[2], cross[1]],
        [cross[2], 0.0, -cross[0]],
        [-cross[1], cross[0], 0.0],
    ];
    let squared = matrix_multiply(skew, skew);
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            let diagonal = if row == column { 1.0 } else { 0.0 };
            diagonal + skew[row][column] + factor * squared[row][column]
        })
    })
}

fn euler_from_matrix(matrix: [[f32; 3]; 3]) -> Vec3 {
    let sy = -matrix[2][0];
    let y = sy.clamp(-1.0, 1.0).asin();
    let (x, z) = if sy.abs() < 0.999_999 {
        (
            matrix[2][1].atan2(matrix[2][2]),
            matrix[1][0].atan2(matrix[0][0]),
        )
    } else {
        ((sy * matrix[0][1]).atan2(matrix[1][1]), 0.0)
    };
    [x.to_degrees(), y.to_degrees(), z.to_degrees()]
}

fn transform_point(point: Vec3, pivot: Vec3, transform: Transform) -> Vec3 {
    let mut output = [0.0; 3];
    for axis in 0..3 {
        output[axis] = (point[axis] - pivot[axis]) * transform.scale_percent[axis] / 100.0;
    }
    output = rotate_x(output, transform.rotation_deg[0].to_radians());
    output = rotate_y(output, transform.rotation_deg[1].to_radians());
    output = rotate_z(output, transform.rotation_deg[2].to_radians());
    [
        output[0] + transform.position[0],
        output[1] + transform.position[1],
        output[2] + transform.position[2],
    ]
}

fn inverse_transform_point(point: Vec3, pivot: Vec3, transform: Transform) -> Vec3 {
    let mut output = [
        point[0] - transform.position[0],
        point[1] - transform.position[1],
        point[2] - transform.position[2],
    ];
    output = rotate_z(output, -transform.rotation_deg[2].to_radians());
    output = rotate_y(output, -transform.rotation_deg[1].to_radians());
    output = rotate_x(output, -transform.rotation_deg[0].to_radians());
    for axis in 0..3 {
        output[axis] = output[axis] * 100.0 / transform.scale_percent[axis] + pivot[axis];
    }
    output
}

fn rotate_x(point: Vec3, angle: f32) -> Vec3 {
    let (sin, cos) = angle.sin_cos();
    [
        point[0],
        point[1] * cos - point[2] * sin,
        point[1] * sin + point[2] * cos,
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

fn rotate_z(point: Vec3, angle: f32) -> Vec3 {
    let (sin, cos) = angle.sin_cos();
    [
        point[0] * cos - point[1] * sin,
        point[0] * sin + point[1] * cos,
        point[2],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> Arc<Mesh> {
        let v = [
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 0.0],
            [0.0, 10.0, 0.0],
            [0.0, 0.0, 10.0],
            [10.0, 0.0, 10.0],
            [10.0, 10.0, 10.0],
            [0.0, 10.0, 10.0],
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
        Arc::new(Mesh { tris })
    }

    fn assert_vec3_near(actual: Vec3, expected: Vec3) {
        for axis in 0..3 {
            assert!(
                (actual[axis] - expected[axis]).abs() < 0.0001,
                "axis {axis}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    fn add_cube(scene: &mut Scene, name: &str) -> ModelId {
        scene.add_model(name.into(), None, cube(), [100.0, 100.0])
    }

    #[test]
    fn packing_uses_a_flat_layout_before_adding_stack_floors() {
        let mut scene = Scene::default();
        add_cube(&mut scene, "One");
        add_cube(&mut scene, "Two");
        let report = scene
            .auto_pack_3d([40.0, 20.0], 30.0, crate::packing::StackOptions::default())
            .unwrap();
        assert_eq!(report.floor_count, 1);
        assert_eq!(report.spacer_count, 0);
        assert_eq!(scene.models().len(), 2);
        assert!(scene.models().iter().all(|model| !model.stack_spacer));
    }

    #[test]
    fn stacked_packing_adds_persistent_spacers_and_one_undo_step() {
        let mut scene = Scene::default();
        let first = add_cube(&mut scene, "One");
        let second = add_cube(&mut scene, "Two");
        let options = crate::packing::StackOptions {
            max_floors: 2,
            ..crate::packing::StackOptions::default()
        };
        let report = scene.auto_pack_3d([14.0, 14.0], 25.0, options).unwrap();
        assert_eq!(report.floor_count, 2);
        assert_eq!(report.spacer_count, 1);
        assert_eq!(scene.models().len(), 3);
        assert!((scene.model(first).unwrap().world_bounds().0[2]).abs() < 0.0001);
        assert!((scene.model(second).unwrap().world_bounds().0[2] - 15.0).abs() < 0.0001);
        let spacer = scene
            .models()
            .iter()
            .find(|model| model.stack_spacer)
            .unwrap();
        assert_eq!(spacer.world_bounds().0[2], 0.0);
        assert!(lumislice_mesh_ops::to_manifold(&spacer.mesh).is_ok());
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 2);
        assert!(scene.redo());
        assert_eq!(scene.models().len(), 3);
        let repeated = scene.auto_pack_3d([14.0, 14.0], 25.0, options).unwrap();
        assert_eq!(repeated.spacer_count, 1);
        assert_eq!(scene.models().len(), 3);
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 3);
        assert!(scene.redo());
        let error = scene.auto_pack_3d([14.0, 14.0], 24.0, options);
        assert!(error.is_err());
        assert_eq!(scene.models().len(), 3);
    }

    #[test]
    fn transform_scales_rotates_and_translates_around_the_base_center() {
        let mesh = cube();
        let transformed = transform_mesh(
            &mesh,
            Transform {
                position: [50.0, 40.0, 3.0],
                rotation_deg: [0.0, 0.0, 90.0],
                scale_percent: [200.0, 100.0, 50.0],
            },
        );
        let (lo, hi) = transformed.bounds();
        assert_vec3_near(lo, [45.0, 30.0, 3.0]);
        assert_vec3_near(hi, [55.0, 50.0, 8.0]);
    }

    #[test]
    fn drop_on_plate_compensates_for_rotation_and_is_undoable() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        scene
            .set_transform(
                id,
                Transform {
                    position: [50.0, 50.0, 0.0],
                    rotation_deg: [45.0, 0.0, 0.0],
                    ..Transform::default()
                },
            )
            .unwrap();
        assert!(scene.selected_model().unwrap().world_bounds().0[2] < 0.0);
        assert!(scene.drop_selected_on_plate().unwrap());
        assert_vec3_near(
            scene.selected_model().unwrap().world_bounds().0,
            [45.0, 39.393_4, 0.0],
        );
        assert!(scene.undo());
        assert!(scene.selected_model().unwrap().world_bounds().0[2] < 0.0);
        assert!(scene.redo());
        assert!((scene.selected_model().unwrap().world_bounds().0[2]).abs() < 0.0001);
    }

    #[test]
    fn picked_face_becomes_the_base_plane_with_one_undoable_transform() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        let original = Transform {
            position: [50.0, 40.0, 7.0],
            rotation_deg: [23.0, -31.0, 47.0],
            scale_percent: [120.0, 80.0, 150.0],
        };
        scene.set_transform(id, original).unwrap();
        assert!(scene.place_face_on_plate(id, 4).unwrap());

        let model = scene.model(id).unwrap();
        let triangle = model.world_mesh().tris[4];
        let normal = vector_cross(
            vector_sub(triangle[1], triangle[0]),
            vector_sub(triangle[2], triangle[0]),
        );
        let normal = vector_scale(normal, 1.0 / vector_dot(normal, normal).sqrt());
        assert_vec3_near(normal, [0.0, 0.0, -1.0]);
        for vertex in triangle {
            assert!(vertex[2].abs() < 0.0001, "{triangle:?}");
        }
        assert!(scene.undo());
        assert_eq!(scene.model(id).unwrap().transform, original);
        assert!(scene.redo());
        for vertex in scene.model(id).unwrap().world_mesh().tris[4] {
            assert!(vertex[2].abs() < 0.0001);
        }
    }

    #[test]
    fn transform_rejects_non_finite_values_and_zero_scale() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        let before = scene.selected_model().unwrap().transform;
        let mut invalid = before;
        invalid.scale_percent[0] = 0.0;
        assert!(scene.set_transform(id, invalid).is_err());
        invalid = before;
        invalid.position[1] = f32::NAN;
        assert!(scene.set_transform(id, invalid).is_err());
        assert_eq!(scene.selected_model().unwrap().transform, before);
    }

    #[test]
    fn mirror_preserves_outward_triangle_winding() {
        let original = cube();
        let mirrored = transform_mesh(
            &original,
            Transform {
                scale_percent: [-100.0, 100.0, 100.0],
                ..Transform::default()
            },
        );
        let normal = |triangle: &[[f32; 3]; 3]| {
            let a = triangle[0];
            let u = [
                triangle[1][0] - a[0],
                triangle[1][1] - a[1],
                triangle[1][2] - a[2],
            ];
            let v = [
                triangle[2][0] - a[0],
                triangle[2][1] - a[1],
                triangle[2][2] - a[2],
            ];
            [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ]
        };
        for (before, after) in original.tris.iter().zip(&mirrored.tris) {
            let before = normal(before);
            let after = normal(after);
            let reflected = [-before[0], before[1], before[2]];
            assert!(
                after[0] * reflected[0] + after[1] * reflected[1] + after[2] * reflected[2] > 0.0
            );
        }
    }

    #[test]
    fn mirror_is_undoable_and_supports_follow_the_reflection() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        let support = scene.add_support(id, [1.0, 2.0, 3.0], SupportLevel::Medium);
        let original = scene.selected_model().unwrap().transform;
        let support_before = scene.selected_model().unwrap().world_supports()[0].position;
        assert!(scene.mirror_selected(0).unwrap());
        assert_eq!(
            scene.selected_model().unwrap().transform.scale_percent[0],
            -100.0
        );
        let mirrored = scene.selected_model().unwrap();
        let (lo, hi) = mirrored.mesh.bounds();
        let expected_x = (lo[0] + hi[0]) * 0.5 - (support_before[0] - (lo[0] + hi[0]) * 0.5)
            + 2.0 * (original.position[0] - (lo[0] + hi[0]) * 0.5);
        assert!((mirrored.world_supports()[0].position[0] - expected_x).abs() < 0.0001);
        assert!(scene.undo());
        assert_eq!(scene.selected_model().unwrap().transform, original);
        assert_eq!(
            Some(scene.selected_model().unwrap().supports[0].id),
            support
        );
        assert!(scene.redo());
        assert_eq!(
            scene.selected_model().unwrap().transform.scale_percent[0],
            -100.0
        );
        assert!(scene.mirror_selected(0).unwrap());
        assert_eq!(
            scene.selected_model().unwrap().transform.scale_percent[0],
            100.0
        );
        assert!(scene.mirror_selected(3).is_err());
    }

    #[test]
    fn auto_layout_separates_models_and_keeps_them_inside_the_plate() {
        let mut scene = Scene::default();
        for index in 0..4 {
            add_cube(&mut scene, &format!("Cube {index}"));
        }
        scene.auto_arrange([26.0, 40.0]).unwrap();
        let bounds: Vec<_> = scene
            .models()
            .iter()
            .map(|model| model.world_bounds())
            .collect();
        for (lo, hi) in &bounds {
            assert!(lo[0] >= 0.0 && lo[1] >= 0.0 && lo[2].abs() < 0.0001);
            assert!(hi[0] <= 26.0 && hi[1] <= 40.0);
        }
        for (index, (a_lo, a_hi)) in bounds.iter().enumerate() {
            for (b_lo, b_hi) in bounds.iter().skip(index + 1) {
                let separated = a_hi[0] <= b_lo[0]
                    || b_hi[0] <= a_lo[0]
                    || a_hi[1] <= b_lo[1]
                    || b_hi[1] <= a_lo[1];
                assert!(separated, "models {index} overlap");
            }
        }
    }

    #[test]
    fn auto_layout_rotates_rectangles_and_accounts_for_support_footprints() {
        let mut scene = Scene::default();
        for name in ["Rectangle 1", "Rectangle 2"] {
            let id = add_cube(&mut scene, name);
            let mut transform = scene.model(id).unwrap().transform;
            transform.scale_percent = [200.0, 50.0, 100.0];
            scene.set_transform(id, transform).unwrap();
        }
        assert!(scene
            .auto_arrange_with_options(
                [16.0, 50.0],
                ArrangeOptions {
                    rotation_step_degrees: 0,
                    ..ArrangeOptions::default()
                }
            )
            .is_err());
        scene.auto_arrange([16.0, 50.0]).unwrap();
        assert!(scene.models().iter().all(|model| {
            let (lo, hi) = model.world_bounds();
            hi[0] - lo[0] < 5.001 && hi[1] - lo[1] > 19.999
        }));

        let mut supported = Scene::default();
        let id = add_cube(&mut supported, "Supported");
        supported.add_support(id, [15.0, 5.0, 5.0], SupportLevel::Medium);
        assert!(supported
            .auto_arrange_with_options(
                [16.0, 16.0],
                ArrangeOptions {
                    rotation_step_degrees: 0,
                    ..ArrangeOptions::default()
                }
            )
            .is_err());
    }

    #[test]
    fn auto_layout_is_one_atomic_undoable_command() {
        let mut scene = Scene::default();
        add_cube(&mut scene, "Cube 1");
        add_cube(&mut scene, "Cube 2");
        let before: Vec<_> = scene.models().iter().map(|model| model.transform).collect();
        scene.auto_arrange([30.0, 30.0]).unwrap();
        let arranged: Vec<_> = scene.models().iter().map(|model| model.transform).collect();
        assert!(scene.undo());
        assert_eq!(
            scene
                .models()
                .iter()
                .map(|model| model.transform)
                .collect::<Vec<_>>(),
            before
        );
        assert!(scene.redo());
        assert_eq!(
            scene
                .models()
                .iter()
                .map(|model| model.transform)
                .collect::<Vec<_>>(),
            arranged
        );
    }

    #[test]
    fn failed_auto_layout_does_not_modify_models_or_history() {
        let mut scene = Scene::default();
        add_cube(&mut scene, "Cube 1");
        add_cube(&mut scene, "Cube 2");
        let before: Vec<_> = scene.models().iter().map(|model| model.transform).collect();
        assert!(scene.auto_arrange([12.0, 12.0]).is_err());
        assert_eq!(
            scene
                .models()
                .iter()
                .map(|model| model.transform)
                .collect::<Vec<_>>(),
            before
        );
        assert!(!scene.can_redo());
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 1);
    }

    #[test]
    fn add_duplicate_delete_and_selection_survive_undo_and_redo() {
        let mut scene = Scene::default();
        let original = add_cube(&mut scene, "Cube");
        let duplicate = scene.duplicate_selected().unwrap();
        assert_ne!(original, duplicate);
        assert_eq!(scene.selected(), Some(duplicate));
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 1);
        assert_eq!(scene.selected(), Some(original));
        assert!(scene.redo());
        assert_eq!(scene.models().len(), 2);
        assert_eq!(scene.selected(), Some(duplicate));
        assert!(scene.remove_selected());
        assert_eq!(scene.models().len(), 1);
        assert_eq!(scene.selected(), Some(original));
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 2);
        assert_eq!(scene.selected(), Some(duplicate));
        assert_eq!(scene.models()[1].id, duplicate);
        assert!(scene.redo());
        assert_eq!(scene.models().len(), 1);
    }

    #[test]
    fn alignment_covers_every_face_center_and_bottom_as_one_undo_step() {
        for alignment in [
            Alignment::Left,
            Alignment::Right,
            Alignment::Front,
            Alignment::Back,
            Alignment::Center,
            Alignment::Bottom,
        ] {
            let mut scene = Scene::default();
            let first = add_cube(&mut scene, "First");
            let second = add_cube(&mut scene, "Second");
            for (id, position) in [(first, [10.0, 30.0, 4.0]), (second, [40.0, 15.0, 8.0])] {
                let mut transform = scene.model(id).unwrap().transform;
                transform.position = position;
                scene.set_transform(id, transform).unwrap();
            }
            scene.select_all();
            let bounds: Vec<_> = scene
                .selected_models()
                .map(|model| model.world_bounds())
                .collect();
            let union_lo: Vec3 = std::array::from_fn(|axis| {
                bounds
                    .iter()
                    .map(|(lo, _)| lo[axis])
                    .fold(f32::INFINITY, f32::min)
            });
            let union_hi: Vec3 = std::array::from_fn(|axis| {
                bounds
                    .iter()
                    .map(|(_, hi)| hi[axis])
                    .fold(f32::NEG_INFINITY, f32::max)
            });
            assert!(scene.align_models(alignment, None).unwrap() >= 1);
            for model in scene.selected_models() {
                let (lo, hi) = model.world_bounds();
                match alignment {
                    Alignment::Left => assert_vec3_near([lo[0]; 3], [union_lo[0]; 3]),
                    Alignment::Right => assert_vec3_near([hi[0]; 3], [union_hi[0]; 3]),
                    Alignment::Front => assert_vec3_near([lo[1]; 3], [union_lo[1]; 3]),
                    Alignment::Back => assert_vec3_near([hi[1]; 3], [union_hi[1]; 3]),
                    Alignment::Center => {
                        assert!((lo[0] + hi[0] - union_lo[0] - union_hi[0]).abs() < 0.0001);
                        assert!((lo[1] + hi[1] - union_lo[1] - union_hi[1]).abs() < 0.0001);
                    }
                    Alignment::Bottom => assert!((lo[2] - union_lo[2]).abs() < 0.0001),
                }
            }
            assert!(scene.undo());
            assert!(scene.redo());
        }
    }

    #[test]
    fn distribute_equalizes_gaps_and_keeps_the_outer_models() {
        let mut scene = Scene::default();
        let first = add_cube(&mut scene, "First");
        let second = add_cube(&mut scene, "Second");
        let third = add_cube(&mut scene, "Third");
        for (id, x) in [(first, 5.0), (second, 19.0), (third, 60.0)] {
            let mut transform = scene.model(id).unwrap().transform;
            transform.position[0] = x;
            scene.set_transform(id, transform).unwrap();
        }
        scene.select_all();
        let first_before = scene.model(first).unwrap().world_bounds();
        let third_before = scene.model(third).unwrap().world_bounds();
        assert_eq!(
            scene.distribute_models(DistributionAxis::X, None).unwrap(),
            1
        );
        let first_after = scene.model(first).unwrap().world_bounds();
        let second_after = scene.model(second).unwrap().world_bounds();
        let third_after = scene.model(third).unwrap().world_bounds();
        assert_eq!(first_before, first_after);
        assert_eq!(third_before, third_after);
        assert!(
            (second_after.0[0] - first_after.1[0] - (third_after.0[0] - second_after.1[0])).abs()
                < 0.0001
        );
        assert!(scene.undo());
        assert_ne!(scene.model(second).unwrap().world_bounds(), second_after);
        assert!(scene
            .distribute_models(DistributionAxis::Y, Some(&[first, second]))
            .is_err());
    }

    #[test]
    fn array_copy_includes_supports_and_is_one_atomic_undo_step() {
        let mut scene = Scene::default();
        let source = add_cube(&mut scene, "Source");
        let support = scene
            .add_support(source, [5.0, 5.0, 10.0], SupportLevel::Medium)
            .unwrap();
        let source_bounds = scene.model(source).unwrap().world_bounds();
        let ids = scene
            .array_models(
                ArrayOptions {
                    count_x: 2,
                    count_y: 2,
                    gap_x_mm: 3.0,
                    gap_y_mm: 4.0,
                },
                None,
            )
            .unwrap();
        assert_eq!(ids.len(), 3);
        assert_eq!(scene.models().len(), 4);
        assert_eq!(scene.selected_count(), 3);
        for id in ids {
            let copy = scene.model(id).unwrap();
            assert_eq!(copy.supports.len(), 1);
            assert_ne!(copy.supports[0].id, support);
            assert_eq!(copy.world_supports()[0].position[2], 10.0);
        }
        let second = scene.models()[1].world_bounds();
        let third = scene.models()[2].world_bounds();
        assert!((second.0[0] - source_bounds.0[0] - 13.0).abs() < 0.0001);
        assert!((third.0[1] - source_bounds.0[1] - 14.0).abs() < 0.0001);
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 1);
        assert_eq!(scene.selected(), Some(source));
        assert!(scene.redo());
        assert_eq!(scene.models().len(), 4);
    }

    #[test]
    fn world_space_split_preserves_unrelated_models_and_is_one_undo_step() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        let other = add_cube(&mut scene, "Other");
        scene.select(id);
        let mut transform = scene.model(id).unwrap().transform;
        transform.position = [50.0, 50.0, 0.0];
        transform.rotation_deg[2] = 90.0;
        transform.scale_percent = [200.0, 100.0, 100.0];
        scene.set_transform(id, transform).unwrap();
        scene.add_support(id, [5.0, 5.0, 10.0], SupportLevel::Medium);
        let other_transform = scene.model(other).unwrap().transform;
        let original_mesh = scene.model(id).unwrap().mesh.clone();
        let original_world_bounds = scene.model(id).unwrap().world_bounds();
        let original_world_support = scene.model(id).unwrap().world_supports()[0].position;
        let parts = lumislice_mesh_ops::split(
            &scene.model(id).unwrap().world_mesh(),
            lumislice_mesh_ops::Plane::new([50.0, 50.0, 5.0], [1.0, 1.0, 0.0]),
        )
        .unwrap();
        let report = scene
            .replace_world_geometry(
                id,
                vec![
                    ("Positive".into(), parts.positive),
                    ("Negative".into(), parts.negative),
                ],
                &[id],
            )
            .unwrap();
        assert_eq!(scene.models().len(), 3);
        assert_eq!(report.models_added, 2);
        assert_eq!(report.supports_preserved, 1);
        assert_eq!(scene.model(other).unwrap().transform, other_transform);
        assert!(scene
            .models()
            .iter()
            .filter(|model| model.id != other)
            .all(|model| {
                model.transform.rotation_deg == [0.0; 3]
                    && model.transform.scale_percent == [100.0; 3]
            }));
        for model in scene.models().iter().filter(|model| model.id != other) {
            let (lo, hi) = model.world_bounds();
            assert_vec3_near(lo, model.mesh.bounds().0);
            assert_vec3_near(hi, model.mesh.bounds().1);
            for axis in 0..3 {
                assert!(lo[axis] >= original_world_bounds.0[axis] - 0.001);
                assert!(hi[axis] <= original_world_bounds.1[axis] + 0.001);
            }
        }
        let support_position = scene
            .models()
            .iter()
            .flat_map(|model| model.world_supports())
            .next()
            .unwrap()
            .position;
        assert_vec3_near(support_position, original_world_support);
        let volume: f64 = scene
            .models()
            .iter()
            .filter(|model| model.id != other)
            .map(|model| {
                lumislice_mesh_ops::to_manifold(&model.world_mesh())
                    .unwrap()
                    .volume()
            })
            .sum();
        assert!((volume - 2000.0).abs() < 0.001);
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 2);
        assert_eq!(scene.model(id).unwrap().transform, transform);
        assert!(Arc::ptr_eq(&scene.model(id).unwrap().mesh, &original_mesh));
        assert_eq!(scene.model(id).unwrap().supports.len(), 1);
        assert!(scene.redo());
        assert_eq!(scene.models().len(), 3);
        assert_eq!(scene.selected(), Some(id));
    }

    #[test]
    fn multi_model_cut_replacement_is_one_atomic_undo_step() {
        let mut scene = Scene::default();
        let first = add_cube(&mut scene, "First");
        let second = add_cube(&mut scene, "Second");
        scene.select_all();
        let mut edits = Vec::new();
        for id in [first, second] {
            let parts = lumislice_mesh_ops::split(
                &scene.model(id).unwrap().world_mesh(),
                lumislice_mesh_ops::Plane::new([0.0, 0.0, 5.0], [0.0, 0.0, 1.0]),
            )
            .unwrap();
            edits.push(WorldGeometryEdit {
                primary: id,
                parts: vec![
                    (format!("{id} positive"), parts.positive),
                    (format!("{id} negative"), parts.negative),
                ],
                consumed: vec![id],
            });
        }
        let report = scene.replace_world_geometry_batch(edits).unwrap();
        assert_eq!(report.models_added, 4);
        assert_eq!(scene.models().len(), 4);
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 2);
        assert!(scene.model(first).is_some());
        assert!(scene.model(second).is_some());
        assert!(scene.redo());
        assert_eq!(scene.models().len(), 4);
    }

    #[test]
    fn boolean_replacement_consumes_operand_and_restores_supports_on_undo() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "A");
        let operand = add_cube(&mut scene, "B");
        let other = add_cube(&mut scene, "Other");
        scene.add_support(id, [5.0, 5.0, 5.0], SupportLevel::Light);
        scene.add_support(operand, [5.0, 5.0, 5.0], SupportLevel::Heavy);
        let mut operand_transform = scene.model(operand).unwrap().transform;
        operand_transform.position[0] += 5.0;
        scene.set_transform(operand, operand_transform).unwrap();
        scene.select(id);
        let result = lumislice_mesh_ops::boolean(
            &scene.model(id).unwrap().world_mesh(),
            &scene.model(operand).unwrap().world_mesh(),
            lumislice_mesh_ops::BooleanOperation::Union,
        )
        .unwrap();
        let report = scene
            .replace_world_geometry(id, vec![("Union".into(), result)], &[id, operand])
            .unwrap();
        assert_eq!(scene.models().len(), 2);
        assert!(scene.model(operand).is_none());
        assert!(scene.model(other).is_some());
        assert_eq!(report.models_removed, 2);
        assert_eq!(report.models_added, 1);
        assert_eq!(report.supports_preserved, 1);
        assert_eq!(report.supports_removed, 1);
        assert_eq!(scene.model(id).unwrap().supports.len(), 1);
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 3);
        assert_eq!(scene.model(id).unwrap().supports.len(), 1);
        assert_eq!(scene.model(operand).unwrap().supports.len(), 1);
        assert_eq!(scene.model(operand).unwrap().transform, operand_transform);
        assert!(scene.redo());
        assert_eq!(scene.models().len(), 2);
        assert!(scene.model(operand).is_none());
    }

    #[test]
    fn hollowing_recipe_reevaluates_source_and_clear_is_undoable() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        let source = scene.model(id).unwrap().preparation_base_mesh.clone();
        let first = Arc::new(transform_mesh(
            &source,
            Transform {
                scale_percent: [90.0, 90.0, 90.0],
                ..Transform::default()
            },
        ));
        let recipe = crate::project::HollowingRecipe::default();
        assert!(scene.apply_hollowing(id, first, recipe.clone()));
        assert!(Arc::ptr_eq(
            &scene.model(id).unwrap().preparation_base_mesh,
            &source
        ));
        let second = Arc::new(transform_mesh(
            &source,
            Transform {
                scale_percent: [80.0, 80.0, 80.0],
                ..Transform::default()
            },
        ));
        assert!(scene.apply_hollowing(id, second, recipe));
        assert!(Arc::ptr_eq(
            &scene.model(id).unwrap().preparation_base_mesh,
            &source
        ));
        assert!(scene.clear_hollowing(id));
        assert_eq!(scene.model(id).unwrap().mesh.tris, source.tris);
        assert!(scene.model(id).unwrap().hollowing_recipe.is_none());
        assert!(scene.undo());
        assert!(scene.model(id).unwrap().hollowing_recipe.is_some());
        assert!(scene.redo());
        assert!(scene.model(id).unwrap().hollowing_recipe.is_none());
    }

    #[test]
    fn recipe_drain_add_edit_delete_are_validated_and_undoable() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        let mut recipe = crate::project::HollowingRecipe::default();
        recipe.settings.drain = false;
        recipe.settings.infill_density_percent = 0.0;
        assert!(scene.update_hollowing_recipe(id, recipe).unwrap());
        let drain = crate::project::DrainRecipe {
            center_mm: [1.0, 5.0, 5.0],
            direction_xyz: [1.0, 0.0, 0.0],
            diameter_mm: 2.0,
            length_mm: 6.0,
        };
        assert_eq!(scene.add_recipe_drain(id, drain).unwrap(), 0);
        assert_eq!(
            scene
                .model(id)
                .unwrap()
                .hollowing_recipe
                .as_ref()
                .unwrap()
                .drains
                .len(),
            1
        );

        let mut moved = drain;
        moved.center_mm[1] = 7.0;
        assert!(scene.update_recipe_drain(id, 0, moved).unwrap());
        assert_eq!(
            scene
                .model(id)
                .unwrap()
                .hollowing_recipe
                .as_ref()
                .unwrap()
                .drains[0],
            moved
        );
        assert!(scene.undo());
        assert_eq!(
            scene
                .model(id)
                .unwrap()
                .hollowing_recipe
                .as_ref()
                .unwrap()
                .drains[0],
            drain
        );
        assert!(scene.redo());

        let mut invalid = moved;
        invalid.direction_xyz = [0.0; 3];
        assert!(scene.update_recipe_drain(id, 0, invalid).is_err());
        assert_eq!(
            scene
                .model(id)
                .unwrap()
                .hollowing_recipe
                .as_ref()
                .unwrap()
                .drains[0],
            moved
        );
        assert!(scene.delete_recipe_drain(id, 0).unwrap());
        assert!(scene
            .model(id)
            .unwrap()
            .hollowing_recipe
            .as_ref()
            .unwrap()
            .drains
            .is_empty());
        assert!(scene.undo());
        assert_eq!(
            scene
                .model(id)
                .unwrap()
                .hollowing_recipe
                .as_ref()
                .unwrap()
                .drains[0],
            moved
        );
        assert!(!scene.update_recipe_drain(id, 9, moved).unwrap());
    }

    #[test]
    fn support_region_paint_edit_erase_and_delete_are_undoable() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        let region = crate::support_regions::SupportRegion {
            id: 0,
            name: "Heavy overhang".into(),
            kind: crate::support_regions::SupportRegionKind::Enforcer,
            preset_name: "Heavy".into(),
            profile: SupportProfile::load(SupportLevel::Heavy).unwrap(),
            triangles: Vec::new(),
        };
        let region_id = scene
            .paint_support_region(id, region, &[0, 2, 2], false)
            .unwrap();
        assert_eq!(scene.model(id).unwrap().support_regions[0].id, region_id);
        assert_eq!(
            scene.model(id).unwrap().support_regions[0].triangles,
            vec![0, 2]
        );
        assert!(scene.undo());
        assert!(scene.model(id).unwrap().support_regions.is_empty());
        assert!(scene.redo());
        assert_eq!(
            scene.model(id).unwrap().support_regions[0].triangles,
            vec![0, 2]
        );

        let mut updated = scene.model(id).unwrap().support_regions[0].clone();
        updated.name = "Renamed".into();
        updated.preset_name = "Custom".into();
        assert!(scene.update_support_region(id, updated.clone()).unwrap());
        assert_eq!(scene.model(id).unwrap().support_regions[0], updated);
        let region_id = scene.paint_support_region(id, updated, &[0], true).unwrap();
        assert_eq!(
            scene.model(id).unwrap().support_regions[0].triangles,
            vec![2]
        );
        assert_eq!(region_id, 1);
        assert!(scene.delete_support_region(id, region_id).unwrap());
        assert!(scene.model(id).unwrap().support_regions.is_empty());
        assert!(scene.undo());
        assert_eq!(scene.model(id).unwrap().support_regions.len(), 1);
    }

    #[test]
    fn local_mesh_replacement_is_undoable() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        let original = scene.model(id).unwrap().mesh.clone();
        let replacement = Arc::new(Mesh {
            tris: original.tris[1..].to_vec(),
        });
        assert!(scene.replace_mesh(id, replacement.clone()));
        assert!(Arc::ptr_eq(&scene.model(id).unwrap().mesh, &replacement));
        assert!(scene.undo());
        assert!(Arc::ptr_eq(&scene.model(id).unwrap().mesh, &original));
        assert!(scene.redo());
        assert!(Arc::ptr_eq(&scene.model(id).unwrap().mesh, &replacement));
    }

    #[test]
    fn transform_undo_redo_coalesces_drag_and_new_action_clears_redo() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        let original = scene.selected_model().unwrap().transform;
        let mut first = original;
        first.position[0] = 40.0;
        scene.set_transform_coalesced(id, first).unwrap();
        let mut second = first;
        second.position[0] = 45.0;
        scene.set_transform_coalesced(id, second).unwrap();
        assert!(scene.undo());
        assert_eq!(scene.selected_model().unwrap().transform, original);
        assert!(scene.redo());
        assert_eq!(scene.selected_model().unwrap().transform, second);
        assert!(scene.undo());
        scene.set_transform(id, first).unwrap();
        assert!(!scene.can_redo());
        assert!(scene.undo());
        assert_eq!(scene.selected_model().unwrap().transform, original);
        assert!(scene.redo());
        assert_eq!(scene.selected_model().unwrap().transform, first);
    }

    #[test]
    fn fit_to_plate_scales_uniformly_centers_and_drops_the_model() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        let mut transform = scene.selected_model().unwrap().transform;
        transform.scale_percent = [200.0, 100.0, 50.0];
        transform.position[2] = 8.0;
        scene.set_transform(id, transform).unwrap();
        assert!(scene.fit_selected_to_plate([12.0, 14.0, 20.0]).unwrap());
        let model = scene.selected_model().unwrap();
        assert_eq!(model.transform.scale_percent, [80.0, 40.0, 20.0]);
        let (lo, hi) = model.world_bounds();
        assert_vec3_near(lo, [2.0, 5.0, 0.0]);
        assert_vec3_near(hi, [10.0, 9.0, 2.0]);
        assert!(scene.undo());
        assert_eq!(scene.selected_model().unwrap().transform, transform);
    }

    #[test]
    fn out_of_bounds_detection_covers_xyz_and_fit_repairs_excess_height() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        let volume = [100.0, 100.0, 8.0];
        assert!(scene
            .out_of_bounds_model_ids([100.0, 100.0, 20.0])
            .is_empty());

        let mut transform = scene.selected_model().unwrap().transform;
        transform.position = [-5.0, 50.0, 30.0];
        scene.set_transform(id, transform).unwrap();
        assert_eq!(scene.out_of_bounds_model_ids(volume), vec![id]);

        assert!(scene.fit_selected_to_plate(volume).unwrap());
        let model = scene.selected_model().unwrap();
        assert_eq!(model.transform.scale_percent, [80.0; 3]);
        assert_vec3_near(model.world_bounds().1, [54.0, 54.0, 8.0]);
        assert!(scene.out_of_bounds_model_ids(volume).is_empty());
    }

    #[test]
    fn quarter_turn_helpers_rotate_the_requested_axis() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        for axis in 0..3 {
            assert!(scene.rotate_selected_90(axis).unwrap());
            assert_eq!(
                scene.selected_model().unwrap().transform.rotation_deg[axis],
                90.0
            );
            assert!(scene.undo());
        }
        assert!(scene.rotate_selected_90(3).is_err());
        assert!(scene.model(id).is_some());
    }

    #[test]
    fn world_space_auto_supports_follow_rotation() {
        let mut scene = Scene::default();
        let id = add_cube(&mut scene, "Cube");
        let mut transform = scene.model(id).unwrap().transform;
        transform.rotation_deg = [30.0, -20.0, 10.0];
        scene.set_transform(id, transform).unwrap();
        let world = [3.0, 4.0, 5.0];
        let contact = ContactPoint {
            position: world,
            kind: lumislice_supports::ContactKind::Overhang,
        };
        assert!(scene.regenerate_auto_supports_from_world(id, vec![contact], SupportLevel::Medium));
        let placed = scene.model(id).unwrap().world_supports()[0].position;
        for axis in 0..3 {
            assert!((placed[axis] - world[axis]).abs() < 1e-3, "{placed:?}");
        }
    }

    #[test]
    fn auto_orientation_reduces_overhangs_and_rests_on_plate() {
        // A small foot under a wide roof: upright, the roof overhangs.
        let mesh = Arc::new(Mesh {
            tris: vec![
                [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
                [[0.0, 0.0, 10.0], [0.0, 10.0, 10.0], [10.0, 0.0, 10.0]],
            ],
        });
        let options = crate::orient::OrientOptions::default();
        let before = crate::orient::evaluate(&mesh, [0.0, 0.0], &options).unwrap();
        let mut scene = Scene::default();
        scene.add_model("Overhang".into(), None, mesh, [100.0, 100.0]);
        let center_before = {
            let (lo, hi) = scene.selected_model().unwrap().world_bounds();
            [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5]
        };
        let chosen = scene.auto_orient_selected(None).unwrap().unwrap();
        assert!(chosen.score < before.score);
        let model = scene.selected_model().unwrap();
        let (lo, hi) = model.world_bounds();
        assert!(lo[2].abs() < 0.0001);
        assert!((center_before[0] - (lo[0] + hi[0]) * 0.5).abs() < 0.001);
        assert!((center_before[1] - (lo[1] + hi[1]) * 0.5).abs() < 0.001);
        assert!(
            model.transform.rotation_deg[0].abs() > 0.0
                || model.transform.rotation_deg[1].abs() > 0.0
        );
        assert!(scene.undo());
        assert_eq!(
            scene.selected_model().unwrap().transform.rotation_deg,
            [0.0; 3]
        );
    }

    #[test]
    fn manual_support_add_move_and_delete_are_undoable() {
        let mut scene = Scene::default();
        let model_id = add_cube(&mut scene, "Cube");
        let support_id = scene
            .add_support(model_id, [2.0, 3.0, 4.0], SupportLevel::Heavy)
            .unwrap();
        assert_eq!(scene.selected_model().unwrap().supports.len(), 1);
        assert!(scene.move_support(model_id, support_id, [4.0, 5.0, 6.0]));
        assert!(scene.move_support(model_id, support_id, [7.0, 8.0, 9.0]));
        assert_eq!(
            scene.selected_model().unwrap().supports[0].position,
            [7.0, 8.0, 9.0]
        );
        assert!(scene.undo());
        assert_eq!(
            scene.selected_model().unwrap().supports[0].position,
            [2.0, 3.0, 4.0]
        );
        assert!(scene.redo());
        assert_eq!(
            scene.selected_model().unwrap().supports[0].position,
            [7.0, 8.0, 9.0]
        );
        assert!(scene.remove_support(model_id, support_id));
        assert!(scene.selected_model().unwrap().supports.is_empty());
        assert!(scene.undo());
        assert_eq!(scene.selected_model().unwrap().supports.len(), 1);
        assert_eq!(
            scene.selected_model().unwrap().supports[0].origin,
            SupportOrigin::Manual
        );
        assert!(scene.redo());
        assert!(scene.selected_model().unwrap().supports.is_empty());
    }

    #[test]
    fn regenerating_auto_supports_preserves_manual_points_and_clear_removes_all() {
        let mut scene = Scene::default();
        let model_id = add_cube(&mut scene, "Cube");
        scene.add_support(model_id, [1.0, 2.0, 3.0], SupportLevel::Light);
        let contact = lumislice_supports::ContactPoint {
            position: [5.0, 5.0, 5.0],
            kind: lumislice_supports::ContactKind::Overhang,
        };
        assert!(scene.regenerate_auto_supports(model_id, vec![contact], SupportLevel::Medium));
        assert_eq!(scene.selected_model().unwrap().supports.len(), 2);
        assert!(scene.regenerate_auto_supports(model_id, Vec::new(), SupportLevel::Medium));
        let supports = &scene.selected_model().unwrap().supports;
        assert_eq!(supports.len(), 1);
        assert_eq!(supports[0].origin, SupportOrigin::Manual);
        assert!(scene.undo());
        assert_eq!(scene.selected_model().unwrap().supports.len(), 2);
        assert!(scene.redo());
        assert!(scene.clear_supports(model_id));
        assert!(scene.selected_model().unwrap().supports.is_empty());
    }

    #[test]
    fn batch_authoring_links_overrides_and_global_parameters_are_undoable() {
        let mut scene = Scene::default();
        let model_id = add_cube(&mut scene, "Cube");
        let original_profile = scene.support_profile();
        let mut profile = original_profile;
        profile.pillar_diameter_mm = 2.4;
        assert!(scene.set_support_profile(profile));
        let ids = scene.add_support_batch(
            model_id,
            &[[1.0, 2.0, 3.0], [8.0, 2.0, 3.0]],
            SupportLevel::Medium,
            &[(1, 0)],
        );
        assert_eq!(ids.len(), 2);
        assert_eq!(
            scene.selected_model().unwrap().supports[1].link_to,
            Some(ids[0])
        );
        let mut custom = profile;
        custom.pillar_diameter_mm = 4.0;
        assert!(scene.set_support_parameters(model_id, ids[1], Some(custom)));
        assert_eq!(scene.selected_model().unwrap().supports[0].parameters, None);
        assert!(scene.undo());
        assert_eq!(scene.selected_model().unwrap().supports[1].parameters, None);
        assert!(scene.undo());
        assert!(scene.selected_model().unwrap().supports.is_empty());
        assert!(scene.redo());
        assert_eq!(
            scene.selected_model().unwrap().supports[1].link_to,
            Some(ids[0])
        );
        assert!(scene.undo());
        assert!(scene.undo());
        assert_eq!(scene.support_profile(), original_profile);
        assert!(scene.redo());
        assert_eq!(scene.support_profile(), profile);
    }

    #[test]
    fn support_positions_follow_model_transform_in_both_directions() {
        let mut scene = Scene::default();
        let model_id = add_cube(&mut scene, "Cube");
        let mut transform = scene.selected_model().unwrap().transform;
        transform.position = [40.0, 30.0, 2.0];
        transform.rotation_deg = [20.0, -15.0, 35.0];
        transform.scale_percent = [150.0, 80.0, 120.0];
        scene.set_transform(model_id, transform).unwrap();
        let model = scene.selected_model().unwrap();
        let local = [2.0, 3.0, 4.0];
        let world = model.world_point(local);
        assert_vec3_near(model.local_point(world), local);
    }

    #[test]
    fn printer_changes_scale_and_center_every_model_on_the_new_plate() {
        let printers = lumislice_core::PrinterDatabase::built_in().unwrap();
        let sequence = [
            "anycubic-photon-mono-4-ultra",
            "anycubic-photon-m3-max",
            "elegoo-mars-3-pro",
            "anycubic-photon-mono-4-ultra",
        ];
        let plates = sequence.map(|id| {
            let printer = printers.get(id).unwrap();
            [printer.display_mm_x, printer.display_mm_y]
        });
        let mut scene = Scene::default();
        let centered = add_cube(&mut scene, "Centered");
        let offset = add_cube(&mut scene, "Offset");
        let mut transform = scene.model(offset).unwrap().transform;
        transform.position[0] += 10.0;
        transform.position[2] = 7.0;
        scene.set_transform(offset, transform).unwrap();
        scene.add_support(centered, [5.0, 5.0, 10.0], SupportLevel::Heavy);

        for pair in plates.windows(2) {
            scene.reposition_for_plate(pair[0], pair[1]).unwrap();
            let mut group_lo = [f32::INFINITY; 3];
            let mut group_hi = [f32::NEG_INFINITY; 3];
            for model in scene.models() {
                let (lo, hi) = model.world_bounds();
                assert!(lo[2].abs() < 0.0001, "{} is not on the plate", model.name);
                for axis in 0..3 {
                    group_lo[axis] = group_lo[axis].min(lo[axis]);
                    group_hi[axis] = group_hi[axis].max(hi[axis]);
                }
                assert_vec3_near(model.transform.scale_percent, [100.0; 3]);
            }
            assert_vec3_near(
                [
                    (group_lo[0] + group_hi[0]) * 0.5,
                    (group_lo[1] + group_hi[1]) * 0.5,
                    group_lo[2],
                ],
                [pair[1][0] * 0.5, pair[1][1] * 0.5, 0.0],
            );
        }
        let model = scene.model(centered).unwrap();
        let offset_model = scene.model(offset).unwrap();
        // The offset model keeps its +10 mm offset from the centred one.
        assert!(
            (offset_model.transform.position[0] - model.transform.position[0] - 10.0).abs()
                < 0.0001
        );
        assert_vec3_near(model.transform.scale_percent, [100.0; 3]);
        assert_eq!(model.supports.len(), 1);
        assert!(scene.undo());
        assert!(scene.redo());
    }

    #[test]
    fn ctrl_toggle_and_shift_range_keep_an_active_detail_model() {
        let mut scene = Scene::default();
        let first = add_cube(&mut scene, "First");
        let second = add_cube(&mut scene, "Second");
        let third = add_cube(&mut scene, "Third");
        assert!(scene.select(first));
        assert!(scene.toggle_selected(second));
        assert_eq!(scene.selected(), Some(second));
        assert_eq!(
            scene.selected_ids().iter().copied().collect::<Vec<_>>(),
            vec![first, second]
        );
        assert!(scene.select_range(third, true));
        assert_eq!(scene.selected_count(), 3);
        assert_eq!(scene.selected(), Some(third));
        assert!(scene.toggle_selected(second));
        assert_eq!(
            scene.selected_ids().iter().copied().collect::<Vec<_>>(),
            vec![first, third]
        );
        assert!(scene.toggle_selected(third));
        assert_eq!(scene.selected(), Some(first));
        assert_eq!(scene.selected_count(), 1);
        assert!(scene.select(first));
        assert!(scene.select_range(third, false));
        assert_eq!(scene.selected_count(), 3);
        assert_eq!(scene.selected(), Some(third));
        assert!(scene.activate_selected(second));
        assert_eq!(scene.selected(), Some(second));
        assert_eq!(scene.selected_count(), 3);
        assert!(!scene.toggle_selected(999));
    }

    #[test]
    fn group_move_coalesces_to_one_undo_and_support_positions_follow() {
        let mut scene = Scene::default();
        let first = add_cube(&mut scene, "First");
        let second = add_cube(&mut scene, "Second");
        let mut second_transform = scene.model(second).unwrap().transform;
        second_transform.position[0] += 20.0;
        scene.set_transform(second, second_transform).unwrap();
        scene.select(first);
        scene.toggle_selected(second);
        let support = scene.add_support(first, [2.0, 3.0, 4.0], SupportLevel::Medium);
        let before: Vec<_> = scene.models().iter().map(|model| model.transform).collect();
        let support_before = scene.model(first).unwrap().world_supports()[0].position;

        let mut target = scene.model(second).unwrap().transform;
        target.position = [target.position[0] + 3.0, target.position[1] - 2.0, 7.0];
        scene
            .set_active_transform_coalesced(second, target)
            .unwrap();
        target.position[0] += 2.0;
        scene
            .set_active_transform_coalesced(second, target)
            .unwrap();
        let after = scene
            .models()
            .iter()
            .map(|model| model.transform)
            .collect::<Vec<_>>();
        for axis in 0..3 {
            assert!(
                (after[0].position[axis] - before[0].position[axis] - [5.0, -2.0, 7.0][axis]).abs()
                    < 0.0001
            );
            assert!(
                (after[1].position[axis] - before[1].position[axis] - [5.0, -2.0, 7.0][axis]).abs()
                    < 0.0001
            );
        }
        let support_after = scene.model(first).unwrap().world_supports()[0].position;
        assert_vec3_near(
            support_after,
            [
                support_before[0] + 5.0,
                support_before[1] - 2.0,
                support_before[2] + 7.0,
            ],
        );
        assert!(scene.undo());
        assert_eq!(
            scene
                .models()
                .iter()
                .map(|model| model.transform)
                .collect::<Vec<_>>(),
            before
        );
        assert_eq!(scene.model(first).unwrap().supports[0].id, support.unwrap());
        assert_vec3_near(
            scene.model(first).unwrap().world_supports()[0].position,
            support_before,
        );
        assert!(scene.redo());
        assert_eq!(
            scene
                .models()
                .iter()
                .map(|model| model.transform)
                .collect::<Vec<_>>(),
            after
        );
    }

    #[test]
    fn group_rotate_scale_and_mirror_preserve_formation_and_undo_atomically() {
        for operation in ["rotate", "scale", "mirror"] {
            let mut scene = Scene::default();
            let first = add_cube(&mut scene, "First");
            let second = add_cube(&mut scene, "Second");
            let mut second_transform = scene.model(second).unwrap().transform;
            second_transform.position[0] += 20.0;
            scene.set_transform(second, second_transform).unwrap();
            scene.select(first);
            scene.toggle_selected(second);
            let before: Vec<_> = scene.models().iter().map(|model| model.transform).collect();
            let pivot = scene.selection_pivot();
            let mut target = scene.model(second).unwrap().transform;
            match operation {
                "rotate" => target.rotation_deg[2] += 90.0,
                "scale" => target.scale_percent = [200.0; 3],
                "mirror" => target.scale_percent[0] = -target.scale_percent[0],
                _ => unreachable!(),
            }
            scene.set_active_transform(second, target).unwrap();
            let after: Vec<_> = scene.models().iter().map(|model| model.transform).collect();
            assert_ne!(before, after, "{operation}");
            match operation {
                "rotate" => {
                    assert!(after
                        .iter()
                        .all(|transform| transform.rotation_deg[2] == 90.0));
                    assert!((after[0].position[1] - (pivot[1] - 10.0)).abs() < 0.0001);
                }
                "scale" => {
                    assert!(after
                        .iter()
                        .all(|transform| transform.scale_percent == [200.0; 3]));
                    assert!(
                        (after[0].position[0] - (2.0 * before[0].position[0] - pivot[0])).abs()
                            < 0.0001
                    );
                }
                "mirror" => {
                    assert!(after
                        .iter()
                        .all(|transform| transform.scale_percent[0] == -100.0));
                    assert!(
                        (after[0].position[0] - (2.0 * pivot[0] - before[0].position[0])).abs()
                            < 0.0001
                    );
                }
                _ => unreachable!(),
            }
            assert!(scene.undo(), "{operation}");
            assert_eq!(
                scene
                    .models()
                    .iter()
                    .map(|model| model.transform)
                    .collect::<Vec<_>>(),
                before
            );
            assert!(scene.redo(), "{operation}");
            assert_eq!(
                scene
                    .models()
                    .iter()
                    .map(|model| model.transform)
                    .collect::<Vec<_>>(),
                after
            );
        }
    }

    #[test]
    fn group_duplicate_and_delete_each_restore_models_and_selection_in_one_step() {
        let mut scene = Scene::default();
        let first = add_cube(&mut scene, "First");
        let second = add_cube(&mut scene, "Second");
        scene.select(first);
        scene.toggle_selected(second);
        let duplicates = scene.duplicate_selection();
        assert_eq!(duplicates.len(), 2);
        assert_eq!(scene.models().len(), 4);
        assert_eq!(
            scene.selected_ids().iter().copied().collect::<Vec<_>>(),
            duplicates
        );
        assert_eq!(scene.selected(), duplicates.last().copied());
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 2);
        assert_eq!(
            scene.selected_ids().iter().copied().collect::<Vec<_>>(),
            vec![first, second]
        );
        assert!(scene.redo());
        assert_eq!(scene.models().len(), 4);
        assert!(scene.remove_selection());
        assert_eq!(scene.models().len(), 2);
        assert_eq!(
            scene
                .models()
                .iter()
                .map(|model| model.id)
                .collect::<Vec<_>>(),
            vec![first, second]
        );
        assert_eq!(scene.selected(), Some(second));
        assert_eq!(scene.selected_count(), 1);
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 4);
        assert_eq!(
            scene.selected_ids().iter().copied().collect::<Vec<_>>(),
            duplicates
        );
        scene.select(first);
        scene.select_range(*duplicates.last().unwrap(), false);
        assert!(scene.remove_selection());
        assert!(scene.models().is_empty());
        assert_eq!(scene.selected(), None);
        assert!(scene.selected_ids().is_empty());
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 4);
        assert_eq!(scene.selected_count(), 4);
    }

    #[test]
    fn label_add_remove_and_mesh_replacement_are_undoable() {
        let mut scene = Scene::default();
        let id = scene.add_model(
            "Cube".into(),
            None,
            Arc::new(
                lumislice_slice::stl::load_stl(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl"),
                )
                .unwrap(),
            ),
            [100.0, 100.0],
        );
        let original = scene.model(id).unwrap().mesh.clone();
        let label = scene
            .add_label(
                id,
                LabelOptions {
                    text: "Деталь 01".into(),
                    height_mm: 2.0,
                    depth_mm: 0.4,
                    ..LabelOptions::default()
                },
            )
            .unwrap();
        assert_eq!(scene.model(id).unwrap().labels.len(), 1);
        assert_ne!(scene.model(id).unwrap().mesh.tris, original.tris);
        assert!(scene.undo());
        assert!(scene.model(id).unwrap().labels.is_empty());
        assert_eq!(scene.model(id).unwrap().mesh.tris, original.tris);
        assert!(scene.redo());
        assert_eq!(scene.model(id).unwrap().labels[0].id, label);
        assert!(scene.remove_label(id, label).unwrap());
        assert_eq!(scene.model(id).unwrap().mesh.tris, original.tris);
        assert!(scene.undo());
        assert_eq!(scene.model(id).unwrap().labels.len(), 1);
        let labeled = scene.model(id).unwrap().mesh.clone();
        assert!(scene.replace_mesh(id, original.clone()));
        assert!(scene.model(id).unwrap().mesh.tris.len() >= labeled.tris.len());
        assert_eq!(scene.model(id).unwrap().labels.len(), 1);
        assert!(scene.undo());
        assert_eq!(scene.model(id).unwrap().mesh.tris, labeled.tris);
        let scaled_base = transform_mesh(
            &original,
            Transform {
                scale_percent: [200.0; 3],
                ..Transform::default()
            },
        );
        assert!(scene.replace_mesh(id, Arc::new(scaled_base)));
        assert_eq!(scene.model(id).unwrap().labels.len(), 1);
        assert!((scene.model(id).unwrap().labels[0].transform.origin[2] - 20.0).abs() < 0.0001);
        assert!(scene.undo());
        assert_eq!(scene.model(id).unwrap().mesh.tris, labeled.tris);
    }

    #[test]
    fn hide_select_all_and_unhide_only_address_visible_models() {
        let mut scene = Scene::default();
        let first = scene.add_model("First".into(), None, cube(), [100.0, 100.0]);
        let second = scene.add_model("Second".into(), None, cube(), [100.0, 100.0]);
        scene.select(first);
        assert!(scene.hide_selected());
        assert!(scene.model(first).unwrap().hidden);
        assert_eq!(scene.selected(), Some(second));
        assert_eq!(scene.selected_count(), 1);
        assert!(scene.select_all());
        assert_eq!(
            scene.selected_ids().iter().copied().collect::<Vec<_>>(),
            vec![second]
        );
        assert!(scene.has_hidden());
        assert!(scene.unhide_all());
        assert!(scene.select_all());
        assert_eq!(scene.selected_count(), 2);
        assert!(!scene.has_hidden());
    }
}
