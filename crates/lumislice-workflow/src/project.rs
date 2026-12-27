use crate::labels::ModelLabel;
use crate::platform::{
    Platform, PlatformId, PlatformSupportSettings, Platforms, PreparationSettings,
};
use crate::print_settings::{PrintSettings, ProjectPrintProfile};
use crate::scene::{ModelId, Scene, SceneModel, SceneSupport, SupportId, SupportOrigin, Transform};
use lumislice_core::{Printer, PrinterDatabase};
use lumislice_slice::{Mesh, Vec3};
use lumislice_supports::{SupportLevel, SupportStructure};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub const FORMAT_VERSION: u32 = 2;
pub const LEGACY_FORMAT_VERSION: u32 = 1;
const MANIFEST_NAME: &str = "project.json";
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MESH_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HollowingSettings {
    pub wall_thickness_mm: f32,
    pub drain: bool,
    pub drain_diameter_mm: f32,
    #[serde(default)]
    pub infill_density_percent: f32,
    #[serde(default)]
    pub infill_pattern: lumislice_core::LatticePattern,
    #[serde(default)]
    pub infill_cell_size_mm: f32,
}

impl Default for HollowingSettings {
    fn default() -> Self {
        Self {
            wall_thickness_mm: 2.0,
            drain: true,
            drain_diameter_mm: 5.0,
            infill_density_percent: 0.0,
            infill_pattern: lumislice_core::LatticePattern::ThreeAxis,
            infill_cell_size_mm: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DrainRecipe {
    pub center_mm: Vec3,
    pub direction_xyz: Vec3,
    pub diameter_mm: f32,
    pub length_mm: f32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HollowingRecipe {
    pub settings: HollowingSettings,
    #[serde(default)]
    pub drains: Vec<DrainRecipe>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SupportProfile {
    Light,
    Medium,
    Heavy,
}

impl From<SupportLevel> for SupportProfile {
    fn from(level: SupportLevel) -> Self {
        match level {
            SupportLevel::Light => Self::Light,
            SupportLevel::Medium => Self::Medium,
            SupportLevel::Heavy => Self::Heavy,
        }
    }
}

impl From<SupportProfile> for SupportLevel {
    fn from(level: SupportProfile) -> Self {
        match level {
            SupportProfile::Light => SupportLevel::Light,
            SupportProfile::Medium => SupportLevel::Medium,
            SupportProfile::Heavy => SupportLevel::Heavy,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SupportStructureProfile {
    #[default]
    Pillars,
    Branches,
    Tree,
}

impl From<SupportStructure> for SupportStructureProfile {
    fn from(structure: SupportStructure) -> Self {
        match structure {
            SupportStructure::Pillars => Self::Pillars,
            SupportStructure::Branches => Self::Branches,
            SupportStructure::Tree => Self::Tree,
        }
    }
}

impl From<SupportStructureProfile> for SupportStructure {
    fn from(structure: SupportStructureProfile) -> Self {
        match structure {
            SupportStructureProfile::Pillars => SupportStructure::Pillars,
            SupportStructureProfile::Branches => SupportStructure::Branches,
            SupportStructureProfile::Tree => SupportStructure::Tree,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum ProjectSupportOrigin {
    Auto,
    Manual,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProjectTransform {
    position: Vec3,
    rotation_deg: Vec3,
    scale_percent: Vec3,
}

impl From<Transform> for ProjectTransform {
    fn from(transform: Transform) -> Self {
        Self {
            position: transform.position,
            rotation_deg: transform.rotation_deg,
            scale_percent: transform.scale_percent,
        }
    }
}

impl From<ProjectTransform> for Transform {
    fn from(transform: ProjectTransform) -> Self {
        Self {
            position: transform.position,
            rotation_deg: transform.rotation_deg,
            scale_percent: transform.scale_percent,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProjectSupport {
    id: SupportId,
    position: Vec3,
    level: SupportProfile,
    origin: ProjectSupportOrigin,
    #[serde(default)]
    parameters: Option<lumislice_supports::SupportProfile>,
    #[serde(default)]
    link_to: Option<SupportId>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProjectModel {
    id: ModelId,
    name: String,
    source: Option<PathBuf>,
    mesh: String,
    #[serde(default)]
    label_base_mesh: Option<String>,
    #[serde(default)]
    preparation_base_mesh: Option<String>,
    #[serde(default)]
    hollowing_recipe: Option<HollowingRecipe>,
    #[serde(default)]
    labels: Vec<ModelLabel>,
    transform: ProjectTransform,
    supports: Vec<ProjectSupport>,
    #[serde(default)]
    support_regions: Vec<crate::support_regions::SupportRegion>,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    stack_spacer: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProjectDocument {
    format_version: u32,
    printer: Printer,
    resin_id: Option<String>,
    print_settings: PrintSettings,
    hollowing: HollowingSettings,
    support_level: SupportProfile,
    #[serde(default)]
    support_structure: SupportStructureProfile,
    #[serde(default)]
    support_parameters: Option<lumislice_supports::SupportProfile>,
    slice_active_only: bool,
    selected_model: Option<ModelId>,
    #[serde(default)]
    selected_models: Vec<ModelId>,
    models: Vec<ProjectModel>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProjectPreparationSettings {
    target_height_mm: f32,
    prepare_hollow: bool,
    thickness_threshold_mm: f32,
    drain_center: Vec3,
    drain_direction: Vec3,
    drain_length_mm: f32,
}

impl From<PreparationSettings> for ProjectPreparationSettings {
    fn from(settings: PreparationSettings) -> Self {
        Self {
            target_height_mm: settings.target_height_mm,
            prepare_hollow: settings.prepare_hollow,
            thickness_threshold_mm: settings.thickness_threshold_mm,
            drain_center: settings.drain_center,
            drain_direction: settings.drain_direction,
            drain_length_mm: settings.drain_length_mm,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProjectPlatform {
    id: PlatformId,
    name: String,
    printer: Printer,
    resin_id: Option<String>,
    print_settings: PrintSettings,
    hollowing: HollowingSettings,
    preparation: ProjectPreparationSettings,
    support_level: SupportProfile,
    support_structure: SupportStructureProfile,
    #[serde(default)]
    support_parameters: Option<lumislice_supports::SupportProfile>,
    crosslinks: bool,
    #[serde(default)]
    manual_supports: bool,
    slice_active_only: bool,
    selected_model: Option<ModelId>,
    #[serde(default)]
    selected_models: Vec<ModelId>,
    models: Vec<ProjectModel>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MultiPlatformDocument {
    format_version: u32,
    active_platform: PlatformId,
    platforms: Vec<ProjectPlatform>,
}

#[derive(Debug)]
pub struct LoadedProject {
    pub platforms: Platforms,
}

impl LoadedProject {
    pub fn active(&self) -> &Platform {
        self.platforms.active()
    }

    pub fn active_mut(&mut self) -> &mut Platform {
        self.platforms.active_mut()
    }

    pub fn select(&mut self, selector: Option<&str>) -> Result<(), String> {
        if let Some(selector) = selector {
            if !self.platforms.select(selector) {
                return Err(format!("unknown project platform: {selector}"));
            }
        }
        Ok(())
    }
}

pub fn is_project_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("lmsproj"))
}

#[allow(clippy::too_many_arguments)]
pub fn save(
    path: &Path,
    scene: &Scene,
    printer: &Printer,
    resin_id: Option<&str>,
    print_settings: &PrintSettings,
    hollowing: HollowingSettings,
    support_level: SupportLevel,
    support_structure: SupportStructure,
    support_parameters: lumislice_supports::SupportProfile,
    slice_active_only: bool,
) -> Result<(), String> {
    print_settings.validate()?;
    support_parameters
        .validate()
        .map_err(|error| error.to_string())?;
    validate_hollowing(hollowing)?;
    validate_scene_recipes(scene)?;
    let models = project_models(scene, "");
    let document = ProjectDocument {
        format_version: LEGACY_FORMAT_VERSION,
        printer: printer.clone(),
        resin_id: resin_id.map(str::to_owned),
        print_settings: print_settings.clone(),
        hollowing,
        support_level: support_level.into(),
        support_structure: support_structure.into(),
        support_parameters: Some(support_parameters),
        slice_active_only,
        selected_model: scene.selected(),
        selected_models: scene.selected_ids().iter().copied().collect(),
        models,
    };
    let meshes = scene_meshes(scene, "");
    write_project(path, &document, &meshes)
}

pub fn save_platforms(path: &Path, platforms: &Platforms) -> Result<(), String> {
    let mut documents = Vec::with_capacity(platforms.len());
    let mut meshes = Vec::new();
    for platform in platforms.iter() {
        validate_platform(platform)?;
        let prefix = format!("platforms/{}/", platform.id);
        documents.push(ProjectPlatform {
            id: platform.id,
            name: platform.name.clone(),
            printer: platform.printer.clone(),
            resin_id: platform.print_profile.resin_id.clone(),
            print_settings: platform.print_profile.settings().clone(),
            hollowing: platform.preparation.hollowing,
            preparation: platform.preparation.clone().into(),
            support_level: platform.supports.level.into(),
            support_structure: platform.supports.structure.into(),
            support_parameters: Some(platform.scene.support_profile()),
            crosslinks: platform.supports.crosslinks,
            manual_supports: platform.supports.manual,
            slice_active_only: platform.slice_active_only,
            selected_model: platform.scene.selected(),
            selected_models: platform.scene.selected_ids().iter().copied().collect(),
            models: project_models(&platform.scene, &prefix),
        });
        meshes.extend(scene_meshes(&platform.scene, &prefix));
    }
    let document = MultiPlatformDocument {
        format_version: FORMAT_VERSION,
        active_platform: platforms.active_id(),
        platforms: documents,
    };
    write_project(path, &document, &meshes)
}

fn validate_platform(platform: &Platform) -> Result<(), String> {
    platform.print_profile.settings().validate()?;
    validate_hollowing(platform.preparation.hollowing)?;
    validate_scene_recipes(&platform.scene)?;
    let preparation = &platform.preparation;
    if !preparation.target_height_mm.is_finite()
        || preparation.target_height_mm <= 0.0
        || !preparation.thickness_threshold_mm.is_finite()
        || preparation.thickness_threshold_mm < 0.0
        || !preparation.drain_length_mm.is_finite()
        || preparation.drain_length_mm <= 0.0
        || !preparation
            .drain_center
            .iter()
            .chain(preparation.drain_direction.iter())
            .all(|value| value.is_finite())
    {
        return Err("Platform preparation settings are invalid".into());
    }
    PrinterDatabase::new(vec![platform.printer.clone()]).map_err(|error| error.to_string())?;
    Ok(())
}

fn project_models(scene: &Scene, prefix: &str) -> Vec<ProjectModel> {
    scene
        .models()
        .iter()
        .map(|model| ProjectModel {
            id: model.id,
            name: model.name.clone(),
            source: model.source.clone(),
            mesh: format!("{prefix}meshes/{:04}.stl", model.id),
            label_base_mesh: (!model.labels.is_empty())
                .then(|| format!("{prefix}meshes/{:04}-base.stl", model.id)),
            preparation_base_mesh: model
                .hollowing_recipe
                .is_some()
                .then(|| format!("{prefix}meshes/{:04}-preparation.stl", model.id)),
            hollowing_recipe: model.hollowing_recipe.clone(),
            labels: model.labels.clone(),
            transform: model.transform.into(),
            hidden: model.hidden,
            stack_spacer: model.stack_spacer,
            support_regions: model.support_regions.clone(),
            supports: model
                .supports
                .iter()
                .map(|support| ProjectSupport {
                    id: support.id,
                    position: support.position,
                    level: support.level.into(),
                    origin: match support.origin {
                        SupportOrigin::Auto => ProjectSupportOrigin::Auto,
                        SupportOrigin::Manual => ProjectSupportOrigin::Manual,
                    },
                    parameters: support.parameters,
                    link_to: support.link_to,
                })
                .collect(),
        })
        .collect()
}

fn scene_meshes(scene: &Scene, prefix: &str) -> Vec<(String, Arc<Mesh>)> {
    scene
        .models()
        .iter()
        .flat_map(|model| {
            let mut meshes = vec![(
                format!("{prefix}meshes/{:04}.stl", model.id),
                model.mesh.clone(),
            )];
            if !model.labels.is_empty() {
                meshes.push((
                    format!("{prefix}meshes/{:04}-base.stl", model.id),
                    model.label_base_mesh.clone(),
                ));
            }
            if model.hollowing_recipe.is_some() {
                meshes.push((
                    format!("{prefix}meshes/{:04}-preparation.stl", model.id),
                    model.preparation_base_mesh.clone(),
                ));
            }
            meshes
        })
        .collect()
}

fn write_project(
    path: &Path,
    document: &impl Serialize,
    meshes: &[(String, Arc<Mesh>)],
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temporary = path.with_extension("lmsproj.tmp");
    let result = write_archive(&temporary, document, meshes);
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
        return result;
    }
    std::fs::rename(temporary, path).map_err(|error| error.to_string())
}

fn write_archive(
    path: &Path,
    document: &impl Serialize,
    meshes: &[(String, Arc<Mesh>)],
) -> Result<(), String> {
    let file = File::create(path).map_err(|error| error.to_string())?;
    let mut archive = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    archive
        .start_file(MANIFEST_NAME, options)
        .map_err(|error| error.to_string())?;
    serde_json::to_writer_pretty(&mut archive, document).map_err(|error| error.to_string())?;
    for (name, mesh) in meshes {
        archive
            .start_file(name, options)
            .map_err(|error| error.to_string())?;
        write_binary_stl(&mut archive, mesh)?;
    }
    archive.finish().map_err(|error| error.to_string())?;
    Ok(())
}

pub fn load(path: &Path) -> Result<LoadedProject, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut archive = ZipArchive::new(file).map_err(|error| error.to_string())?;
    let bytes = {
        let mut manifest = archive
            .by_name(MANIFEST_NAME)
            .map_err(|_| "The project does not contain project.json".to_owned())?;
        let mut bytes = Vec::new();
        manifest
            .by_ref()
            .take(MAX_MANIFEST_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err("The project manifest is too large".into());
        }
        bytes
    };
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    let version = value
        .get("format_version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "The project format version is missing".to_owned())?;
    let version = u32::try_from(version)
        .map_err(|_| format!("Unsupported project format version {version}"))?;
    let platforms = match version {
        LEGACY_FORMAT_VERSION => {
            let document: ProjectDocument =
                serde_json::from_value(value).map_err(|error| error.to_string())?;
            vec![load_legacy_platform(&mut archive, document)?]
        }
        FORMAT_VERSION => {
            let document: MultiPlatformDocument =
                serde_json::from_value(value).map_err(|error| error.to_string())?;
            let active = document.active_platform;
            let mut platforms = Vec::with_capacity(document.platforms.len());
            for platform in document.platforms {
                platforms.push(load_platform(&mut archive, platform)?);
            }
            return Ok(LoadedProject {
                platforms: Platforms::from_parts(platforms, active)?,
            });
        }
        _ => {
            return Err(format!(
                "Unsupported project format version {version}; expected {LEGACY_FORMAT_VERSION} or {FORMAT_VERSION}"
            ));
        }
    };
    Ok(LoadedProject {
        platforms: Platforms::from_parts(platforms, 1)?,
    })
}

fn load_legacy_platform(
    archive: &mut ZipArchive<File>,
    document: ProjectDocument,
) -> Result<Platform, String> {
    document.print_settings.validate()?;
    validate_hollowing(document.hollowing)?;
    let support_parameters = resolve_support_parameters(
        document.support_level,
        document.support_structure,
        document.support_parameters,
    )?;
    let scene = load_scene(
        archive,
        document.models,
        document.selected_model,
        document.selected_models,
        support_parameters,
    )?;
    PrinterDatabase::new(vec![document.printer.clone()]).map_err(|error| error.to_string())?;
    let print_profile = ProjectPrintProfile::from_parts(
        &document.printer,
        document.resin_id,
        document.print_settings,
    );
    let mut platform = Platform::new(1, "Platform 1".into(), document.printer, print_profile);
    platform.scene = scene;
    platform.preparation.hollowing = document.hollowing;
    platform.supports = PlatformSupportSettings {
        level: document.support_level.into(),
        structure: document.support_structure.into(),
        crosslinks: support_parameters.crosslinks,
        manual: false,
    };
    platform.slice_active_only = document.slice_active_only;
    Ok(platform)
}

fn load_platform(
    archive: &mut ZipArchive<File>,
    document: ProjectPlatform,
) -> Result<Platform, String> {
    document.print_settings.validate()?;
    validate_hollowing(document.hollowing)?;
    let support_parameters = resolve_support_parameters(
        document.support_level,
        document.support_structure,
        document.support_parameters,
    )?;
    let scene = load_scene(
        archive,
        document.models,
        document.selected_model,
        document.selected_models,
        support_parameters,
    )?;
    PrinterDatabase::new(vec![document.printer.clone()]).map_err(|error| error.to_string())?;
    let print_profile = ProjectPrintProfile::from_parts(
        &document.printer,
        document.resin_id,
        document.print_settings,
    );
    let preparation = PreparationSettings {
        hollowing: document.hollowing,
        target_height_mm: document.preparation.target_height_mm,
        prepare_hollow: document.preparation.prepare_hollow,
        thickness_threshold_mm: document.preparation.thickness_threshold_mm,
        drain_center: document.preparation.drain_center,
        drain_direction: document.preparation.drain_direction,
        drain_length_mm: document.preparation.drain_length_mm,
    };
    let mut platform = Platform::new(document.id, document.name, document.printer, print_profile);
    platform.scene = scene;
    platform.preparation = preparation;
    validate_platform(&platform)?;
    platform.supports = PlatformSupportSettings {
        level: document.support_level.into(),
        structure: document.support_structure.into(),
        crosslinks: document.crosslinks,
        manual: document.manual_supports,
    };
    platform.slice_active_only = document.slice_active_only;
    Ok(platform)
}

fn resolve_support_parameters(
    level: SupportProfile,
    structure: SupportStructureProfile,
    parameters: Option<lumislice_supports::SupportProfile>,
) -> Result<lumislice_supports::SupportProfile, String> {
    let mut profile = match parameters {
        Some(profile) => profile,
        None => lumislice_supports::SupportProfile::load(level.into())
            .map_err(|error| error.to_string())?,
    };
    profile.structure = structure.into();
    profile.validate().map_err(|error| error.to_string())?;
    Ok(profile)
}

fn load_scene(
    archive: &mut ZipArchive<File>,
    models: Vec<ProjectModel>,
    selected: Option<ModelId>,
    selected_models: Vec<ModelId>,
    support_parameters: lumislice_supports::SupportProfile,
) -> Result<Scene, String> {
    let mut loaded = Vec::with_capacity(models.len());
    for model in models {
        if let Some(recipe) = &model.hollowing_recipe {
            validate_recipe(recipe)?;
        }
        let mesh = {
            let mut entry = archive
                .by_name(&model.mesh)
                .map_err(|_| format!("{} is missing its embedded mesh", model.name))?;
            let mut bytes = Vec::new();
            entry
                .by_ref()
                .take(MAX_MESH_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| error.to_string())?;
            if bytes.len() as u64 > MAX_MESH_BYTES {
                return Err(format!("The embedded mesh for {} is too large", model.name));
            }
            read_binary_stl(&bytes)?
        };
        let label_base_mesh = match model.label_base_mesh.as_deref() {
            Some(name) => {
                let mut entry = archive
                    .by_name(name)
                    .map_err(|_| format!("{} is missing its unlabeled mesh", model.name))?;
                let mut bytes = Vec::new();
                entry
                    .by_ref()
                    .take(MAX_MESH_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|error| error.to_string())?;
                if bytes.len() as u64 > MAX_MESH_BYTES {
                    return Err(format!(
                        "The unlabeled mesh for {} is too large",
                        model.name
                    ));
                }
                read_binary_stl(&bytes)?
            }
            None => mesh.clone(),
        };
        let preparation_base_mesh = match model.preparation_base_mesh.as_deref() {
            Some(name) => {
                let mut entry = archive
                    .by_name(name)
                    .map_err(|_| format!("{} is missing its preparation mesh", model.name))?;
                let mut bytes = Vec::new();
                entry
                    .by_ref()
                    .take(MAX_MESH_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|error| error.to_string())?;
                if bytes.len() as u64 > MAX_MESH_BYTES {
                    return Err(format!(
                        "The preparation mesh for {} is too large",
                        model.name
                    ));
                }
                read_binary_stl(&bytes)?
            }
            None => mesh.clone(),
        };
        let supports = model
            .supports
            .into_iter()
            .map(|support| SceneSupport {
                id: support.id,
                position: support.position,
                level: support.level.into(),
                origin: match support.origin {
                    ProjectSupportOrigin::Auto => SupportOrigin::Auto,
                    ProjectSupportOrigin::Manual => SupportOrigin::Manual,
                },
                parameters: support.parameters,
                link_to: support.link_to,
            })
            .collect();
        loaded.push(SceneModel {
            id: model.id,
            name: model.name,
            source: model.source,
            mesh: Arc::new(mesh),
            label_base_mesh: Arc::new(label_base_mesh),
            preparation_base_mesh: Arc::new(preparation_base_mesh),
            hollowing_recipe: model.hollowing_recipe,
            labels: model.labels,
            transform: model.transform.into(),
            supports,
            support_regions: model.support_regions,
            hidden: model.hidden,
            stack_spacer: model.stack_spacer,
        });
    }
    let mut scene = Scene::default();
    scene.replace_support_profile(support_parameters);
    scene.replace_models(loaded, selected, selected_models)?;
    Ok(scene)
}

fn validate_scene_recipes(scene: &Scene) -> Result<(), String> {
    for model in scene.models() {
        if let Some(recipe) = &model.hollowing_recipe {
            validate_recipe(recipe)?;
        }
        for region in &model.support_regions {
            region.validate(model.mesh.tris.len())?;
        }
    }
    Ok(())
}

pub fn validate_recipe(recipe: &HollowingRecipe) -> Result<(), String> {
    validate_hollowing(recipe.settings)?;
    for drain in &recipe.drains {
        if !drain
            .center_mm
            .iter()
            .chain(drain.direction_xyz.iter())
            .all(|value| value.is_finite())
            || !drain.diameter_mm.is_finite()
            || drain.diameter_mm <= 0.0
            || !drain.length_mm.is_finite()
            || drain.length_mm <= 0.0
            || drain
                .direction_xyz
                .iter()
                .map(|value| value * value)
                .sum::<f32>()
                <= f32::EPSILON
        {
            return Err("A directed drain in the hollowing recipe is invalid".into());
        }
    }
    Ok(())
}

fn validate_hollowing(settings: HollowingSettings) -> Result<(), String> {
    if !settings.wall_thickness_mm.is_finite()
        || settings.wall_thickness_mm <= 0.0
        || !settings.drain_diameter_mm.is_finite()
        || settings.drain_diameter_mm <= 0.0
        || !settings.infill_density_percent.is_finite()
        || !(0.0..=100.0).contains(&settings.infill_density_percent)
        || !settings.infill_cell_size_mm.is_finite()
        || settings.infill_cell_size_mm < 0.0
    {
        return Err(
            "Hollowing dimensions must be positive and infill density must be from 0 to 100".into(),
        );
    }
    Ok(())
}

fn write_binary_stl(writer: &mut impl Write, mesh: &Mesh) -> Result<(), String> {
    writer
        .write_all(&[0_u8; 80])
        .map_err(|error| error.to_string())?;
    let triangle_count = u32::try_from(mesh.tris.len())
        .map_err(|_| "The model has too many triangles for binary STL".to_owned())?;
    writer
        .write_all(&triangle_count.to_le_bytes())
        .map_err(|error| error.to_string())?;
    for triangle in &mesh.tris {
        for value in [0.0_f32; 3]
            .into_iter()
            .chain(triangle.iter().flatten().copied())
        {
            writer
                .write_all(&value.to_le_bytes())
                .map_err(|error| error.to_string())?;
        }
        writer
            .write_all(&0_u16.to_le_bytes())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn read_binary_stl(bytes: &[u8]) -> Result<Mesh, String> {
    let mut cursor = Cursor::new(bytes);
    let stl = stl_io::read_stl(&mut cursor).map_err(|error| error.to_string())?;
    let mut tris = Vec::with_capacity(stl.faces.len());
    for face in stl.faces {
        let mut triangle = [[0.0; 3]; 3];
        for (corner, index) in face.vertices.into_iter().enumerate() {
            let vertex = stl
                .vertices
                .get(index)
                .ok_or_else(|| "An embedded STL vertex index is out of bounds".to_owned())?;
            triangle[corner] = [vertex[0], vertex[1], vertex[2]];
        }
        tris.push(triangle);
    }
    if tris.is_empty() {
        return Err("An embedded mesh contains no triangles".into());
    }
    Ok(Mesh { tris })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine;
    use sha2::{Digest, Sha256};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn hollowing_settings_default_to_zero_infill_and_keep_stored_30() {
        assert_eq!(HollowingSettings::default().infill_density_percent, 0.0);
        let stored = HollowingSettings {
            infill_density_percent: 30.0,
            ..HollowingSettings::default()
        };
        let json = serde_json::to_string(&stored).unwrap();
        let restored: HollowingSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.infill_density_percent, 30.0);
    }

    fn output_path() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "lumislice-project-{}-{unique}.lmsproj",
            std::process::id()
        ))
    }

    fn cube() -> Arc<Mesh> {
        Arc::new(
            lumislice_slice::stl::load_stl(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl"),
            )
            .unwrap(),
        )
    }

    fn small_printer() -> Printer {
        let mut printer = PrinterDatabase::built_in()
            .unwrap()
            .get("elegoo-mars-3-pro")
            .unwrap()
            .clone();
        printer.resolution_x = 64;
        printer.resolution_y = 64;
        printer.display_mm_x = 30.0;
        printer.display_mm_y = 30.0;
        printer.build_height_mm = 20.0;
        printer
    }

    fn platform(id: PlatformId, name: &str) -> Platform {
        let printer = small_printer();
        let mut settings = PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        let profile =
            ProjectPrintProfile::from_parts(&printer, Some("resin-test".into()), settings);
        Platform::new(id, name.into(), printer, profile)
    }

    fn layers_hash(job: &lumislice_core::PrintJob) -> [u8; 32] {
        let mut hash = Sha256::new();
        for layer in &job.layers {
            hash.update(layer.z_mm.to_le_bytes());
            for value in [
                layer.params.exposure_s,
                layer.params.lift_height_mm,
                layer.params.lift_speed_mm_min,
                layer.params.retract_speed_mm_min,
                layer.params.light_off_delay_s,
            ] {
                hash.update(value.to_le_bytes());
            }
            hash.update(layer.image.width.to_le_bytes());
            hash.update(layer.image.height.to_le_bytes());
            hash.update(layer.image.pixels.to_vec());
        }
        hash.finalize().into()
    }

    #[test]
    fn project_round_trip_preserves_scene_settings_supports_and_layer_hashes() {
        let printer = small_printer();
        let mut scene = Scene::default();
        let id = scene.add_model("Cube".into(), Some("cube.stl".into()), cube(), [30.0, 30.0]);
        let mut transform = scene.selected_model().unwrap().transform;
        transform.position = [17.0, 12.0, 3.0];
        transform.rotation_deg = [10.0, 20.0, 30.0];
        transform.scale_percent = [50.0, 60.0, 70.0];
        scene.set_transform(id, transform).unwrap();
        let first_support = scene
            .add_support(id, [2.0, 3.0, 4.0], SupportLevel::Heavy)
            .unwrap();
        let second_support = scene
            .add_support(id, [4.0, 3.0, 4.0], SupportLevel::Heavy)
            .unwrap();
        assert!(scene.link_supports(id, second_support, first_support));
        let mut support_parameters =
            lumislice_supports::SupportProfile::load(SupportLevel::Heavy).unwrap();
        support_parameters.structure = SupportStructure::Tree;
        support_parameters.pillar_diameter_mm = 2.1;
        support_parameters.branch_spacing_mm = 6.0;
        let mut override_parameters = support_parameters;
        override_parameters.structure = SupportStructure::Pillars;
        override_parameters.contact_diameter_mm = 1.3;
        assert!(scene.set_support_parameters(id, second_support, Some(override_parameters)));
        assert!(scene.set_support_profile(support_parameters));
        let mut settings = PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        settings.exposure_s = 3.25;
        settings.bottom_layers = 3;
        settings.transition_layers = 2;
        settings.anti_alias_level = 4;
        settings.blur_level = 1;
        settings.grayscale = crate::print_settings::GrayscaleRange {
            min: 0,
            mid: 96,
            max: 220,
            gamma: 1.0,
            display_correction: 1.2,
        };
        settings.printer_mask = crate::printer_mask::PrinterMask::new(64, 64).unwrap();
        settings.printer_mask.set(20, 20, true).unwrap();
        let hollowing = HollowingSettings {
            wall_thickness_mm: 1.8,
            drain: true,
            drain_diameter_mm: 4.5,
            infill_density_percent: 25.0,
            ..HollowingSettings::default()
        };
        let path = output_path();
        let recipe = HollowingRecipe {
            settings: hollowing,
            drains: vec![DrainRecipe {
                center_mm: [1.0, 5.0, 5.0],
                direction_xyz: [1.0, 0.0, 0.0],
                diameter_mm: 3.0,
                length_mm: 6.0,
            }],
        };
        assert!(scene.apply_hollowing(id, cube(), recipe.clone()));
        let region_id = scene
            .paint_support_region(
                id,
                crate::support_regions::SupportRegion {
                    id: 0,
                    name: "Heavy island".into(),
                    kind: crate::support_regions::SupportRegionKind::Enforcer,
                    preset_name: "Heavy".into(),
                    profile: support_parameters,
                    triangles: Vec::new(),
                },
                &[0, 1],
                false,
            )
            .unwrap();
        save(
            &path,
            &scene,
            &printer,
            Some("resin-test"),
            &settings,
            hollowing,
            SupportLevel::Heavy,
            SupportStructure::Tree,
            support_parameters,
            false,
        )
        .unwrap();
        let loaded = load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let loaded = loaded.active();

        assert_eq!(loaded.printer, printer);
        assert_eq!(loaded.id, 1);
        assert_eq!(loaded.print_profile.resin_id.as_deref(), Some("resin-test"));
        assert_eq!(loaded.print_profile.settings(), &settings);
        assert_eq!(loaded.preparation.hollowing, hollowing);
        assert_eq!(loaded.supports.level, SupportLevel::Heavy);
        assert_eq!(loaded.supports.structure, SupportStructure::Tree);
        assert_eq!(loaded.scene.support_profile(), support_parameters);
        assert_eq!(loaded.scene.models().len(), 1);
        let restored = loaded.scene.model(id).unwrap();
        assert_eq!(restored.mesh.tris, scene.model(id).unwrap().mesh.tris);
        assert_eq!(restored.transform, transform);
        assert_eq!(restored.supports, scene.model(id).unwrap().supports);
        assert_eq!(restored.source, Some(PathBuf::from("cube.stl")));
        assert_eq!(restored.hollowing_recipe, Some(recipe));
        assert_eq!(
            restored.support_regions,
            scene.model(id).unwrap().support_regions
        );
        assert_eq!(restored.support_regions[0].id, region_id);
        assert_eq!(
            restored.preparation_base_mesh.tris,
            scene.model(id).unwrap().preparation_base_mesh.tris
        );

        let before =
            engine::slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        let after = engine::slice_models(
            loaded.scene.models(),
            &loaded.printer.machine_profile(),
            loaded.print_profile.settings(),
        )
        .unwrap();
        assert_eq!(layers_hash(&before), layers_hash(&after));
    }

    #[test]
    fn project_round_trip_preserves_multi_selection_and_editable_cyrillic_labels() {
        let mut printer = PrinterDatabase::built_in()
            .unwrap()
            .get("elegoo-mars-3-pro")
            .unwrap()
            .clone();
        printer.resolution_x = 64;
        printer.resolution_y = 64;
        printer.display_mm_x = 50.0;
        printer.display_mm_y = 50.0;
        printer.build_height_mm = 30.0;
        let mut scene = Scene::default();
        let first = scene.add_model("First".into(), None, cube(), [50.0, 50.0]);
        let second = scene.add_model("Second".into(), None, cube(), [50.0, 50.0]);
        scene.select(first);
        scene.toggle_selected(second);
        let label_id = scene
            .add_label(
                first,
                crate::labels::LabelOptions {
                    text: "Корпус ЖЯ 01".into(),
                    height_mm: 2.0,
                    depth_mm: 0.4,
                    offset_mm: [0.5, -0.5],
                    rotation_deg: 20.0,
                    ..crate::labels::LabelOptions::default()
                },
            )
            .unwrap();
        let settings = PrintSettings::from_profiles(&printer, None);
        let hollowing = HollowingSettings {
            wall_thickness_mm: 2.0,
            drain: false,
            drain_diameter_mm: 4.0,
            infill_density_percent: 0.0,
            ..HollowingSettings::default()
        };
        let path = output_path();
        save(
            &path,
            &scene,
            &printer,
            None,
            &settings,
            hollowing,
            SupportLevel::Medium,
            SupportStructure::Pillars,
            scene.support_profile(),
            false,
        )
        .unwrap();
        let mut loaded = load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let loaded = loaded.active_mut();
        assert_eq!(loaded.scene.selected(), Some(second));
        assert_eq!(
            loaded
                .scene
                .selected_ids()
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            vec![first, second]
        );
        let restored = loaded.scene.model(first).unwrap();
        assert_eq!(restored.labels, scene.model(first).unwrap().labels);
        assert_eq!(restored.mesh.tris, scene.model(first).unwrap().mesh.tris);
        assert_eq!(
            restored.label_base_mesh.tris,
            scene.model(first).unwrap().label_base_mesh.tris
        );
        assert!(loaded.scene.remove_label(first, label_id).unwrap());
        assert!(loaded.scene.model(first).unwrap().labels.is_empty());
        assert_eq!(loaded.scene.model(first).unwrap().mesh.tris, cube().tris);
    }

    #[test]
    fn project_round_trip_embeds_png_labels_and_stack_spacers() {
        let mut printer = small_printer();
        printer.display_mm_x = 14.0;
        printer.display_mm_y = 14.0;
        printer.build_height_mm = 30.0;
        let mut scene = Scene::default();
        let first = scene.add_model("First".into(), None, cube(), [14.0, 14.0]);
        scene.add_model("Second".into(), None, cube(), [14.0, 14.0]);
        scene
            .auto_pack_3d(
                [14.0, 14.0],
                30.0,
                crate::packing::StackOptions {
                    max_floors: 2,
                    ..crate::packing::StackOptions::default()
                },
            )
            .unwrap();
        let png = image::RgbaImage::from_fn(4, 4, |x, y| {
            if (1..3).contains(&x) && (1..3).contains(&y) {
                image::Rgba([0, 0, 0, 255])
            } else {
                image::Rgba([255, 255, 255, 255])
            }
        });
        let mut bytes = std::io::Cursor::new(Vec::new());
        png.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        scene
            .add_label(
                first,
                crate::labels::LabelOptions {
                    text: String::new(),
                    image: Some(crate::image_labels::ImageLabelOptions {
                        name: "marker.png".into(),
                        source: crate::image_labels::ImageLabelSource::Png(bytes.into_inner()),
                        size_mm: [4.0, 4.0],
                        threshold: 128,
                        invert: false,
                    }),
                    ..crate::labels::LabelOptions::default()
                },
            )
            .unwrap();
        let settings = PrintSettings::from_profiles(&printer, None);
        let path = output_path();
        save(
            &path,
            &scene,
            &printer,
            None,
            &settings,
            HollowingSettings::default(),
            SupportLevel::Medium,
            SupportStructure::Pillars,
            scene.support_profile(),
            false,
        )
        .unwrap();
        let mut loaded = load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let loaded = loaded.active_mut();
        assert_eq!(loaded.scene.models().len(), 3);
        assert_eq!(
            loaded.scene.model(first).unwrap().labels,
            scene.model(first).unwrap().labels
        );
        assert!(loaded.scene.models().iter().any(|model| model.stack_spacer));
        assert_eq!(
            loaded.scene.model(first).unwrap().mesh.tris,
            scene.model(first).unwrap().mesh.tris
        );
    }

    #[test]
    fn multiple_platform_round_trip_preserves_all_settings_scenes_and_active_id() {
        let mut first = platform(3, "First");
        let first_model = first.scene.add_model(
            "First cube".into(),
            Some("first.stl".into()),
            cube(),
            [30.0, 30.0],
        );
        first
            .scene
            .add_support(first_model, [1.0, 2.0, 0.0], SupportLevel::Light);
        first.print_profile.settings_mut().exposure_s = 2.75;
        first.preparation = PreparationSettings {
            hollowing: HollowingSettings {
                wall_thickness_mm: 1.4,
                drain: false,
                drain_diameter_mm: 3.5,
                infill_density_percent: 45.0,
                ..HollowingSettings::default()
            },
            target_height_mm: 85.0,
            prepare_hollow: true,
            thickness_threshold_mm: 0.8,
            drain_center: [1.0, 2.0, 3.0],
            drain_direction: [0.0, 1.0, 0.0],
            drain_length_mm: 12.0,
        };
        first.supports = PlatformSupportSettings {
            level: SupportLevel::Light,
            structure: SupportStructure::Tree,
            crosslinks: false,
            manual: true,
        };
        first.slice_active_only = true;

        let mut second = platform(9, "Second");
        second.printer.resolution_x = 32;
        second.printer.id = "second-printer".into();
        second.print_profile.printer_id = second.printer.id.clone();
        second.print_profile.resin_id = Some("other-resin".into());
        second.print_profile.settings_mut().layer_height_mm = 0.1;
        second.print_profile.settings_mut().exposure_s = 6.0;
        second
            .scene
            .add_model("Second cube".into(), None, cube(), [30.0, 30.0]);
        second.supports.level = SupportLevel::Heavy;
        second.supports.structure = SupportStructure::Pillars;
        second.supports.crosslinks = true;
        second.revision = 5;
        second.saved_revision = 2;

        let platforms = Platforms::from_parts(vec![first, second], 9).unwrap();
        let path = output_path();
        save_platforms(&path, &platforms).unwrap();
        let loaded = load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        assert_eq!(loaded.platforms.len(), 2);
        assert_eq!(loaded.platforms.active_id(), 9);
        let first = loaded.platforms.get(3).unwrap();
        let second = loaded.active();
        assert_eq!(first.name, "First");
        assert_eq!(first.scene.models()[0].name, "First cube");
        assert_eq!(first.scene.models()[0].supports.len(), 1);
        assert_eq!(first.print_profile.settings().exposure_s, 2.75);
        assert_eq!(first.preparation.target_height_mm, 85.0);
        assert!(first.preparation.prepare_hollow);
        assert_eq!(first.preparation.drain_center, [1.0, 2.0, 3.0]);
        assert_eq!(first.supports.level, SupportLevel::Light);
        assert_eq!(first.supports.structure, SupportStructure::Tree);
        assert!(first.supports.manual);
        assert!(first.slice_active_only);
        assert_eq!(second.scene.models()[0].name, "Second cube");
        assert_eq!(second.printer.resolution_x, 32);
        assert_eq!(
            second.print_profile.resin_id.as_deref(),
            Some("other-resin")
        );
        assert_eq!(second.print_profile.settings().layer_height_mm, 0.1);
        assert_eq!(second.supports.level, SupportLevel::Heavy);
        assert_eq!(second.revision, 0);
        assert!(!loaded.platforms.is_dirty());
    }

    #[test]
    fn legacy_project_migrates_to_multiplatform_without_changing_contents() {
        let original = platform(1, "Legacy");
        let path = output_path();
        save(
            &path,
            &original.scene,
            &original.printer,
            original.print_profile.resin_id.as_deref(),
            original.print_profile.settings(),
            original.preparation.hollowing,
            SupportLevel::Medium,
            SupportStructure::Branches,
            original.scene.support_profile(),
            true,
        )
        .unwrap();
        let mut loaded = load(&path).unwrap();
        assert_eq!(loaded.active().name, "Platform 1");
        assert!(loaded.active().slice_active_only);
        loaded.platforms.rename(1, "Migrated").unwrap();
        save_platforms(&path, &loaded.platforms).unwrap();
        let migrated = load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(migrated.active().name, "Migrated");
        assert_eq!(
            migrated.active().print_profile.settings(),
            original.print_profile.settings()
        );
        assert_eq!(
            migrated.active().supports.structure,
            SupportStructure::Branches
        );
    }

    #[test]
    fn platform_mesh_entries_do_not_collide() {
        let mut first = platform(1, "First");
        first
            .scene
            .add_model("Cube".into(), None, cube(), [30.0, 30.0]);
        let mut second = platform(2, "Second");
        second
            .scene
            .add_model("Cube".into(), None, cube(), [30.0, 30.0]);
        let platforms = Platforms::from_parts(vec![first, second], 1).unwrap();
        let path = output_path();
        save_platforms(&path, &platforms).unwrap();
        let file = File::open(&path).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();
        assert!(archive.by_name("platforms/1/meshes/0001.stl").is_ok());
        assert!(archive.by_name("platforms/2/meshes/0001.stl").is_ok());
        drop(archive);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn project_extension_is_case_insensitive() {
        assert!(is_project_path(Path::new("scene.LMSPROJ")));
        assert!(!is_project_path(Path::new("cube.stl")));
    }
}
