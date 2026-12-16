use crate::labels::ModelLabel;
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

pub const FORMAT_VERSION: u32 = 1;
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
            SupportProfile::Light => Self::Light,
            SupportProfile::Medium => Self::Medium,
            SupportProfile::Heavy => Self::Heavy,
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
            SupportStructureProfile::Pillars => Self::Pillars,
            SupportStructureProfile::Branches => Self::Branches,
            SupportStructureProfile::Tree => Self::Tree,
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
    labels: Vec<ModelLabel>,
    transform: ProjectTransform,
    supports: Vec<ProjectSupport>,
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

#[derive(Debug)]
pub struct LoadedProject {
    pub scene: Scene,
    pub printer: Printer,
    pub print_profile: ProjectPrintProfile,
    pub hollowing: HollowingSettings,
    pub support_level: SupportLevel,
    pub support_structure: SupportStructure,
    pub support_parameters: lumislice_supports::SupportProfile,
    pub slice_active_only: bool,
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
    let models: Vec<_> = scene
        .models()
        .iter()
        .map(|model| ProjectModel {
            id: model.id,
            name: model.name.clone(),
            source: model.source.clone(),
            mesh: format!("meshes/{:04}.stl", model.id),
            label_base_mesh: (!model.labels.is_empty())
                .then(|| format!("meshes/{:04}-base.stl", model.id)),
            labels: model.labels.clone(),
            transform: model.transform.into(),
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
        .collect();
    let document = ProjectDocument {
        format_version: FORMAT_VERSION,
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
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temporary = path.with_extension("lmsproj.tmp");
    let result = write_archive(&temporary, &document, scene.models());
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
        return result;
    }
    std::fs::rename(temporary, path).map_err(|error| error.to_string())
}

fn write_archive(
    path: &Path,
    document: &ProjectDocument,
    models: &[SceneModel],
) -> Result<(), String> {
    let file = File::create(path).map_err(|error| error.to_string())?;
    let mut archive = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    archive
        .start_file(MANIFEST_NAME, options)
        .map_err(|error| error.to_string())?;
    serde_json::to_writer_pretty(&mut archive, document).map_err(|error| error.to_string())?;
    for model in models {
        let name = format!("meshes/{:04}.stl", model.id);
        archive
            .start_file(name, options)
            .map_err(|error| error.to_string())?;
        write_binary_stl(&mut archive, &model.mesh)?;
        if !model.labels.is_empty() {
            archive
                .start_file(format!("meshes/{:04}-base.stl", model.id), options)
                .map_err(|error| error.to_string())?;
            write_binary_stl(&mut archive, &model.label_base_mesh)?;
        }
    }
    archive.finish().map_err(|error| error.to_string())?;
    Ok(())
}

pub fn load(path: &Path) -> Result<LoadedProject, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut archive = ZipArchive::new(file).map_err(|error| error.to_string())?;
    let document: ProjectDocument = {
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
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?
    };
    if document.format_version != FORMAT_VERSION {
        return Err(format!(
            "Unsupported project format version {}; expected {}",
            document.format_version, FORMAT_VERSION
        ));
    }
    document.print_settings.validate()?;
    validate_hollowing(document.hollowing)?;
    let support_parameters = match document.support_parameters {
        Some(profile) => {
            profile.validate().map_err(|error| error.to_string())?;
            profile
        }
        None => {
            let mut profile =
                lumislice_supports::SupportProfile::load(document.support_level.into())
                    .map_err(|error| error.to_string())?;
            profile.structure = document.support_structure.into();
            profile
        }
    };
    let printer = document.printer;
    PrinterDatabase::new(vec![printer.clone()]).map_err(|error| error.to_string())?;
    let mut models = Vec::with_capacity(document.models.len());
    for model in document.models {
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
        models.push(SceneModel {
            id: model.id,
            name: model.name,
            source: model.source,
            mesh: Arc::new(mesh),
            label_base_mesh: Arc::new(label_base_mesh),
            labels: model.labels,
            transform: model.transform.into(),
            supports,
        });
    }
    let mut scene = Scene::default();
    scene.replace_support_profile(support_parameters);
    scene.replace_models(models, document.selected_model, document.selected_models)?;
    let print_profile =
        ProjectPrintProfile::from_parts(&printer, document.resin_id, document.print_settings);
    Ok(LoadedProject {
        scene,
        printer,
        print_profile,
        hollowing: document.hollowing,
        support_level: document.support_level.into(),
        support_structure: document.support_structure.into(),
        support_parameters,
        slice_active_only: document.slice_active_only,
    })
}

fn validate_hollowing(settings: HollowingSettings) -> Result<(), String> {
    if !settings.wall_thickness_mm.is_finite()
        || settings.wall_thickness_mm <= 0.0
        || !settings.drain_diameter_mm.is_finite()
        || settings.drain_diameter_mm <= 0.0
        || !settings.infill_density_percent.is_finite()
        || !(0.0..=100.0).contains(&settings.infill_density_percent)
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
            display_correction: 1.2,
        };
        settings.printer_mask = crate::printer_mask::PrinterMask::new(64, 64).unwrap();
        settings.printer_mask.set(20, 20, true).unwrap();
        let hollowing = HollowingSettings {
            wall_thickness_mm: 1.8,
            drain: true,
            drain_diameter_mm: 4.5,
            infill_density_percent: 25.0,
        };
        let path = output_path();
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

        assert_eq!(loaded.printer, printer);
        assert_eq!(loaded.print_profile.resin_id.as_deref(), Some("resin-test"));
        assert_eq!(loaded.print_profile.settings(), &settings);
        assert_eq!(loaded.hollowing, hollowing);
        assert_eq!(loaded.support_level, SupportLevel::Heavy);
        assert_eq!(loaded.support_structure, SupportStructure::Tree);
        assert_eq!(loaded.support_parameters, support_parameters);
        assert_eq!(loaded.scene.support_profile(), support_parameters);
        assert_eq!(loaded.scene.models().len(), 1);
        let restored = loaded.scene.model(id).unwrap();
        assert_eq!(restored.mesh.tris, scene.model(id).unwrap().mesh.tris);
        assert_eq!(restored.transform, transform);
        assert_eq!(restored.supports, scene.model(id).unwrap().supports);
        assert_eq!(restored.source, Some(PathBuf::from("cube.stl")));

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
            false,
        )
        .unwrap();
        let mut loaded = load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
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
    fn project_extension_is_case_insensitive() {
        assert!(is_project_path(Path::new("scene.LMSPROJ")));
        assert!(!is_project_path(Path::new("cube.stl")));
    }
}
