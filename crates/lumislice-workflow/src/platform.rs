use crate::print_settings::ProjectPrintProfile;
use crate::project::HollowingSettings;
use crate::scene::Scene;
use lumislice_core::{PrintEstimate, PrintJob, Printer};
use lumislice_supports::{SupportLevel, SupportStructure};
use std::sync::Arc;

pub type PlatformId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlatformRevision {
    pub id: PlatformId,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceCompletion {
    Applied,
    Stale,
    Missing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PreparationSettings {
    pub hollowing: HollowingSettings,
    pub target_height_mm: f32,
    pub prepare_hollow: bool,
    pub thickness_threshold_mm: f32,
    pub drain_center: [f32; 3],
    pub drain_direction: [f32; 3],
    pub drain_length_mm: f32,
}

impl Default for PreparationSettings {
    fn default() -> Self {
        Self {
            hollowing: HollowingSettings {
                wall_thickness_mm: 2.0,
                drain: true,
                drain_diameter_mm: 5.0,
                infill_density_percent: 30.0,
            },
            target_height_mm: 100.0,
            prepare_hollow: false,
            thickness_threshold_mm: 1.0,
            drain_center: [0.0; 3],
            drain_direction: [1.0, 0.0, 0.0],
            drain_length_mm: 10.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlatformSupportSettings {
    pub level: SupportLevel,
    pub structure: SupportStructure,
    pub crosslinks: bool,
    pub manual: bool,
}

impl Default for PlatformSupportSettings {
    fn default() -> Self {
        Self {
            level: SupportLevel::Medium,
            structure: SupportStructure::Branches,
            crosslinks: true,
            manual: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Platform {
    pub id: PlatformId,
    pub name: String,
    pub scene: Scene,
    pub printer: Printer,
    pub print_profile: ProjectPrintProfile,
    pub preparation: PreparationSettings,
    pub supports: PlatformSupportSettings,
    pub slice_active_only: bool,
    pub revision: u64,
    pub saved_revision: u64,
    pub job: Option<Arc<PrintJob>>,
    pub job_is_imported: bool,
    pub job_format: Option<crate::engine::OutputFormat>,
    pub parameter_jobs: Vec<crate::engine::ParameterJob>,
    pub selected_parameter_job: usize,
    pub estimate_job: Option<PrintJob>,
    pub estimate: Option<PrintEstimate>,
}

impl Platform {
    pub fn new(
        id: PlatformId,
        name: String,
        printer: Printer,
        print_profile: ProjectPrintProfile,
    ) -> Self {
        Self {
            id,
            name,
            scene: Scene::default(),
            printer,
            print_profile,
            preparation: PreparationSettings::default(),
            supports: PlatformSupportSettings::default(),
            slice_active_only: false,
            revision: 0,
            saved_revision: 0,
            job: None,
            job_is_imported: false,
            job_format: None,
            parameter_jobs: Vec::new(),
            selected_parameter_job: 0,
            estimate_job: None,
            estimate: None,
        }
    }

    pub fn key(&self) -> PlatformRevision {
        PlatformRevision {
            id: self.id,
            revision: self.revision,
        }
    }

    pub fn invalidate_job(&mut self) {
        self.job = None;
        self.job_is_imported = false;
        self.job_format = None;
        self.parameter_jobs.clear();
        self.selected_parameter_job = 0;
        self.estimate_job = None;
        self.estimate = None;
        self.revision = self.revision.wrapping_add(1);
    }

    fn accept_slice(
        &mut self,
        revision: u64,
        jobs: Vec<crate::engine::ParameterJob>,
        format: crate::engine::OutputFormat,
    ) -> bool {
        if self.revision != revision || jobs.is_empty() {
            return false;
        }
        self.estimate = Some(PrintEstimate::from_job(&jobs[0].job));
        self.estimate_job = None;
        self.job = Some(jobs[0].job.clone());
        self.job_is_imported = false;
        self.job_format = Some(format);
        self.parameter_jobs = jobs;
        self.selected_parameter_job = 0;
        true
    }

    fn duplicate(&self, id: PlatformId, name: String) -> Self {
        let mut duplicate = self.clone();
        duplicate.id = id;
        duplicate.name = name;
        duplicate
    }
}

#[derive(Clone, Debug)]
pub struct Platforms {
    platforms: Vec<Platform>,
    active: PlatformId,
    next_id: PlatformId,
    revision: u64,
    saved_revision: u64,
}

impl Platforms {
    pub fn new(platform: Platform) -> Self {
        let active = platform.id;
        let next_id = platform.id;
        Self {
            platforms: vec![platform],
            active,
            next_id,
            revision: 0,
            saved_revision: 0,
        }
    }

    pub fn from_parts(mut platforms: Vec<Platform>, active: PlatformId) -> Result<Self, String> {
        if platforms.is_empty() {
            return Err("A project must contain at least one platform".into());
        }
        let mut ids = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        let mut next_id = 0;
        for platform in &mut platforms {
            if platform.id == 0 || !ids.insert(platform.id) {
                return Err("Platform IDs must be unique and greater than zero".into());
            }
            let name = validate_name(&platform.name)?;
            if !names.insert(name.clone()) {
                return Err("Platform names must be unique".into());
            }
            platform.name = name;
            next_id = next_id.max(platform.id);
        }
        if !ids.contains(&active) {
            return Err("The active platform does not exist".into());
        }
        Ok(Self {
            platforms,
            active,
            next_id,
            revision: 0,
            saved_revision: 0,
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = &Platform> {
        self.platforms.iter()
    }

    pub fn len(&self) -> usize {
        self.platforms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.platforms.is_empty()
    }

    pub fn active_id(&self) -> PlatformId {
        self.active
    }

    pub fn active(&self) -> &Platform {
        self.get(self.active).expect("active platform must exist")
    }

    pub fn active_mut(&mut self) -> &mut Platform {
        let active = self.active;
        self.get_mut(active).expect("active platform must exist")
    }

    pub fn get(&self, id: PlatformId) -> Option<&Platform> {
        self.platforms.iter().find(|platform| platform.id == id)
    }

    pub fn get_mut(&mut self, id: PlatformId) -> Option<&mut Platform> {
        self.platforms.iter_mut().find(|platform| platform.id == id)
    }

    pub fn switch(&mut self, id: PlatformId) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        self.active = id;
        true
    }

    pub fn select(&mut self, selector: &str) -> bool {
        let selector = selector.trim();
        if let Ok(id) = selector.parse::<PlatformId>() {
            if self.get(id).is_some() {
                return self.switch(id);
            }
        }
        let id = self
            .platforms
            .iter()
            .find(|platform| platform.name == selector)
            .map(|platform| platform.id);
        id.is_some_and(|id| self.switch(id))
    }

    pub fn add(
        &mut self,
        name: String,
        printer: Printer,
        print_profile: ProjectPrintProfile,
    ) -> PlatformId {
        let id = self.allocate_id();
        let name = self.unique_name(&name);
        self.platforms
            .push(Platform::new(id, name, printer, print_profile));
        self.active = id;
        self.changed();
        id
    }

    pub fn duplicate_active(&mut self) -> PlatformId {
        let id = self.allocate_id();
        let name = self.unique_name(&format!("{} copy", self.active().name));
        let duplicate = self.active().duplicate(id, name);
        self.platforms.push(duplicate);
        self.active = id;
        self.changed();
        id
    }

    pub fn rename(&mut self, id: PlatformId, name: &str) -> Result<bool, String> {
        let name = validate_name(name)?;
        let Some(platform) = self.get_mut(id) else {
            return Ok(false);
        };
        if platform.name == name {
            return Ok(false);
        }
        if self
            .platforms
            .iter()
            .any(|platform| platform.id != id && platform.name == name)
        {
            return Err("Platform names must be unique".into());
        }
        let platform = self.get_mut(id).expect("platform was found");
        platform.name = name;
        self.changed();
        Ok(true)
    }

    pub fn delete(&mut self, id: PlatformId) -> bool {
        if self.platforms.len() == 1 {
            return false;
        }
        let Some(index) = self.platforms.iter().position(|platform| platform.id == id) else {
            return false;
        };
        self.platforms.remove(index);
        if self.active == id {
            self.active = self.platforms[index.min(self.platforms.len() - 1)].id;
        }
        self.changed();
        true
    }

    pub fn complete_slice(&mut self, key: PlatformRevision, job: PrintJob) -> SliceCompletion {
        let Some(platform) = self.get_mut(key.id) else {
            return SliceCompletion::Missing;
        };
        let format = crate::engine::OutputFormat::native(&platform.printer);
        let job = crate::engine::ParameterJob {
            name: "Print job".into(),
            model_ids: Vec::new(),
            job: Arc::new(job),
        };
        if platform.accept_slice(key.revision, vec![job], format) {
            SliceCompletion::Applied
        } else {
            SliceCompletion::Stale
        }
    }

    pub fn complete_parameter_slice(
        &mut self,
        key: PlatformRevision,
        jobs: Vec<crate::engine::ParameterJob>,
        format: crate::engine::OutputFormat,
    ) -> SliceCompletion {
        let Some(platform) = self.get_mut(key.id) else {
            return SliceCompletion::Missing;
        };
        if platform.accept_slice(key.revision, jobs, format) {
            SliceCompletion::Applied
        } else {
            SliceCompletion::Stale
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
            || self
                .platforms
                .iter()
                .any(|platform| platform.revision != platform.saved_revision)
    }

    pub fn mark_saved(&mut self) {
        self.saved_revision = self.revision;
        for platform in &mut self.platforms {
            platform.saved_revision = platform.revision;
        }
    }

    fn unique_name(&self, base: &str) -> String {
        let base = validate_name(base).unwrap_or_else(|_| "Platform".into());
        if self.platforms.iter().all(|platform| platform.name != base) {
            return base;
        }
        for serial in 2_u64.. {
            let suffix = format!(" {serial}");
            let prefix_len = 80_usize.saturating_sub(suffix.chars().count());
            let prefix: String = base.chars().take(prefix_len).collect();
            let candidate = format!("{prefix}{suffix}");
            if self
                .platforms
                .iter()
                .all(|platform| platform.name != candidate)
            {
                return candidate;
            }
        }
        unreachable!()
    }

    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    fn allocate_id(&mut self) -> PlatformId {
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }
        while self.get(self.next_id).is_some() {
            self.next_id = self.next_id.wrapping_add(1);
            if self.next_id == 0 {
                self.next_id = 1;
            }
        }
        self.next_id
    }
}

fn validate_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Platform name must not be empty".into());
    }
    if name.chars().count() > 80 {
        return Err("Platform name must contain at most 80 characters".into());
    }
    Ok(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::print_settings::PrintSettings;
    use lumislice_core::{Layer, LayerImage, LayerParams, PrinterDatabase};

    fn printer() -> Printer {
        PrinterDatabase::built_in()
            .unwrap()
            .get("elegoo-mars-3-pro")
            .unwrap()
            .clone()
    }

    fn collection() -> Platforms {
        let printer = printer();
        let profile = ProjectPrintProfile::from_parts(
            &printer,
            None,
            PrintSettings::from_profiles(&printer, None),
        );
        Platforms::new(Platform::new(1, "Platform 1".into(), printer, profile))
    }

    fn job(exposure_s: f32) -> PrintJob {
        let printer = printer();
        let mut settings = PrintSettings::from_profiles(&printer, None);
        settings.exposure_s = exposure_s;
        PrintJob {
            machine_name: printer.full_name(),
            resolution: (2, 2),
            display_mm: (20.0, 20.0),
            machine_z_mm: 20.0,
            layer_height_mm: 0.05,
            bottom_layers: 0,
            bottom: settings.bottom_params(),
            normal: settings.normal_params(),
            transition_layers: 0,
            anti_alias_level: 1,
            blur_level: 0,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 20.0,
            support_volume_ml: 0.0,
            modified_timestamp_minutes: 0,
            layers: vec![Layer {
                image: LayerImage {
                    width: 2,
                    height: 2,
                    pixels: vec![255; 4].into(),
                },
                z_mm: 0.05,
                params: LayerParams {
                    exposure_s,
                    ..settings.normal_params()
                },
            }],
        }
    }

    #[test]
    fn add_duplicate_rename_delete_and_switch_keep_stable_ids() {
        let mut platforms = collection();
        let first = platforms.active_id();
        platforms.active_mut().revision = 4;
        let second = platforms.add(
            "Second".into(),
            printer(),
            platforms.active().print_profile.clone(),
        );
        assert_ne!(first, second);
        let third = platforms.duplicate_active();
        assert_ne!(second, third);
        assert_eq!(platforms.active().revision, 0);
        assert!(platforms.switch(first));
        assert_eq!(platforms.active().revision, 4);
        platforms.rename(second, "  Renamed  ").unwrap();
        assert_eq!(platforms.get(second).unwrap().name, "Renamed");
        assert!(!platforms.switch(u64::MAX));
        assert!(platforms.select("Renamed"));
        assert_eq!(platforms.active_id(), second);
        assert!(platforms.delete(second));
        assert_ne!(platforms.active_id(), second);
        assert!(platforms.get(second).is_none());
        assert!(platforms.delete(third));
        assert!(!platforms.delete(first));
        assert_eq!(platforms.len(), 1);
        assert!(platforms.is_dirty());
        platforms.mark_saved();
        assert!(!platforms.is_dirty());
    }

    #[test]
    fn duplicate_has_independent_scene_settings_and_revision() {
        let mut platforms = collection();
        platforms.active_mut().revision = 7;
        platforms.active_mut().supports.level = SupportLevel::Heavy;
        platforms.active_mut().scene.add_model(
            "Cube".into(),
            None,
            Arc::new(lumislice_slice::Mesh {
                tris: vec![[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]],
            }),
            [30.0, 30.0],
        );
        let duplicate = platforms.duplicate_active();
        assert_eq!(platforms.active().revision, 7);
        let original_transform = platforms.get(1).unwrap().scene.models()[0].transform;
        let mut changed = original_transform;
        changed.position[0] += 5.0;
        let id = platforms.active().scene.models()[0].id;
        platforms
            .active_mut()
            .scene
            .set_transform(id, changed)
            .unwrap();
        platforms.active_mut().invalidate_job();
        platforms.active_mut().supports.level = SupportLevel::Light;
        assert_eq!(platforms.get(1).unwrap().revision, 7);
        assert_eq!(
            platforms.get(1).unwrap().scene.models()[0].transform,
            original_transform
        );
        assert_eq!(platforms.active().scene.models()[0].transform, changed);
        assert_eq!(
            platforms.get(1).unwrap().supports.level,
            SupportLevel::Heavy
        );
        assert_eq!(platforms.get(duplicate).unwrap().revision, 8);
    }

    #[test]
    fn slicing_results_route_by_id_and_reject_stale_or_deleted_platforms() {
        let mut platforms = collection();
        let second = platforms.add(
            "Second".into(),
            printer(),
            platforms.active().print_profile.clone(),
        );
        let first_key = platforms.get(1).unwrap().key();
        let second_key = platforms.get(second).unwrap().key();
        assert_eq!(
            platforms.complete_slice(second_key, job(4.0)),
            SliceCompletion::Applied
        );
        assert!(platforms.get(1).unwrap().job.is_none());
        assert_eq!(
            platforms.get(second).unwrap().job.as_ref().unwrap().layers[0]
                .params
                .exposure_s,
            4.0
        );
        assert_eq!(
            platforms
                .get(second)
                .unwrap()
                .estimate
                .as_ref()
                .unwrap()
                .layer_count,
            1
        );
        assert_eq!(
            platforms.complete_slice(first_key, job(7.0)),
            SliceCompletion::Applied
        );
        assert_eq!(
            platforms.complete_slice(second_key, job(9.0)),
            SliceCompletion::Applied
        );
        let stale = PlatformRevision {
            id: second,
            revision: second_key.revision.wrapping_add(1),
        };
        assert_eq!(
            platforms.complete_slice(stale, job(12.0)),
            SliceCompletion::Stale
        );
        assert_eq!(
            platforms.get(second).unwrap().job.as_ref().unwrap().layers[0]
                .params
                .exposure_s,
            9.0
        );
        assert!(platforms.delete(second));
        assert_eq!(
            platforms.complete_slice(second_key, job(15.0)),
            SliceCompletion::Missing
        );
    }

    #[test]
    fn names_and_active_selection_are_validated() {
        let mut platforms = collection();
        assert!(platforms.rename(1, " ").is_err());
        assert!(platforms.rename(1, &"x".repeat(81)).is_err());
        let profile = platforms.active().print_profile.clone();
        let second = platforms.add("Platform 1".into(), printer(), profile);
        assert_eq!(platforms.get(second).unwrap().name, "Platform 1 2");
        assert!(platforms.rename(1, "Platform 1 2").is_err());
        assert!(platforms.select("1"));
        assert!(Platforms::from_parts(Vec::new(), 1).is_err());
        assert!(Platforms::from_parts(vec![platforms.active().clone()], 2).is_err());
    }
}
