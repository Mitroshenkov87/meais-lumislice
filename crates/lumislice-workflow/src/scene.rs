use lumislice_slice::{Mesh, Vec3};
use lumislice_supports::{ContactPoint, SupportLevel};
use std::path::PathBuf;
use std::sync::Arc;

pub type ModelId = u64;
pub type SupportId = u64;

const LAYOUT_MARGIN_MM: f32 = 2.0;
const LAYOUT_GAP_MM: f32 = 2.0;
const BOUNDS_EPSILON_MM: f32 = 0.0001;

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
}

#[derive(Clone, Debug)]
pub struct SceneModel {
    pub id: ModelId,
    pub name: String,
    pub source: Option<PathBuf>,
    pub mesh: Arc<Mesh>,
    pub transform: Transform,
    pub supports: Vec<SceneSupport>,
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

    #[cfg(test)]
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
enum Action {
    Add {
        model: SceneModel,
        index: usize,
    },
    Remove {
        model: SceneModel,
        index: usize,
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
    SetSupports {
        id: ModelId,
        before: Vec<SceneSupport>,
        after: Vec<SceneSupport>,
        moved_support: Option<SupportId>,
    },
    ReplaceModels {
        before: Vec<SceneModel>,
        after: Vec<SceneModel>,
        selected: ModelId,
    },
}

#[derive(Clone, Debug)]
struct HistoryEntry {
    action: Action,
    selected_before: Option<ModelId>,
    selected_after: Option<ModelId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GeometryEditReport {
    pub models_removed: usize,
    pub models_added: usize,
    pub supports_preserved: usize,
    pub supports_removed: usize,
}

#[derive(Debug, Default)]
pub struct Scene {
    models: Vec<SceneModel>,
    selected: Option<ModelId>,
    next_id: ModelId,
    next_support_id: SupportId,
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
}

impl Scene {
    pub fn models(&self) -> &[SceneModel] {
        &self.models
    }

    pub fn selected(&self) -> Option<ModelId> {
        self.selected
    }

    pub fn selected_model(&self) -> Option<&SceneModel> {
        self.model(self.selected?)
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
        true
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
            mesh,
            transform: Transform {
                position: [plate[0] * 0.5, plate[1] * 0.5, 0.0],
                ..Transform::default()
            },
            supports: Vec::new(),
        };
        let index = self.models.len();
        self.execute(Action::Add { model, index });
        id
    }

    pub fn duplicate_selected(&mut self) -> Option<ModelId> {
        let source = self.selected_model()?.clone();
        let id = self.allocate_id();
        let mut model = source;
        model.id = id;
        model.name = format!("{} #{}", model.name, id);
        model.transform.position[0] += 10.0;
        model.transform.position[1] += 10.0;
        for support in &mut model.supports {
            support.id = self.allocate_support_id();
        }
        let index = self.models.len();
        self.execute(Action::Add { model, index });
        Some(id)
    }

    pub fn remove_selected(&mut self) -> bool {
        let Some(id) = self.selected else {
            return false;
        };
        let Some(index) = self.models.iter().position(|model| model.id == id) else {
            return false;
        };
        let model = self.models[index].clone();
        self.execute(Action::Remove { model, index });
        true
    }

    pub fn replace_mesh(&mut self, id: ModelId, mesh: Arc<Mesh>) -> bool {
        if self.model(id).is_none() {
            return false;
        }
        let mut models = self.models.clone();
        if let Some(model) = models.iter_mut().find(|model| model.id == id) {
            model.mesh = mesh;
            model.source = None;
        }
        self.replace_models_undoable(models, Some(id)).is_ok()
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
                mesh: Arc::new(mesh),
                transform: Transform {
                    position: [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]],
                    ..Transform::default()
                },
                supports,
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

    pub fn add_support(
        &mut self,
        id: ModelId,
        position: Vec3,
        level: SupportLevel,
    ) -> Option<SupportId> {
        if !position.iter().all(|value| value.is_finite()) {
            return None;
        }
        let model = self.model(id)?;
        let mut supports = model.supports.clone();
        let support_id = self.allocate_support_id();
        supports.push(SceneSupport {
            id: support_id,
            position,
            level,
            origin: SupportOrigin::Manual,
        });
        self.set_supports(id, supports, None);
        Some(support_id)
    }

    pub fn remove_support(&mut self, id: ModelId, support_id: SupportId) -> bool {
        let Some(model) = self.model(id) else {
            return false;
        };
        let mut supports = model.supports.clone();
        let previous_len = supports.len();
        supports.retain(|support| support.id != support_id);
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
        let selected = self.selected;
        self.undo.push(HistoryEntry {
            action: Action::SetSupports {
                id,
                before,
                after,
                moved_support,
            },
            selected_before: selected,
            selected_after: selected,
        });
        self.redo.clear();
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
            if let Some(entry) = self.undo.last_mut() {
                if let Action::SetTransform {
                    id: previous_id,
                    after,
                    ..
                } = &mut entry.action
                {
                    if *previous_id == id {
                        *after = transform;
                        entry.selected_after = self.selected;
                        return Ok(());
                    }
                }
            }
        }
        let selected = self.selected;
        self.undo.push(HistoryEntry {
            action: Action::SetTransform {
                id,
                before,
                after: transform,
            },
            selected_before: selected,
            selected_after: selected,
        });
        Ok(())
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
        self.set_transform(id, transform)?;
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
        self.set_transform(id, transform)?;
        Ok(true)
    }

    /// Turns the selected model to the best print orientation (see
    /// [`crate::orient`]), keeps it centred where it was and drops it on the
    /// plate. Returns the chosen orientation, or `None` without a selection.
    pub fn auto_orient_selected(
        &mut self,
        build_volume_mm: Option<[f32; 3]>,
    ) -> Result<Option<crate::orient::Orientation>, String> {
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
            ..crate::orient::OrientOptions::default()
        };
        let Some(orientation) = crate::orient::best_orientation(&scaled, &options) else {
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
    ) -> Result<(), String> {
        let mut model_ids = std::collections::HashSet::new();
        let mut support_ids = std::collections::HashSet::new();
        let mut next_id = 0;
        let mut next_support_id = 0;
        for model in &models {
            if model.id == 0 || !model_ids.insert(model.id) {
                return Err("Project model IDs must be unique and greater than zero".into());
            }
            model.transform.validate()?;
            if model.mesh.tris.is_empty()
                || model
                    .mesh
                    .tris
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|coordinate| !coordinate.is_finite())
            {
                return Err(format!("{} has invalid mesh data", model.name));
            }
            for support in &model.supports {
                if support.id == 0
                    || !support_ids.insert(support.id)
                    || !support.position.iter().all(|value| value.is_finite())
                {
                    return Err("Project support IDs and positions are invalid".into());
                }
                next_support_id = next_support_id.max(support.id);
            }
            next_id = next_id.max(model.id);
        }
        if selected.is_some_and(|id| !model_ids.contains(&id)) {
            return Err("The selected project model does not exist".into());
        }
        self.models = models;
        self.selected = selected.or_else(|| self.models.first().map(|model| model.id));
        self.next_id = next_id;
        self.next_support_id = next_support_id;
        self.undo.clear();
        self.redo.clear();
        Ok(())
    }

    pub fn auto_arrange(&mut self, plate: [f32; 2]) -> Result<(), String> {
        if !plate
            .iter()
            .all(|dimension| dimension.is_finite() && *dimension > LAYOUT_MARGIN_MM * 2.0)
        {
            return Err("The build plate is too small for automatic layout".into());
        }
        let mut placements = Vec::with_capacity(self.models.len());
        let mut cursor_x = LAYOUT_MARGIN_MM;
        let mut cursor_y = LAYOUT_MARGIN_MM;
        let mut row_depth = 0.0_f32;
        for model in &self.models {
            let (lo, hi) = model.world_bounds();
            let size = [hi[0] - lo[0], hi[1] - lo[1]];
            if !size
                .iter()
                .all(|dimension| dimension.is_finite() && *dimension >= 0.0)
            {
                return Err(format!("{} has invalid bounds", model.name));
            }
            if size[0] + LAYOUT_MARGIN_MM * 2.0 > plate[0] + BOUNDS_EPSILON_MM
                || size[1] + LAYOUT_MARGIN_MM * 2.0 > plate[1] + BOUNDS_EPSILON_MM
            {
                return Err(format!("{} does not fit on the build plate", model.name));
            }
            if cursor_x > LAYOUT_MARGIN_MM
                && cursor_x + size[0] > plate[0] - LAYOUT_MARGIN_MM + BOUNDS_EPSILON_MM
            {
                cursor_x = LAYOUT_MARGIN_MM;
                cursor_y += row_depth + LAYOUT_GAP_MM;
                row_depth = 0.0;
            }
            if cursor_y + size[1] > plate[1] - LAYOUT_MARGIN_MM + BOUNDS_EPSILON_MM {
                return Err("The models do not fit on the build plate together".into());
            }
            let mut transform = model.transform;
            transform.position[0] += cursor_x - lo[0];
            transform.position[1] += cursor_y - lo[1];
            transform.position[2] -= lo[2];
            placements.push((model.id, transform));
            cursor_x += size[0] + LAYOUT_GAP_MM;
            row_depth = row_depth.max(size[1]);
        }
        let before: Vec<_> = self
            .models
            .iter()
            .map(|model| (model.id, model.transform))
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

    pub fn undo(&mut self) -> bool {
        let Some(entry) = self.undo.pop() else {
            return false;
        };
        match &entry.action {
            Action::Add { model, .. } => {
                self.models.retain(|candidate| candidate.id != model.id);
            }
            Action::Remove { model, index } => {
                self.models
                    .insert((*index).min(self.models.len()), model.clone());
            }
            Action::SetTransform { id, before, .. } => {
                if let Some(model) = self.models.iter_mut().find(|model| model.id == *id) {
                    model.transform = *before;
                }
            }
            Action::SetTransforms { before, .. } => self.apply_transforms(before),
            Action::SetSupports { id, before, .. } => self.apply_supports(*id, before),
            Action::ReplaceModels { before, .. } => self.models = before.clone(),
        }
        self.selected = entry.selected_before.filter(|id| self.model(*id).is_some());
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
            Action::Remove { model, .. } => {
                self.models.retain(|candidate| candidate.id != model.id);
            }
            Action::SetTransform { id, after, .. } => {
                if let Some(model) = self.models.iter_mut().find(|model| model.id == *id) {
                    model.transform = *after;
                }
            }
            Action::SetTransforms { after, .. } => self.apply_transforms(after),
            Action::SetSupports { id, after, .. } => self.apply_supports(*id, after),
            Action::ReplaceModels { after, .. } => self.models = after.clone(),
        }
        self.selected = entry.selected_after.filter(|id| self.model(*id).is_some());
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
        let selected_before = self.selected;
        match &action {
            Action::Add { model, index } => {
                self.models
                    .insert((*index).min(self.models.len()), model.clone());
                self.selected = Some(model.id);
            }
            Action::Remove { model, index } => {
                self.models.retain(|candidate| candidate.id != model.id);
                if self.selected == Some(model.id) {
                    self.selected = self
                        .models
                        .get(*index)
                        .or_else(|| self.models.get(index.saturating_sub(1)))
                        .map(|model| model.id);
                }
            }
            Action::SetTransforms { after, .. } => self.apply_transforms(after),
            Action::ReplaceModels {
                after, selected, ..
            } => {
                self.models = after.clone();
                self.selected = Some(*selected);
            }
            Action::SetTransform { .. } | Action::SetSupports { .. } => unreachable!(),
        }
        self.undo.push(HistoryEntry {
            action,
            selected_before,
            selected_after: self.selected,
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
}
