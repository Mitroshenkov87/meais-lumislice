mod agent;

use crate::analysis::{FaceHighlight, HighlightMap};
use crate::custom_printer::CustomPrinterProfile;
use crate::custom_resin::CustomResinProfile;
use crate::i18n::{Language, Text};
use crate::labels::{LabelFace, LabelMode, LabelOptions};
use crate::layer_preview::LayerSelection;
use crate::layer_tools::{LayerEditor, LayerShape, LayerTool, LayerView, ReferenceMode};
use crate::measurement::{MeasurementKind, MeasurementValue};
use crate::model_export::ModelExportResult;
use crate::platform::{Platform, PlatformId, PlatformRevision, Platforms, SliceCompletion};
use crate::print_settings::{LayerEdit, PrintSettings, ProjectPrintProfile, VariableLayerHeight};
use crate::scene::{ModelId, Scene, SceneModel, SupportOrigin};
use crate::tools::{
    palette_query_matches, palette_selection, tool_is_visible, Command, ToolbarTool, ViewMode,
    WorkspaceTab, TOOLBAR_GROUPS, VIEWPORT_TOOLS,
};
use crate::viewport::SupportSelection;
use crate::{branding, custom_printer, custom_resin, engine, icons, layout, theme, viewport};
use eframe::egui::{self, RichText};
use lumislice_core::{
    OutputFormatCatalog, PrintEstimate, PrintJob, Printer, PrinterDatabase, ResinDatabase,
    ResinProfile,
};
use lumislice_slice::Mesh;
use lumislice_supports::{SupportLevel, SupportProfile, SupportStructure};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Hollow,
    Analyze,
    Collision,
    Thickness,
    Prepare,
    AutoOrient,
    DrainManual,
    DrainEdit(usize),
    DrainDelete(usize),
    Supports,
    Slice,
    Export,
    SeparateExport,
    BatchMeshExport,
    Calibration,
    Network,
    Boolean(lumislice_mesh_ops::BooleanOperation),
    Cut,
    Split,
    Repair,
    ExtractShells,
    KeepShell,
    Coat,
    OuterWrap,
    DetectSharp,
    RemoveSharp,
    LayerAnalysis,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SliceScope {
    Active,
    #[default]
    All,
}

enum WorkerResult {
    Mesh {
        operation: Operation,
        id: ModelId,
        mesh: Mesh,
    },
    Hollowed {
        operation: Operation,
        id: ModelId,
        mesh: Mesh,
        recipe: crate::project::HollowingRecipe,
    },
    WorldMeshes {
        operation: Operation,
        id: ModelId,
        meshes: Vec<Mesh>,
        consumed: Vec<ModelId>,
        report: Option<Box<lumislice_mesh_ops::AdvancedRepairReport>>,
    },
    CutPreview {
        edits: Vec<crate::scene::WorldGeometryEdit>,
    },
    SectionCaps {
        key: ([u32; 4], u64, bool),
        caps: HashMap<ModelId, Vec<[[f32; 3]; 3]>>,
    },
    ShellsExtracted {
        id: ModelId,
        shells: Vec<lumislice_mesh_ops::MeshShell>,
    },
    SharpDetected {
        id: ModelId,
        triangles: Vec<lumislice_mesh_ops::SharpTriangle>,
    },
    Analyzed {
        report: lumislice_mesh_ops::MeshReport,
    },
    CollisionsChecked {
        report: crate::collision::CollisionReport,
        revision: u64,
    },
    ThicknessChecked {
        id: ModelId,
        report: lumislice_mesh_ops::ThicknessReport,
    },
    Prepared {
        id: ModelId,
        mesh: Mesh,
        report: Box<lumislice_mesh_ops::PrepReport>,
    },
    OrientationProgress {
        completed: usize,
        total: usize,
    },
    Oriented {
        id: ModelId,
        transform: crate::scene::Transform,
        source_transform: crate::scene::Transform,
        orientation: Option<crate::orient::Orientation>,
    },
    SupportsGenerated {
        id: ModelId,
        contacts: Vec<crate::support_regions::RegionalContact>,
        level: SupportLevel,
    },
    SupportProgress {
        completed: u32,
        total: u32,
    },
    SliceProgress {
        platform_id: PlatformId,
        revision: u64,
        completed: u32,
        total: u32,
    },
    Sliced {
        platform_id: PlatformId,
        jobs: Vec<engine::ParameterJob>,
        format: engine::OutputFormat,
        revision: u64,
    },
    Exported {
        bytes: usize,
        path: PathBuf,
    },
    ModelsExported {
        results: Vec<ModelExportResult>,
    },
    BatchMeshesExported {
        entries: Vec<crate::mesh_io::BatchExportEntry>,
    },
    CalibrationExported {
        files: usize,
        path: PathBuf,
    },
    NetworkDiscovered {
        printers: Vec<crate::network::DiscoveredPrinter>,
    },
    NetworkStatus {
        status: crate::network::PrinterStatus,
    },
    NetworkUploaded {
        receipt: crate::network::UploadReceipt,
    },
    LayerIssuesAnalyzed {
        report: crate::layer_analysis::LayerIssueReport,
    },
    Failed {
        error: String,
    },
}

#[derive(Clone)]
struct AgentOperation {
    command: String,
    status: String,
    completed: Option<u64>,
    total: Option<u64>,
    result: Option<lumislice_control::ControlResult>,
    error: Option<lumislice_control::ControlError>,
}

struct PendingAgentConfirmation {
    request: crate::agent_ipc::AgentRequest,
    summary: String,
}

struct CutPreviewState {
    scene: Scene,
    edits: Vec<crate::scene::WorldGeometryEdit>,
    source_revision: u64,
}

struct PendingLayerPngImport {
    from: usize,
    images: Vec<lumislice_core::LayerImage>,
}

impl PendingLayerPngImport {
    fn approved(self, approved: bool) -> Option<Self> {
        approved.then_some(self)
    }
}

struct HighlightWorkerResult {
    platform_id: PlatformId,
    revision: u64,
    highlights: HighlightMap,
}

pub struct LumisliceApp {
    language: Language,
    workspace_tab: WorkspaceTab,
    platforms: Platforms,
    platform_rename: String,
    show_platform_rename: bool,
    printers: Vec<Printer>,
    custom_profiles: Vec<CustomPrinterProfile>,
    custom_profiles_path: Option<PathBuf>,
    custom_printer_draft: CustomPrinterProfile,
    custom_mask_texture: Option<egui::TextureHandle>,
    custom_mask_erase: bool,
    show_custom_printer: bool,
    custom_resins: Vec<CustomResinProfile>,
    custom_resins_path: Option<PathBuf>,
    custom_resin_draft: ResinProfile,
    custom_resin_original: Option<String>,
    custom_resin_settings: PrintSettings,
    show_custom_resin: bool,
    show_calibration: bool,
    calibration_config: crate::calibration::CalibrationConfig,
    calibration_exposures: String,
    calibration_output: Option<PathBuf>,
    show_network: bool,
    show_model_export: bool,
    model_export_selected: HashSet<ModelId>,
    model_export_folder: Option<PathBuf>,
    model_export_format: engine::OutputFormat,
    model_export_results: Vec<ModelExportResult>,
    network_printer_id: String,
    network_printer_name: String,
    network_address: String,
    network_port: u16,
    network_discovery_port: u16,
    network_status: String,
    rotate_flyout_open: bool,
    out_of_bounds: Vec<ModelId>,
    resins: Vec<ResinProfile>,
    vendors: Vec<String>,
    selected_printer: usize,
    output_formats: OutputFormatCatalog,
    selected_output_format: Option<String>,
    plate_mm: [f32; 2],
    selected_resin: Option<usize>,
    selected_vendor: usize,
    print_profile: ProjectPrintProfile,
    scene: Scene,
    geometry: crate::geometry::GeometryState,
    cut_preview: Option<CutPreviewState>,
    model_tools: crate::model_tools::ModelToolsState,
    label_draft: LabelOptions,
    image_label_path: Option<PathBuf>,
    image_label_size: [f32; 2],
    image_label_threshold: u8,
    image_label_invert: bool,
    slice_scope: SliceScope,
    transform_edit_active: bool,
    transform_mode: viewport::GizmoMode,
    gizmo_state: viewport::GizmoState,
    support_mesh_cache: crate::support_mesh::SupportMeshCache,
    panels: layout::EditorPanels,
    arrange_spacing: f32,
    arrange_rotation_step: u32,
    stack_floor_gap: f32,
    stack_spacer_diameter: f32,
    stack_max_floors: u32,
    wall_thickness: f32,
    drain: bool,
    drain_diameter: f32,
    target_height: f32,
    prepare_hollow: bool,
    thickness_threshold: f32,
    mesh_report: Option<lumislice_mesh_ops::MeshReport>,
    thickness_report: Option<lumislice_mesh_ops::ThicknessReport>,
    thickness_model: Option<ModelId>,
    thickness_heatmap: Option<Arc<crate::analysis::ThicknessHeatMap>>,
    collision_report: Option<crate::collision::CollisionReport>,
    collision_highlights: Arc<crate::collision::CollisionHighlightMap>,
    measurement: crate::measurement::Measurement,
    infill_density: f32,
    infill_pattern: lumislice_core::LatticePattern,
    infill_cell_size: f32,
    drain_center: [f32; 3],
    drain_direction: [f32; 3],
    drain_length: f32,
    drain_placement: bool,
    selected_drain: Option<viewport::DrainSelection>,
    drain_drag_active: bool,
    base_face_placement: bool,
    support_level: SupportLevel,
    support_authoring: viewport::SupportAuthoringMode,
    support_symmetry: Option<lumislice_supports::SymmetryAxis>,
    two_point_start: Option<(SupportSelection, Option<SupportSelection>)>,
    manual_supports: bool,
    selected_support: Option<SupportSelection>,
    support_presets: crate::support_presets::SupportPresetStore,
    support_preset_selection: String,
    support_preset_name: String,
    support_region_painting: bool,
    selected_support_region: Option<crate::support_regions::SupportRegionId>,
    support_region_name: String,
    support_region_kind: crate::support_regions::SupportRegionKind,
    support_region_radius: f32,
    support_region_preset: String,
    job: Option<Arc<PrintJob>>,
    parameter_jobs: Vec<engine::ParameterJob>,
    selected_parameter_job: usize,
    job_is_imported: bool,
    job_format: Option<engine::OutputFormat>,
    estimate_job: Option<PrintJob>,
    estimate: Option<PrintEstimate>,
    revision: u64,
    view_mode: ViewMode,
    layer_selection: LayerSelection,
    layer_view: LayerView,
    layer_editor: LayerEditor,
    layer_edit_revision: u64,
    layer_texture_revision: u64,
    layer_reference: Option<Arc<PrintJob>>,
    layer_reference_name: String,
    layer_issues: Option<crate::layer_analysis::LayerIssueReport>,
    selected_layer_issue: Option<usize>,
    layer_issue_flash_started: Option<Instant>,
    pending_layer_center: Option<[f32; 2]>,
    layer_png_from: u32,
    layer_png_to: u32,
    pending_layer_png_import: Option<PendingLayerPngImport>,
    layer_texture: Option<egui::TextureHandle>,
    layer_texture_number: Option<u32>,
    mini_view: Option<Box<crate::mini_view::MiniView>>,
    mini_texture: Option<egui::TextureHandle>,
    mini_texture_number: Option<u32>,
    overhangs_enabled: bool,
    auto_orient_on_import: bool,
    pending_orientations: VecDeque<ModelId>,
    orientation_settings: crate::orient::OrientationSettings,
    overhang_angle_degrees: f32,
    overhang_highlights: Arc<HighlightMap>,
    highlight_revision: u64,
    highlight_dirty: bool,
    highlight_busy: bool,
    highlight_worker_rx: Option<Receiver<HighlightWorkerResult>>,
    orbit: viewport::Orbit,
    view_settings: viewport::ViewSettings,
    section: viewport::ClippingPlane,
    section_worker_rx: Option<Receiver<WorkerResult>>,
    section_pending: Option<([u32; 4], u64, bool)>,
    section_computed: Option<([u32; 4], u64, bool)>,
    splash_texture: Option<egui::TextureHandle>,
    declauded_texture: Option<egui::TextureHandle>,
    splash_started: Instant,
    splash_duration: Duration,
    show_about: bool,
    support_copied_at: Option<Instant>,
    show_command_palette: bool,
    command_palette_query: String,
    command_palette_selected: usize,
    show_shortcuts: bool,
    shortcuts: crate::shortcuts::ShortcutBindings,
    shortcut_capture: Option<Command>,
    shortcut_error: Option<String>,
    busy: Option<Operation>,
    slice_progress: Option<(u32, u32)>,
    support_cancel: Option<Arc<AtomicBool>>,
    worker_rx: Option<Receiver<WorkerResult>>,
    support_generation_profile: Option<SupportProfile>,
    support_generation_revision: Option<u64>,
    status: String,
    status_is_error: bool,
    project_path: Option<PathBuf>,
    recent: crate::recent::RecentFiles,
    recent_store: Option<PathBuf>,
    generation: crate::generation::GenerationFlow,
    close_prompt: bool,
    allow_close: bool,
    last_title: std::cell::RefCell<String>,
    preferences_dir: Option<PathBuf>,
    last_saved_preferences: crate::recent::Preferences,
    agent_ipc: Option<crate::agent_ipc::AgentIpc>,
    agent_ipc_enabled: bool,
    agent_read_only: bool,
    agent_endpoint_input: String,
    show_agent_settings: bool,
    pending_agent_confirmation: Option<PendingAgentConfirmation>,
    agent_events: VecDeque<serde_json::Value>,
    agent_event_sequence: u64,
    agent_operations: HashMap<String, AgentOperation>,
    agent_requests: HashMap<String, (String, lumislice_control::ControlResult)>,
    agent_slice_operation: Option<String>,
    agent_orient_operation: Option<String>,
    agent_support_operation: Option<String>,
    agent_next_operation: u64,
}

impl LumisliceApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial_model: Option<PathBuf>,
        agent_ipc: Option<(Option<PathBuf>, bool)>,
    ) -> Result<Self, String> {
        cc.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
        let preferences_dir = crate::recent::config_dir();
        let preferences = preferences_dir
            .as_deref()
            .map(crate::recent::load_preferences)
            .unwrap_or_default();
        let database = PrinterDatabase::built_in().map_err(|error| error.to_string())?;
        let output_formats = OutputFormatCatalog::built_in().map_err(|error| error.to_string())?;
        let mut printers = database.printers().to_vec();
        let custom_profiles_path = custom_printer::profiles_path();
        let custom_profiles = match custom_profiles_path.as_deref() {
            Some(path) => custom_printer::load(path)?,
            None => Vec::new(),
        };
        for profile in &custom_profiles {
            printers.push(profile.printer()?);
        }
        let resin_database = ResinDatabase::built_in().map_err(|error| error.to_string())?;
        let mut resins = resin_database.profiles().to_vec();
        let custom_resins_path = crate::custom_resin::profiles_path();
        let custom_resins = match custom_resins_path.as_deref() {
            Some(path) => crate::custom_resin::load(path)?,
            None => Vec::new(),
        };
        for profile in custom_resins.iter().rev() {
            resins.insert(0, profile.resin()?);
        }
        let selected_printer = preferences
            .printer_id
            .as_deref()
            .and_then(|id| printers.iter().position(|printer| printer.id == id))
            .or_else(|| {
                printers
                    .iter()
                    .position(|printer| printer.id == "elegoo-mars-3-pro")
            })
            .unwrap_or(0);
        let selected_output_format = preferences.output_format.as_deref().and_then(|suffix| {
            let printer = &printers[selected_printer];
            let format =
                crate::output::resolve_output_format(&output_formats, printer, Some(suffix))
                    .ok()?;
            crate::output::validate_output_format(&output_formats, printer, &format).ok()?;
            (suffix != printer.file_format).then(|| suffix.to_owned())
        });
        let selected_resin = preferences
            .resin_id
            .as_deref()
            .and_then(|id| resins.iter().position(|resin| resin.id == id))
            .or_else(|| {
                resins
                    .iter()
                    .position(|resin| resin.matches_printer(&printers[selected_printer]))
            });
        let mut print_profile = preferences
            .print_settings
            .clone()
            .map(|settings| {
                ProjectPrintProfile::from_parts(
                    &printers[selected_printer],
                    selected_resin.map(|index| resins[index].id.clone()),
                    settings,
                )
            })
            .unwrap_or_else(|| {
                ProjectPrintProfile::new(
                    &printers[selected_printer],
                    selected_resin.map(|index| &resins[index]),
                )
            });
        if let Some(profile) = custom_profiles
            .iter()
            .find(|profile| profile.id == printers[selected_printer].id)
        {
            print_profile.settings_mut().printer_mask = profile.mask.clone();
        }
        let mut custom_resin_draft = selected_resin
            .map(|index| resins[index].clone())
            .unwrap_or_else(|| {
                crate::custom_resin::profile_from_settings(
                    "Custom resin".into(),
                    print_profile.settings(),
                )
            });
        custom_resin_draft.id = "Custom resin".into();
        custom_resin_draft.machine_count = 1;
        let mut vendors: Vec<String> = printers
            .iter()
            .map(|printer| printer.vendor.clone())
            .collect();
        vendors.sort();
        vendors.dedup();
        viewport::initialize(cc);
        let splash_duration = std::env::var("LUMISLICE_SPLASH_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .map(Duration::from_millis)
            .unwrap_or(Duration::from_millis(3000));
        let plate_mm = [
            printers[selected_printer].display_mm_x,
            printers[selected_printer].display_mm_y,
        ];
        let language = match std::env::var("LUMISLICE_MOCK_LANG").ok().as_deref() {
            Some("en") => Language::English,
            Some("ru") => Language::Russian,
            _ => preferences.language,
        };
        let generation_dir = crate::recent::config_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("generation");
        let generation = crate::generation::GenerationFlow::new(
            generation_dir,
            100.0_f32
                .min(printers[selected_printer].build_height_mm)
                .min(printers[selected_printer].display_mm_x)
                .min(printers[selected_printer].display_mm_y),
            printers[selected_printer].build_height_mm,
            language,
        );
        let native_output_format = engine::OutputFormat::native(&printers[selected_printer]);
        let agent_ipc = match agent_ipc {
            Some((endpoint, read_only)) => Some((endpoint, read_only)),
            None if preferences.agent_ipc_enabled => Some((
                preferences.agent_endpoint.clone(),
                preferences.agent_read_only,
            )),
            None => None,
        };
        let agent_ipc = agent_ipc
            .map(|(endpoint, read_only)| {
                crate::agent_ipc::AgentIpc::spawn(endpoint, read_only, &cc.egui_ctx)
            })
            .transpose()?;
        let agent_ipc_enabled = agent_ipc.is_some();
        let agent_read_only = agent_ipc.as_ref().map_or(
            preferences.agent_read_only,
            crate::agent_ipc::AgentIpc::read_only,
        );
        let agent_endpoint_input = agent_ipc
            .as_ref()
            .map(|ipc| ipc.endpoint().display().to_string())
            .or_else(|| {
                preferences
                    .agent_endpoint
                    .as_ref()
                    .map(|path| path.display().to_string())
            })
            .unwrap_or_else(|| {
                lumislice_control::default_gui_endpoint()
                    .display()
                    .to_string()
            });
        let mut initial_platform = Platform::new(
            1,
            "Platform 1".into(),
            printers[selected_printer].clone(),
            print_profile.clone(),
        );
        initial_platform.preparation.hollowing = crate::project::HollowingSettings {
            wall_thickness_mm: preferences.wall_thickness,
            drain: preferences.drain,
            drain_diameter_mm: preferences.drain_diameter,
            infill_density_percent: 30.0,
            ..crate::project::HollowingSettings::default()
        };
        initial_platform.supports.level = preferences
            .support_level
            .parse()
            .unwrap_or(SupportLevel::Medium);
        initial_platform.slice_active_only = preferences.slice_active_only;
        let platforms = Platforms::new(initial_platform);
        let mut app = Self {
            language,
            workspace_tab: preferences.workspace_tab,
            platforms,
            platform_rename: String::new(),
            show_platform_rename: false,
            printers,
            custom_profiles,
            custom_profiles_path,
            custom_printer_draft: CustomPrinterProfile::default(),
            custom_mask_texture: None,
            custom_mask_erase: false,
            show_custom_printer: false,
            custom_resins,
            custom_resins_path,
            custom_resin_draft,
            custom_resin_original: None,
            custom_resin_settings: print_profile.settings().clone(),
            show_custom_resin: false,
            show_calibration: false,
            calibration_config: crate::calibration::CalibrationConfig::default(),
            calibration_exposures: "1.5, 2.0, 2.5, 3.0, 3.5".into(),
            calibration_output: None,
            show_network: false,
            show_model_export: false,
            model_export_selected: HashSet::new(),
            model_export_folder: None,
            model_export_format: native_output_format,
            model_export_results: Vec::new(),
            network_printer_id: "compatible-printer".into(),
            network_printer_name: "HTTP JSON v1 printer".into(),
            network_address: "127.0.0.1".into(),
            network_port: 8080,
            network_discovery_port: 30000,
            network_status: String::new(),
            rotate_flyout_open: false,
            out_of_bounds: Vec::new(),
            resins,
            vendors,
            selected_printer,
            output_formats,
            selected_output_format,
            plate_mm,
            selected_resin,
            selected_vendor: 0,
            print_profile,
            scene: Scene::with_support_profile(preferences.support_parameters),
            geometry: crate::geometry::GeometryState::default(),
            cut_preview: None,
            model_tools: crate::model_tools::ModelToolsState::default(),
            label_draft: LabelOptions::default(),
            image_label_path: None,
            image_label_size: [10.0, 10.0],
            image_label_threshold: 128,
            image_label_invert: false,
            slice_scope: if preferences.slice_active_only {
                SliceScope::Active
            } else {
                SliceScope::All
            },
            transform_edit_active: false,
            transform_mode: viewport::GizmoMode::default(),
            gizmo_state: viewport::GizmoState::default(),
            support_mesh_cache: crate::support_mesh::SupportMeshCache::default(),
            panels: preferences.panels.clone(),
            arrange_spacing: 2.0,
            arrange_rotation_step: 90,
            stack_floor_gap: 5.0,
            stack_spacer_diameter: 3.0,
            stack_max_floors: 4,
            wall_thickness: preferences.wall_thickness,
            drain: preferences.drain,
            drain_diameter: preferences.drain_diameter,
            target_height: 100.0,
            prepare_hollow: false,
            thickness_threshold: 1.0,
            mesh_report: None,
            thickness_report: None,
            thickness_model: None,
            thickness_heatmap: None,
            collision_report: None,
            collision_highlights: Arc::new(crate::collision::CollisionHighlightMap::new()),
            measurement: crate::measurement::Measurement::default(),
            infill_density: 30.0,
            infill_pattern: lumislice_core::LatticePattern::ThreeAxis,
            infill_cell_size: 0.0,
            drain_center: [0.0, 0.0, 0.0],
            drain_direction: [1.0, 0.0, 0.0],
            drain_length: 10.0,
            drain_placement: false,
            selected_drain: None,
            drain_drag_active: false,
            base_face_placement: false,
            support_level: preferences
                .support_level
                .parse()
                .unwrap_or(SupportLevel::Medium),
            support_authoring: viewport::SupportAuthoringMode::Single,
            support_symmetry: None,
            two_point_start: None,
            manual_supports: false,
            selected_support: None,
            support_presets: preferences.support_presets.clone(),
            support_preset_selection: "Middle".into(),
            support_preset_name: String::new(),
            support_region_painting: false,
            selected_support_region: None,
            support_region_name: "Enforcer 1".into(),
            support_region_kind: crate::support_regions::SupportRegionKind::Enforcer,
            support_region_radius: 3.0,
            support_region_preset: "Middle".into(),
            job: None,
            parameter_jobs: Vec::new(),
            selected_parameter_job: 0,
            job_is_imported: false,
            job_format: None,
            estimate_job: None,
            estimate: None,
            revision: 0,
            view_mode: ViewMode::default(),
            layer_selection: LayerSelection::default(),
            layer_view: LayerView::default(),
            layer_editor: LayerEditor::default(),
            layer_edit_revision: 0,
            layer_texture_revision: u64::MAX,
            layer_reference: None,
            layer_reference_name: String::new(),
            layer_issues: None,
            selected_layer_issue: None,
            layer_issue_flash_started: None,
            pending_layer_center: None,
            layer_png_from: 1,
            layer_png_to: 1,
            pending_layer_png_import: None,
            layer_texture: None,
            layer_texture_number: None,
            mini_view: None,
            mini_texture: None,
            mini_texture_number: None,
            overhangs_enabled: preferences.overhangs_enabled,
            auto_orient_on_import: preferences.auto_orient_on_import,
            pending_orientations: VecDeque::new(),
            orientation_settings: preferences.orientation,
            overhang_angle_degrees: preferences.overhang_angle_degrees,
            overhang_highlights: Arc::new(HighlightMap::new()),
            highlight_revision: 0,
            highlight_dirty: false,
            highlight_busy: false,
            highlight_worker_rx: None,
            orbit: viewport::Orbit::default(),
            view_settings: preferences.viewport.clone(),
            section: viewport::ClippingPlane::default(),
            section_worker_rx: None,
            section_pending: None,
            section_computed: None,
            splash_texture: branding::splash_texture(&cc.egui_ctx),
            declauded_texture: branding::declauded_texture(&cc.egui_ctx),
            splash_started: Instant::now(),
            splash_duration,
            show_about: false,
            support_copied_at: None,
            show_command_palette: false,
            command_palette_query: String::new(),
            command_palette_selected: 0,
            show_shortcuts: false,
            shortcuts: preferences.shortcuts.clone(),
            shortcut_capture: None,
            shortcut_error: None,
            busy: None,
            slice_progress: None,
            support_cancel: None,
            worker_rx: None,
            support_generation_profile: None,
            support_generation_revision: None,
            status: Text::Ready.get(language).to_owned(),
            status_is_error: false,
            project_path: None,
            recent: crate::recent::config_dir()
                .map(|dir| crate::recent::RecentFiles::load(&dir.join("recent.toml")))
                .unwrap_or_default(),
            recent_store: crate::recent::config_dir().map(|dir| dir.join("recent.toml")),
            generation,
            close_prompt: false,
            allow_close: false,
            last_title: std::cell::RefCell::new(String::new()),
            preferences_dir,
            last_saved_preferences: preferences,
            agent_ipc,
            agent_ipc_enabled,
            agent_read_only,
            agent_endpoint_input,
            show_agent_settings: false,
            pending_agent_confirmation: None,
            agent_events: VecDeque::new(),
            agent_event_sequence: 0,
            agent_operations: HashMap::new(),
            agent_requests: HashMap::new(),
            agent_slice_operation: None,
            agent_orient_operation: None,
            agent_support_operation: None,
            agent_next_operation: 1,
        };
        if app.workspace_tab == WorkspaceTab::Preview {
            app.view_mode = ViewMode::Layers;
        }
        layout::restore_sections(&cc.egui_ctx, &app.panels.sections);
        if let Some(path) = initial_model {
            app.load_path(path)?;
            app.start_next_auto_orient(&cc.egui_ctx);
        }
        if std::env::var_os("LUMISLICE_MOCK_MODEL_MANAGER").is_some() {
            app.generation.show_models = true;
        }
        if let Ok(mode) = std::env::var("LUMISLICE_MOCK_OPEN") {
            app.generation.open();
            app.generation.set_mode(match mode.as_str() {
                "text" => crate::generation::SourceMode::Text,
                _ => crate::generation::SourceMode::Photo,
            });
        }
        if let Ok(mode) = std::env::var("LUMISLICE_MOCK_AUTOSTART") {
            app.generation.open();
            app.generation.set_mode(match mode.as_str() {
                "text" => crate::generation::SourceMode::Text,
                _ => crate::generation::SourceMode::Photo,
            });
            app.generation.start();
        }
        Ok(app)
    }

    fn t(&self, text: Text) -> &'static str {
        text.get(self.language)
    }

    fn set_workspace_tab(&mut self, tab: WorkspaceTab) {
        self.workspace_tab = tab;
        self.rotate_flyout_open = false;
        match tab {
            WorkspaceTab::Prepare | WorkspaceTab::Print => {
                self.view_mode = ViewMode::Model;
            }
            WorkspaceTab::Preview => {
                self.view_mode = ViewMode::Layers;
                self.manual_supports = false;
                self.support_region_painting = false;
                self.drain_placement = false;
                self.base_face_placement = false;
                self.measurement.set_kind(None);
            }
        }
    }

    fn preference_snapshot(&self) -> crate::recent::Preferences {
        crate::recent::Preferences {
            auto_orient_on_import: self.auto_orient_on_import,
            language: self.language,
            workspace_tab: self.workspace_tab,
            orientation: self.orientation_settings,
            panels: self.panels.clone(),
            printer_id: Some(self.printer().id.clone()),
            output_format: self.selected_output_format.clone(),
            resin_id: self
                .selected_resin
                .map(|index| self.resins[index].id.clone()),
            print_settings: Some(self.print_profile.settings().clone()),
            wall_thickness: self.wall_thickness,
            drain: self.drain,
            drain_diameter: self.drain_diameter,
            support_level: match self.support_level {
                SupportLevel::Light => "light",
                SupportLevel::Medium => "medium",
                SupportLevel::Heavy => "heavy",
            }
            .into(),
            support_parameters: self.scene.support_profile(),
            overhangs_enabled: self.overhangs_enabled,
            overhang_angle_degrees: self.overhang_angle_degrees,
            slice_active_only: self.slice_scope == SliceScope::Active,
            viewport: self.view_settings.clone(),
            shortcuts: self.shortcuts.clone(),
            support_presets: self.support_presets.clone(),
            agent_ipc_enabled: self.agent_ipc_enabled,
            agent_read_only: self.agent_read_only,
            agent_endpoint: (!self.agent_endpoint_input.trim().is_empty())
                .then(|| PathBuf::from(self.agent_endpoint_input.trim())),
        }
    }

    fn persist_preferences(&mut self) {
        let snapshot = self.preference_snapshot();
        if snapshot == self.last_saved_preferences {
            return;
        }
        self.last_saved_preferences = snapshot.clone();
        if let Some(dir) = &self.preferences_dir {
            if let Err(error) = crate::recent::save_preferences(dir, &snapshot) {
                crate::logging::log(&format!("preference save failed: {error}"));
            }
        }
    }

    fn printer(&self) -> &Printer {
        &self.printers[self.selected_printer]
    }

    fn machine_profile(&self) -> lumislice_core::MachineProfile {
        self.printer().machine_profile()
    }

    fn selected_output(&self) -> Result<engine::OutputFormat, String> {
        crate::output::resolve_output_format(
            &self.output_formats,
            self.printer(),
            self.selected_output_format.as_deref(),
        )
    }

    fn validated_output(&self) -> Result<engine::OutputFormat, String> {
        let format = self.selected_output()?;
        crate::output::validate_output_settings(
            self.printer(),
            &format,
            self.print_profile.settings(),
        )?;
        Ok(format)
    }

    fn export_output(&self) -> Result<engine::OutputFormat, String> {
        if self.job_is_imported {
            let format = self
                .job_format
                .clone()
                .ok_or_else(|| "The sliced job has no output format".to_owned())?;
            format
                .ensure_supported()
                .map_err(|error| error.to_string())?;
            Ok(format)
        } else {
            self.validated_output()
        }
    }

    fn output_choices(&self) -> Vec<crate::output::OutputFormatChoice> {
        crate::output::declared_output_formats(&self.output_formats, self.printer())
    }

    fn store_active_platform(&mut self) {
        let printer = self.printer().clone();
        let hollowing = self.hollowing_settings();
        let platform = self.platforms.active_mut();
        platform.scene = self.scene.clone();
        platform.printer = printer;
        platform.print_profile = self.print_profile.clone();
        platform.preparation = crate::platform::PreparationSettings {
            hollowing,
            target_height_mm: self.target_height,
            prepare_hollow: self.prepare_hollow,
            thickness_threshold_mm: self.thickness_threshold,
            drain_center: self.drain_center,
            drain_direction: self.drain_direction,
            drain_length_mm: self.drain_length,
        };
        platform.supports = crate::platform::PlatformSupportSettings {
            level: self.support_level,
            structure: self.scene.support_profile().structure,
            crosslinks: self.scene.support_profile().crosslinks,
            manual: self.manual_supports,
        };
        platform.slice_active_only = self.slice_scope == SliceScope::Active;
        platform.revision = self.revision;
        platform.job = self.job.clone();
        platform.job_is_imported = self.job_is_imported;
        platform.job_format = self.job_format.clone();
        platform.parameter_jobs = self.parameter_jobs.clone();
        platform.selected_parameter_job = self.selected_parameter_job;
        platform.estimate_job = self.estimate_job.clone();
        platform.estimate = self.estimate;
    }

    fn load_active_platform(&mut self) {
        let platform = self.platforms.active_mut();
        self.selected_printer = match self
            .printers
            .iter()
            .position(|printer| printer.id == platform.printer.id)
        {
            Some(index) => {
                self.printers[index] = platform.printer.clone();
                index
            }
            None => {
                self.printers.push(platform.printer.clone());
                self.printers.len() - 1
            }
        };
        self.plate_mm = [platform.printer.display_mm_x, platform.printer.display_mm_y];
        self.selected_resin = platform
            .print_profile
            .resin_id
            .as_deref()
            .and_then(|id| self.resins.iter().position(|resin| resin.id == id));
        self.print_profile = platform.print_profile.clone();
        self.scene = std::mem::take(&mut platform.scene);
        self.target_height = platform.preparation.target_height_mm;
        self.prepare_hollow = platform.preparation.prepare_hollow;
        self.thickness_threshold = platform.preparation.thickness_threshold_mm;
        self.wall_thickness = platform.preparation.hollowing.wall_thickness_mm;
        self.drain = platform.preparation.hollowing.drain;
        self.drain_diameter = platform.preparation.hollowing.drain_diameter_mm;
        self.infill_density = platform.preparation.hollowing.infill_density_percent;
        self.infill_pattern = platform.preparation.hollowing.infill_pattern;
        self.infill_cell_size = platform.preparation.hollowing.infill_cell_size_mm;
        self.drain_center = platform.preparation.drain_center;
        self.drain_direction = platform.preparation.drain_direction;
        self.drain_length = platform.preparation.drain_length_mm;
        self.support_level = platform.supports.level;
        self.manual_supports = platform.supports.manual;
        self.slice_scope = if platform.slice_active_only {
            SliceScope::Active
        } else {
            SliceScope::All
        };
        self.revision = platform.revision;
        self.job = platform.job.take();
        self.job_is_imported = platform.job_is_imported;
        self.job_format = platform.job_format.take();
        self.parameter_jobs = std::mem::take(&mut platform.parameter_jobs);
        self.selected_parameter_job = platform.selected_parameter_job;
        self.estimate_job = platform.estimate_job.take();
        self.estimate = platform.estimate;
        self.view_mode = if self.job.is_some() {
            ViewMode::Layers
        } else {
            ViewMode::Model
        };
        self.layer_selection = LayerSelection::default();
        self.layer_view.reset();
        self.layer_editor = LayerEditor::default();
        self.layer_reference = None;
        self.layer_reference_name.clear();
        self.clear_layer_issues();
        self.layer_texture = None;
        self.layer_texture_number = None;
        self.mini_view = None;
        self.mini_texture = None;
        self.mini_texture_number = None;
        self.selected_support = None;
        self.selected_support_region = None;
        self.support_region_painting = false;
        self.selected_drain = None;
        self.drain_drag_active = false;
        self.geometry.clear_results();
        self.two_point_start = None;
        self.mesh_report = None;
        self.thickness_report = None;
        self.thickness_model = None;
        self.thickness_heatmap = None;
        self.transform_edit_active = false;
        self.out_of_bounds = self
            .scene
            .out_of_bounds_model_ids(self.machine_profile().build_volume_mm());
        self.orbit = viewport::Orbit::default();
        self.rotate_flyout_open = false;
        self.slice_progress = None;
        self.invalidate_highlights();
    }

    fn switch_platform(&mut self, id: PlatformId) {
        if id == self.platforms.active_id()
            || (self.busy.is_some() && self.busy != Some(Operation::Slice))
        {
            return;
        }
        self.store_active_platform();
        if self.platforms.switch(id) {
            self.load_active_platform();
            self.status = self.t(Text::Ready).to_owned();
            self.status_is_error = false;
        }
    }

    fn add_platform(&mut self) {
        if self.busy.is_some() {
            return;
        }
        self.store_active_platform();
        let number = self.platforms.len() + 1;
        let printer = self.printer().clone();
        let profile = self.print_profile.clone();
        self.platforms
            .add(format!("Platform {number}"), printer, profile);
        self.load_active_platform();
    }

    fn duplicate_platform(&mut self) {
        if self.busy.is_some() {
            return;
        }
        self.store_active_platform();
        self.platforms.duplicate_active();
        self.load_active_platform();
    }

    fn delete_platform(&mut self) {
        if self.busy.is_some() {
            return;
        }
        self.store_active_platform();
        if self.platforms.delete(self.platforms.active_id()) {
            self.load_active_platform();
        }
    }

    fn rename_platform(&mut self) -> Result<(), String> {
        let id = self.platforms.active_id();
        self.platforms.rename(id, &self.platform_rename)?;
        self.show_platform_rename = false;
        Ok(())
    }

    fn reload_printer_profile(&mut self) {
        self.selected_output_format = None;
        let new_plate = [self.printer().display_mm_x, self.printer().display_mm_y];
        if self.plate_mm != new_plate {
            let old_plate = self.plate_mm;
            self.plate_mm = new_plate;
            if let Err(error) = self.scene.reposition_for_plate(old_plate, new_plate) {
                self.set_error(error);
            }
            self.invalidate_job();
        }
        self.selected_resin = self
            .resins
            .iter()
            .position(|resin| resin.matches_printer(self.printer()));
        self.orbit = viewport::Orbit::default();
        self.rotate_flyout_open = false;
        self.reset_print_settings();
    }

    fn selected_custom_resin(&self) -> Option<usize> {
        let name = &self.resins[self.selected_resin?].id;
        self.custom_resins
            .iter()
            .position(|profile| profile.name.trim() == name)
    }

    fn reset_print_settings(&mut self) {
        let before = self.print_profile.settings().clone();
        self.print_profile = ProjectPrintProfile::new(
            self.printer(),
            self.selected_resin.map(|index| &self.resins[index]),
        );
        if let Some(index) = self.selected_custom_resin() {
            *self.print_profile.settings_mut() = self.custom_resins[index].settings.clone();
        }
        self.print_profile.settings_mut().printer_mask = self
            .custom_profiles
            .iter()
            .find(|profile| profile.id == self.printer().id)
            .map(|profile| profile.mask.clone())
            .unwrap_or_default();
        if settings_change_requires_new_layers(&before, self.print_profile.settings()) {
            self.invalidate_job();
        } else {
            self.invalidate_job_for_settings();
        }
    }

    fn invalidate_job_for_settings(&mut self) {
        let settings = self.print_profile.settings();
        let mut estimate_job = self
            .job
            .take()
            .and_then(|job| Arc::try_unwrap(job).ok())
            .or_else(|| self.estimate_job.take());
        let estimate = estimate_job.as_mut().map(|job| {
            job.layer_height_mm = settings.layer_height_mm;
            job.bottom_layers = settings.bottom_layers;
            job.bottom = settings.bottom_params();
            job.normal = settings.normal_params();
            job.transition_layers = settings.transition_layers;
            job.resin_density_g_ml = settings.resin_density_g_ml;
            job.resin_cost_per_kg = settings.resin_cost_per_kg();
            for (index, layer) in job.layers.iter_mut().enumerate() {
                let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
                layer.params = settings.params_for_layer(number);
            }
            PrintEstimate::from_job(job)
        });
        self.invalidate_job();
        self.estimate_job = estimate_job;
        self.estimate = estimate;
    }

    fn invalidate_job(&mut self) {
        self.job = None;
        self.parameter_jobs.clear();
        self.selected_parameter_job = 0;
        self.job_is_imported = false;
        self.job_format = None;
        self.estimate_job = None;
        self.estimate = None;
        self.revision = self.revision.wrapping_add(1);
        self.agent_event("revision_changed", None);
        self.view_mode = ViewMode::Model;
        self.layer_selection = LayerSelection::default();
        self.layer_view.reset();
        self.layer_editor = LayerEditor::default();
        self.layer_reference = None;
        self.layer_reference_name.clear();
        self.clear_layer_issues();
        self.layer_texture = None;
        self.layer_texture_number = None;
        self.mini_view = None;
        self.mini_texture = None;
        self.mini_texture_number = None;
        if self.workspace_tab == WorkspaceTab::Preview {
            self.set_workspace_tab(workspace_after_job_invalidation(self.workspace_tab));
        }
        self.out_of_bounds = self
            .scene
            .out_of_bounds_model_ids(self.machine_profile().build_volume_mm());
        self.collision_report = None;
        self.thickness_model = None;
        self.thickness_heatmap = None;
        self.collision_highlights = Arc::new(crate::collision::CollisionHighlightMap::new());
        self.measurement.clear();
        self.invalidate_highlights();
    }

    fn invalidate_highlights(&mut self) {
        self.highlight_revision = self.highlight_revision.wrapping_add(1);
        self.highlight_dirty = true;
        self.overhang_highlights = Arc::new(HighlightMap::new());
    }

    fn open_model(&mut self, ctx: &egui::Context) {
        let paths = rfd::FileDialog::new()
            .add_filter(self.t(Text::ModelFiles), &["stl", "3mf", "obj", "glb"])
            .add_filter(
                self.t(Text::SlicedFiles),
                lumislice_fileformats::inspect::SLICED_FILE_EXTENSIONS,
            )
            .pick_files();
        if let Some(paths) = paths {
            self.load_paths(paths, ctx);
        }
    }

    fn load_paths(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        let sliced_files = paths
            .iter()
            .filter(|path| lumislice_fileformats::inspect::is_supported_path(path))
            .count();
        let mut loaded = 0_usize;
        let mut errors = Vec::new();
        for path in paths {
            match self.load_path(path.clone()) {
                Ok(()) => loaded += 1,
                Err(error) => errors.push(format!("{}: {error}", path.display())),
            }
        }
        if errors.is_empty() {
            if sliced_files == 0 {
                self.status = format!("{}: {loaded}", self.t(Text::ModelLoaded));
            } else if loaded > 1 {
                self.status = format!("{}: {loaded}", self.t(Text::SlicedFiles));
            }
            self.status_is_error = false;
        } else {
            self.set_error(errors.join("; "));
        }
        self.start_next_auto_orient(ctx);
    }

    fn load_path(&mut self, path: PathBuf) -> Result<(), String> {
        if crate::project::is_project_path(&path) {
            return self.open_project_file(path);
        }
        if lumislice_fileformats::inspect::is_supported_path(&path) {
            return self.open_sliced_file(path);
        }
        let printer = self.printer().clone();
        let id = engine::load_model_into_scene(&mut self.scene, &printer, path.clone())?;
        if self.auto_orient_on_import {
            self.pending_orientations.push_back(id);
        }
        self.record_recent(&path);
        crate::logging::log(&format!("model opened: {}", path.display()));
        self.invalidate_job();
        Ok(())
    }

    fn open_sliced_file(&mut self, path: PathBuf) -> Result<(), String> {
        let inspected =
            lumislice_fileformats::inspect::read_path(&path).map_err(|error| error.to_string())?;
        let layers = inspected.job.layers.len();
        let format = engine::OutputFormat::for_profile(
            &inspected.format,
            inspected.version,
            Some(inspected.encrypted),
        );
        self.estimate = Some(PrintEstimate::from_job(&inspected.job));
        self.estimate_job = None;
        self.job = Some(Arc::new(inspected.job));
        self.job_is_imported = true;
        self.job_format = Some(format);
        self.set_workspace_tab(WorkspaceTab::Preview);
        self.layer_selection = LayerSelection::default();
        self.layer_view.reset();
        self.layer_editor = LayerEditor::default();
        self.layer_reference = None;
        self.layer_reference_name.clear();
        self.clear_layer_issues();
        self.layer_texture = None;
        self.layer_texture_number = None;
        self.mini_view = None;
        self.mini_texture = None;
        self.mini_texture_number = None;
        self.revision = self.revision.wrapping_add(1);
        self.record_recent(&path);
        self.status = self
            .t(Text::SlicedFileLoaded)
            .replace("{format}", &inspected.format.to_ascii_uppercase())
            .replace("{layers}", &layers.to_string())
            .replace("{path}", &path.display().to_string());
        self.status_is_error = false;
        Ok(())
    }

    fn record_recent(&mut self, path: &std::path::Path) {
        self.recent.record(path);
        if let Some(store) = &self.recent_store {
            let _ = self.recent.save(store);
        }
    }

    fn is_dirty(&self) -> bool {
        self.platforms.is_dirty() || self.revision != self.platforms.active().saved_revision
    }

    fn hollowing_settings(&self) -> crate::project::HollowingSettings {
        crate::project::HollowingSettings {
            wall_thickness_mm: self.wall_thickness,
            drain: self.drain,
            drain_diameter_mm: self.drain_diameter,
            infill_density_percent: self.infill_density,
            infill_pattern: self.infill_pattern,
            infill_cell_size_mm: self.infill_cell_size,
        }
    }

    fn save_project_to(&mut self, path: PathBuf) -> bool {
        let path = if crate::project::is_project_path(&path) {
            path
        } else {
            path.with_extension("lmsproj")
        };
        self.store_active_platform();
        let result = crate::project::save_platforms(&path, &self.platforms);
        match result {
            Ok(()) => {
                self.project_path = Some(path.clone());
                self.platforms.mark_saved();
                self.record_recent(&path);
                crate::logging::log(&format!("project saved: {}", path.display()));
                self.status = format!("{}: {}", self.t(Text::ProjectSaved), path.display());
                self.status_is_error = false;
                true
            }
            Err(error) => {
                crate::logging::log(&format!("project save failed: {error}"));
                self.set_error(error);
                false
            }
        }
    }

    fn save_project(&mut self, save_as: bool) -> bool {
        let path = if save_as {
            None
        } else {
            self.project_path.clone()
        };
        let path = match path {
            Some(path) => Some(path),
            None => rfd::FileDialog::new()
                .add_filter("Lumislice project", &["lmsproj"])
                .set_file_name("project.lmsproj")
                .save_file(),
        };
        match path {
            Some(path) => self.save_project_to(path),
            None => false,
        }
    }

    fn open_project_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Lumislice project", &["lmsproj"])
            .pick_file()
        {
            if let Err(error) = self.open_project_file(path) {
                self.set_error(error);
            }
        }
    }

    fn open_project_file(&mut self, path: PathBuf) -> Result<(), String> {
        let loaded = crate::project::load(&path)?;
        self.platforms = loaded.platforms;
        self.load_active_platform();
        self.platforms.mark_saved();
        self.two_point_start = None;
        self.project_path = Some(path.clone());
        self.record_recent(&path);
        crate::logging::log(&format!("project opened: {}", path.display()));
        self.status = format!("{}: {}", self.t(Text::ProjectOpened), path.display());
        self.status_is_error = false;
        Ok(())
    }

    fn update_window_title(&self, ctx: &egui::Context) {
        let name = self
            .project_path
            .as_ref()
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned());
        let product = format!("MEAIS Lumislice {}", crate::branding::display_version());
        let mut title = product.clone();
        if let Some(name) = name {
            title = format!("{name} — {product}");
        }
        if self.is_dirty() {
            title.insert(0, '*');
        }
        if self.last_title.borrow().as_str() != title {
            *self.last_title.borrow_mut() = title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let files = ctx.input(|input| input.raw.dropped_files.clone());
        if files.is_empty() {
            return;
        }
        if self.busy.is_some() {
            self.set_error(self.t(Text::DropWhileBusy).into());
            return;
        }
        let mut paths = Vec::with_capacity(files.len());
        for file in files {
            let path = file.path();
            if path.as_os_str().is_empty() {
                self.set_error(self.t(Text::DroppedPathMissing).into());
                return;
            }
            paths.push(path.to_path_buf());
        }
        self.load_paths(paths, ctx);
    }

    fn set_error(&mut self, error: String) {
        self.status = format!("{}: {error}", self.t(Text::OperationFailed));
        self.status_is_error = true;
    }

    fn select_model_with_modifiers(&mut self, id: ModelId, ctrl: bool, shift: bool) {
        if self.scene.select_with_modifiers(id, ctrl, shift) {
            self.geometry.clear_results();
            if self.slice_scope == SliceScope::Active {
                self.invalidate_job();
            }
        }
    }

    fn models_for_slicing(&self) -> Vec<SceneModel> {
        match self.slice_scope {
            SliceScope::Active => self.scene.selected_model().cloned().into_iter().collect(),
            SliceScope::All => self
                .scene
                .models()
                .iter()
                .filter(|model| !model.hidden)
                .cloned()
                .collect(),
        }
    }

    fn undo(&mut self) {
        if self.view_mode == ViewMode::Layers {
            if let Some(layer) = self
                .job
                .as_ref()
                .and_then(|job| self.layer_selection.index(job.layers.len()))
            {
                if self.layer_editor.can_undo(layer) {
                    let job = Arc::make_mut(self.job.as_mut().unwrap());
                    if self.layer_editor.undo(job, layer) {
                        self.finish_layer_edit(Text::LayerEditUndone);
                    }
                    return;
                }
            }
        }
        if self.scene.undo() {
            self.geometry.clear_results();
            self.invalidate_job();
            self.transform_edit_active = false;
            self.status = self.t(Text::Ready).to_owned();
            self.status_is_error = false;
        }
    }

    fn finish_layer_edit(&mut self, message: Text) {
        if let Some(job) = self.job.as_deref() {
            self.estimate = Some(PrintEstimate::from_job(job));
            self.estimate_job = None;
        }
        self.layer_edit_revision = self.layer_edit_revision.wrapping_add(1);
        self.layer_texture_number = None;
        self.clear_layer_issues();
        self.status = self.t(message).to_owned();
        self.status_is_error = false;
    }

    fn redo(&mut self) {
        if self.scene.redo() {
            self.geometry.clear_results();
            self.invalidate_job();
            self.transform_edit_active = false;
            self.status = self.t(Text::Ready).to_owned();
            self.status_is_error = false;
        }
    }

    fn duplicate_selected(&mut self) {
        if !self.scene.duplicate_selection().is_empty() {
            self.invalidate_job();
        }
    }

    fn delete_selected(&mut self) {
        if self.scene.remove_selection() {
            self.invalidate_job();
        }
    }

    fn drop_selected_on_plate(&mut self) {
        match self.scene.drop_selected_on_plate() {
            Ok(true) => self.invalidate_job(),
            Ok(false) => {}
            Err(error) => self.set_error(error),
        }
    }

    fn auto_orient_selected(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        let Some(model) = self.scene.selected_model() else {
            return;
        };
        let id = model.id;
        let source_transform = model.transform;
        let mut scene = self.scene.clone();
        scene.select(id);
        let settings = self.orientation_settings;
        let volume = self.machine_profile().build_volume_mm();
        let (sender, receiver) = std::sync::mpsc::channel();
        let progress_sender = sender.clone();
        let progress_ctx = ctx.clone();
        let worker_ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = scene
                .auto_orient_selected_with_progress(Some(volume), settings, |completed, total| {
                    let _ = progress_sender
                        .send(WorkerResult::OrientationProgress { completed, total });
                    progress_ctx.request_repaint();
                })
                .map(|orientation| {
                    let transform = scene.model(id).map(|model| model.transform);
                    (orientation, transform)
                })
                .map_err(|error| error.to_string());
            let result = match result {
                Ok((orientation, Some(transform))) => WorkerResult::Oriented {
                    id,
                    transform,
                    source_transform,
                    orientation,
                },
                Ok((_, None)) => WorkerResult::Failed {
                    error: "The selected model no longer exists".into(),
                },
                Err(error) => WorkerResult::Failed { error },
            };
            let _ = sender.send(result);
            worker_ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::AutoOrient);
        self.slice_progress = Some((0, 0));
        self.status = self.t(Text::Working).to_owned();
        self.status_is_error = false;
    }

    fn start_next_auto_orient(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        while let Some(id) = self.pending_orientations.pop_front() {
            if self.scene.select(id) {
                self.auto_orient_selected(ctx);
                return;
            }
        }
    }

    fn fit_selected_to_plate(&mut self) {
        let result = self
            .scene
            .fit_selected_to_plate(self.machine_profile().build_volume_mm());
        self.finish_transform(result);
    }

    fn rotate_selected_90(&mut self, axis: usize) {
        let result = self.scene.rotate_selected_90(axis);
        self.finish_transform(result);
    }

    fn mirror_selected(&mut self, axis: usize) {
        let result = self.scene.mirror_selected(axis);
        self.finish_transform(result);
    }

    fn finish_transform(&mut self, result: Result<bool, String>) {
        match result {
            Ok(true) => {
                self.invalidate_job();
                self.status = self.t(Text::Ready).to_owned();
                self.status_is_error = false;
            }
            Ok(false) => {}
            Err(error) => self.set_error(error),
        }
    }

    fn frame_selection(&mut self) {
        let mut low = [f32::INFINITY; 3];
        let mut high = [f32::NEG_INFINITY; 3];
        for model in self.scene.selected_models() {
            let (model_low, model_high) = model.world_bounds();
            for axis in 0..3 {
                low[axis] = low[axis].min(model_low[axis]);
                high[axis] = high[axis].max(model_high[axis]);
            }
        }
        if !low.iter().all(|value| value.is_finite()) {
            return;
        }
        let machine = self.machine_profile();
        let center_target = [
            machine.display_mm.0 * 0.5,
            machine.display_mm.1 * 0.5,
            machine.build_height_mm * 0.35,
        ];
        self.orbit.pan =
            std::array::from_fn(|axis| (low[axis] + high[axis]) * 0.5 - center_target[axis]);
        let selection_size = (0..3)
            .map(|axis| high[axis] - low[axis])
            .fold(1.0_f32, f32::max);
        let scene_size = machine
            .display_mm
            .0
            .max(machine.display_mm.1)
            .max(machine.build_height_mm);
        self.orbit.zoom = (scene_size * 2.1 / (selection_size * 2.5)).clamp(0.35, 4.0);
    }

    fn apply_image_label(&mut self, choose_file: bool) {
        let Some(model_id) = self.scene.selected() else {
            self.set_error(self.t(Text::NoModel).into());
            return;
        };
        if choose_file || self.image_label_path.is_none() {
            self.image_label_path = rfd::FileDialog::new()
                .add_filter(self.t(Text::ImageFiles), &["png", "svg"])
                .pick_file();
        }
        let Some(path) = self.image_label_path.clone() else {
            return;
        };
        let image = match crate::image_labels::ImageLabelOptions::from_path(
            &path,
            self.image_label_size,
            self.image_label_threshold,
            self.image_label_invert,
        ) {
            Ok(image) => image,
            Err(error) => {
                self.set_error(error);
                return;
            }
        };
        let mut options = self.label_draft.clone();
        options.image = Some(image);
        match self.scene.add_label(model_id, options) {
            Ok(_) => {
                self.invalidate_job();
                self.status = self.t(Text::LabelAdded).to_owned();
                self.status_is_error = false;
            }
            Err(error) => self.set_error(error),
        }
    }

    fn auto_arrange(&mut self) {
        let plate = self.machine_profile().display_mm;
        match self.scene.auto_arrange_with_options(
            plate.into(),
            crate::scene::ArrangeOptions {
                spacing_mm: self.arrange_spacing,
                rotation_step_degrees: self.arrange_rotation_step,
            },
        ) {
            Ok(()) => self.invalidate_job(),
            Err(error) => self.set_error(error),
        }
    }

    fn auto_pack_3d(&mut self) {
        let machine = self.machine_profile();
        match self.scene.auto_pack_3d(
            machine.display_mm.into(),
            machine.build_height_mm,
            crate::packing::StackOptions {
                arrange: crate::scene::ArrangeOptions {
                    spacing_mm: self.arrange_spacing,
                    rotation_step_degrees: self.arrange_rotation_step,
                },
                floor_gap_mm: self.stack_floor_gap,
                spacer_diameter_mm: self.stack_spacer_diameter,
                max_floors: self.stack_max_floors,
            },
        ) {
            Ok(report) => {
                self.invalidate_job();
                self.status = format!(
                    "{}: {} · {}",
                    self.t(Text::StackedDone),
                    report.floor_count,
                    report.spacer_count
                );
                self.status_is_error = false;
            }
            Err(error) => self.set_error(error),
        }
    }

    fn slicing_out_of_bounds(&self) -> bool {
        self.models_for_slicing()
            .iter()
            .any(|model| self.out_of_bounds.contains(&model.id))
    }

    fn command_enabled(&self, command: Command) -> bool {
        let has_active = self.scene.selected_model().is_some();
        let idle = self.busy.is_none();
        match command {
            Command::Open
            | Command::OpenProject
            | Command::SaveProject
            | Command::SaveProjectAs => idle,
            Command::Undo => {
                let layer_undo = self.job.as_ref().is_some_and(|job| {
                    self.layer_selection
                        .index(job.layers.len())
                        .is_some_and(|layer| self.layer_editor.can_undo(layer))
                });
                idle && (self.scene.can_undo()
                    || (self.view_mode == ViewMode::Layers && layer_undo))
            }
            Command::Redo => idle && self.scene.can_redo(),
            Command::Duplicate
            | Command::Delete
            | Command::HideSelected
            | Command::FrameSelection
            | Command::Move
            | Command::Rotate
            | Command::Scale
            | Command::DropOnPlate
            | Command::AutoOrient
            | Command::Rotate90(_)
            | Command::FitToPlate
            | Command::ImageLabel
            | Command::OuterWrap
            | Command::Hollow
            | Command::Supports => idle && has_active,
            Command::ManualSupports => idle && (has_active || self.manual_supports),
            Command::SelectAll => idle && self.scene.models().iter().any(|model| !model.hidden),
            Command::UnhideAll => idle && self.scene.has_hidden(),
            Command::AutoArrange | Command::Pack3D => idle && !self.scene.models().is_empty(),
            Command::Align(_) | Command::ArrayCopy | Command::CutPreview => idle && has_active,
            Command::Distribute(_) => idle && self.scene.selected_count() >= 3,
            Command::BatchMeshExport => {
                idle && self.scene.models().iter().any(|model| !model.hidden)
            }
            Command::CycleSlicerBackend => idle,
            Command::Slice => {
                idle && !self.models_for_slicing().is_empty()
                    && !self.slicing_out_of_bounds()
                    && self.print_profile.settings().validate().is_ok()
                    && self.validated_output().is_ok()
            }
            Command::Export => idle && self.job.is_some() && self.export_output().is_ok(),
            Command::ResetView
            | Command::SectionToggle
            | Command::ViewFront
            | Command::ViewRight
            | Command::ViewTop
            | Command::CyclePanel(_)
            | Command::OpenPalette
            | Command::ShowShortcuts
            | Command::Exit => true,
        }
    }

    fn execute_command(&mut self, command: Command, ctx: &egui::Context) {
        if !self.command_enabled(command) {
            return;
        }
        match command {
            Command::Open => self.open_model(ctx),
            Command::OpenProject => self.open_project_dialog(),
            Command::SaveProject => {
                self.save_project(false);
            }
            Command::SaveProjectAs => {
                self.save_project(true);
            }
            Command::Undo => self.undo(),
            Command::Redo => self.redo(),
            Command::Duplicate => self.duplicate_selected(),
            Command::Delete => self.delete_selected(),
            Command::SelectAll => {
                if self.scene.select_all() && self.slice_scope == SliceScope::Active {
                    self.invalidate_job();
                }
            }
            Command::HideSelected => {
                if self.scene.hide_selected() {
                    self.invalidate_job();
                }
            }
            Command::UnhideAll => {
                if self.scene.unhide_all() {
                    self.invalidate_job();
                }
            }
            Command::Move | Command::Rotate | Command::Scale => {
                self.transform_mode = match command {
                    Command::Move => viewport::GizmoMode::Move,
                    Command::Rotate => viewport::GizmoMode::Rotate,
                    Command::Scale => viewport::GizmoMode::Scale,
                    _ => unreachable!(),
                };
            }
            Command::DropOnPlate => self.drop_selected_on_plate(),
            Command::AutoOrient => {
                self.pending_orientations.clear();
                self.auto_orient_selected(ctx);
            }
            Command::Rotate90(axis) => self.rotate_selected_90(axis),
            Command::FitToPlate => self.fit_selected_to_plate(),
            Command::AutoArrange => self.auto_arrange(),
            Command::Align(alignment) => self.apply_model_tools_action(
                crate::model_tools::ModelToolsAction::Align(alignment),
                ctx,
            ),
            Command::Distribute(axis) => self.apply_model_tools_action(
                crate::model_tools::ModelToolsAction::Distribute(axis),
                ctx,
            ),
            Command::ArrayCopy => {
                let options = self.model_tools.array;
                self.apply_model_tools_action(
                    crate::model_tools::ModelToolsAction::Array(options),
                    ctx,
                );
            }
            Command::BatchMeshExport => self.apply_model_tools_action(
                crate::model_tools::ModelToolsAction::BatchExport {
                    format: self.model_tools.batch_format,
                    collision_policy: self.model_tools.collision_policy,
                },
                ctx,
            ),
            Command::CutPreview => self.start_cut_preview(ctx),
            Command::Pack3D => self.auto_pack_3d(),
            Command::ImageLabel => self.apply_image_label(true),
            Command::OuterWrap => self.start_mesh_operation(Operation::OuterWrap, ctx),
            Command::Hollow => self.start_mesh_operation(Operation::Hollow, ctx),
            Command::Supports => self.start_support_generation(ctx),
            Command::ManualSupports => {
                self.manual_supports = !self.manual_supports;
                self.support_region_painting = false;
                self.drain_placement = false;
                self.base_face_placement = false;
                self.measurement.set_kind(None);
                self.selected_support = None;
                self.two_point_start = None;
                self.set_workspace_tab(WorkspaceTab::Prepare);
            }
            Command::CycleSlicerBackend => {
                let next = match self.print_profile.settings().slicer_backend {
                    lumislice_slice::SlicerBackend::Auto => lumislice_slice::SlicerBackend::Cpu,
                    lumislice_slice::SlicerBackend::Cpu => lumislice_slice::SlicerBackend::Gpu,
                    lumislice_slice::SlicerBackend::Gpu => lumislice_slice::SlicerBackend::Auto,
                };
                self.print_profile.settings_mut().slicer_backend = next;
                self.invalidate_job();
                self.status = format!("{}: {next}", self.t(Text::SlicerBackend));
                self.status_is_error = false;
            }
            Command::Slice => self.start_slicing(ctx),
            Command::Export => self.start_export(ctx),
            Command::ResetView => self.orbit = viewport::Orbit::default(),
            Command::SectionToggle => {
                self.section.enabled = !self.section.enabled;
                if self.section.enabled {
                    self.center_section_on_selection();
                    self.view_mode.select(ViewMode::Model, false);
                }
            }
            Command::FrameSelection => self.frame_selection(),
            Command::ViewFront | Command::ViewRight | Command::ViewTop => {
                self.orbit.pitch = if command == Command::ViewTop {
                    1.45
                } else {
                    0.12
                };
                self.orbit.yaw = if command == Command::ViewRight {
                    0.0
                } else {
                    -std::f32::consts::FRAC_PI_2
                };
            }
            Command::CyclePanel(reverse) => {
                let tab = self.workspace_tab.cycled(reverse);
                self.set_workspace_tab(tab);
            }
            Command::OpenPalette => {
                self.show_command_palette = true;
                self.command_palette_query.clear();
                self.command_palette_selected = 0;
                ctx.memory_mut(|memory| {
                    memory.request_focus(egui::Id::unique("command-palette-search"))
                });
            }
            Command::ShowShortcuts => self.show_shortcuts = true,
            Command::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    fn handle_close_request(&mut self, ctx: &egui::Context) {
        if ctx.input(|input| input.viewport().close_requested())
            && !self.allow_close
            && self.is_dirty()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_prompt = true;
        }
        if !self.close_prompt {
            return;
        }
        let mut decision = None;
        egui::Window::new(self.t(Text::UnsavedChanges))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(RichText::new(self.t(Text::UnsavedChangesPrompt)).color(theme::TEXT));
                ui.horizontal(|ui| {
                    if ui
                        .button(RichText::new(self.t(Text::Save)).color(theme::TEXT))
                        .clicked()
                    {
                        decision = Some(0);
                    }
                    if ui
                        .button(RichText::new(self.t(Text::Discard)).color(theme::TEXT))
                        .clicked()
                    {
                        decision = Some(1);
                    }
                    if ui
                        .button(RichText::new(self.t(Text::Cancel)).color(theme::TEXT))
                        .clicked()
                    {
                        decision = Some(2);
                    }
                });
            });
        match decision {
            Some(0) => {
                if self.save_project(false) {
                    self.close_prompt = false;
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    self.close_prompt = false;
                }
            }
            Some(1) => {
                self.close_prompt = false;
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(2) => self.close_prompt = false,
            _ => {}
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.shortcut_capture.is_some() {
            return;
        }
        let keyboard_free = !ctx.egui_wants_keyboard_input();
        let command = ctx.input_mut(|input| {
            let routed = input.events.iter().find_map(|event| match event {
                egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    ..
                } => self
                    .shortcuts
                    .command_for_key(*key, *modifiers, keyboard_free, self.workspace_tab)
                    .map(|command| (*key, *modifiers, command)),
                _ => None,
            });
            routed.and_then(|(key, modifiers, command)| {
                input.consume_key(modifiers, key).then_some(command)
            })
        });
        if let Some(command) = command {
            self.execute_command(command, ctx);
        } else if self.workspace_tab == WorkspaceTab::Preview && keyboard_free {
            let tool = ctx.input_mut(|input| {
                if input.consume_key(egui::Modifiers::NONE, egui::Key::B) {
                    Some(LayerTool::Brush)
                } else if input.consume_key(egui::Modifiers::NONE, egui::Key::L) {
                    Some(LayerTool::Line)
                } else {
                    None
                }
            });
            if let Some(tool) = tool {
                self.layer_view.tool = tool;
            }
            let direction = ctx.input_mut(|input| {
                if input.consume_key(egui::Modifiers::NONE, egui::Key::Q) {
                    Some(-1)
                } else if input.consume_key(egui::Modifiers::NONE, egui::Key::E) {
                    Some(1)
                } else {
                    None
                }
            });
            if let Some(direction) = direction {
                self.focus_relative_layer_issue(direction);
            }
        }
    }

    fn start_cut_preview(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        let models: Vec<_> = self
            .scene
            .selected_models()
            .map(|model| (model.id, model.name.clone(), model.world_mesh()))
            .collect();
        if models.is_empty() {
            self.set_error("Select at least one model to cut".into());
            return;
        }
        let plane =
            lumislice_mesh_ops::Plane::new(self.geometry.plane_point, self.geometry.plane_normal);
        let keep_both = self.geometry.cut_keep_both || self.geometry.connectors_enabled;
        let connector_options = self
            .geometry
            .connectors_enabled
            .then_some(self.geometry.connector_options);
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let mut edits = Vec::with_capacity(models.len());
                for (id, base_name, world_mesh) in models {
                    let mut parts = Vec::new();
                    if let Some(options) = connector_options {
                        let connected =
                            lumislice_mesh_ops::split_with_connectors(&world_mesh, plane, options)
                                .map_err(|error| error.to_string())?;
                        parts.push((format!("{base_name} positive"), connected.positive));
                        parts.push((format!("{base_name} negative"), connected.negative));
                        for (index, dowel) in connected.dowels.into_iter().enumerate() {
                            parts.push((format!("{base_name} dowel {}", index + 1), dowel));
                        }
                    } else if keep_both {
                        let split = lumislice_mesh_ops::split(&world_mesh, plane)
                            .map_err(|error| error.to_string())?;
                        parts.push((format!("{base_name} positive"), split.positive));
                        parts.push((format!("{base_name} negative"), split.negative));
                    } else {
                        parts.push((
                            format!("{base_name} cut"),
                            lumislice_mesh_ops::cut(&world_mesh, plane)
                                .map_err(|error| error.to_string())?,
                        ));
                    }
                    edits.push(crate::scene::WorldGeometryEdit {
                        primary: id,
                        parts,
                        consumed: vec![id],
                    });
                }
                Ok::<_, String>(WorkerResult::CutPreview { edits })
            })()
            .unwrap_or_else(|error| WorkerResult::Failed { error });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::Cut);
        self.cut_preview = None;
        self.status = self.t(Text::Working).to_owned();
        self.status_is_error = false;
    }

    fn apply_cut_preview(&mut self) {
        let Some(preview) = self.cut_preview.take() else {
            return;
        };
        if preview.source_revision != self.revision {
            self.set_error("The scene changed after the cut preview was created".into());
            return;
        }
        match self.scene.replace_world_geometry_batch(preview.edits) {
            Ok(report) => {
                self.invalidate_job();
                self.status = format!(
                    "{} · {}: {}",
                    self.t(Text::GeometryDone),
                    self.t(Text::Models),
                    report.models_added
                );
                self.status_is_error = false;
            }
            Err(error) => self.set_error(error),
        }
    }

    fn cut_preview_dialog(&mut self, ctx: &egui::Context) {
        if self.cut_preview.is_none() {
            return;
        }
        let mut apply = false;
        let mut cancel = false;
        let part_count = self
            .cut_preview
            .as_ref()
            .map_or(0, |preview| preview.scene.models().len());
        egui::Window::new(self.t(Text::CutPreview))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(format!("{}: {part_count}", self.t(Text::Models)));
                ui.label(self.t(Text::CutPreviewHint));
                ui.horizontal(|ui| {
                    if theme::primary_button(ui, self.t(Text::CutApply), true, None).clicked() {
                        apply = true;
                    }
                    if theme::secondary_button(ui, self.t(Text::Cancel), true, None).clicked() {
                        cancel = true;
                    }
                });
            });
        if apply {
            self.apply_cut_preview();
        } else if cancel {
            self.cut_preview = None;
        }
    }

    fn start_mesh_operation(&mut self, operation: Operation, ctx: &egui::Context) {
        let Some(model) = self.scene.selected_model() else {
            return;
        };
        let id = model.id;
        if operation == Operation::Thickness {
            self.thickness_model = None;
            self.thickness_heatmap = None;
        }
        let mesh = match operation {
            Operation::Hollow => model.preparation_base_mesh.as_ref().clone(),
            Operation::DrainManual | Operation::DrainEdit(_) | Operation::DrainDelete(_)
                if model.hollowing_recipe.is_some() =>
            {
                model.preparation_base_mesh.as_ref().clone()
            }
            _ => model.label_base_mesh.as_ref().clone(),
        };
        let world_mesh = model.world_mesh();
        let hollowing_recipe = match operation {
            Operation::Hollow => {
                let mut recipe = model.hollowing_recipe.clone().unwrap_or_default();
                recipe.settings = self.hollowing_settings();
                Some(recipe)
            }
            Operation::DrainManual => model.hollowing_recipe.clone().map(|mut recipe| {
                recipe.drains.push(crate::project::DrainRecipe {
                    center_mm: self.drain_center,
                    direction_xyz: self.drain_direction,
                    diameter_mm: self.drain_diameter,
                    length_mm: self.drain_length,
                });
                recipe
            }),
            Operation::DrainEdit(index) => model.hollowing_recipe.clone().map(|mut recipe| {
                if let Some(drain) = recipe.drains.get_mut(index) {
                    *drain = crate::project::DrainRecipe {
                        center_mm: self.drain_center,
                        direction_xyz: self.drain_direction,
                        diameter_mm: self.drain_diameter,
                        length_mm: self.drain_length,
                    };
                }
                recipe
            }),
            Operation::DrainDelete(index) => model.hollowing_recipe.clone().map(|mut recipe| {
                if index < recipe.drains.len() {
                    recipe.drains.remove(index);
                }
                recipe
            }),
            _ => None,
        };
        if matches!(
            operation,
            Operation::DrainEdit(_) | Operation::DrainDelete(_)
        ) && hollowing_recipe.is_none()
        {
            self.set_error("The model has no hollowing recipe".into());
            return;
        }
        let operand = match operation {
            Operation::Boolean(_) => {
                let Some(operand_id) = self.geometry.operand.filter(|operand_id| {
                    *operand_id != id && self.scene.model(*operand_id).is_some()
                }) else {
                    self.set_error(self.t(Text::SelectBooleanOperand).into());
                    return;
                };
                Some((
                    operand_id,
                    self.scene.model(operand_id).unwrap().world_mesh(),
                ))
            }
            _ => None,
        };
        let wall_thickness = self.wall_thickness;
        let drain_diameter = self.drain_diameter;
        let target_height = self.target_height;
        let prepare_hollow = self.prepare_hollow;
        let thickness_threshold = self.thickness_threshold;
        let plane =
            lumislice_mesh_ops::Plane::new(self.geometry.plane_point, self.geometry.plane_normal);
        let shells = self.geometry.shells.clone();
        let shell_index = self.geometry.selected_shell;
        let coating_thickness = self.geometry.coating_thickness;
        let sharp_angle = self.geometry.sharp_angle;
        let wrap_resolution = self.geometry.wrap_resolution;
        let manual_hole = lumislice_mesh_ops::DirectedDrainHole::new(
            self.drain_center,
            self.drain_direction,
            self.drain_length,
        );
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let world_result =
                |meshes: Vec<Mesh>,
                 consumed,
                 report: Option<lumislice_mesh_ops::AdvancedRepairReport>| {
                    WorkerResult::WorldMeshes {
                        operation,
                        id,
                        meshes,
                        consumed,
                        report: report.map(Box::new),
                    }
                };
            let result = match operation {
                Operation::Hollow => {
                    let recipe = hollowing_recipe.clone().unwrap();
                    engine::evaluate_hollowing_recipe(&mesh, &recipe).map(|mesh| {
                        WorkerResult::Hollowed {
                            operation,
                            id,
                            mesh,
                            recipe,
                        }
                    })
                }
                Operation::Analyze => Ok(WorkerResult::Analyzed {
                    report: engine::analyze_model(&world_mesh),
                }),
                Operation::Thickness => engine::model_thickness(
                    &world_mesh,
                    lumislice_mesh_ops::ThicknessOptions {
                        minimum_thickness_mm: thickness_threshold,
                        ..Default::default()
                    },
                )
                .map(|report| WorkerResult::ThicknessChecked { id, report }),
                Operation::Prepare => engine::prepare_model(
                    &mesh,
                    lumislice_mesh_ops::PrepOptions {
                        target_height_mm: target_height,
                        hollow: prepare_hollow.then_some(lumislice_mesh_ops::HollowOptions {
                            wall_thickness_mm: wall_thickness,
                            drain_diameter_mm: drain_diameter,
                        }),
                        thickness: lumislice_mesh_ops::ThicknessOptions {
                            minimum_thickness_mm: thickness_threshold,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                )
                .map(|(mesh, report)| WorkerResult::Prepared {
                    id,
                    mesh,
                    report: Box::new(report),
                }),
                Operation::DrainManual | Operation::DrainEdit(_) | Operation::DrainDelete(_)
                    if hollowing_recipe.is_some() =>
                {
                    let recipe = hollowing_recipe.clone().unwrap();
                    engine::evaluate_hollowing_recipe(&mesh, &recipe).map(|mesh| {
                        WorkerResult::Hollowed {
                            operation,
                            id,
                            mesh,
                            recipe,
                        }
                    })
                }
                Operation::DrainManual => engine::drain_model(&mesh, drain_diameter, manual_hole)
                    .map(|mesh| WorkerResult::Mesh {
                        operation,
                        id,
                        mesh,
                    }),
                Operation::Boolean(boolean_operation) => {
                    let (operand_id, operand_mesh) = operand.unwrap();
                    lumislice_mesh_ops::boolean(&world_mesh, &operand_mesh, boolean_operation)
                        .map(|mesh| world_result(vec![mesh], vec![id, operand_id], None))
                        .map_err(|error| error.to_string())
                }
                Operation::Cut => lumislice_mesh_ops::cut(&world_mesh, plane)
                    .map(|mesh| world_result(vec![mesh], vec![id], None))
                    .map_err(|error| error.to_string()),
                Operation::Split => lumislice_mesh_ops::split(&world_mesh, plane)
                    .map(|parts| world_result(vec![parts.positive, parts.negative], vec![id], None))
                    .map_err(|error| error.to_string()),
                Operation::Repair => lumislice_mesh_ops::repair(&world_mesh)
                    .map(|(mesh, report)| world_result(vec![mesh], vec![id], Some(report)))
                    .map_err(|error| error.to_string()),
                Operation::ExtractShells => lumislice_mesh_ops::extract_shells(&world_mesh)
                    .map(|shells| WorkerResult::ShellsExtracted { id, shells })
                    .map_err(|error| error.to_string()),
                Operation::KeepShell => {
                    lumislice_mesh_ops::shell_selection_report(&world_mesh, &shells, shell_index)
                        .map(|(mesh, report)| world_result(vec![mesh], vec![id], Some(report)))
                        .map_err(|error| error.to_string())
                }
                Operation::Coat => lumislice_mesh_ops::coat(&world_mesh, coating_thickness)
                    .map(|(mesh, report)| world_result(vec![mesh], vec![id], Some(report)))
                    .map_err(|error| error.to_string()),
                Operation::OuterWrap => {
                    lumislice_mesh_ops::outer_wrap(&world_mesh, wrap_resolution)
                        .map(|(mesh, report)| world_result(vec![mesh], vec![id], Some(report)))
                        .map_err(|error| error.to_string())
                }
                Operation::DetectSharp => {
                    lumislice_mesh_ops::detect_sharp_triangles(&world_mesh, sharp_angle)
                        .map(|triangles| WorkerResult::SharpDetected { id, triangles })
                        .map_err(|error| error.to_string())
                }
                Operation::RemoveSharp => {
                    lumislice_mesh_ops::remove_sharp_triangles(&world_mesh, sharp_angle)
                        .map(|(mesh, report)| world_result(vec![mesh], vec![id], Some(report)))
                        .map_err(|error| error.to_string())
                }
                _ => unreachable!(),
            }
            .unwrap_or_else(|error| WorkerResult::Failed { error });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(operation);
        self.slice_progress = None;
        self.status = self.t(Text::Working).to_owned();
        self.status_is_error = false;
    }

    fn change_support_level(&mut self, level: SupportLevel, ctx: &egui::Context) {
        if level == self.support_level || self.busy.is_some() {
            return;
        }
        let regeneration_target =
            support_regeneration_target(&self.scene, self.support_level, level);
        self.support_level = level;
        let previous = self.scene.support_profile();
        if let Ok(mut profile) = SupportProfile::load(level) {
            profile.structure = previous.structure;
            profile.crosslinks = previous.crosslinks;
            profile.model_clearance_mm = previous.model_clearance_mm;
            profile.branch_spacing_mm = previous.branch_spacing_mm;
            profile.branch_diameter_mm = previous.branch_diameter_mm;
            profile.branch_angle_degrees = previous.branch_angle_degrees;
            self.scene.set_support_profile(profile);
        }
        self.invalidate_job();
        if regeneration_target.is_some() {
            self.start_support_generation(ctx);
        }
    }

    fn start_support_generation(&mut self, ctx: &egui::Context) {
        let Some(id) = self.scene.selected() else {
            return;
        };
        let level = self.support_level;
        let profile = self.scene.support_profile();
        self.start_support_generation_for(id, level, profile, ctx);
    }

    fn start_support_generation_for(
        &mut self,
        id: ModelId,
        level: SupportLevel,
        profile: SupportProfile,
        ctx: &egui::Context,
    ) -> bool {
        if self.busy.is_some() {
            return false;
        }
        let Some(model) = self.scene.model(id) else {
            return false;
        };
        let mesh = model.world_mesh();
        let regions = model.support_regions.clone();
        let layer_height = self.print_profile.settings().layer_height_mm;
        let machine = self.machine_profile();
        let (sender, receiver) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let worker_ctx = ctx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let progress_sender = sender.clone();
            let progress_ctx = ctx.clone();
            let result = run_support_generation_with_control(
                id,
                mesh,
                regions,
                level,
                profile,
                machine,
                layer_height,
                move |completed, total| {
                    let _ =
                        progress_sender.send(WorkerResult::SupportProgress { completed, total });
                    progress_ctx.request_repaint();
                },
                move || worker_cancel.load(Ordering::Relaxed),
            );
            let _ = sender.send(result);
            worker_ctx.request_repaint();
        });
        self.support_generation_profile = Some(profile);
        self.support_generation_revision = Some(self.revision);
        self.worker_rx = Some(receiver);
        self.support_cancel = Some(cancel);
        self.busy = Some(Operation::Supports);
        self.slice_progress = Some((0, 0));
        self.status = self.t(Text::Working).to_owned();
        self.status_is_error = false;
        true
    }

    fn start_slicing(&mut self, ctx: &egui::Context) {
        let models = self.models_for_slicing();
        if models.is_empty() {
            return;
        }
        if self.slicing_out_of_bounds() {
            self.status = self.t(Text::SliceBlockedOutside).to_owned();
            self.status_is_error = true;
            return;
        }
        let format = match self.validated_output() {
            Ok(format) => format,
            Err(error) => {
                self.set_error(error);
                return;
            }
        };
        if let Err(error) = self.print_profile.settings().validate() {
            self.set_error(error);
            return;
        }
        let machine = self.machine_profile();
        let settings = self.print_profile.settings().clone();
        let options = engine::SliceOptions {
            support_structure: self.scene.support_profile().structure,
            crosslinks: self.scene.support_profile().crosslinks,
            support_parameters: Some(self.scene.support_profile()),
        };
        let revision = self.revision;
        let platform_id = self.platforms.active_id();
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let progress_sender = sender.clone();
            let progress_ctx = ctx.clone();
            let result = match engine::slice_parameter_jobs_with_options_and_progress(
                &models,
                &machine,
                &settings,
                options,
                move |completed, total| {
                    if progress_sender
                        .send(WorkerResult::SliceProgress {
                            platform_id,
                            revision,
                            completed,
                            total,
                        })
                        .is_ok()
                    {
                        progress_ctx.request_repaint();
                    }
                },
            ) {
                Ok(jobs) => WorkerResult::Sliced {
                    platform_id,
                    jobs,
                    format,
                    revision,
                },
                Err(error) => WorkerResult::Failed { error },
            };
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::Slice);
        self.slice_progress = Some((0, 0));
        self.status = self.t(Text::Working).to_owned();
        self.status_is_error = false;
    }

    fn start_collision_detection(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() || self.scene.models().len() < 2 {
            return;
        }
        let models = self.scene.models().to_vec();
        let revision = self.revision;
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let report = crate::collision::detect_collisions(&models);
            let _ = sender.send(WorkerResult::CollisionsChecked { report, revision });
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::Collision);
        self.slice_progress = None;
        self.status = self.t(Text::Working).to_owned();
        self.status_is_error = false;
    }

    fn ensure_overhang_detection(&mut self, ctx: &egui::Context) {
        if !self.overhangs_enabled || !self.highlight_dirty || self.highlight_busy {
            return;
        }
        if self.scene.models().is_empty() {
            self.highlight_dirty = false;
            return;
        }
        self.start_overhang_detection(ctx);
    }

    fn start_overhang_detection(&mut self, ctx: &egui::Context) {
        let models = self.scene.models().to_vec();
        let revision = self.highlight_revision;
        let platform_id = self.platforms.active_id();
        let angle = self.overhang_angle_degrees;
        let layer_height = self.print_profile.settings().layer_height_mm;
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let highlights = models
                .into_iter()
                .map(|model| {
                    let mesh = model.world_mesh();
                    let faces = crate::analysis::highlight_faces(&mesh, angle, layer_height);
                    (model.id, faces)
                })
                .collect();
            let _ = sender.send(HighlightWorkerResult {
                platform_id,
                revision,
                highlights,
            });
            ctx.request_repaint();
        });
        self.highlight_worker_rx = Some(receiver);
        self.highlight_busy = true;
    }

    fn poll_overhang_worker(&mut self) {
        let result = match self.highlight_worker_rx.as_ref() {
            Some(receiver) => match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    self.highlight_busy = false;
                    self.highlight_worker_rx = None;
                    self.highlight_dirty = false;
                    self.set_error(self.t(Text::OverhangWorkerStopped).into());
                    return;
                }
            },
            None => None,
        };
        let Some(result) = result else {
            return;
        };
        self.highlight_busy = false;
        self.highlight_worker_rx = None;
        if result.platform_id == self.platforms.active_id()
            && result.revision == self.highlight_revision
            && self.overhangs_enabled
        {
            self.overhang_highlights = Arc::new(result.highlights);
            self.highlight_dirty = false;
        }
    }

    fn start_model_export(&mut self, ctx: &egui::Context) {
        let Some(model) = self.scene.selected_model() else {
            return;
        };
        let mesh = model.world_mesh();
        let file_stem = model
            .source
            .as_deref()
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned())
            .filter(|stem| !stem.is_empty())
            .unwrap_or_else(|| "lumislice".into());
        let path = rfd::FileDialog::new()
            .set_file_name(format!("{file_stem}.stl"))
            .add_filter(self.t(Text::ModelFiles), &["stl", "obj", "3mf"])
            .save_file();
        let Some(path) = path else {
            return;
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = match engine::export_prepared_model(&mesh, &path) {
                Ok(bytes) => WorkerResult::Exported { bytes, path },
                Err(error) => WorkerResult::Failed { error },
            };
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::Export);
        self.status = self.t(Text::Working).to_owned();
        self.status_is_error = false;
    }

    fn start_export(&mut self, ctx: &egui::Context) {
        let Some(job) = self.job.clone() else {
            return;
        };
        let format = match self.export_output() {
            Ok(format) => format,
            Err(error) => {
                self.set_error(error);
                return;
            }
        };
        let file_stem = self
            .scene
            .selected_model()
            .and_then(|model| model.source.as_deref())
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned())
            .filter(|stem| !stem.is_empty())
            .unwrap_or_else(|| "lumislice".into());
        let path = rfd::FileDialog::new()
            .set_file_name(format!("{file_stem}.{}", format.extension()))
            .add_filter(
                format.extension().to_ascii_uppercase(),
                &[format.extension()],
            )
            .save_file();
        let Some(mut path) = path else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension(format.extension());
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let printer = self.printer().clone();
        std::thread::spawn(move || {
            let result = match engine::export_with_options(&job, &printer, &path, &format, None) {
                Ok(bytes) => WorkerResult::Exported { bytes, path },
                Err(error) => WorkerResult::Failed { error },
            };
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::Export);
        self.status = self.t(Text::Working).to_owned();
        self.status_is_error = false;
    }

    fn open_separate_models_export(&mut self) {
        self.model_export_selected = self.scene.models().iter().map(|model| model.id).collect();
        self.model_export_results.clear();
        let native = engine::OutputFormat::native(self.printer());
        self.model_export_format = if native.is_supported() {
            native
        } else {
            engine::OutputFormat::Ctb
        };
        self.show_model_export = true;
    }

    fn start_separate_models_export(&mut self, ctx: &egui::Context) {
        let Some(folder) = self.model_export_folder.clone() else {
            self.set_error(self.t(Text::NoExportFolder).into());
            return;
        };
        let models = self.scene.models().to_vec();
        let selected = self.model_export_selected.clone();
        let printer = self.printer().clone();
        let settings = self.print_profile.settings().clone();
        let format = self.model_export_format.clone();
        let slice_options = engine::SliceOptions {
            support_structure: self.scene.support_profile().structure,
            crosslinks: self.scene.support_profile().crosslinks,
            support_parameters: Some(self.scene.support_profile()),
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = crate::model_export::export_models_separately(
                &models,
                &selected,
                &printer,
                &settings,
                crate::model_export::SeparateExportOptions {
                    folder: &folder,
                    format: &format,
                    slice_options,
                },
            )
            .map(|results| WorkerResult::ModelsExported { results })
            .unwrap_or_else(|error| WorkerResult::Failed { error });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::SeparateExport);
        self.status = self.t(Text::Working).to_owned();
        self.status_is_error = false;
    }

    fn separate_models_export_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.show_model_export {
            return;
        }
        let mut open = self.show_model_export;
        let mut start = false;
        let ctx = ui.ctx().clone();
        let models: Vec<(ModelId, String)> = self
            .scene
            .models()
            .iter()
            .map(|model| (model.id, model.name.clone()))
            .collect();
        egui::Window::new(self.t(Text::SeparateModels))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(egui::vec2(560.0, 480.0))
            .show(ui, |ui| {
                ui.label(RichText::new(self.t(Text::SeparateModelsHint)).color(theme::MUTED));
                ui.horizontal(|ui| {
                    if ui.button(self.t(Text::SelectAll)).clicked() {
                        self.model_export_selected = models.iter().map(|(id, _)| *id).collect();
                    }
                    if ui.button(self.t(Text::SelectNone)).clicked() {
                        self.model_export_selected.clear();
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt("separate-model-selection")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        for (id, name) in &models {
                            let mut selected = self.model_export_selected.contains(id);
                            if ui.checkbox(&mut selected, name).changed() {
                                if selected {
                                    self.model_export_selected.insert(*id);
                                } else {
                                    self.model_export_selected.remove(id);
                                }
                            }
                        }
                    });
                layout::property_grid(ui, "separate-export-grid", |ui| {
                    ui.label(self.t(Text::ExportFolder));
                    layout::property_cell(ui, |ui| {
                        let folder = self
                            .model_export_folder
                            .as_deref()
                            .map(display_path)
                            .unwrap_or_else(|| self.t(Text::ChooseFolder).into());
                        if ui.button(folder).clicked() {
                            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                self.model_export_folder = Some(folder);
                            }
                        }
                    });
                    ui.end_row();
                    ui.label(self.t(Text::ExportFormat));
                    layout::property_cell(ui, |ui| {
                        egui::ComboBox::from_id_salt("separate-export-format")
                            .selected_text(
                                self.model_export_format.extension().to_ascii_uppercase(),
                            )
                            .show_ui(ui, |ui| {
                                for format in crate::model_export::supported_formats() {
                                    ui.selectable_value(
                                        &mut self.model_export_format,
                                        format.clone(),
                                        format.extension().to_ascii_uppercase(),
                                    );
                                }
                            });
                    });
                    ui.end_row();
                });
                if theme::primary_button(
                    ui,
                    self.t(Text::StartSeparateExport),
                    self.busy.is_none()
                        && !self.model_export_selected.is_empty()
                        && self.model_export_folder.is_some(),
                    None,
                )
                .clicked()
                {
                    start = true;
                }
                if !self.model_export_results.is_empty() {
                    ui.separator();
                    ui.label(
                        RichText::new(self.t(Text::ModelExportResults))
                            .color(theme::TEXT)
                            .strong(),
                    );
                    egui::ScrollArea::vertical()
                        .id_salt("separate-model-results")
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for result in &self.model_export_results {
                                ui.group(|ui| {
                                    ui.label(
                                        RichText::new(&result.name).color(theme::TEXT).strong(),
                                    );
                                    ui.label(
                                        RichText::new(display_path(&result.path))
                                            .color(theme::MUTED)
                                            .small(),
                                    );
                                    match &result.result {
                                        Ok(exported) => {
                                            ui.label(format!(
                                                "{} · {} {} · {} {}",
                                                self.t(Text::ExportSucceeded),
                                                exported.layers,
                                                self.t(Text::Layers),
                                                exported.bytes,
                                                self.t(Text::Bytes),
                                            ));
                                            ui.label(
                                                RichText::new(compact_estimate(
                                                    &exported.estimate,
                                                    self.print_profile.settings(),
                                                    self.language,
                                                ))
                                                .color(theme::MUTED)
                                                .small(),
                                            );
                                        }
                                        Err(error) => {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{}: {error}",
                                                    self.t(Text::ExportFailed)
                                                ))
                                                .color(egui::Color32::from_rgb(255, 135, 125)),
                                            );
                                        }
                                    }
                                });
                            }
                        });
                }
            });
        self.show_model_export = open;
        if start {
            self.start_separate_models_export(&ctx);
        }
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        // Drain every queued message in one frame. The slicer reports progress
        // from a background thread far more often than frames are drawn, and
        // taking one message per frame left the final result stuck behind
        // hundreds of stale progress updates (the GUI looked frozen).
        let result = loop {
            let Some(receiver) = self.worker_rx.as_ref() else {
                return;
            };
            match receiver.try_recv() {
                Ok(WorkerResult::SliceProgress {
                    platform_id,
                    revision,
                    completed,
                    total,
                }) => {
                    if platform_id == self.platforms.active_id() && revision == self.revision {
                        self.slice_progress = Some((completed, total));
                        self.agent_slice_progress(completed, total);
                    }
                }
                Ok(WorkerResult::SupportProgress { completed, total }) => {
                    let completed = self
                        .slice_progress
                        .map_or(completed, |(previous, _)| previous.max(completed));
                    self.slice_progress = Some((completed, total));
                    self.agent_support_progress(completed, total);
                }
                Ok(WorkerResult::OrientationProgress { completed, total }) => {
                    self.slice_progress = Some((completed as u32, total as u32));
                    self.agent_orient_progress(completed, total);
                }
                Ok(result) => break result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.busy = None;
                    self.worker_rx = None;
                    self.set_error(self.t(Text::WorkerStopped).into());
                    return;
                }
            }
        };
        self.busy = None;
        self.slice_progress = None;
        self.support_cancel = None;
        self.worker_rx = None;
        match result {
            WorkerResult::Mesh {
                operation,
                id,
                mesh,
            } => {
                if self.scene.replace_mesh(id, Arc::new(mesh)) {
                    self.invalidate_job();
                    self.status = self
                        .t(match operation {
                            Operation::Hollow => Text::HollowDone,
                            Operation::DrainManual => Text::DrainDone,
                            _ => Text::SupportsDone,
                        })
                        .to_owned();
                    self.status_is_error = false;
                }
            }
            WorkerResult::Hollowed {
                operation,
                id,
                mesh,
                recipe,
            } => {
                if self.scene.apply_hollowing(id, Arc::new(mesh), recipe) {
                    self.invalidate_job();
                    if matches!(operation, Operation::DrainDelete(_)) {
                        self.selected_drain = None;
                    }
                    self.drain_drag_active = false;
                    self.status = self
                        .t(if operation == Operation::Hollow {
                            Text::HollowDone
                        } else {
                            Text::DrainDone
                        })
                        .to_owned();
                    self.status_is_error = false;
                }
            }
            WorkerResult::WorldMeshes {
                operation,
                id,
                meshes,
                consumed,
                report,
            } => {
                let base_name = self
                    .scene
                    .model(id)
                    .map(|model| model.name.clone())
                    .unwrap_or_else(|| self.t(Text::Model).to_owned());
                let operation_name = match operation {
                    Operation::Boolean(lumislice_mesh_ops::BooleanOperation::Union) => {
                        self.t(Text::Union)
                    }
                    Operation::Boolean(lumislice_mesh_ops::BooleanOperation::Difference) => {
                        self.t(Text::Difference)
                    }
                    Operation::Boolean(lumislice_mesh_ops::BooleanOperation::Intersection) => {
                        self.t(Text::Intersection)
                    }
                    Operation::Cut => self.t(Text::Cut),
                    Operation::Split => self.t(Text::Split),
                    Operation::Repair | Operation::RemoveSharp => self.t(Text::Repair),
                    Operation::KeepShell => self.t(Text::KeepShell),
                    Operation::Coat => self.t(Text::ApplyCoating),
                    _ => self.t(Text::GeometryOperations),
                };
                let parts = meshes
                    .into_iter()
                    .enumerate()
                    .map(|(index, mesh)| {
                        let name = if operation == Operation::Split {
                            format!(
                                "{} {}",
                                base_name,
                                if index == 0 {
                                    self.t(Text::PositivePart)
                                } else {
                                    self.t(Text::NegativePart)
                                }
                            )
                        } else {
                            format!("{base_name} {operation_name}")
                        };
                        (name, mesh)
                    })
                    .collect();
                match self.scene.replace_world_geometry(id, parts, &consumed) {
                    Ok(edit) => {
                        self.invalidate_job();
                        self.geometry.clear_results();
                        if let Some(report) = report {
                            self.mesh_report = Some(report.after.clone());
                            self.geometry.repair_report = Some(*report);
                        }
                        self.status = format!(
                            "{} · {}: {} · {}: {} · {}: {}",
                            self.t(Text::GeometryDone),
                            self.t(Text::Models),
                            edit.models_added,
                            self.t(Text::SupportsPreserved),
                            edit.supports_preserved,
                            self.t(Text::SupportsRemoved),
                            edit.supports_removed,
                        );
                        self.status_is_error = false;
                    }
                    Err(error) => self.set_error(error),
                }
            }
            WorkerResult::CutPreview { edits } => {
                let mut preview_scene = self.scene.clone();
                match preview_scene.replace_world_geometry_batch(edits.clone()) {
                    Ok(_) => {
                        self.cut_preview = Some(CutPreviewState {
                            scene: preview_scene,
                            edits,
                            source_revision: self.revision,
                        });
                        self.status = self.t(Text::CutPreview).to_owned();
                        self.status_is_error = false;
                    }
                    Err(error) => self.set_error(error),
                }
            }
            WorkerResult::ShellsExtracted { id, shells } => {
                if self.scene.model(id).is_some() {
                    let count = shells.len();
                    self.geometry.shells = shells;
                    self.geometry.selected_shell = 0;
                    self.status = format!("{}: {count}", self.t(Text::ShellCount));
                    self.status_is_error = false;
                }
            }
            WorkerResult::SharpDetected { id, triangles } => {
                if self.scene.model(id).is_some() {
                    let count = triangles.len();
                    self.geometry.sharp_triangles = triangles;
                    self.status = format!("{}: {count}", self.t(Text::SharpTriangles));
                    self.status_is_error = false;
                }
            }
            WorkerResult::Analyzed { report } => {
                self.status = self.t(Text::AnalysisDone).to_owned();
                self.status_is_error = false;
                self.mesh_report = Some(report);
            }
            WorkerResult::CollisionsChecked { report, revision } => {
                if revision == self.revision {
                    self.status = format!(
                        "{}: {}",
                        self.t(Text::CollisionDetectionDone),
                        report.pairs.len()
                    );
                    self.status_is_error = false;
                    self.collision_highlights = Arc::new(report.highlights.clone());
                    self.collision_report = Some(report);
                } else {
                    self.status = self.t(Text::Ready).to_owned();
                    self.status_is_error = false;
                }
            }
            WorkerResult::ThicknessChecked { id, report } => {
                self.status = format!(
                    "{}: {}",
                    self.t(Text::ThicknessDone),
                    report.violation_count
                );
                self.status_is_error = false;
                self.thickness_model = Some(id);
                self.thickness_heatmap = Some(Arc::new(crate::analysis::ThicknessHeatMap::new(
                    id,
                    &report,
                    self.thickness_threshold,
                )));
                self.thickness_report = Some(report);
            }
            WorkerResult::Prepared { id, mesh, report } => {
                if self.scene.replace_mesh(id, Arc::new(mesh)) {
                    self.invalidate_job();
                    self.mesh_report = Some(report.repair.after.clone());
                    self.thickness_report = Some(report.thickness.clone());
                    self.status = self.t(Text::PreparationDone).to_owned();
                    self.status_is_error = false;
                }
            }
            WorkerResult::Oriented {
                id,
                transform,
                source_transform,
                orientation,
            } => {
                if self.agent_orient_cancelled() {
                    self.agent_orient_operation = None;
                    return;
                }
                if self.scene.model(id).map(|model| model.transform) != Some(source_transform) {
                    self.fail_agent_orient("The model changed while orientation was running");
                    self.set_error("The model changed while orientation was running".into());
                    return;
                }
                let applied = if transform == source_transform {
                    Ok(())
                } else {
                    self.scene.set_transform(id, transform)
                };
                match applied {
                    Ok(()) => {
                        if orientation.is_some() {
                            self.invalidate_job();
                        }
                        if let Some(orientation) = orientation {
                            self.status = format!(
                                "{}: X {:.0}°, Y {:.0}° · {:.1} mm",
                                self.t(Text::AutoOrientDone),
                                orientation.rotation_deg[0],
                                orientation.rotation_deg[1],
                                orientation.height_mm
                            );
                            if let Some(estimate) = orientation.support_estimate {
                                self.status.push_str(&format!(
                                    " · {} {} · {:.1} mm³",
                                    estimate.contact_count,
                                    localized(self.language, "contacts", "контактов"),
                                    estimate.volume_mm3
                                ));
                            }
                            self.finish_agent_orient(orientation, id);
                        }
                        self.status_is_error = false;
                    }
                    Err(error) => {
                        self.fail_agent_orient(&error);
                        self.set_error(error);
                    }
                }
            }
            WorkerResult::SupportsGenerated {
                id,
                contacts,
                level,
            } => {
                let profile = self
                    .support_generation_profile
                    .take()
                    .unwrap_or_else(|| self.scene.support_profile());
                if self.agent_support_cancelled() {
                    self.agent_support_operation = None;
                    self.support_generation_revision = None;
                    return;
                }
                let generated = contacts.len();
                let revision_unchanged = self
                    .support_generation_revision
                    .take()
                    .is_none_or(|revision| revision == self.revision);
                let applied = revision_unchanged
                    && self
                        .scene
                        .regenerate_auto_supports_with_regions_from_world(id, contacts, level);
                if applied {
                    self.scene.set_support_profile(profile);
                    self.support_level = level;
                    self.invalidate_job();
                    self.manual_supports = true;
                    self.view_mode = ViewMode::Model;
                    self.status = self.t(Text::SupportsDone).to_owned();
                    self.status_is_error = false;
                }
                self.finish_agent_support(id, generated, applied);
            }
            WorkerResult::Sliced {
                platform_id,
                jobs,
                format,
                revision,
            } => {
                if self.agent_slice_cancelled() {
                    self.agent_slice_operation = None;
                    return;
                }
                if jobs.is_empty() {
                    if platform_id == self.platforms.active_id() {
                        self.set_error("Slicing produced no parameter jobs".into());
                    }
                    return;
                }
                let mut backend_status = format!(
                    "{}: {}",
                    self.t(Text::SlicerBackend),
                    jobs[0]
                        .slicer_backend
                        .map(|backend| backend.to_string())
                        .unwrap_or_default()
                );
                if let Some(adapter) = &jobs[0].gpu_adapter {
                    backend_status.push_str(&format!(" · {adapter}"));
                }
                if jobs[0].gpu_fallback.is_some() {
                    backend_status.push_str(&format!(" · {}", self.t(Text::GpuFallback)));
                }
                if platform_id == self.platforms.active_id() {
                    if revision == self.revision {
                        let estimate = PrintEstimate::from_job(&jobs[0].job);
                        self.status = format!("{} · {backend_status}", self.t(Text::SliceDone));
                        self.status_is_error = false;
                        self.layer_selection = LayerSelection::default();
                        self.layer_view.reset();
                        self.layer_editor = LayerEditor::default();
                        self.layer_reference = None;
                        self.layer_reference_name.clear();
                        self.layer_texture = None;
                        self.layer_texture_number = None;
                        self.mini_view = None;
                        self.mini_texture = None;
                        self.mini_texture_number = None;
                        self.clear_layer_issues();
                        self.set_workspace_tab(WorkspaceTab::Preview);
                        self.estimate_job = None;
                        self.estimate = Some(estimate);
                        self.job = Some(jobs[0].job.clone());
                        self.selected_parameter_job = 0;
                        self.parameter_jobs = jobs;
                        self.job_is_imported = false;
                        self.job_format = Some(format);
                        self.finish_agent_slice(true);
                    } else {
                        self.finish_agent_slice(false);
                        self.status = self.t(Text::Ready).to_owned();
                        self.status_is_error = false;
                    }
                } else {
                    let key = PlatformRevision {
                        id: platform_id,
                        revision,
                    };
                    match self.platforms.complete_parameter_slice(key, jobs, format) {
                        SliceCompletion::Applied => {
                            self.status = format!("{} · {backend_status}", self.t(Text::SliceDone));
                            self.status_is_error = false;
                        }
                        SliceCompletion::Stale | SliceCompletion::Missing => {}
                    }
                }
            }
            WorkerResult::Exported { bytes, path } => {
                self.status = format!(
                    "{}: {} ({} {})",
                    self.t(Text::ExportDone),
                    display_path(&path),
                    bytes,
                    self.t(Text::Bytes)
                );
                self.status_is_error = false;
            }
            WorkerResult::ModelsExported { results } => {
                let ok = results
                    .iter()
                    .filter(|result| result.result.is_ok())
                    .count();
                let failed = results.len() - ok;
                self.status = format!(
                    "{} · {}",
                    self.t(Text::SeparateExportDone),
                    self.t(Text::SeparateExportSummary)
                        .replace("{ok}", &ok.to_string())
                        .replace("{failed}", &failed.to_string())
                );
                self.status_is_error = failed > 0;
                self.model_export_results = results;
                self.show_model_export = true;
            }
            WorkerResult::BatchMeshesExported { entries } => {
                self.status = format!("{}: {}", self.t(Text::ExportSucceeded), entries.len());
                self.status_is_error = false;
            }
            WorkerResult::CalibrationExported { files, path } => {
                self.status = format!(
                    "{}: {files} · {}",
                    self.t(Text::CalibrationDone),
                    display_path(&path)
                );
                self.status_is_error = false;
            }
            WorkerResult::NetworkDiscovered { printers } => {
                if let Some(printer) = printers.first() {
                    self.network_printer_id = printer.descriptor.id.clone();
                    self.network_printer_name = printer.descriptor.name.clone();
                    self.network_address = printer.address.clone();
                    self.network_port = printer.port;
                    self.network_status = printer.descriptor.name.clone();
                } else {
                    self.network_status = self.t(Text::NetworkNoPrinters).to_owned();
                }
            }
            WorkerResult::NetworkStatus { status } => {
                self.network_status = format!(
                    "{} · {} · {}/{}",
                    status.state,
                    status.job.unwrap_or_default(),
                    status.current_layer.unwrap_or(0),
                    status.total_layers.unwrap_or(0)
                );
                if let Some(progress) = status.progress_percent {
                    self.network_status.push_str(&format!(" · {progress:.1}%"));
                }
            }
            WorkerResult::NetworkUploaded { receipt } => {
                self.network_status = format!(
                    "{}: {} {}",
                    self.t(Text::NetworkUploadDone),
                    receipt.id.unwrap_or_default(),
                    receipt.state.unwrap_or_default()
                );
            }
            WorkerResult::LayerIssuesAnalyzed { report } => {
                self.status = format!("{}: {}", self.t(Text::LayerIssuesDone), report.issues.len());
                self.status_is_error = false;
                self.layer_issues = Some(report);
                if !self
                    .layer_issues
                    .as_ref()
                    .is_none_or(|report| report.issues.is_empty())
                {
                    self.focus_layer_issue(0);
                }
            }
            WorkerResult::Failed { error } => {
                self.support_generation_profile = None;
                self.support_generation_revision = None;
                if error == lumislice_supports::SUPPORT_GENERATION_CANCELLED {
                    self.status = self.t(Text::GenerationCancelled).to_owned();
                    self.status_is_error = false;
                } else {
                    self.fail_agent_slice(&error);
                    self.fail_agent_orient(&error);
                    self.fail_agent_support(&error);
                    self.set_error(error);
                }
            }
            WorkerResult::SupportProgress { .. }
            | WorkerResult::SliceProgress { .. }
            | WorkerResult::OrientationProgress { .. }
            | WorkerResult::SectionCaps { .. } => unreachable!(),
        }
        self.start_next_auto_orient(ctx);
    }

    fn splash(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(theme::BACKGROUND))
            .show(ui, |ui| {
                let width = ui.available_width();
                let image_width = width.min(960.0);
                let image_height = image_width * 9.0 / 16.0;
                ui.add_space(((ui.available_height() - image_height) * 0.5).max(20.0));
                ui.vertical_centered(|ui| {
                    if let Some(texture) = &self.splash_texture {
                        ui.add(
                            egui::Image::new(texture)
                                .fit_to_exact_size(egui::vec2(image_width, image_height)),
                        );
                    }
                });
            });
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    fn workspace_tab_button(&self, ui: &mut egui::Ui, tab: WorkspaceTab) -> Option<WorkspaceTab> {
        let active = self.workspace_tab == tab;
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(136.0, 32.0), egui::Sense::click());
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.hovered() {
            ui.painter().rect_filled(rect, 3.0, theme::PANEL_ALT);
        }
        let color = if active { theme::ACCENT } else { theme::TEXT };
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 18.0, rect.center().y - 1.0),
            egui::vec2(18.0, 18.0),
        );
        icons::paint_workspace(ui.painter(), tab, icon_rect, color);
        ui.painter().text(
            egui::pos2(rect.left() + 34.0, rect.center().y - 1.0),
            egui::Align2::LEFT_CENTER,
            self.t(tab.label()),
            egui::FontId::proportional(13.0),
            color,
        );
        if active {
            ui.painter().line_segment(
                [
                    egui::pos2(rect.left() + 8.0, rect.bottom() - 1.0),
                    egui::pos2(rect.right() - 8.0, rect.bottom() - 1.0),
                ],
                egui::Stroke::new(2.0, theme::ACCENT),
            );
        }
        response.clicked().then_some(tab)
    }

    fn platform_menu(&mut self, ui: &mut egui::Ui) {
        let idle = self.busy.is_none() && !self.generation.is_active();
        let can_switch = !self.generation.is_active()
            && (self.busy.is_none() || self.busy == Some(Operation::Slice));
        let platforms: Vec<_> = self
            .platforms
            .iter()
            .map(|platform| (platform.id, platform.name.clone()))
            .collect();
        let active = self.platforms.active_id();
        let mut switch = None;
        let mut add = false;
        let mut duplicate = false;
        let mut rename = false;
        let mut delete = false;
        let active_name = self.platforms.active().name.clone();
        egui::ComboBox::from_id_salt("platform-menu")
            .selected_text(active_name)
            .width(140.0)
            .show_ui(ui, |ui| {
                for (id, name) in platforms {
                    let response = ui.add_enabled(
                        can_switch,
                        egui::Button::selectable(
                            id == active,
                            RichText::new(name).color(theme::TEXT),
                        ),
                    );
                    if response.clicked() {
                        switch = Some(id);
                        ui.close();
                    }
                }
                ui.separator();
                if ui
                    .add_enabled(idle, egui::Button::new(self.t(Text::AddPlatform)))
                    .clicked()
                {
                    add = true;
                    ui.close();
                }
                if ui
                    .add_enabled(idle, egui::Button::new(self.t(Text::DuplicatePlatform)))
                    .clicked()
                {
                    duplicate = true;
                    ui.close();
                }
                if ui
                    .add_enabled(idle, egui::Button::new(self.t(Text::RenamePlatform)))
                    .clicked()
                {
                    rename = true;
                    ui.close();
                }
                if ui
                    .add_enabled(
                        idle && self.platforms.len() > 1,
                        egui::Button::new(self.t(Text::DeletePlatform)),
                    )
                    .clicked()
                {
                    delete = true;
                    ui.close();
                }
            });
        if let Some(id) = switch {
            self.switch_platform(id);
        }
        if add {
            self.add_platform();
        }
        if duplicate {
            self.duplicate_platform();
        }
        if delete {
            self.delete_platform();
        }
        if rename {
            self.platform_rename = self.platforms.active().name.clone();
            self.show_platform_rename = true;
        }
    }

    fn platform_rename_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.show_platform_rename {
            return;
        }
        let mut open = self.show_platform_rename;
        let mut apply = false;
        egui::Window::new(self.t(Text::RenamePlatform))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ui, |ui| {
                ui.label(self.t(Text::PlatformName));
                let response = ui.text_edit_singleline(&mut self.platform_rename);
                if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    apply = true;
                }
                if ui.button(self.t(Text::Save)).clicked() {
                    apply = true;
                }
            });
        self.show_platform_rename = open;
        if apply {
            if let Err(error) = self.rename_platform() {
                self.show_platform_rename = true;
                self.set_error(error);
            }
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        layout::menu_bar().show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.label(
                    RichText::new("MEAIS Lumislice")
                        .size(18.0)
                        .color(theme::TEXT)
                        .strong(),
                );
                ui.separator();
                ui.menu_button(self.t(Text::File), |ui| {
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::Open,
                        Text::OpenModel,
                        Text::OpenModelHint,
                        "Ctrl+Shift+O",
                    );
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::OpenProject,
                        Text::OpenProject,
                        Text::OpenProjectHint,
                        "Ctrl+O",
                    );
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::SaveProject,
                        Text::SaveProject,
                        Text::SaveProjectHint,
                        "Ctrl+S",
                    );
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::SaveProjectAs,
                        Text::SaveProjectAs,
                        Text::SaveProjectHint,
                        "Ctrl+Shift+S",
                    );
                    let save_model = ui.add_enabled(
                        self.busy.is_none() && self.scene.selected_model().is_some(),
                        egui::Button::new(self.t(Text::SaveModelAs)),
                    );
                    if save_model
                        .on_hover_text(self.t(Text::SaveModelAsHint))
                        .clicked()
                    {
                        ui.close();
                        self.start_model_export(&ctx);
                    }
                    ui.menu_button(self.t(Text::RecentFiles), |ui| {
                        let paths: Vec<PathBuf> = self.recent.paths().to_vec();
                        if paths.is_empty() {
                            ui.label(
                                RichText::new(self.t(Text::NoRecentFiles)).color(theme::MUTED),
                            );
                        }
                        for path in paths {
                            let label = path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.display().to_string());
                            if ui
                                .button(RichText::new(label).color(theme::TEXT))
                                .on_hover_text(path.display().to_string())
                                .clicked()
                            {
                                ui.close();
                                self.load_paths(vec![path], ui.ctx());
                            }
                        }
                        if !self.recent.paths().is_empty() {
                            ui.separator();
                            if ui
                                .button(
                                    RichText::new(self.t(Text::ClearRecentFiles))
                                        .color(theme::TEXT),
                                )
                                .clicked()
                            {
                                self.recent.clear();
                                if let Some(store) = &self.recent_store {
                                    let _ = self.recent.save(store);
                                }
                            }
                        }
                    });
                    ui.separator();
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::Export,
                        Text::Export,
                        Text::ExportHint,
                        "Ctrl+E",
                    );
                    if ui
                        .add_enabled(
                            self.busy.is_none() && !self.scene.models().is_empty(),
                            egui::Button::new(self.t(Text::SeparateModels)),
                        )
                        .on_hover_text(self.t(Text::SeparateModelsHint))
                        .clicked()
                    {
                        self.open_separate_models_export();
                        ui.close();
                    }
                    ui.separator();
                    self.menu_command(ui, &ctx, Command::Exit, Text::Exit, Text::Exit, "Ctrl+Q");
                });
                ui.menu_button(self.t(Text::Edit), |ui| {
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::Undo,
                        Text::Undo,
                        Text::UndoHint,
                        "Ctrl+Z",
                    );
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::Redo,
                        Text::Redo,
                        Text::RedoHint,
                        "Ctrl+Shift+Z",
                    );
                    ui.separator();
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::Duplicate,
                        Text::Duplicate,
                        Text::DuplicateHint,
                        "Ctrl+D",
                    );
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::Delete,
                        Text::Delete,
                        Text::DeleteHint,
                        "X / Delete",
                    );
                    ui.separator();
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::SelectAll,
                        Text::SelectAll,
                        Text::SelectAllHint,
                        "A",
                    );
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::HideSelected,
                        Text::HideSelected,
                        Text::HideSelectedHint,
                        "H",
                    );
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::UnhideAll,
                        Text::UnhideAll,
                        Text::UnhideAllHint,
                        "Alt+H",
                    );
                });
                ui.menu_button(self.t(Text::View), |ui| {
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::ResetView,
                        Text::ResetView,
                        Text::ResetViewHint,
                        "Home",
                    );
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::FrameSelection,
                        Text::FrameSelection,
                        Text::FrameSelectionHint,
                        "F",
                    );
                    ui.separator();
                    for (command, label) in [
                        (Command::ViewFront, Text::ViewFront),
                        (Command::ViewRight, Text::ViewRight),
                        (Command::ViewTop, Text::ViewTop),
                    ] {
                        self.menu_command(
                            ui,
                            &ctx,
                            command,
                            label,
                            Text::ViewDirectionHint,
                            command.shortcut(),
                        );
                    }
                    ui.separator();
                    let auto_orient = self.t(Text::AutoOrientOnImport);
                    ui.checkbox(&mut self.auto_orient_on_import, auto_orient)
                        .on_hover_text(self.t(Text::AutoOrientOnImportHint));
                    ui.separator();
                    ui.menu_button(self.t(Text::Language), |ui| {
                        let previous_language = self.language;
                        ui.selectable_value(
                            &mut self.language,
                            Language::Russian,
                            RichText::new("Русский").color(theme::TEXT),
                        )
                        .on_hover_text(self.t(Text::LanguageHint));
                        ui.selectable_value(
                            &mut self.language,
                            Language::English,
                            RichText::new("English").color(theme::TEXT),
                        )
                        .on_hover_text(self.t(Text::LanguageHint));
                        if previous_language != self.language {
                            self.status = self.t(Text::Ready).to_owned();
                            self.status_is_error = false;
                        }
                    });
                });
                ui.menu_button(self.t(Text::Printer), |ui| {
                    ui.set_min_width(300.0);
                    ui.label(RichText::new(self.t(Text::Printer)).color(theme::TEXT));
                    let previous_printer = self.selected_printer;
                    let visible_printers = self.visible_printers();
                    egui::ScrollArea::vertical()
                        .id_salt("menu-printers")
                        .max_height(300.0)
                        .show(ui, |ui| {
                            for index in visible_printers {
                                ui.selectable_value(
                                    &mut self.selected_printer,
                                    index,
                                    RichText::new(self.printers[index].full_name())
                                        .color(theme::TEXT),
                                );
                            }
                        });
                    if previous_printer != self.selected_printer {
                        self.reload_printer_profile();
                    }
                    ui.separator();
                    ui.label(RichText::new(self.t(Text::Resin)).color(theme::TEXT));
                    let previous_resin = self.selected_resin;
                    for (index, resin) in self.resins.iter().enumerate() {
                        ui.selectable_value(
                            &mut self.selected_resin,
                            Some(index),
                            RichText::new(&resin.id).color(theme::TEXT),
                        )
                        .on_hover_text(self.t(Text::ResinHint));
                    }
                    if previous_resin != self.selected_resin {
                        self.reset_print_settings();
                    }
                });
                ui.menu_button(self.t(Text::Help), |ui| {
                    let palette_shortcut = self.shortcuts.shortcut(Command::OpenPalette);
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::OpenPalette,
                        Text::CommandPalette,
                        Text::CommandPaletteHint,
                        &palette_shortcut,
                    );
                    let map_shortcut = self.shortcuts.shortcut(Command::ShowShortcuts);
                    self.menu_command(
                        ui,
                        &ctx,
                        Command::ShowShortcuts,
                        Text::ShortcutMap,
                        Text::ShortcutMapHint,
                        &map_shortcut,
                    );
                    ui.separator();
                    if ui
                        .button(self.t(Text::About))
                        .on_hover_text(self.t(Text::AboutHint))
                        .clicked()
                    {
                        self.show_about = true;
                        ui.close();
                    }
                });
                ui.separator();
                let mut selected_workspace = None;
                for tab in WorkspaceTab::ALL {
                    if let Some(selected) = self.workspace_tab_button(ui, tab) {
                        selected_workspace = Some(selected);
                    }
                }
                if let Some(tab) = selected_workspace {
                    self.set_workspace_tab(tab);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(crate::branding::display_version()).color(theme::MUTED));
                    ui.label(RichText::new(self.t(Text::Theme)).color(theme::MUTED));
                });
            });
        });
    }

    fn command_label(&self, command: Command) -> String {
        match command {
            Command::Rotate90(axis) => format!(
                "{} {} +90°",
                self.t(command.label()),
                ["X", "Y", "Z"].get(axis).copied().unwrap_or("?")
            ),
            _ => self.t(command.label()).to_owned(),
        }
    }

    fn command_hint(&self, command: Command, default: Text) -> String {
        if matches!(command, Command::Slice | Command::Export) {
            let output = if command == Command::Export {
                self.export_output()
            } else {
                self.validated_output()
            };
            let format = output.unwrap_or_else(|_| engine::OutputFormat::native(self.printer()));
            let valid = if command == Command::Export {
                self.export_output().is_ok()
            } else {
                self.validated_output().is_ok()
            };
            if !valid {
                return format!(
                    "{}: .{}",
                    self.t(Text::UnsupportedExportHint),
                    format.extension()
                );
            }
        }
        self.t(default).to_owned()
    }

    fn menu_command(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        command: Command,
        label: Text,
        hint: Text,
        shortcut: &str,
    ) {
        let hint = self.command_hint(command, hint);
        let response = ui
            .add_enabled(
                self.command_enabled(command),
                egui::Button::new(self.t(label)).shortcut_text(shortcut),
            )
            .on_hover_text(hint);
        if response.clicked() {
            ui.close();
            self.execute_command(command, ctx);
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        layout::toolbar().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if self.workspace_tab == WorkspaceTab::Prepare {
                    self.platform_menu(ui);
                    ui.separator();
                }
                let group_sizes = TOOLBAR_GROUPS.map(|tools| {
                    tools
                        .iter()
                        .filter(|tool| tool_is_visible(**tool, self.workspace_tab))
                        .count()
                });
                let visible = layout::visible_toolbar_groups(ui.available_width(), group_sizes);
                let mut first_group = true;
                for (group, tools) in TOOLBAR_GROUPS.into_iter().enumerate() {
                    if !visible[group] || group_sizes[group] == 0 {
                        continue;
                    }
                    if !first_group {
                        ui.separator();
                    }
                    first_group = false;
                    for tool in tools {
                        if tool_is_visible(*tool, self.workspace_tab) {
                            self.toolbar_button(ui, &ctx, *tool);
                        }
                    }
                }
                if visible.contains(&false) {
                    if !first_group {
                        ui.separator();
                    }
                    ui.menu_button(RichText::new("...").size(14.0), |ui| {
                        for (group, tools) in TOOLBAR_GROUPS.into_iter().enumerate() {
                            if visible[group] || group_sizes[group] == 0 {
                                continue;
                            }
                            for tool in tools {
                                if !tool_is_visible(*tool, self.workspace_tab) {
                                    continue;
                                }
                                let hint = self.command_hint(tool.command(), tool.hint());
                                let response = ui
                                    .add_enabled(
                                        self.command_enabled(tool.command()),
                                        egui::Button::new(self.t(tool.label()))
                                            .shortcut_text(tool.shortcut()),
                                    )
                                    .on_hover_text(hint);
                                if response.clicked() {
                                    ui.close();
                                    self.execute_command(tool.command(), &ctx);
                                }
                            }
                        }
                    })
                    .response
                    .on_hover_text(format!(
                        "{}\n{}",
                        self.t(Text::Overflow),
                        self.t(Text::OverflowHint)
                    ));
                }
            });
        });
    }

    fn toolbar_button(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, tool: ToolbarTool) {
        let hint = format!(
            "{}\n{}\n{}",
            self.t(tool.label()),
            self.command_hint(tool.command(), tool.hint()),
            tool.shortcut()
        );
        let enabled = self.command_enabled(tool.command());
        let response = theme::secondary_button(ui, "", enabled, Some(layout::TOOL_BUTTON_SIZE))
            .on_hover_text(hint);
        let color = if enabled {
            theme::TEXT
        } else {
            theme::DISABLED_TEXT
        };
        icons::paint(ui.painter(), tool, response.rect, color);
        if response.clicked() {
            self.execute_command(tool.command(), ctx);
        }
    }

    fn models_sidebar(&mut self, ui: &mut egui::Ui) {
        if self.workspace_tab != WorkspaceTab::Prepare {
            return;
        }
        let mut panel_open = self.panels.models_open;
        let mut toggle_panel = false;
        layout::models(ui, &mut panel_open, |ui, expanded| {
            if !expanded {
                ui.vertical_centered(|ui| {
                    ui.add_space(4.0);
                    let response =
                        theme::secondary_button(ui, "", true, Some(egui::vec2(24.0, 24.0)))
                            .on_hover_text(self.t(Text::ShowModelsPanel));
                    icons::chevron(ui.painter(), response.rect, theme::TEXT, true);
                    if response.clicked() {
                        toggle_panel = true;
                    }
                });
                return;
            }
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(self.t(Text::Models))
                        .size(14.0)
                        .color(theme::TEXT)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let response =
                        theme::secondary_button(ui, "", true, Some(egui::vec2(24.0, 24.0)))
                            .on_hover_text(self.t(Text::HideModelsPanel));
                    icons::chevron(ui.painter(), response.rect, theme::TEXT, false);
                    if response.clicked() {
                        toggle_panel = true;
                    }
                });
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("models-sidebar-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| self.scene_controls(ui));
        });
        if toggle_panel {
            panel_open = !panel_open;
        }
        self.panels.models_open = panel_open;
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        layout::restore_sections(&ctx, &self.panels.sections);
        let mut panel_open = self.panels.right_open;
        let mut toggle_panel = false;
        layout::controls(ui, &mut panel_open, |ui, expanded| {
            if !expanded {
                ui.vertical_centered(|ui| {
                    ui.add_space(4.0);
                    let response =
                        theme::secondary_button(ui, "", true, Some(egui::vec2(24.0, 24.0)))
                            .on_hover_text(self.t(Text::ShowPanel));
                    icons::chevron(ui.painter(), response.rect, theme::TEXT, false);
                    if response.clicked() {
                        toggle_panel = true;
                    }
                });
                return;
            }
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(self.t(self.workspace_tab.label()))
                        .size(14.0)
                        .color(theme::TEXT)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let response =
                        theme::secondary_button(ui, "", true, Some(egui::vec2(24.0, 24.0)))
                            .on_hover_text(self.t(Text::HidePanel));
                    icons::chevron(ui.painter(), response.rect, theme::TEXT, true);
                    if response.clicked() {
                        toggle_panel = true;
                    }
                });
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("controls-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| match self.workspace_tab {
                    WorkspaceTab::Prepare => self.prepare_controls(ui, &ctx),
                    WorkspaceTab::Preview => self.preview_controls(ui, &ctx),
                    WorkspaceTab::Print => self.print_controls(ui, &ctx),
                });
        });
        if toggle_panel {
            panel_open = !panel_open;
        }
        self.panels.right_open = panel_open;
        self.panels.sections = layout::saved_sections(&ctx);
    }

    fn prepare_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(
            RichText::new(self.t(Text::PrepareWorkflowHint))
                .color(theme::MUTED)
                .small(),
        );
        ui.add_space(6.0);
        self.printer_simple_controls(ui);
        ui.add_space(4.0);
        self.primary_actions(ui, ctx);
        layout::section(
            ui,
            "prepare-print-settings-section",
            RichText::new(self.t(Text::PrintSettings))
                .color(theme::TEXT)
                .strong(),
            false,
            None,
            |ui| self.print_settings_controls(ui),
        );
        ui.add_space(4.0);
        let advanced_open = self.panels.advanced_open;
        let response = layout::section(
            ui,
            "advanced-section",
            RichText::new(self.t(Text::Advanced))
                .color(theme::TEXT)
                .strong(),
            false,
            Some(advanced_open),
            |ui| self.advanced_controls(ui, ctx),
        );
        if response.header_response.clicked() {
            self.panels.toggle_advanced();
        }
    }

    fn clear_layer_issues(&mut self) {
        self.layer_issues = None;
        self.selected_layer_issue = None;
        self.layer_issue_flash_started = None;
        self.pending_layer_center = None;
    }

    fn start_layer_analysis(&mut self, ctx: &egui::Context) {
        let Some(job) = self.job.clone() else {
            return;
        };
        if self.busy.is_some() {
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = crate::layer_analysis::analyze_layers(
                &job,
                crate::layer_analysis::LayerAnalysisOptions::default(),
            )
            .map(|report| WorkerResult::LayerIssuesAnalyzed { report })
            .unwrap_or_else(|error| WorkerResult::Failed { error });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::LayerAnalysis);
        self.clear_layer_issues();
        self.status = self.t(Text::Working).to_owned();
        self.status_is_error = false;
    }

    fn focus_layer_issue(&mut self, index: usize) {
        let Some(issue) = self
            .layer_issues
            .as_ref()
            .and_then(|report| report.issues.get(index))
            .cloned()
        else {
            return;
        };
        let layer_count = self.job.as_ref().map_or(0, |job| job.layers.len());
        self.layer_selection.set_number(issue.layer, layer_count);
        self.pending_layer_center = Some(issue.center_px);
        self.selected_layer_issue = Some(index);
        self.layer_issue_flash_started = Some(Instant::now());
        self.set_workspace_tab(WorkspaceTab::Preview);
    }

    fn focus_relative_layer_issue(&mut self, direction: i32) {
        let Some(len) = self.layer_issues.as_ref().map(|report| report.issues.len()) else {
            return;
        };
        if len == 0 {
            return;
        }
        let current = self.selected_layer_issue.unwrap_or(0);
        let next = if direction < 0 {
            current.checked_sub(1).unwrap_or(len - 1)
        } else {
            (current + 1) % len
        };
        self.focus_layer_issue(next);
    }

    fn layer_issue_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut focus = None;
        ui.horizontal(|ui| {
            if theme::secondary_button(
                ui,
                self.t(Text::AnalyzeLayerIssues),
                self.busy.is_none() && self.job.is_some(),
                None,
            )
            .clicked()
            {
                self.start_layer_analysis(ctx);
            }
            if theme::secondary_button(
                ui,
                "Q",
                !self
                    .layer_issues
                    .as_ref()
                    .is_none_or(|report| report.issues.is_empty()),
                Some(egui::vec2(28.0, 24.0)),
            )
            .on_hover_text(self.t(Text::PreviousIssue))
            .clicked()
            {
                self.focus_relative_layer_issue(-1);
            }
            if theme::secondary_button(
                ui,
                "E",
                !self
                    .layer_issues
                    .as_ref()
                    .is_none_or(|report| report.issues.is_empty()),
                Some(egui::vec2(28.0, 24.0)),
            )
            .on_hover_text(self.t(Text::NextIssue))
            .clicked()
            {
                self.focus_relative_layer_issue(1);
            }
        });
        let Some(report) = &self.layer_issues else {
            ui.label(RichText::new(self.t(Text::LayerIssuesEmpty)).color(theme::MUTED));
            return;
        };
        ui.label(format!(
            "{}: {} · {}: {}",
            self.t(Text::Layers),
            report.analyzed_layers,
            self.t(Text::LayerIssues),
            report.issues.len()
        ));
        if report.issues.is_empty() {
            ui.label(RichText::new(self.t(Text::NoLayerIssues)).color(theme::MUTED));
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("layer-issue-list")
            .max_height(180.0)
            .show(ui, |ui| {
                for (index, issue) in report.issues.iter().enumerate() {
                    let label = format!(
                        "{} {} · {} · {} px",
                        self.t(Text::LayerNumber),
                        issue.layer,
                        localized(
                            self.language,
                            layer_issue_kind_en(issue.kind),
                            layer_issue_kind_ru(issue.kind)
                        ),
                        issue.area_px
                    );
                    let response = if self.selected_layer_issue == Some(index) {
                        theme::selected_button(ui, label, true, None)
                    } else {
                        theme::secondary_button(ui, label, true, None)
                    };
                    if response.clicked() {
                        focus = Some(index);
                    }
                }
            });
        if let Some(index) = focus {
            self.focus_layer_issue(index);
        }
    }

    fn layer_png_controls(&mut self, ui: &mut egui::Ui) {
        let layer_count = self.job.as_ref().map_or(0, |job| job.layers.len());
        let maximum = u32::try_from(layer_count).unwrap_or(u32::MAX).max(1);
        let mut import = false;
        let mut export = false;
        ui.label(self.t(Text::LayerPngRange));
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.layer_png_from)
                    .range(1..=maximum)
                    .fixed_decimals(0),
            );
            ui.label("–");
            ui.add(
                egui::DragValue::new(&mut self.layer_png_to)
                    .range(1..=maximum)
                    .fixed_decimals(0),
            );
        });
        ui.horizontal(|ui| {
            if theme::secondary_button(ui, self.t(Text::ImportPng), self.job.is_some(), None)
                .clicked()
            {
                import = true;
            }
            if theme::secondary_button(ui, self.t(Text::ExportPng), self.job.is_some(), None)
                .clicked()
            {
                export = true;
            }
        });
        if import {
            self.import_layer_png_range();
        }
        if export {
            self.export_layer_png_range();
        }
    }

    fn preview_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        layout::section(
            ui,
            "preview-section-inspection",
            RichText::new(self.t(Text::Section))
                .color(theme::TEXT)
                .strong(),
            true,
            None,
            |ui| self.section_controls(ui),
        );
        layout::section(
            ui,
            "preview-output-section",
            RichText::new(self.t(Text::SliceExport))
                .color(theme::TEXT)
                .strong(),
            true,
            None,
            |ui| self.output_controls(ui, ctx),
        );
        layout::section(
            ui,
            "preview-layer-issues-section",
            RichText::new(self.t(Text::LayerIssues))
                .color(theme::TEXT)
                .strong(),
            true,
            None,
            |ui| self.layer_issue_controls(ui, ctx),
        );
        layout::section(
            ui,
            "preview-layer-png-section",
            self.t(Text::LayerPng),
            false,
            None,
            |ui| self.layer_png_controls(ui),
        );
        layout::section(
            ui,
            "preview-estimate-section",
            RichText::new(self.t(Text::Estimate))
                .color(theme::TEXT)
                .strong(),
            true,
            None,
            |ui| self.estimate_controls(ui),
        );
    }

    fn print_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.printer_simple_controls(ui);
        if theme::primary_button(
            ui,
            self.t(Text::NetworkPrinting),
            self.busy.is_none(),
            Some(egui::vec2(ui.available_width(), 30.0)),
        )
        .on_hover_text(self.t(Text::NetworkPrintingHint))
        .clicked()
        {
            self.show_network = true;
        }
        if !self.network_status.is_empty() {
            ui.label(RichText::new(&self.network_status).color(theme::MUTED));
        }
        layout::section(
            ui,
            "print-export-section",
            RichText::new(self.t(Text::Export))
                .color(theme::TEXT)
                .strong(),
            true,
            None,
            |ui| self.export_controls(ui, ctx),
        );
        layout::section(
            ui,
            "print-estimate-section",
            RichText::new(self.t(Text::Estimate))
                .color(theme::TEXT)
                .strong(),
            true,
            None,
            |ui| self.estimate_controls(ui),
        );
    }

    fn primary_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        for (tool, primary, height) in [
            (ToolbarTool::Hollow, false, 26.0),
            (ToolbarTool::Supports, false, 26.0),
            (ToolbarTool::Slice, true, 28.0),
        ] {
            let command = tool.command();
            if command_button(
                ui,
                tool,
                self.t(tool.label()),
                self.command_enabled(command),
                egui::vec2(ui.available_width(), height),
                primary,
            )
            .on_hover_text(self.command_hint(command, tool.hint()))
            .clicked()
            {
                self.execute_command(command, ctx);
            }
        }
        layout::section(
            ui,
            "estimate-section",
            RichText::new(self.t(Text::Estimate))
                .color(theme::TEXT)
                .strong(),
            true,
            None,
            |ui| self.estimate_controls(ui),
        );
    }

    fn estimate_controls(&self, ui: &mut egui::Ui) {
        let Some(estimate) = self.estimate else {
            ui.label(RichText::new(self.t(Text::EstimateEmpty)).color(theme::MUTED));
            return;
        };
        layout::property_grid(ui, "estimate-grid", |ui| {
            for (label, value) in
                estimate_rows(&estimate, self.print_profile.settings(), self.language)
            {
                ui.label(label);
                layout::property_cell(ui, |ui| {
                    ui.label(RichText::new(value).color(theme::TEXT));
                });
                ui.end_row();
            }
        });
    }

    fn slicer_backend_controls(&mut self, ui: &mut egui::Ui) {
        let previous = self.print_profile.settings().slicer_backend;
        let mut selected = previous;
        ui.add_enabled_ui(self.busy.is_none(), |ui| {
            layout::property_grid(ui, "slicer-backend-grid", |ui| {
                ui.label(self.t(Text::SlicerBackend));
                layout::property_cell(ui, |ui| {
                    egui::ComboBox::from_id_salt("slicer-backend")
                        .selected_text(self.t(match selected {
                            lumislice_slice::SlicerBackend::Auto => Text::BackendAuto,
                            lumislice_slice::SlicerBackend::Cpu => Text::BackendCpu,
                            lumislice_slice::SlicerBackend::Gpu => Text::BackendGpu,
                        }))
                        .show_ui(ui, |ui| {
                            for (backend, text) in [
                                (lumislice_slice::SlicerBackend::Auto, Text::BackendAuto),
                                (lumislice_slice::SlicerBackend::Cpu, Text::BackendCpu),
                                (lumislice_slice::SlicerBackend::Gpu, Text::BackendGpu),
                            ] {
                                ui.selectable_value(&mut selected, backend, self.t(text));
                            }
                        });
                });
                ui.end_row();
            });
        });
        ui.label(
            RichText::new(self.t(Text::SlicerBackendHint))
                .color(theme::MUTED)
                .small(),
        );
        if selected != previous {
            self.print_profile.settings_mut().slicer_backend = selected;
            self.invalidate_job();
        }
    }

    fn advanced_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        layout::section(
            ui,
            "slicer-backend-section",
            self.t(Text::SlicerBackend),
            false,
            None,
            |ui| self.slicer_backend_controls(ui),
        );
        layout::section(
            ui,
            "orientation-settings-section",
            self.t(Text::OrientationObjective),
            false,
            None,
            |ui| self.orientation_advanced_controls(ui),
        );
        layout::section(
            ui,
            "transform-section",
            self.t(Text::Transform),
            false,
            None,
            |ui| self.transform_section(ui),
        );
        layout::section(
            ui,
            "text-labels-section",
            self.t(Text::TextLabels),
            false,
            None,
            |ui| self.label_controls(ui),
        );
        layout::section(
            ui,
            "printer-details-section",
            self.t(Text::PrinterDetails),
            false,
            None,
            |ui| self.printer_controls(ui),
        );
        layout::section(
            ui,
            "preparation-section",
            self.t(Text::PrintPreparation),
            false,
            None,
            |ui| self.preparation_controls(ui, ctx),
        );
        layout::section(
            ui,
            "geometry-section",
            self.t(Text::GeometryOperations),
            false,
            None,
            |ui| self.geometry_controls(ui, ctx),
        );
        layout::section(
            ui,
            "advanced-repair-section",
            self.t(Text::AdvancedRepair),
            false,
            None,
            |ui| self.advanced_repair_controls(ui, ctx),
        );
        layout::section(
            ui,
            "hollow-section",
            self.t(Text::HollowDetails),
            false,
            None,
            |ui| {
                self.hollow_controls(ui, ctx);
            },
        );
        layout::section(
            ui,
            "supports-section",
            self.t(Text::SupportDetails),
            false,
            None,
            |ui| self.supports_controls(ui, ctx),
        );
        layout::section(
            ui,
            "view-tools-section",
            self.t(Text::ViewTools),
            false,
            None,
            |ui| self.view_tools_controls(ui, ctx),
        );
        layout::section(
            ui,
            "viewport-settings-section",
            self.t(Text::ViewportPersonalization),
            false,
            None,
            |ui| self.viewport_settings_controls(ui),
        );
        layout::section(
            ui,
            "overhang-section",
            self.t(Text::PreviewOptions),
            false,
            None,
            |ui| self.overhang_controls(ui),
        );
    }

    fn scene_controls(&mut self, ui: &mut egui::Ui) {
        let button_width = ((ui.available_width() - 6.0) * 0.5).max(0.0);
        ui.horizontal(|ui| {
            if theme::secondary_button(
                ui,
                self.t(Text::OpenModel),
                self.busy.is_none() && !self.generation.is_active(),
                Some(egui::vec2(button_width, 26.0)),
            )
            .on_hover_text(self.t(Text::OpenModelHint))
            .clicked()
            {
                self.open_model(ui.ctx());
            }
            if theme::secondary_button(
                ui,
                self.t(Text::CreateModel),
                self.busy.is_none() && !self.generation.is_active(),
                Some(egui::vec2(button_width, 26.0)),
            )
            .on_hover_text(self.t(Text::CreateModelHint))
            .clicked()
            {
                self.generation.open();
            }
        });
        if theme::secondary_button(
            ui,
            self.t(Text::ManageModels),
            true,
            Some(egui::vec2(ui.available_width(), 24.0)),
        )
        .clicked()
        {
            self.generation.show_models = true;
        }
        ui.add_space(4.0);
        if self.scene.models().is_empty() {
            ui.label(RichText::new(self.t(Text::NoModel)).color(theme::MUTED));
        } else {
            let models: Vec<_> = self
                .scene
                .models()
                .iter()
                .map(|model| (model.id, model.name.clone(), model.hidden))
                .collect();
            egui::ScrollArea::vertical()
                .id_salt("scene-models")
                .max_height(110.0)
                .show(ui, |ui| {
                    for (id, name, hidden) in models {
                        let color = if hidden { theme::MUTED } else { theme::TEXT };
                        let mut name = RichText::new(name).color(color);
                        if hidden {
                            name = name.italics();
                        }
                        let response = ui.add_enabled(
                            !hidden,
                            egui::Button::selectable(self.scene.is_selected(id), name),
                        );
                        if response
                            .on_hover_text(self.t(Text::ModelListHint))
                            .clicked()
                        {
                            let modifiers = ui.input(|input| input.modifiers);
                            self.select_model_with_modifiers(id, modifiers.ctrl, modifiers.shift);
                        }
                    }
                });
        }
        let has_active = self.scene.selected_model().is_some();
        if self.scene.selected_count() > 1 {
            ui.label(
                RichText::new(format!(
                    "{}: {} · {}: {}",
                    self.t(Text::SelectedModels),
                    self.scene.selected_count(),
                    self.t(Text::ActiveDetailModel),
                    self.scene
                        .selected_model()
                        .map(|model| model.name.as_str())
                        .unwrap_or("—")
                ))
                .color(theme::ACCENT),
            );
        }
        let can_edit = has_active && self.busy.is_none();
        let action_width = ((ui.available_width() - 6.0) * 0.5).max(0.0);
        ui.horizontal(|ui| {
            if theme::secondary_button(
                ui,
                self.t(Text::Duplicate),
                can_edit,
                Some(egui::vec2(action_width, 26.0)),
            )
            .on_hover_text(self.t(Text::DuplicateHint))
            .clicked()
            {
                self.duplicate_selected();
            }
            if theme::secondary_button(
                ui,
                self.t(Text::Delete),
                can_edit,
                Some(egui::vec2(action_width, 26.0)),
            )
            .on_hover_text(self.t(Text::DeleteHint))
            .clicked()
            {
                self.delete_selected();
            }
        });
        if theme::secondary_button(
            ui,
            self.t(Text::BestOrientation),
            can_edit,
            Some(egui::vec2(ui.available_width(), 26.0)),
        )
        .on_hover_text(self.t(Text::BestOrientationHint))
        .clicked()
        {
            self.pending_orientations.clear();
            self.auto_orient_selected(ui.ctx());
        }
        let actions = self.model_tools.controls(
            ui,
            self.language,
            self.scene.selected_count(),
            self.scene.models().iter().any(|model| !model.hidden),
            self.busy.is_none(),
        );
        for action in actions {
            self.apply_model_tools_action(action, ui.ctx());
        }
        self.orientation_controls(ui);
    }

    fn apply_model_tools_action(
        &mut self,
        action: crate::model_tools::ModelToolsAction,
        ctx: &egui::Context,
    ) {
        use crate::model_tools::ModelToolsAction;
        let result = match action {
            ModelToolsAction::Align(alignment) => self
                .scene
                .align_models(alignment, None)
                .map(|moved| moved > 0),
            ModelToolsAction::Distribute(axis) => self
                .scene
                .distribute_models(axis, None)
                .map(|moved| moved > 0),
            ModelToolsAction::Array(options) => match self.scene.array_models(options, None) {
                Ok(ids) => {
                    self.invalidate_job();
                    self.status = format!("{}: {}", self.t(Text::ArrayCopy), ids.len());
                    self.status_is_error = false;
                    return;
                }
                Err(error) => Err(error),
            },
            ModelToolsAction::BatchExport {
                format,
                collision_policy,
            } => {
                self.start_batch_mesh_export(format, collision_policy, ctx);
                return;
            }
        };
        match result {
            Ok(true) => self.invalidate_job(),
            Ok(false) => {}
            Err(error) => self.set_error(error),
        }
    }

    fn start_batch_mesh_export(
        &mut self,
        format: &'static str,
        collision_policy: crate::mesh_io::BatchCollisionPolicy,
        ctx: &egui::Context,
    ) {
        if self.busy.is_some() {
            return;
        }
        let Some(output_dir) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        let models = self.scene.models().to_vec();
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result =
                crate::mesh_io::save_models_batch(&models, &output_dir, format, collision_policy)
                    .map(|entries| WorkerResult::BatchMeshesExported { entries })
                    .unwrap_or_else(|error| WorkerResult::Failed { error });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::BatchMeshExport);
        self.status = self.t(Text::Working).to_owned();
        self.status_is_error = false;
    }

    fn orientation_controls(&mut self, ui: &mut egui::Ui) {
        layout::property_grid(ui, "orientation-objective-grid", |ui| {
            ui.label(self.t(Text::OrientationObjective));
            layout::property_cell(ui, |ui| {
                egui::ComboBox::from_id_salt("orientation-objective")
                    .selected_text(orientation_objective_text(
                        self.orientation_settings.objective,
                        self.language,
                    ))
                    .show_ui(ui, |ui| {
                        for objective in crate::orient::OrientationObjective::ALL {
                            ui.selectable_value(
                                &mut self.orientation_settings.objective,
                                objective,
                                orientation_objective_text(objective, self.language),
                            );
                        }
                    });
            });
            ui.end_row();
        });
        if matches!(
            self.orientation_settings.objective,
            crate::orient::OrientationObjective::ProtectedFace
                | crate::orient::OrientationObjective::SupportAware
        ) {
            ui.label(self.t(Text::ProtectedFaceNormal));
            let protected_hint = self.t(Text::ProtectedFaceNormal);
            vector_fields(
                ui,
                &mut self.orientation_settings.protected_face_normal,
                -1.0..=1.0,
                0.05,
                protected_hint,
            );
        }
    }

    fn orientation_advanced_controls(&mut self, ui: &mut egui::Ui) {
        if matches!(
            self.orientation_settings.objective,
            crate::orient::OrientationObjective::Weighted
                | crate::orient::OrientationObjective::SupportAware
        ) {
            ui.label(self.t(Text::OrientationWeights));
            for value in [
                &mut self.orientation_settings.support_weight,
                &mut self.orientation_settings.height_weight,
                &mut self.orientation_settings.section_weight,
            ] {
                ui.add(egui::DragValue::new(value).range(0.0..=100.0).speed(0.01));
            }
        }
    }

    fn model_details_controls(&self, ui: &mut egui::Ui) {
        let Some(model) = self.scene.selected_model() else {
            return;
        };
        let (lo, hi) = model.world_bounds();
        layout::property_grid(ui, "model-details-grid", |ui| {
            ui.label(self.t(Text::Model));
            layout::property_cell(ui, |ui| {
                ui.label(RichText::new(&model.name).color(theme::TEXT));
            });
            ui.end_row();
            ui.label(self.t(Text::Triangles));
            layout::property_cell(ui, |ui| {
                ui.label(model.mesh.tris.len().to_string());
            });
            ui.end_row();
            ui.label(self.t(Text::Dimensions));
            layout::property_cell(ui, |ui| {
                ui.label(format!(
                    "{:.1} × {:.1} × {:.1}",
                    hi[0] - lo[0],
                    hi[1] - lo[1],
                    hi[2] - lo[2]
                ));
            });
            ui.end_row();
        });
        if let Some(source) = &model.source {
            ui.label(RichText::new(source.display().to_string()).color(theme::MUTED));
        }
        ui.add_space(4.0);
    }

    fn transform_section(&mut self, ui: &mut egui::Ui) {
        self.model_details_controls(ui);
        let can_edit = self.scene.selected_model().is_some() && self.busy.is_none();
        if theme::secondary_button(
            ui,
            self.t(Text::AutoArrange),
            !self.scene.models().is_empty() && self.busy.is_none(),
            Some(egui::vec2(ui.available_width(), 26.0)),
        )
        .on_hover_text(self.t(Text::AutoArrangeHint))
        .clicked()
        {
            self.auto_arrange();
        }
        layout::property_grid(ui, "arrange-options-grid", |ui| {
            ui.label(self.t(Text::ArrangeSpacing));
            layout::property_value(
                ui,
                egui::DragValue::new(&mut self.arrange_spacing)
                    .range(0.0..=50.0)
                    .speed(0.1),
            );
            ui.end_row();
            ui.label(self.t(Text::ArrangeRotationStep));
            layout::property_cell(ui, |ui| {
                egui::ComboBox::from_id_salt("arrange-rotation-step")
                    .selected_text(format!("{}°", self.arrange_rotation_step))
                    .show_ui(ui, |ui| {
                        for step in [0, 15, 30, 45, 90, 180] {
                            ui.selectable_value(
                                &mut self.arrange_rotation_step,
                                step,
                                format!("{step}°"),
                            );
                        }
                    });
            });
            ui.end_row();
        });
        layout::section(
            ui,
            "stacked-printing-section",
            self.t(Text::StackedPrinting),
            false,
            None,
            |ui| {
                layout::property_grid(ui, "stacked-printing-grid", |ui| {
                    ui.label(self.t(Text::FloorGap));
                    layout::property_value(
                        ui,
                        egui::DragValue::new(&mut self.stack_floor_gap)
                            .range(1.0..=100.0)
                            .speed(0.5),
                    );
                    ui.end_row();
                    ui.label(self.t(Text::SpacerDiameter));
                    layout::property_value(
                        ui,
                        egui::DragValue::new(&mut self.stack_spacer_diameter)
                            .range(0.5..=20.0)
                            .speed(0.1),
                    );
                    ui.end_row();
                    ui.label(self.t(Text::MaxFloors));
                    layout::property_value(
                        ui,
                        egui::DragValue::new(&mut self.stack_max_floors).range(2..=16),
                    );
                    ui.end_row();
                });
                if theme::secondary_button(
                    ui,
                    self.t(Text::Pack3D),
                    !self.scene.models().is_empty() && self.busy.is_none(),
                    Some(egui::vec2(ui.available_width(), 26.0)),
                )
                .on_hover_text(self.t(Text::Pack3DHint))
                .clicked()
                {
                    self.auto_pack_3d();
                }
            },
        );
        let exact_open = self.panels.exact_values_open;
        let response = layout::section(
            ui,
            "exact-values-section",
            self.t(Text::ExactValues),
            false,
            Some(exact_open),
            |ui| self.transform_controls(ui, can_edit),
        );
        if response.header_response.clicked() {
            self.panels.toggle_exact_values();
        }
    }

    fn transform_controls(&mut self, ui: &mut egui::Ui, enabled: bool) {
        let Some(model) = self.scene.selected_model() else {
            return;
        };
        let id = model.id;
        let original = model.transform;
        let mut transform = original;
        let mut changed = false;
        let mut mirror_axis = None;
        ui.add_enabled_ui(enabled, |ui| {
            ui.label(self.t(Text::Position));
            changed |= vector_fields(
                ui,
                &mut transform.position,
                -10000.0..=10000.0,
                0.1,
                self.t(Text::PositionHint),
            );
            ui.horizontal_wrapped(|ui| {
                for (axis, delta, label) in [
                    (0, -1.0, "X-"),
                    (0, 1.0, "X+"),
                    (1, -1.0, "Y-"),
                    (1, 1.0, "Y+"),
                    (2, -1.0, "Z-"),
                    (2, 1.0, "Z+"),
                ] {
                    if ui
                        .small_button(label)
                        .on_hover_text(self.t(Text::MoveHint))
                        .clicked()
                    {
                        transform.position[axis] += delta;
                        changed = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(self.t(Text::Rotation));
                if ui
                    .small_button(self.t(Text::ResetRotation))
                    .on_hover_text(self.t(Text::ResetRotationHint))
                    .clicked()
                {
                    transform.rotation_deg = [0.0; 3];
                    changed = true;
                }
            });
            changed |= vector_fields(
                ui,
                &mut transform.rotation_deg,
                -36000.0..=36000.0,
                1.0,
                self.t(Text::RotationHint),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(self.t(Text::Scale));
                if ui
                    .small_button("-10%")
                    .on_hover_text(self.t(Text::ScaleDownHint))
                    .clicked()
                {
                    for scale in &mut transform.scale_percent {
                        *scale = if *scale < 0.0 {
                            (*scale + 10.0).min(-1.0)
                        } else {
                            (*scale - 10.0).max(1.0)
                        };
                    }
                    changed = true;
                }
                if ui
                    .small_button("+10%")
                    .on_hover_text(self.t(Text::ScaleUpHint))
                    .clicked()
                {
                    for scale in &mut transform.scale_percent {
                        *scale += if *scale < 0.0 { -10.0 } else { 10.0 };
                    }
                    changed = true;
                }
                if ui
                    .small_button(self.t(Text::ResetScale))
                    .on_hover_text(self.t(Text::ResetScaleHint))
                    .clicked()
                {
                    transform.scale_percent = [100.0; 3];
                    changed = true;
                }
            });
            changed |= vector_fields(
                ui,
                &mut transform.scale_percent,
                -10000.0..=10000.0,
                1.0,
                self.t(Text::ScaleHint),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(self.t(Text::Mirror));
                for (axis, label) in ["X", "Y", "Z"].into_iter().enumerate() {
                    if ui
                        .small_button(label)
                        .on_hover_text(self.t(Text::MirrorHint))
                        .clicked()
                    {
                        mirror_axis = Some(axis);
                    }
                }
            });
            if theme::secondary_button(
                ui,
                self.t(Text::SelectBaseFace),
                true,
                Some(egui::vec2(ui.available_width(), 26.0)),
            )
            .on_hover_text(self.t(Text::SelectBaseFaceHint))
            .clicked()
            {
                self.base_face_placement = true;
                self.drain_placement = false;
                self.manual_supports = false;
                self.measurement.set_kind(None);
                self.set_workspace_tab(WorkspaceTab::Prepare);
            }
        });
        if let Some(axis) = mirror_axis {
            self.mirror_selected(axis);
            return;
        }
        if changed && transform != original {
            let result = if self.transform_edit_active {
                self.scene.set_active_transform_coalesced(id, transform)
            } else {
                self.scene.set_active_transform(id, transform)
            };
            if let Err(error) = result {
                self.set_error(error);
            } else {
                self.invalidate_job();
            }
            self.transform_edit_active = true;
        } else {
            self.transform_edit_active = false;
        }
    }

    fn label_controls(&mut self, ui: &mut egui::Ui) {
        let Some(model) = self.scene.selected_model() else {
            ui.label(RichText::new(self.t(Text::NoModel)).color(theme::MUTED));
            return;
        };
        let model_id = model.id;
        let language = self.language;
        let existing: Vec<_> = model
            .labels
            .iter()
            .map(|label| {
                (
                    label.id,
                    label.display_name().to_owned(),
                    label.options.mode,
                )
            })
            .collect();
        let mut remove_label = None;
        for (id, text, mode) in existing {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{} · {}",
                        text,
                        self.t(match mode {
                            LabelMode::Emboss => Text::Emboss,
                            LabelMode::Engrave => Text::Engrave,
                        })
                    ))
                    .color(theme::TEXT),
                );
                if ui
                    .small_button("-")
                    .on_hover_text(self.t(Text::RemoveLabel))
                    .clicked()
                {
                    remove_label = Some(id);
                }
            });
        }
        ui.label(RichText::new(self.t(Text::TextLabelsHint)).color(theme::MUTED));
        let enabled = self.busy.is_none();
        let mut apply = false;
        let mut apply_image = false;
        ui.add_enabled_ui(enabled, |ui| {
            ui.label(self.t(Text::LabelText));
            ui.add(
                egui::TextEdit::singleline(&mut self.label_draft.text)
                    .hint_text(Text::LabelTextHint.get(language))
                    .desired_width(ui.available_width()),
            );
            layout::property_grid(ui, "text-label-properties", |ui| {
                ui.label(self.t(Text::LabelMode));
                layout::property_cell(ui, |ui| {
                    egui::ComboBox::from_id_salt("label-mode")
                        .selected_text(self.t(match self.label_draft.mode {
                            LabelMode::Emboss => Text::Emboss,
                            LabelMode::Engrave => Text::Engrave,
                        }))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.label_draft.mode,
                                LabelMode::Emboss,
                                Text::Emboss.get(language),
                            );
                            ui.selectable_value(
                                &mut self.label_draft.mode,
                                LabelMode::Engrave,
                                Text::Engrave.get(language),
                            );
                        });
                });
                ui.end_row();
                ui.label(self.t(Text::LabelFace));
                layout::property_cell(ui, |ui| {
                    egui::ComboBox::from_id_salt("label-face")
                        .selected_text(self.t(label_face_text(self.label_draft.face)))
                        .show_ui(ui, |ui| {
                            for face in [
                                LabelFace::Top,
                                LabelFace::Bottom,
                                LabelFace::Front,
                                LabelFace::Back,
                                LabelFace::Left,
                                LabelFace::Right,
                            ] {
                                ui.selectable_value(
                                    &mut self.label_draft.face,
                                    face,
                                    label_face_text(face).get(language),
                                );
                            }
                        });
                });
                ui.end_row();
                ui.label(self.t(Text::LabelHeight));
                layout::property_value(
                    ui,
                    egui::DragValue::new(&mut self.label_draft.height_mm)
                        .range(0.5..=200.0)
                        .speed(0.1)
                        .fixed_decimals(2),
                );
                ui.end_row();
                ui.label(self.t(Text::LabelDepth));
                layout::property_value(
                    ui,
                    egui::DragValue::new(&mut self.label_draft.depth_mm)
                        .range(0.05..=20.0)
                        .speed(0.05)
                        .fixed_decimals(2),
                );
                ui.end_row();
                ui.label(self.t(Text::LabelOffset));
                layout::property_cell(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (axis, label) in ["X", "Y"].into_iter().enumerate() {
                            ui.add(
                                egui::DragValue::new(&mut self.label_draft.offset_mm[axis])
                                    .prefix(format!("{label} "))
                                    .range(-10000.0..=10000.0)
                                    .speed(0.1)
                                    .fixed_decimals(2),
                            );
                        }
                    });
                });
                ui.end_row();
                ui.label(self.t(Text::LabelRotation));
                layout::property_value(
                    ui,
                    egui::DragValue::new(&mut self.label_draft.rotation_deg)
                        .range(-36000.0..=36000.0)
                        .speed(1.0)
                        .fixed_decimals(1),
                );
                ui.end_row();
            });
            if theme::primary_button(
                ui,
                self.t(Text::ApplyLabel),
                true,
                Some(egui::vec2(ui.available_width(), 26.0)),
            )
            .clicked()
            {
                apply = true;
            }
            ui.separator();
            if theme::secondary_button(
                ui,
                self.t(Text::ChooseImage),
                true,
                Some(egui::vec2(ui.available_width(), 26.0)),
            )
            .clicked()
            {
                self.image_label_path = rfd::FileDialog::new()
                    .add_filter(self.t(Text::ImageFiles), &["png", "svg"])
                    .pick_file();
            }
            if let Some(path) = &self.image_label_path {
                ui.label(
                    RichText::new(path.display().to_string())
                        .color(theme::MUTED)
                        .small(),
                );
            }
            layout::property_grid(ui, "image-label-properties", |ui| {
                ui.label(self.t(Text::ImageSize));
                layout::property_cell(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (axis, label) in ["W", "H"].into_iter().enumerate() {
                            ui.add(
                                egui::DragValue::new(&mut self.image_label_size[axis])
                                    .prefix(format!("{label} "))
                                    .range(0.1..=500.0)
                                    .speed(0.1),
                            );
                        }
                    });
                });
                ui.end_row();
                ui.label(self.t(Text::ImageThreshold));
                layout::property_value(
                    ui,
                    egui::Slider::new(&mut self.image_label_threshold, 1..=255),
                );
                ui.end_row();
                ui.label(self.t(Text::Invert));
                layout::property_cell(ui, |ui| {
                    ui.checkbox(&mut self.image_label_invert, "");
                });
                ui.end_row();
            });
            if theme::primary_button(
                ui,
                self.t(Text::ApplyImage),
                self.image_label_path.is_some(),
                Some(egui::vec2(ui.available_width(), 26.0)),
            )
            .clicked()
            {
                apply_image = true;
            }
        });
        if apply {
            match self.scene.add_label(model_id, self.label_draft.clone()) {
                Ok(_) => {
                    self.label_draft.text.clear();
                    self.invalidate_job();
                    self.status = self.t(Text::LabelAdded).to_owned();
                    self.status_is_error = false;
                }
                Err(error) => self.set_error(error),
            }
        }
        if apply_image {
            self.apply_image_label(false);
        }
        if let Some(label_id) = remove_label {
            match self.scene.remove_label(model_id, label_id) {
                Ok(true) => {
                    self.invalidate_job();
                    self.status = self.t(Text::LabelRemoved).to_owned();
                    self.status_is_error = false;
                }
                Ok(false) => {}
                Err(error) => self.set_error(error),
            }
        }
    }

    fn printer_simple_controls(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(self.t(Text::Printer))
                .color(theme::TEXT)
                .strong(),
        );
        let previous_printer = self.selected_printer;
        let selected_name = self.printer().full_name();
        egui::ComboBox::from_id_salt("simple-printer")
            .selected_text(RichText::new(selected_name).color(theme::TEXT))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for index in self.visible_printers() {
                    ui.selectable_value(
                        &mut self.selected_printer,
                        index,
                        RichText::new(self.printers[index].full_name()).color(theme::TEXT),
                    );
                }
            })
            .response
            .on_hover_text(self.t(Text::PrinterHint));
        if previous_printer != self.selected_printer {
            self.reload_printer_profile();
        }
        if theme::secondary_button(
            ui,
            self.t(Text::CustomPrinter),
            self.busy.is_none(),
            Some(egui::vec2(ui.available_width(), 26.0)),
        )
        .on_hover_text(self.t(Text::CustomPrinterHint))
        .clicked()
        {
            self.custom_printer_draft = CustomPrinterProfile {
                name: self.t(Text::CustomPrinter).to_owned(),
                ..CustomPrinterProfile::default()
            };
            self.custom_mask_texture = None;
            self.custom_mask_erase = false;
            self.show_custom_printer = true;
        }
        if theme::secondary_button(
            ui,
            self.t(Text::CustomResin),
            self.busy.is_none(),
            Some(egui::vec2(ui.available_width(), 26.0)),
        )
        .on_hover_text(self.t(Text::CustomResinHint))
        .clicked()
        {
            self.open_custom_resin_editor();
        }
        if theme::secondary_button(
            ui,
            self.t(Text::SaveResinVariant),
            self.busy.is_none(),
            Some(egui::vec2(ui.available_width(), 26.0)),
        )
        .on_hover_text(self.t(Text::SaveResinVariantHint))
        .clicked()
        {
            self.save_resin_variant();
        }
        if theme::secondary_button(
            ui,
            self.t(Text::Calibration),
            self.busy.is_none(),
            Some(egui::vec2(ui.available_width(), 26.0)),
        )
        .on_hover_text(self.t(Text::CalibrationHint))
        .clicked()
        {
            self.show_calibration = true;
        }
    }

    fn output_format_controls(&mut self, ui: &mut egui::Ui) {
        let choices = self.output_choices();
        let selected_suffix = self
            .selected_output_format
            .as_deref()
            .unwrap_or(&self.printer().file_format)
            .to_owned();
        let mut next_suffix = selected_suffix.clone();
        let format_label = self.t(Text::OutputFormat);
        let format_hint = self.t(Text::OutputFormatHint);
        let unsupported_hint = self.t(Text::NativeWriterMissing);
        ui.add_enabled_ui(self.busy.is_none(), |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format_label).color(theme::TEXT));
                egui::ComboBox::from_id_salt("output-format")
                    .selected_text(selected_suffix.to_ascii_uppercase())
                    .show_ui(ui, |ui| {
                        for choice in &choices {
                            let response = ui.selectable_value(
                                &mut next_suffix,
                                choice.suffix.clone(),
                                RichText::new(choice.suffix.to_ascii_uppercase())
                                    .color(theme::TEXT),
                            );
                            if choice.format.is_supported() {
                                response.on_hover_text(format_hint);
                            } else {
                                response.on_hover_text(format!(
                                    "{unsupported_hint}: .{}",
                                    choice.suffix
                                ));
                            }
                        }
                    })
                    .response
                    .on_hover_text(format_hint);
            });
        });
        if next_suffix != selected_suffix {
            self.selected_output_format =
                (next_suffix != self.printer().file_format).then_some(next_suffix);
        }
        let format = self
            .selected_output()
            .unwrap_or_else(|_| engine::OutputFormat::native(self.printer()));
        if self.validated_output().is_err() {
            ui.label(
                RichText::new(format!(
                    "{}: .{}",
                    self.t(Text::UnsupportedExportHint),
                    format.extension()
                ))
                .color(theme::ACCENT),
            );
        }
    }

    fn save_custom_printer(&mut self) {
        let mut profile = self.custom_printer_draft.clone();
        let mut serial = self.custom_profiles.len() + 1;
        loop {
            profile.id = format!("custom-{serial}");
            if !self.printers.iter().any(|printer| printer.id == profile.id) {
                break;
            }
            serial += 1;
        }
        let printer = match profile.printer() {
            Ok(printer) => printer,
            Err(error) => {
                self.set_error(error);
                return;
            }
        };
        let Some(path) = self.custom_profiles_path.clone() else {
            self.set_error("The user configuration directory is unavailable".into());
            return;
        };
        let mut profiles = self.custom_profiles.clone();
        profiles.push(profile);
        if let Err(error) = custom_printer::save(&path, &profiles) {
            self.set_error(error);
            return;
        }
        self.printers.push(printer);
        self.custom_profiles = profiles;
        self.selected_printer = self.printers.len() - 1;
        if !self.vendors.iter().any(|vendor| vendor == "Custom") {
            self.vendors.push("Custom".into());
            self.vendors.sort();
        }
        self.show_custom_printer = false;
        self.reload_printer_profile();
        self.status = self.t(Text::CustomProfileSaved).to_owned();
        self.status_is_error = false;
    }

    fn open_custom_resin_editor(&mut self) {
        self.custom_resin_original = None;
        self.custom_resin_settings = self.print_profile.settings().clone();
        if let Some(profile) = self.selected_resin.map(|index| self.resins[index].clone()) {
            if let Some(index) = self
                .custom_resins
                .iter()
                .position(|custom| custom.name == profile.id)
            {
                self.custom_resin_original = Some(profile.id.clone());
                self.custom_resin_draft = profile;
                self.custom_resin_settings = self.custom_resins[index].settings.clone();
            } else {
                self.custom_resin_draft = crate::custom_resin::profile_from_settings(
                    self.t(Text::CustomResin).to_owned(),
                    self.print_profile.settings(),
                );
            }
        }
        self.show_custom_resin = true;
    }

    fn delete_custom_resin(&mut self) {
        let Some(custom_index) = self.selected_custom_resin() else {
            return;
        };
        let Some(path) = self.custom_resins_path.clone() else {
            self.set_error("The user configuration directory is unavailable".into());
            return;
        };
        let mut profiles = self.custom_resins.clone();
        profiles.remove(custom_index);
        if let Err(error) = custom_resin::save(&path, &profiles) {
            self.set_error(error);
            return;
        }
        if let Some(index) = self.selected_resin {
            self.resins.remove(index);
        }
        self.custom_resins = profiles;
        self.selected_resin = self
            .resins
            .iter()
            .position(|resin| resin.matches_printer(self.printer()));
        self.reset_print_settings();
        self.status = self.t(Text::CustomResinDeleted).to_owned();
        self.status_is_error = false;
    }

    fn custom_printer_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.show_custom_printer {
            return;
        }
        let mut open = self.show_custom_printer;
        let mut draft = self.custom_printer_draft.clone();
        let mut save = false;
        let mut mask_error = None;
        egui::Window::new(self.t(Text::CustomPrinter))
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .show(ui, |ui| {
                layout::property_grid(ui, "custom-printer-grid", |ui| {
                    ui.label(self.t(Text::PrinterName));
                    ui.text_edit_singleline(&mut draft.name)
                        .on_hover_text(self.t(Text::CustomPrinterHint));
                    ui.end_row();
                    ui.label(self.t(Text::BuildVolume));
                    layout::property_cell(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (axis, label) in ["X", "Y", "Z"].into_iter().enumerate() {
                                ui.add(
                                    egui::DragValue::new(&mut draft.build_volume_mm[axis])
                                        .prefix(label)
                                        .range(1.0..=2000.0)
                                        .speed(1.0)
                                        .fixed_decimals(1),
                                );
                            }
                        });
                    });
                    ui.end_row();
                    ui.label(self.t(Text::Resolution));
                    layout::property_cell(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (axis, label) in ["X", "Y"].into_iter().enumerate() {
                                ui.add(
                                    egui::DragValue::new(&mut draft.resolution[axis])
                                        .prefix(label)
                                        .range(1..=32768),
                                );
                            }
                        });
                    });
                    ui.end_row();
                    ui.label(self.t(Text::PixelSize));
                    layout::property_cell(ui, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut draft.pixel_size_um)
                                .range(0.1..=1000.0)
                                .speed(0.1)
                                .fixed_decimals(1),
                        )
                        .on_hover_text(self.t(Text::CustomPrinterHint));
                    });
                    ui.end_row();
                    ui.label(self.t(Text::OutputFormat));
                    layout::property_cell(ui, |ui| {
                        egui::ComboBox::from_id_salt("custom-printer-output-format")
                            .selected_text(format!(".{}", draft.output_format))
                            .show_ui(ui, |ui| {
                                for format in crate::output::custom_output_formats() {
                                    let suffix = match format {
                                        engine::OutputFormat::CtbEncrypted => "ctb-encrypted",
                                        _ => format.extension(),
                                    };
                                    ui.selectable_value(
                                        &mut draft.output_format,
                                        suffix.to_owned(),
                                        format!(".{suffix}"),
                                    );
                                }
                            });
                    });
                    ui.end_row();
                });
                ui.separator();
                if let Err(error) = printer_mask_controls(
                    ui,
                    &mut draft,
                    &mut self.custom_mask_texture,
                    &mut self.custom_mask_erase,
                    self.language,
                ) {
                    mask_error = Some(error);
                }
                ui.add_space(8.0);
                if theme::primary_button(
                    ui,
                    self.t(Text::SaveCustomPrinter),
                    true,
                    Some(egui::vec2(ui.available_width(), 28.0)),
                )
                .on_hover_text(self.t(Text::CustomPrinterHint))
                .clicked()
                {
                    save = true;
                }
            });
        self.show_custom_printer = open;
        self.custom_printer_draft = draft;
        if let Some(error) = mask_error {
            self.set_error(error);
        }
        if save {
            self.save_custom_printer();
        }
    }

    fn save_resin_variant(&mut self) {
        let settings = self.print_profile.settings().clone();
        let base = self
            .selected_resin
            .map(|index| self.resins[index].id.clone())
            .unwrap_or_else(|| self.t(Text::Resin).to_owned());
        let base = resin_variant_base(&base, settings.layer_height_mm);
        let mut name = base.clone();
        let mut serial = 2;
        while self.resins.iter().any(|resin| resin.id == name) {
            name = format!("{base} ({serial})");
            serial += 1;
        }
        self.custom_resin_draft = crate::custom_resin::profile_from_settings(name, &settings);
        self.custom_resin_settings = settings;
        self.custom_resin_original = None;
        self.save_custom_resin();
        if !self.status_is_error {
            self.status = self.t(Text::CustomResinVariantSaved).to_owned();
        }
    }

    fn save_custom_resin(&mut self) {
        let mut profile = self.custom_resin_draft.clone();
        profile.id = profile.id.trim().to_owned();
        profile.machine_count = 1;
        if profile.id.is_empty() {
            self.set_error("Custom resin name must not be empty".into());
            return;
        }
        let is_original = self.custom_resin_original.as_deref() == Some(profile.id.as_str());
        if self.resins.iter().any(|resin| resin.id == profile.id) && !is_original {
            self.set_error(self.t(Text::CustomResinExists).into());
            return;
        }
        let mut settings = self.custom_resin_settings.clone();
        settings.exposure_s = profile.exposure_s;
        settings.bottom_exposure_s = profile.bottom_exposure_s;
        settings.lift_height_mm = profile.lift_height_mm;
        settings.lift_speed_mm_min = profile.lift_speed_mm_min;
        settings.retract_speed_mm_min = profile.retract_speed_mm_min;
        settings.bottom_lift_height_mm = profile.bottom_lift_height_mm;
        settings.bottom_lift_speed_mm_min = profile.bottom_lift_speed_mm_min;
        settings.bottom_retract_speed_mm_min = profile.bottom_retract_speed_mm_min;
        settings.resin_density_g_ml = profile.resin_density_g_ml;
        settings.resin_bottle_price = profile.resin_cost_per_kg
            * settings.resin_bottle_volume_ml
            * settings.resin_density_g_ml
            / 1000.0;
        let id = self
            .custom_resin_original
            .as_ref()
            .and_then(|original| {
                self.custom_resins
                    .iter()
                    .find(|custom| &custom.name == original)
                    .map(|custom| custom.id.clone())
            })
            .unwrap_or_else(|| {
                let mut serial = self.custom_resins.len() + 1;
                loop {
                    let id = format!("custom-resin-{serial}");
                    if !self.custom_resins.iter().any(|custom| custom.id == id) {
                        break id;
                    }
                    serial += 1;
                }
            });
        let custom = match CustomResinProfile::new(id, profile.id.clone(), settings) {
            Ok(custom) => custom,
            Err(error) => {
                self.set_error(error);
                return;
            }
        };
        let mut customs = self.custom_resins.clone();
        if let Some(original) = &self.custom_resin_original {
            customs.retain(|custom| &custom.name != original);
        }
        if let Err(error) = crate::custom_resin::upsert(&mut customs, custom) {
            self.set_error(error);
            return;
        }
        let Some(path) = &self.custom_resins_path else {
            self.set_error("The user configuration directory is unavailable".into());
            return;
        };
        if let Err(error) = crate::custom_resin::save(path, &customs) {
            self.set_error(error);
            return;
        }
        let built_ins: Vec<_> = self
            .resins
            .iter()
            .skip(self.custom_resins.len())
            .cloned()
            .collect();
        let mut resins = Vec::with_capacity(customs.len() + built_ins.len());
        for custom in &customs {
            match custom.resin() {
                Ok(resin) => resins.push(resin),
                Err(error) => {
                    self.set_error(error);
                    return;
                }
            }
        }
        resins.extend(built_ins);
        self.resins = resins;
        self.custom_resins = customs;
        self.selected_resin = self.resins.iter().position(|resin| resin.id == profile.id);
        self.custom_resin_original = None;
        self.show_custom_resin = false;
        self.reset_print_settings();
        self.status = self.t(Text::CustomResinSaved).to_owned();
        self.status_is_error = false;
    }

    fn custom_resin_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.show_custom_resin {
            return;
        }
        let mut open = self.show_custom_resin;
        let mut draft = self.custom_resin_draft.clone();
        let mut save = false;
        egui::Window::new(self.t(Text::CustomResin))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ui, |ui| {
                layout::property_grid(ui, "custom-resin-grid", |ui| {
                    ui.label(self.t(Text::Resin));
                    layout::property_cell(ui, |ui| {
                        ui.text_edit_singleline(&mut draft.id);
                    });
                    ui.end_row();
                    for (label, value) in [
                        (self.t(Text::Exposure), &mut draft.exposure_s),
                        (self.t(Text::BottomExposure), &mut draft.bottom_exposure_s),
                        (self.t(Text::LiftHeight), &mut draft.lift_height_mm),
                        (self.t(Text::LiftSpeed), &mut draft.lift_speed_mm_min),
                        (self.t(Text::RetractSpeed), &mut draft.retract_speed_mm_min),
                        (self.t(Text::ResinDensity), &mut draft.resin_density_g_ml),
                    ] {
                        ui.label(label);
                        layout::property_cell(ui, |ui| {
                            ui.add(egui::DragValue::new(value).speed(0.1).range(0.0..=10000.0));
                        });
                        ui.end_row();
                    }
                    ui.label(self.t(Text::ResinCostPerKg));
                    layout::property_cell(ui, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut draft.resin_cost_per_kg)
                                .speed(1.0)
                                .range(0.0..=1_000_000.0),
                        );
                    });
                    ui.end_row();
                });
                if theme::primary_button(ui, self.t(Text::SaveCustomResin), true, None).clicked() {
                    save = true;
                }
            });
        self.show_custom_resin = open;
        self.custom_resin_draft = draft;
        if save {
            self.save_custom_resin();
        }
    }

    fn printer_controls(&mut self, ui: &mut egui::Ui) {
        let all_vendors = self.t(Text::AllVendors);
        let vendor_name = if self.selected_vendor == 0 {
            all_vendors.to_owned()
        } else {
            self.vendors[self.selected_vendor - 1].clone()
        };
        let previous_vendor = self.selected_vendor;
        let previous_printer = self.selected_printer;
        let previous_resin = self.selected_resin;
        let selected_name = self.printer().full_name();
        let resin_name = self
            .selected_resin
            .map(|index| self.resins[index].id.clone())
            .unwrap_or_else(|| self.t(Text::PrinterProfile).to_owned());
        let compatible_printers = self.t(Text::CompatiblePrinters);
        layout::property_grid(ui, "printer-properties-grid", |ui| {
            ui.label(self.t(Text::Vendor));
            layout::property_cell(ui, |ui| {
                egui::ComboBox::from_id_salt("vendor")
                    .selected_text(vendor_name)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.selected_vendor,
                            0,
                            RichText::new(all_vendors).color(theme::TEXT),
                        );
                        for (index, vendor) in self.vendors.iter().enumerate() {
                            ui.selectable_value(
                                &mut self.selected_vendor,
                                index + 1,
                                RichText::new(vendor).color(theme::TEXT),
                            );
                        }
                    })
                    .response
                    .on_hover_text(self.t(Text::VendorHint));
            });
            ui.end_row();
            ui.label(self.t(Text::Printer));
            layout::property_cell(ui, |ui| {
                egui::ComboBox::from_id_salt("printer")
                    .selected_text(selected_name)
                    .show_ui(ui, |ui| {
                        for index in self.visible_printers() {
                            ui.selectable_value(
                                &mut self.selected_printer,
                                index,
                                RichText::new(self.printers[index].full_name()).color(theme::TEXT),
                            );
                        }
                    })
                    .response
                    .on_hover_text(self.t(Text::PrinterHint));
            });
            ui.end_row();
            ui.label(self.t(Text::Resin));
            layout::property_cell(ui, |ui| {
                egui::ComboBox::from_id_salt("resin-profile")
                    .selected_text(resin_name)
                    .show_ui(ui, |ui| {
                        for (index, resin) in self.resins.iter().enumerate() {
                            ui.selectable_value(
                                &mut self.selected_resin,
                                Some(index),
                                RichText::new(format!(
                                    "{} ({} {})",
                                    resin.id, resin.machine_count, compatible_printers
                                ))
                                .color(theme::TEXT),
                            )
                            .on_hover_text(self.t(Text::ResinHint));
                        }
                    })
                    .response
                    .on_hover_text(self.t(Text::ResinHint));
            });
            ui.end_row();
        });
        if theme::secondary_button(ui, self.t(Text::CustomResin), self.busy.is_none(), None)
            .on_hover_text(self.t(Text::CustomResinHint))
            .clicked()
        {
            self.open_custom_resin_editor();
        }
        if self.selected_custom_resin().is_some()
            && theme::secondary_button(
                ui,
                self.t(Text::DeleteCustomResin),
                self.busy.is_none(),
                Some(egui::vec2(ui.available_width(), 26.0)),
            )
            .clicked()
        {
            self.delete_custom_resin();
        }
        if previous_vendor != self.selected_vendor {
            let visible = self.visible_printers();
            if !visible.contains(&self.selected_printer) {
                if let Some(index) = visible.first() {
                    self.selected_printer = *index;
                    self.reload_printer_profile();
                }
            }
        }
        if previous_printer != self.selected_printer {
            self.reload_printer_profile();
        }
        if previous_resin != self.selected_resin {
            self.reset_print_settings();
        }
        let printer = self.printer();
        ui.label(format!(
            "{}: {:.1} × {:.1} × {:.1}; {} × {} px",
            self.t(Text::BuildVolume),
            printer.display_mm_x,
            printer.display_mm_y,
            printer.build_height_mm,
            printer.resolution_x,
            printer.resolution_y
        ));
    }

    fn print_settings_controls(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(self.t(Text::ProjectProfileHint)).color(theme::MUTED));
        let before: PrintSettings = self.print_profile.settings().clone();
        let mut edited = before.clone();
        let mut reset = false;
        ui.add_enabled_ui(self.busy.is_none(), |ui| {
            let settings = &mut edited;
            layout::property_grid(ui, "print-settings-grid", |ui| {
                float_print_field(
                    ui,
                    self.t(Text::LayerHeight),
                    &mut settings.layer_height_mm,
                    crate::print_settings::MIN_LAYER_HEIGHT_MM
                        ..=crate::print_settings::MAX_LAYER_HEIGHT_MM,
                    0.005,
                    3,
                    self.t(Text::LayerHeightHint),
                );
                float_print_field(
                    ui,
                    self.t(Text::Exposure),
                    &mut settings.exposure_s,
                    f32::EPSILON..=crate::print_settings::MAX_EXPOSURE_S,
                    0.1,
                    2,
                    self.t(Text::ExposureHint),
                );
                integer_print_field(
                    ui,
                    self.t(Text::BottomLayers),
                    &mut settings.bottom_layers,
                    0..=crate::print_settings::MAX_LAYER_COUNT,
                    self.t(Text::BottomLayersHint),
                );
                float_print_field(
                    ui,
                    self.t(Text::BottomExposure),
                    &mut settings.bottom_exposure_s,
                    f32::EPSILON..=crate::print_settings::MAX_EXPOSURE_S,
                    0.5,
                    2,
                    self.t(Text::BottomExposureHint),
                );
                integer_print_field(
                    ui,
                    self.t(Text::TransitionLayers),
                    &mut settings.transition_layers,
                    0..=crate::print_settings::MAX_LAYER_COUNT,
                    self.t(Text::TransitionLayersHint),
                );
                float_print_field(
                    ui,
                    self.t(Text::LiftHeight),
                    &mut settings.lift_height_mm,
                    0.0..=crate::print_settings::MAX_LIFT_HEIGHT_MM,
                    0.1,
                    2,
                    self.t(Text::LiftHeightHint),
                );
                float_print_field(
                    ui,
                    self.t(Text::LiftSpeed),
                    &mut settings.lift_speed_mm_min,
                    0.0..=crate::print_settings::MAX_SPEED_MM_MIN,
                    5.0,
                    1,
                    self.t(Text::LiftSpeedHint),
                );
                float_print_field(
                    ui,
                    self.t(Text::RetractSpeed),
                    &mut settings.retract_speed_mm_min,
                    0.0..=crate::print_settings::MAX_SPEED_MM_MIN,
                    5.0,
                    1,
                    self.t(Text::RetractSpeedHint),
                );
                float_print_field(
                    ui,
                    self.t(Text::BottomLiftHeight),
                    &mut settings.bottom_lift_height_mm,
                    0.0..=crate::print_settings::MAX_LIFT_HEIGHT_MM,
                    0.1,
                    2,
                    self.t(Text::BottomMotionHint),
                );
                float_print_field(
                    ui,
                    self.t(Text::BottomLiftSpeed),
                    &mut settings.bottom_lift_speed_mm_min,
                    0.0..=crate::print_settings::MAX_SPEED_MM_MIN,
                    5.0,
                    1,
                    self.t(Text::BottomMotionHint),
                );
                float_print_field(
                    ui,
                    self.t(Text::BottomRetractSpeed),
                    &mut settings.bottom_retract_speed_mm_min,
                    0.0..=crate::print_settings::MAX_SPEED_MM_MIN,
                    5.0,
                    1,
                    self.t(Text::BottomMotionHint),
                );
                float_print_field(
                    ui,
                    self.t(Text::LightOffDelay),
                    &mut settings.light_off_delay_s,
                    0.0..=crate::print_settings::MAX_LIGHT_OFF_DELAY_S,
                    0.1,
                    2,
                    self.t(Text::LightOffDelayHint),
                );
                integer_print_field(
                    ui,
                    self.t(Text::AntiAliasLevel),
                    &mut settings.anti_alias_level,
                    1..=crate::print_settings::MAX_ANTI_ALIAS_LEVEL,
                    self.t(Text::AntiAliasLevelHint),
                );
                integer_print_field(
                    ui,
                    self.t(Text::BlurLevel),
                    &mut settings.blur_level,
                    0..=crate::print_settings::MAX_BLUR_LEVEL,
                    self.t(Text::BlurLevelHint),
                );
                float_print_field(
                    ui,
                    self.t(Text::XyCompensation),
                    &mut settings.xy_compensation_mm,
                    -crate::print_settings::MAX_XY_COMPENSATION_MM
                        ..=crate::print_settings::MAX_XY_COMPENSATION_MM,
                    0.01,
                    3,
                    self.t(Text::XyCompensationHint),
                );
                ui.label(self.t(Text::Morphology));
                layout::property_cell(ui, |ui| {
                    egui::ComboBox::from_id_salt("layer-morphology")
                        .selected_text(match settings.morphology {
                            crate::print_settings::MorphologyOperation::None => {
                                self.t(Text::MorphologyNone)
                            }
                            crate::print_settings::MorphologyOperation::Erode => {
                                self.t(Text::MorphologyErode)
                            }
                            crate::print_settings::MorphologyOperation::Dilate => {
                                self.t(Text::MorphologyDilate)
                            }
                        })
                        .show_ui(ui, |ui| {
                            for (operation, text) in [
                                (
                                    crate::print_settings::MorphologyOperation::None,
                                    Text::MorphologyNone,
                                ),
                                (
                                    crate::print_settings::MorphologyOperation::Erode,
                                    Text::MorphologyErode,
                                ),
                                (
                                    crate::print_settings::MorphologyOperation::Dilate,
                                    Text::MorphologyDilate,
                                ),
                            ] {
                                ui.selectable_value(
                                    &mut settings.morphology,
                                    operation,
                                    self.t(text),
                                );
                            }
                        });
                });
                ui.end_row();
                integer_print_field(
                    ui,
                    self.t(Text::MorphologyRadius),
                    &mut settings.morphology_radius_px,
                    0..=crate::print_settings::MAX_MORPHOLOGY_RADIUS_PX,
                    self.t(Text::MorphologyRadius),
                );
                float_print_field(
                    ui,
                    self.t(Text::RestBeforeLift),
                    &mut settings.rest_before_lift_s,
                    0.0..=crate::print_settings::MAX_LIGHT_OFF_DELAY_S,
                    0.1,
                    2,
                    self.t(Text::RestBeforeLift),
                );
                float_print_field(
                    ui,
                    self.t(Text::RestAfterLift),
                    &mut settings.rest_after_lift_s,
                    0.0..=crate::print_settings::MAX_LIGHT_OFF_DELAY_S,
                    0.1,
                    2,
                    self.t(Text::RestAfterLift),
                );
                float_print_field(
                    ui,
                    self.t(Text::LiftHeight2),
                    &mut settings.lift_height_2_mm,
                    0.0..=crate::print_settings::MAX_LIFT_HEIGHT_MM,
                    0.1,
                    2,
                    self.t(Text::LiftHeight2),
                );
                float_print_field(
                    ui,
                    self.t(Text::LiftSpeed2),
                    &mut settings.lift_speed_2_mm_min,
                    0.0..=crate::print_settings::MAX_SPEED_MM_MIN,
                    1.0,
                    1,
                    self.t(Text::LiftSpeed2),
                );
                float_print_field(
                    ui,
                    self.t(Text::RetractHeight2),
                    &mut settings.retract_height_2_mm,
                    0.0..=crate::print_settings::MAX_LIFT_HEIGHT_MM,
                    0.1,
                    2,
                    self.t(Text::RetractHeight2),
                );
                float_print_field(
                    ui,
                    self.t(Text::RetractSpeed2),
                    &mut settings.retract_speed_2_mm_min,
                    0.0..=crate::print_settings::MAX_SPEED_MM_MIN,
                    1.0,
                    1,
                    self.t(Text::RetractSpeed2),
                );
                ui.label(self.t(Text::LightPwm));
                layout::property_value(
                    ui,
                    egui::DragValue::new(&mut settings.light_pwm).range(1..=255),
                );
                ui.end_row();
                ui.label(self.t(Text::BottomLightPwm));
                layout::property_value(
                    ui,
                    egui::DragValue::new(&mut settings.bottom_light_pwm).range(1..=255),
                );
                ui.end_row();
                ui.label(self.t(Text::GrayscaleRange));
                layout::property_cell(ui, |ui| {
                    ui.vertical(|ui| {
                        for (label, value) in [
                            (self.t(Text::GrayMin), &mut settings.grayscale.min),
                            (self.t(Text::GrayMid), &mut settings.grayscale.mid),
                            (self.t(Text::GrayMax), &mut settings.grayscale.max),
                        ] {
                            ui.add(
                                egui::DragValue::new(value)
                                    .prefix(format!("{label} "))
                                    .range(0..=255),
                            );
                        }
                    });
                });
                ui.end_row();
                float_print_field(
                    ui,
                    localized(self.language, "Grayscale gamma", "Гамма полутонов"),
                    &mut settings.grayscale.gamma,
                    0.1..=5.0,
                    0.05,
                    2,
                    localized(self.language, "Grayscale gamma", "Гамма полутонов"),
                );
                float_print_field(
                    ui,
                    self.t(Text::DisplayCorrection),
                    &mut settings.grayscale.display_correction,
                    0.1..=5.0,
                    0.05,
                    2,
                    self.t(Text::DisplayCorrection),
                );
                float_print_field(
                    ui,
                    self.t(Text::ResinBottlePrice),
                    &mut settings.resin_bottle_price,
                    0.0..=1_000_000.0,
                    1.0,
                    2,
                    self.t(Text::ResinBottlePrice),
                );
                float_print_field(
                    ui,
                    self.t(Text::ResinBottleVolume),
                    &mut settings.resin_bottle_volume_ml,
                    f32::EPSILON..=1_000_000.0,
                    10.0,
                    1,
                    self.t(Text::ResinBottleVolume),
                );
                float_print_field(
                    ui,
                    self.t(Text::ResinDensity),
                    &mut settings.resin_density_g_ml,
                    f32::EPSILON..=10.0,
                    0.01,
                    3,
                    self.t(Text::ResinDensity),
                );
                ui.label(RichText::new(self.t(Text::ResinCurrency)).color(theme::TEXT));
                layout::property_cell(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut settings.resin_currency)
                            .desired_width(64.0),
                    );
                });
                ui.end_row();
            });
            advanced_layer_controls(
                ui,
                settings,
                self.scene.models(),
                self.scene.selected(),
                self.language,
            );
            if theme::secondary_button(ui, self.t(Text::ResetPrintSettings), true, None)
                .on_hover_text(self.t(Text::ResetPrintSettingsHint))
                .clicked()
            {
                reset = true;
            }
        });
        if reset {
            self.reset_print_settings();
        } else if before != edited {
            let mut edited = edited;
            edited.variable_layers.sort_by_key(|entry| entry.from_layer);
            edited.layer_edits.sort_by_key(|edit| edit.layer);
            let requires_new_layers = settings_change_requires_new_layers(&before, &edited);
            *self.print_profile.settings_mut() = edited;
            if requires_new_layers {
                self.invalidate_job();
            } else {
                self.invalidate_job_for_settings();
            }
        }
        ui.separator();
    }

    fn geometry_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let active = self.scene.selected();
        let can_edit = self.busy.is_none() && active.is_some();
        let can_boolean = can_edit
            && self
                .geometry
                .operand
                .is_some_and(|id| Some(id) != active && self.scene.model(id).is_some());
        ui.label(
            RichText::new(self.t(Text::GeometryWorldHint))
                .color(theme::MUTED)
                .small(),
        );
        ui.label(self.t(Text::BooleanOperand));
        let selected_operand = self
            .geometry
            .operand
            .and_then(|id| self.scene.model(id))
            .map(|model| model.name.as_str())
            .unwrap_or("—");
        egui::ComboBox::from_id_salt("boolean-operand")
            .selected_text(selected_operand)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for model in self.scene.models() {
                    if Some(model.id) == active {
                        continue;
                    }
                    ui.selectable_value(&mut self.geometry.operand, Some(model.id), &model.name);
                }
            });
        ui.horizontal(|ui| {
            for (operation, text) in [
                (lumislice_mesh_ops::BooleanOperation::Union, Text::Union),
                (
                    lumislice_mesh_ops::BooleanOperation::Difference,
                    Text::Difference,
                ),
                (
                    lumislice_mesh_ops::BooleanOperation::Intersection,
                    Text::Intersection,
                ),
            ] {
                if ui
                    .add_enabled(can_boolean, egui::Button::new(self.t(text)))
                    .clicked()
                {
                    self.start_mesh_operation(Operation::Boolean(operation), ctx);
                }
            }
        });
        layout::property_grid(ui, "plane-properties-grid", |ui| {
            ui.label(self.t(Text::PlanePoint));
            layout::property_cell(ui, |ui| {
                ui.horizontal(|ui| {
                    for value in &mut self.geometry.plane_point {
                        ui.add(egui::DragValue::new(value).speed(0.5));
                    }
                });
            });
            ui.end_row();
            ui.label(self.t(Text::PlaneNormal));
            layout::property_cell(ui, |ui| {
                ui.horizontal(|ui| {
                    for value in &mut self.geometry.plane_normal {
                        ui.add(egui::DragValue::new(value).range(-1.0..=1.0).speed(0.1));
                    }
                });
            });
            ui.end_row();
        });
        let full_width = Some(egui::vec2(ui.available_width(), 26.0));
        if theme::secondary_button(ui, self.t(Text::CenterPlane), can_edit, full_width).clicked() {
            if let Some(model) = self.scene.selected_model() {
                let (lo, hi) = model.world_bounds();
                self.geometry.plane_point = [
                    (lo[0] + hi[0]) * 0.5,
                    (lo[1] + hi[1]) * 0.5,
                    (lo[2] + hi[2]) * 0.5,
                ];
            }
        }
        let keep_both_label = self.t(Text::CutKeepBoth);
        ui.checkbox(&mut self.geometry.cut_keep_both, keep_both_label);
        let connectors_label = self.t(Text::Connectors);
        if ui
            .checkbox(&mut self.geometry.connectors_enabled, connectors_label)
            .changed()
            && self.geometry.connectors_enabled
        {
            self.geometry.cut_keep_both = true;
        }
        if self.geometry.connectors_enabled {
            ui.label(
                RichText::new(self.t(Text::ConnectorHint))
                    .color(theme::MUTED)
                    .small(),
            );
            ui.label(self.t(Text::ConnectorKind));
            egui::ComboBox::from_id_salt("cut-connector-kind")
                .selected_text(format!("{:?}", self.geometry.connector_options.kind))
                .show_ui(ui, |ui| {
                    for kind in [
                        lumislice_mesh_ops::ConnectorKind::Pin,
                        lumislice_mesh_ops::ConnectorKind::Dowel,
                        lumislice_mesh_ops::ConnectorKind::Plug,
                    ] {
                        ui.selectable_value(
                            &mut self.geometry.connector_options.kind,
                            kind,
                            format!("{kind:?}"),
                        );
                    }
                });
            egui::CollapsingHeader::new(self.t(Text::Advanced))
                .id_salt("cut-connector-advanced")
                .default_open(true)
                .show(ui, |ui| {
                    ui.label(self.t(Text::ConnectorCount));
                    ui.add(
                        egui::DragValue::new(&mut self.geometry.connector_options.count)
                            .range(1..=16),
                    );
                    ui.label(self.t(Text::ConnectorDiameter));
                    ui.add(
                        egui::DragValue::new(&mut self.geometry.connector_options.diameter_mm)
                            .range(0.5..=50.0)
                            .speed(0.1),
                    );
                    ui.label(self.t(Text::ConnectorDepth));
                    ui.add(
                        egui::DragValue::new(&mut self.geometry.connector_options.depth_mm)
                            .range(0.5..=100.0)
                            .speed(0.1),
                    );
                    ui.label(self.t(Text::ConnectorTolerance));
                    ui.add(
                        egui::DragValue::new(&mut self.geometry.connector_options.tolerance_mm)
                            .range(0.0..=2.0)
                            .speed(0.01),
                    );
                });
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(can_edit, egui::Button::new(self.t(Text::CutPreview)))
                .on_hover_text(self.t(Text::CutHint))
                .clicked()
            {
                self.start_cut_preview(ctx);
            }
            if ui
                .add_enabled(can_edit, egui::Button::new(self.t(Text::SplitPlane)))
                .on_hover_text(self.t(Text::SplitHint))
                .clicked()
            {
                self.start_mesh_operation(Operation::Split, ctx);
            }
        });
        ui.label(
            RichText::new(self.t(Text::GeometrySupportHint))
                .color(theme::MUTED)
                .small(),
        );
    }

    fn advanced_repair_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let can_edit = self.busy.is_none() && self.scene.selected_model().is_some();
        let full_width = Some(egui::vec2(ui.available_width(), 26.0));
        if theme::secondary_button(ui, self.t(Text::RepairAndValidate), can_edit, full_width)
            .clicked()
        {
            self.start_mesh_operation(Operation::Repair, ctx);
        }
        if theme::secondary_button(ui, self.t(Text::ExtractShells), can_edit, full_width).clicked()
        {
            self.start_mesh_operation(Operation::ExtractShells, ctx);
        }
        if !self.geometry.shells.is_empty() {
            ui.label(self.t(Text::ShellSelection));
            egui::ComboBox::from_id_salt("repair-shell-selection")
                .selected_text(format!(
                    "{} · {:.3} mm³",
                    self.geometry.selected_shell + 1,
                    self.geometry.shells[self.geometry.selected_shell].volume_mm3
                ))
                .show_ui(ui, |ui| {
                    for (index, shell) in self.geometry.shells.iter().enumerate() {
                        ui.selectable_value(
                            &mut self.geometry.selected_shell,
                            index,
                            format!("{} · {:.3} mm³", index + 1, shell.volume_mm3),
                        );
                    }
                });
            if theme::secondary_button(ui, self.t(Text::KeepShell), can_edit, full_width).clicked()
            {
                self.start_mesh_operation(Operation::KeepShell, ctx);
            }
        }
        layout::property_grid(ui, "advanced-repair-properties-grid", |ui| {
            ui.label(self.t(Text::CoatingThickness));
            layout::property_value(
                ui,
                egui::DragValue::new(&mut self.geometry.coating_thickness)
                    .range(0.01..=10.0)
                    .speed(0.05),
            );
            ui.end_row();
            ui.label(self.t(Text::SharpAngle));
            layout::property_value(
                ui,
                egui::DragValue::new(&mut self.geometry.sharp_angle)
                    .range(0.1..=45.0)
                    .speed(0.1),
            );
            ui.end_row();
            ui.label(self.t(Text::WrapResolution));
            layout::property_value(
                ui,
                egui::DragValue::new(&mut self.geometry.wrap_resolution).range(8..=256),
            );
            ui.end_row();
        });
        if theme::secondary_button(ui, self.t(Text::ApplyCoating), can_edit, full_width).clicked() {
            self.start_mesh_operation(Operation::Coat, ctx);
        }
        if theme::secondary_button(ui, self.t(Text::OuterWrap), can_edit, full_width)
            .on_hover_text(self.t(Text::OuterWrapHint))
            .clicked()
        {
            self.start_mesh_operation(Operation::OuterWrap, ctx);
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(can_edit, egui::Button::new(self.t(Text::DetectSharp)))
                .clicked()
            {
                self.start_mesh_operation(Operation::DetectSharp, ctx);
            }
            if ui
                .add_enabled(can_edit, egui::Button::new(self.t(Text::RemoveSharp)))
                .clicked()
            {
                self.start_mesh_operation(Operation::RemoveSharp, ctx);
            }
        });
        if let Some(report) = &self.mesh_report {
            ui.label(format!(
                "{}: {}",
                self.t(Text::SelfIntersections),
                report.self_intersection_count
            ));
            for marker in report.self_intersection_locations.iter().take(5) {
                ui.label(
                    RichText::new(format!(
                        "T{}–T{} [{:.2}, {:.2}, {:.2}]",
                        marker.triangle_indices[0],
                        marker.triangle_indices[1],
                        marker.position[0],
                        marker.position[1],
                        marker.position[2],
                    ))
                    .color(theme::MUTED)
                    .small(),
                );
            }
        }
        if let Some(report) = &self.geometry.repair_report {
            ui.label(format!(
                "{}: {} -> {} · {}: {} -> {}",
                self.t(Text::Triangles),
                report.before.triangle_count,
                report.after.triangle_count,
                self.t(Text::MeshBoundaryEdges),
                report.before.boundary_edge_count,
                report.after.boundary_edge_count,
            ));
        }
        if !self.geometry.sharp_triangles.is_empty() {
            ui.label(format!(
                "{}: {}",
                self.t(Text::SharpTriangles),
                self.geometry.sharp_triangles.len()
            ));
            for marker in self.geometry.sharp_triangles.iter().take(5) {
                ui.label(
                    RichText::new(format!(
                        "T{} [{:.2}, {:.2}, {:.2}] · {:.2}°",
                        marker.triangle_index,
                        marker.position[0],
                        marker.position[1],
                        marker.position[2],
                        marker.minimum_angle_deg,
                    ))
                    .color(theme::MUTED)
                    .small(),
                );
            }
        }
    }

    fn preparation_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let can_edit = self.busy.is_none() && self.scene.selected_model().is_some();
        layout::property_grid(ui, "preparation-properties-grid", |ui| {
            ui.label(self.t(Text::TargetHeight));
            layout::property_cell(ui, |ui| {
                ui.add(
                    egui::DragValue::new(&mut self.target_height)
                        .range(1.0..=1000.0)
                        .speed(1.0),
                );
            });
            ui.end_row();
            ui.label(self.t(Text::ThicknessThreshold));
            layout::property_cell(ui, |ui| {
                ui.add(
                    egui::DragValue::new(&mut self.thickness_threshold)
                        .range(0.0..=20.0)
                        .speed(0.1),
                );
            });
            ui.end_row();
            ui.label(self.t(Text::PrepareHollow));
            layout::property_cell(ui, |ui| {
                ui.checkbox(&mut self.prepare_hollow, "");
            });
            ui.end_row();
        });
        let full_width = Some(egui::vec2(ui.available_width(), 26.0));
        if theme::secondary_button(ui, self.t(Text::AnalyzeMesh), can_edit, full_width).clicked() {
            self.start_mesh_operation(Operation::Analyze, ctx);
        }
        if theme::secondary_button(ui, self.t(Text::CheckThickness), can_edit, full_width).clicked()
        {
            self.start_mesh_operation(Operation::Thickness, ctx);
        }
        if theme::secondary_button(ui, self.t(Text::Prepare), can_edit, full_width)
            .on_hover_text(self.t(Text::PrepareHint))
            .clicked()
        {
            self.start_mesh_operation(Operation::Prepare, ctx);
        }
        if theme::secondary_button(ui, self.t(Text::SaveModelAs), can_edit, full_width)
            .on_hover_text(self.t(Text::SaveModelAsHint))
            .clicked()
        {
            self.start_model_export(ctx);
        }
        if let Some(report) = &self.mesh_report {
            ui.label(format!(
                "{}: {} / {}",
                self.t(Text::MeshComponents),
                report.component_count,
                report.triangle_count
            ));
            ui.label(format!(
                "{}: {}",
                self.t(Text::MeshBoundaryEdges),
                report.boundary_edge_count
            ));
            ui.label(format!(
                "{}: {}",
                self.t(Text::MeshNonManifoldEdges),
                report.non_manifold_edge_count
            ));
        }
        let mut heatmap_enabled = self.thickness_heatmap.is_some();
        if ui
            .add_enabled(
                self.thickness_model.is_some(),
                egui::Checkbox::new(&mut heatmap_enabled, self.t(Text::ThicknessHeatMap)),
            )
            .changed()
        {
            self.thickness_heatmap = if heatmap_enabled {
                self.thickness_model
                    .zip(self.thickness_report.as_ref())
                    .map(|(id, report)| {
                        Arc::new(crate::analysis::ThicknessHeatMap::new(
                            id,
                            report,
                            self.thickness_threshold,
                        ))
                    })
            } else {
                None
            };
        }
        if let Some(report) = &self.thickness_report {
            ui.label(format!(
                "{}: {}",
                self.t(Text::ThicknessSamples),
                report.sample_count
            ));
            ui.label(format!(
                "{}: {}",
                self.t(Text::MinimumThickness),
                report
                    .minimum_mm
                    .map_or_else(|| "—".into(), |value| format!("{value:.3}"))
            ));
            ui.label(format!(
                "{}: {}",
                self.t(Text::ThinRegions),
                report.violation_count
            ));
            for marker in report.violations.iter().take(5) {
                ui.label(
                    RichText::new(format!(
                        "[{:.2}, {:.2}, {:.2}] = {:.3} mm",
                        marker.position[0],
                        marker.position[1],
                        marker.position[2],
                        marker.thickness_mm
                    ))
                    .color(theme::MUTED)
                    .small(),
                );
            }
        }
    }

    fn select_drain(&mut self, selection: viewport::DrainSelection) {
        let Some(drain) = self
            .scene
            .model(selection.model_id)
            .and_then(|model| model.hollowing_recipe.as_ref())
            .and_then(|recipe| recipe.drains.get(selection.drain_index))
            .copied()
        else {
            self.selected_drain = None;
            return;
        };
        self.scene.select(selection.model_id);
        self.selected_drain = Some(selection);
        self.drain_center = drain.center_mm;
        self.drain_direction = drain.direction_xyz;
        self.drain_diameter = drain.diameter_mm;
        self.drain_length = drain.length_mm;
    }

    fn hollow_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        layout::property_grid(ui, "hollow-properties-grid", |ui| {
            ui.label(self.t(Text::WallThickness));
            layout::property_value(
                ui,
                egui::DragValue::new(&mut self.wall_thickness)
                    .range(0.3..=10.0)
                    .speed(0.1),
            )
            .on_hover_text(self.t(Text::WallThicknessHint));
            ui.end_row();
            ui.label(self.t(Text::Drain));
            layout::property_cell(ui, |ui| {
                ui.checkbox(&mut self.drain, "")
                    .on_hover_text(self.t(Text::DrainHint));
            });
            ui.end_row();
            ui.label(self.t(Text::DrainDiameter));
            layout::property_cell(ui, |ui| {
                ui.add_enabled(
                    self.drain,
                    egui::DragValue::new(&mut self.drain_diameter)
                        .range(1.0..=20.0)
                        .speed(0.5),
                )
                .on_hover_text(self.t(Text::DrainHint));
            });
            ui.end_row();
            ui.label(self.t(Text::InfillDensity));
            layout::property_value(
                ui,
                egui::DragValue::new(&mut self.infill_density)
                    .range(0.0..=100.0)
                    .speed(1.0),
            );
            ui.end_row();
            ui.label(self.t(Text::LatticePattern));
            layout::property_cell(ui, |ui| {
                egui::ComboBox::from_id_salt("lattice-pattern")
                    .selected_text(lattice_pattern_text(self.infill_pattern, self.language))
                    .show_ui(ui, |ui| {
                        for pattern in [
                            lumislice_core::LatticePattern::ThreeAxis,
                            lumislice_core::LatticePattern::Bcc,
                            lumislice_core::LatticePattern::Fcc,
                        ] {
                            ui.selectable_value(
                                &mut self.infill_pattern,
                                pattern,
                                lattice_pattern_text(pattern, self.language),
                            );
                        }
                    });
            });
            ui.end_row();
            ui.label(self.t(Text::InfillCellSize));
            layout::property_value(
                ui,
                egui::DragValue::new(&mut self.infill_cell_size)
                    .range(0.0..=100.0)
                    .speed(0.1),
            );
            ui.end_row();
            ui.label(self.t(Text::DrainPosition));
            layout::property_cell(ui, |ui| {
                ui.horizontal(|ui| {
                    for value in self.drain_center.iter_mut().rev() {
                        ui.add(egui::DragValue::new(value).speed(0.5));
                    }
                })
            });
            ui.end_row();
            ui.label(self.t(Text::DrainDirection));
            layout::property_cell(ui, |ui| {
                ui.horizontal(|ui| {
                    for value in self.drain_direction.iter_mut().rev() {
                        ui.add(egui::DragValue::new(value).range(-1.0..=1.0).speed(0.1));
                    }
                })
            });
            ui.end_row();
            ui.label(self.t(Text::DrainLength));
            layout::property_value(
                ui,
                egui::DragValue::new(&mut self.drain_length)
                    .range(0.5..=500.0)
                    .speed(1.0),
            );
            ui.end_row();
        });
        if command_button(
            ui,
            ToolbarTool::Hollow,
            self.t(Text::Hollow),
            self.command_enabled(Command::Hollow),
            egui::vec2(ui.available_width(), 26.0),
            false,
        )
        .on_hover_text(self.t(Text::HollowHint))
        .clicked()
        {
            self.start_mesh_operation(Operation::Hollow, ctx);
        }
        if theme::secondary_button(
            ui,
            self.t(Text::PlaceDrain),
            self.command_enabled(Command::Hollow),
            Some(egui::vec2(ui.available_width(), 26.0)),
        )
        .clicked()
        {
            self.drain_placement = true;
            self.base_face_placement = false;
            self.manual_supports = false;
            self.support_region_painting = false;
            self.measurement.set_kind(Some(MeasurementKind::PointPoint));
            self.set_workspace_tab(WorkspaceTab::Prepare);
        }
        if theme::secondary_button(
            ui,
            self.t(Text::AddDrain),
            self.command_enabled(Command::Hollow),
            Some(egui::vec2(ui.available_width(), 26.0)),
        )
        .clicked()
        {
            self.start_mesh_operation(Operation::DrainManual, ctx);
        }
        let recipe = self
            .scene
            .selected_model()
            .and_then(|model| model.hollowing_recipe.as_ref())
            .map(|recipe| recipe.drains.len());
        if let Some(drain_count) = recipe {
            ui.label(format!("{}: {drain_count}", self.t(Text::Drain)));
            if let Some(model) = self.scene.selected_model() {
                let model_id = model.id;
                let drains = model
                    .hollowing_recipe
                    .as_ref()
                    .map(|recipe| recipe.drains.clone())
                    .unwrap_or_default();
                for (index, drain) in drains.iter().enumerate() {
                    let selected = self.selected_drain
                        == Some(viewport::DrainSelection {
                            model_id,
                            drain_index: index,
                        });
                    let label = format!(
                        "{} {} · {:.1} mm",
                        self.t(Text::Drain),
                        index + 1,
                        drain.diameter_mm
                    );
                    let response = if selected {
                        theme::selected_button(ui, label, self.busy.is_none(), None)
                    } else {
                        theme::secondary_button(ui, label, self.busy.is_none(), None)
                    };
                    if response.clicked() {
                        self.select_drain(viewport::DrainSelection {
                            model_id,
                            drain_index: index,
                        });
                    }
                }
            }
            if self.selected_drain.is_some() {
                ui.label(
                    RichText::new(localized(
                        self.language,
                        "Drag the drain marker on the model, or edit its values above",
                        "Перетащите маркер дренажа по модели или измените значения выше",
                    ))
                    .color(theme::MUTED)
                    .small(),
                );
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            self.busy.is_none(),
                            egui::Button::new(localized(
                                self.language,
                                "Apply drain changes",
                                "Применить изменения дренажа",
                            )),
                        )
                        .clicked()
                    {
                        if let Some(selection) = self.selected_drain {
                            self.start_mesh_operation(
                                Operation::DrainEdit(selection.drain_index),
                                ctx,
                            );
                        }
                    }
                    if ui
                        .add_enabled(self.busy.is_none(), egui::Button::new(self.t(Text::Delete)))
                        .clicked()
                    {
                        if let Some(selection) = self.selected_drain {
                            self.start_mesh_operation(
                                Operation::DrainDelete(selection.drain_index),
                                ctx,
                            );
                        }
                    }
                });
            }
            if theme::secondary_button(
                ui,
                self.t(Text::ClearHollowing),
                self.busy.is_none(),
                Some(egui::vec2(ui.available_width(), 26.0)),
            )
            .clicked()
            {
                if let Some(id) = self.scene.selected() {
                    if self.scene.clear_hollowing(id) {
                        self.selected_drain = None;
                        self.drain_drag_active = false;
                        self.invalidate_job();
                        self.status = self.t(Text::HollowingCleared).to_owned();
                        self.status_is_error = false;
                    }
                }
            }
        }
    }

    fn symmetry_partner(&self, selection: SupportSelection) -> Option<SupportSelection> {
        let axis = self.support_symmetry?;
        let model = self.scene.model(selection.model_id)?;
        let supports = model.world_supports();
        let support = supports
            .iter()
            .find(|support| support.id == selection.support_id)?;
        let (lo, hi) = model.world_bounds();
        let center = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
        let mirrored = lumislice_supports::mirrored_positions(&[support.position], axis, center);
        if mirrored.len() < 2 {
            return None;
        }
        let expected = mirrored[1];
        supports
            .iter()
            .find(|candidate| {
                candidate.id != support.id
                    && (0..3).all(|axis| (candidate.position[axis] - expected[axis]).abs() < 0.001)
            })
            .map(|candidate| SupportSelection {
                model_id: selection.model_id,
                support_id: candidate.id,
            })
    }

    fn author_supports(
        &mut self,
        model_id: ModelId,
        world_points: &[[f32; 3]],
        internal_links: &[(usize, usize)],
        external_links: &[(usize, u64)],
    ) -> Vec<SupportSelection> {
        let Some(model) = self.scene.model(model_id) else {
            return Vec::new();
        };
        let center = model.world_bounds();
        let center = [
            (center.0[0] + center.1[0]) * 0.5,
            (center.0[1] + center.1[1]) * 0.5,
        ];
        let mut expanded = Vec::new();
        let mut originals = Vec::new();
        for (index, point) in world_points.iter().copied().enumerate() {
            let positions = self.support_symmetry.map_or_else(
                || vec![point],
                |axis| lumislice_supports::mirrored_positions(&[point], axis, center),
            );
            originals.push((index, expanded.len(), positions.len()));
            expanded.extend(positions);
        }
        let mut links = Vec::new();
        for &(from, to) in internal_links {
            if let (Some((_, from_start, from_count)), Some((_, to_start, _))) = (
                originals
                    .iter()
                    .find(|(index, _, _)| *index == from)
                    .copied(),
                originals.iter().find(|(index, _, _)| *index == to).copied(),
            ) {
                for mirror in 0..from_count {
                    links.push((from_start + mirror, to_start + mirror));
                }
            }
        }
        let external_links: Vec<_> = external_links
            .iter()
            .copied()
            .filter(|(index, _)| *index < expanded.len())
            .collect();
        let local: Vec<_> = expanded
            .iter()
            .map(|point| model.local_point(*point))
            .collect();
        let ids = self.scene.add_support_batch_with_external(
            model_id,
            &local,
            self.support_level,
            &links,
            &external_links,
        );
        if ids.is_empty() {
            return Vec::new();
        }
        self.scene.select(model_id);
        self.invalidate_job();
        ids.into_iter()
            .map(|support_id| SupportSelection {
                model_id,
                support_id,
            })
            .collect()
    }

    fn author_surface_point(&mut self, edit: viewport::SupportSurfaceEdit) {
        let model_id = edit.selection.model_id;
        if self.support_authoring == viewport::SupportAuthoringMode::TwoPoint {
            if let Some((start, mirror_start)) = self.two_point_start.take() {
                if start.model_id == model_id {
                    let external = match (self.support_symmetry.is_some(), mirror_start) {
                        (true, Some(mirror)) => {
                            vec![(0, start.support_id), (1, mirror.support_id)]
                        }
                        _ => vec![(0, start.support_id)],
                    };
                    let added = self.author_supports(model_id, &[edit.position], &[], &external);
                    self.selected_support = added.first().copied();
                    return;
                }
            }
            let added = self.author_supports(model_id, &[edit.position], &[], &[]);
            if let Some(start) = added.first().copied() {
                self.two_point_start = Some((start, added.get(1).copied()));
                self.selected_support = Some(start);
            }
        } else {
            self.selected_support = self
                .author_supports(model_id, &[edit.position], &[], &[])
                .first()
                .copied();
        }
    }

    fn author_stroke(&mut self, stroke: &[viewport::SupportSurfaceEdit]) {
        let Some(first) = stroke.first() else {
            return;
        };
        let model_id = first.selection.model_id;
        let Some(model) = self.scene.model(model_id) else {
            return;
        };
        let world: Vec<_> = stroke.iter().map(|edit| edit.position).collect();
        let spacing = self.scene.support_profile().xy_contact_spacing_mm;
        let existing: Vec<_> = model
            .world_supports()
            .into_iter()
            .map(|support| support.position)
            .collect();
        let points = if self.support_authoring == viewport::SupportAuthoringMode::Contour {
            let mut closed = world.clone();
            if closed.len() >= 3 {
                closed.push(closed[0]);
            }
            let mut points = lumislice_supports::resample_stroke(&closed, spacing, &existing);
            if let Ok(contacts) = lumislice_supports::auto_support_points_with_profile(
                &model.world_mesh(),
                self.scene.support_profile(),
                self.print_profile.settings().layer_height_mm,
            ) {
                for contact in lumislice_supports::contacts_in_contour(contacts, &world) {
                    let mut used = existing.clone();
                    used.extend(points.iter().copied());
                    points.extend(lumislice_supports::resample_stroke(
                        &[contact.position],
                        spacing,
                        &used,
                    ));
                }
            }
            points
        } else {
            lumislice_supports::resample_stroke(&world, spacing, &existing)
        };
        self.selected_support = self
            .author_supports(model_id, &points, &[], &[])
            .first()
            .copied();
    }

    fn apply_region_stroke(&mut self, stroke: &[viewport::RegionPaintEdit]) {
        let Some(first) = stroke.first() else {
            return;
        };
        let model_id = first.hit.model_id;
        let erase = first.action == viewport::RegionPaintAction::Erase;
        let existing = self.selected_support_region.and_then(|region_id| {
            self.scene
                .model(model_id)
                .and_then(|model| {
                    model
                        .support_regions
                        .iter()
                        .find(|region| region.id == region_id)
                })
                .cloned()
        });
        if erase && existing.is_none() {
            self.set_error(
                localized(
                    self.language,
                    "Select a region before erasing",
                    "Выберите область перед удалением штрихов",
                )
                .into(),
            );
            return;
        }
        let Some(model) = self.scene.model(model_id) else {
            return;
        };
        let mut triangles = BTreeSet::new();
        for edit in stroke {
            let center = model.local_point(edit.hit.position);
            match crate::support_regions::triangles_in_brush(
                &model.mesh,
                center,
                self.support_region_radius,
            ) {
                Ok(selected) => triangles.extend(selected),
                Err(error) => {
                    self.set_error(error);
                    return;
                }
            }
            triangles.insert(edit.hit.triangle_index as u32);
        }
        let triangles: Vec<u32> = triangles.into_iter().collect();
        let mut region = existing.unwrap_or_else(|| crate::support_regions::SupportRegion {
            id: 0,
            name: self.support_region_name.clone(),
            kind: crate::support_regions::SupportRegionKind::Enforcer,
            preset_name: self.support_region_preset.clone(),
            profile: self
                .support_presets
                .profile(&self.support_region_preset)
                .unwrap_or_else(|| self.scene.support_profile()),
            triangles: Vec::new(),
        });
        if !erase {
            let creating = region.id == 0;
            region.kind = match first.action {
                viewport::RegionPaintAction::Enforce if creating => self.support_region_kind,
                viewport::RegionPaintAction::Enforce => {
                    crate::support_regions::SupportRegionKind::Enforcer
                }
                viewport::RegionPaintAction::Block => {
                    crate::support_regions::SupportRegionKind::Blocker
                }
                viewport::RegionPaintAction::Erase => region.kind,
            };
            region.preset_name = self.support_region_preset.clone();
            region.profile = self
                .support_presets
                .profile(&self.support_region_preset)
                .unwrap_or_else(|| self.scene.support_profile());
        }
        match self
            .scene
            .paint_support_region(model_id, region, &triangles, erase)
        {
            Ok(region_id) => {
                self.scene.select(model_id);
                self.selected_support_region = Some(region_id);
                self.invalidate_job();
                self.status = localized(
                    self.language,
                    "Support region updated",
                    "Область поддержек обновлена",
                )
                .into();
                self.status_is_error = false;
            }
            Err(error) => self.set_error(error),
        }
    }

    fn support_preset_controls(&mut self, ui: &mut egui::Ui) {
        let names = self.support_presets.names();
        ui.label(localized(
            self.language,
            "Named preset",
            "Именованный пресет",
        ));
        let mut selection = self.support_preset_selection.clone();
        egui::ComboBox::from_id_salt("named-support-preset")
            .selected_text(&selection)
            .show_ui(ui, |ui| {
                for name in names {
                    ui.selectable_value(&mut selection, name.clone(), name);
                }
            });
        if selection != self.support_preset_selection {
            self.support_preset_selection = selection.clone();
            self.support_preset_name = selection.clone();
            if let Some(profile) = self.support_presets.profile(&selection) {
                if self.scene.set_support_profile(profile) {
                    self.invalidate_job();
                }
            }
        }
        ui.label(localized(self.language, "Preset name", "Имя пресета"));
        ui.text_edit_singleline(&mut self.support_preset_name);
        if ui
            .button(localized(
                self.language,
                "Save current as preset",
                "Сохранить текущие как пресет",
            ))
            .clicked()
        {
            match self
                .support_presets
                .save(&self.support_preset_name, self.scene.support_profile())
            {
                Ok(()) => {
                    self.support_preset_selection = self.support_preset_name.trim().to_owned();
                    self.status = localized(
                        self.language,
                        "Support preset saved",
                        "Пресет поддержек сохранён",
                    )
                    .into();
                    self.status_is_error = false;
                }
                Err(error) => self.set_error(error),
            }
        }
        let user_selected = self
            .support_presets
            .user_presets()
            .iter()
            .any(|preset| preset.name == self.support_preset_selection);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    user_selected,
                    egui::Button::new(localized(self.language, "Rename", "Переименовать")),
                )
                .clicked()
            {
                let selected = self.support_preset_selection.clone();
                match self
                    .support_presets
                    .rename(&selected, &self.support_preset_name)
                {
                    Ok(()) => {
                        self.support_preset_selection = self.support_preset_name.trim().to_owned()
                    }
                    Err(error) => self.set_error(error),
                }
            }
            if ui
                .add_enabled(
                    user_selected,
                    egui::Button::new(localized(self.language, "Delete preset", "Удалить пресет")),
                )
                .clicked()
            {
                let selected = self.support_preset_selection.clone();
                match self.support_presets.delete(&selected) {
                    Ok(_) => self.support_preset_selection = "Middle".into(),
                    Err(error) => self.set_error(error),
                }
            }
        });
        ui.horizontal(|ui| {
            if ui
                .button(localized(self.language, "Import JSON", "Импорт JSON"))
                .clicked()
            {
                self.import_support_presets();
            }
            if ui
                .button(localized(self.language, "Export JSON", "Экспорт JSON"))
                .clicked()
            {
                self.export_support_presets();
            }
        });
    }

    fn import_support_presets(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON", &["json"])
            .pick_file()
        else {
            return;
        };
        let result = std::fs::read_to_string(&path)
            .map_err(|error| error.to_string())
            .and_then(|text| self.support_presets.import_json(&text));
        match result {
            Ok(count) => {
                self.status = format!(
                    "{count} · {}",
                    localized(
                        self.language,
                        "Support presets imported",
                        "Пресеты поддержек импортированы"
                    )
                );
                self.status_is_error = false;
            }
            Err(error) => self.set_error(error),
        }
    }

    fn export_support_presets(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON", &["json"])
            .set_file_name("support-presets.json")
            .save_file()
        else {
            return;
        };
        match self.support_presets.export_json().and_then(|text| {
            lumislice_mdl::util::atomic_write(&path, text.as_bytes())
                .map_err(|error| error.to_string())
        }) {
            Ok(()) => {
                self.status = localized(
                    self.language,
                    "Support presets exported",
                    "Пресеты поддержек экспортированы",
                )
                .into();
                self.status_is_error = false;
            }
            Err(error) => self.set_error(error),
        }
    }

    fn support_region_controls(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.label(
            RichText::new(localized(
                self.language,
                "Enforcer / blocker regions",
                "Области принудительных поддержек / запрета",
            ))
            .strong(),
        );
        if ui
            .checkbox(
                &mut self.support_region_painting,
                localized(self.language, "Paint regions", "Раскраска областей"),
            )
            .changed()
            && self.support_region_painting
        {
            self.manual_supports = false;
            self.drain_placement = false;
            self.base_face_placement = false;
            self.measurement.set_kind(None);
            self.set_workspace_tab(WorkspaceTab::Prepare);
        }
        ui.label(
            RichText::new(localized(
                self.language,
                "Left: enforcer · Right: blocker · Shift+drag: erase",
                "ЛКМ: принудительные · ПКМ: запрет · Shift+перетаскивание: стирание",
            ))
            .color(theme::MUTED)
            .small(),
        );
        layout::property_grid(ui, "support-region-brush", |ui| {
            ui.label(localized(
                self.language,
                "Brush radius, mm",
                "Радиус кисти, мм",
            ));
            layout::property_value(
                ui,
                egui::DragValue::new(&mut self.support_region_radius)
                    .range(0.1..=100.0)
                    .speed(0.2),
            );
            ui.end_row();
        });
        ui.horizontal(|ui| {
            if ui
                .button(localized(
                    self.language,
                    "New enforcer",
                    "Новая принудительная",
                ))
                .clicked()
            {
                self.selected_support_region = None;
                self.support_region_kind = crate::support_regions::SupportRegionKind::Enforcer;
                self.support_region_name = "Enforcer".into();
                self.support_region_painting = true;
            }
            if ui
                .button(localized(self.language, "New blocker", "Новая запретная"))
                .clicked()
            {
                self.selected_support_region = None;
                self.support_region_kind = crate::support_regions::SupportRegionKind::Blocker;
                self.support_region_name = "Blocker".into();
                self.support_region_painting = true;
            }
        });
        let regions = self
            .scene
            .selected_model()
            .map(|model| model.support_regions.clone())
            .unwrap_or_default();
        for region in &regions {
            let selected = self.selected_support_region == Some(region.id);
            let label = format!(
                "#{} {} · {} · {} triangles",
                region.id,
                region.name,
                match region.kind {
                    crate::support_regions::SupportRegionKind::Enforcer =>
                        localized(self.language, "Enforcer", "Принудительная"),
                    crate::support_regions::SupportRegionKind::Blocker =>
                        localized(self.language, "Blocker", "Запретная"),
                },
                region.triangles.len()
            );
            let response = if selected {
                theme::selected_button(ui, label, true, None)
            } else {
                theme::secondary_button(ui, label, true, None)
            };
            if response.clicked() {
                self.selected_support_region = Some(region.id);
                self.support_region_name = region.name.clone();
                self.support_region_kind = region.kind;
                self.support_region_preset = region.preset_name.clone();
            }
        }
        let Some(mut region) = self
            .selected_support_region
            .and_then(|id| regions.iter().find(|region| region.id == id))
            .cloned()
        else {
            return;
        };
        let region_id = region.id;
        let mut changed = false;
        ui.label(localized(self.language, "Region name", "Имя области"));
        if ui
            .text_edit_singleline(&mut self.support_region_name)
            .changed()
        {
            region.name = self.support_region_name.clone();
            changed = true;
        }
        let mut kind = region.kind;
        egui::ComboBox::from_id_salt("support-region-kind")
            .selected_text(match kind {
                crate::support_regions::SupportRegionKind::Enforcer => {
                    localized(self.language, "Enforcer", "Принудительная")
                }
                crate::support_regions::SupportRegionKind::Blocker => {
                    localized(self.language, "Blocker", "Запретная")
                }
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut kind,
                    crate::support_regions::SupportRegionKind::Enforcer,
                    localized(self.language, "Enforcer", "Принудительная"),
                );
                ui.selectable_value(
                    &mut kind,
                    crate::support_regions::SupportRegionKind::Blocker,
                    localized(self.language, "Blocker", "Запретная"),
                );
            });
        if kind != region.kind {
            region.kind = kind;
            self.support_region_kind = kind;
            changed = true;
        }
        let mut preset = region.preset_name.clone();
        egui::ComboBox::from_id_salt("support-region-preset")
            .selected_text(&preset)
            .show_ui(ui, |ui| {
                for name in self.support_presets.names() {
                    ui.selectable_value(&mut preset, name.clone(), name);
                }
            });
        if preset != region.preset_name {
            region.preset_name = preset.clone();
            self.support_region_preset = preset.clone();
            if let Some(profile) = self.support_presets.profile(&preset) {
                region.profile = profile;
            }
            changed = true;
        }
        changed |= support_profile_editor(
            ui,
            "selected-support-region-profile",
            self.language,
            &mut region.profile,
        );
        if changed {
            match self
                .scene
                .update_support_region(self.scene.selected().unwrap_or(0), region)
            {
                Ok(true) => self.invalidate_job(),
                Ok(false) => {}
                Err(error) => self.set_error(error),
            }
        }
        if ui
            .button(localized(self.language, "Delete region", "Удалить область"))
            .clicked()
        {
            match self
                .scene
                .delete_support_region(self.scene.selected().unwrap_or(0), region_id)
            {
                Ok(true) => {
                    self.selected_support_region = None;
                    self.invalidate_job();
                }
                Ok(false) => {}
                Err(error) => self.set_error(error),
            }
        }
    }

    fn support_activity_controls(&mut self, ui: &mut egui::Ui) {
        if self.busy != Some(Operation::Supports) {
            return;
        }
        if let Some((completed, total)) = self.slice_progress {
            if total > 0 {
                ui.add(
                    egui::ProgressBar::new(completed as f32 / total as f32)
                        .desired_width(ui.available_width())
                        .text(format!("{}: {completed}/{total}", self.t(Text::Supports))),
                );
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(self.t(Text::Working));
                });
            }
        }
        if theme::secondary_button(ui, self.t(Text::Cancel), true, None).clicked() {
            if let Some(cancel) = &self.support_cancel {
                cancel.store(true, Ordering::Relaxed);
                self.status = self.t(Text::Cancelling).to_owned();
            }
        }
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }

    fn supports_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let language = self.language;
        let support_count = self
            .scene
            .selected_model()
            .map_or(0, |model| model.supports.len());
        let mut selected_level = self.support_level;
        layout::property_grid(ui, "support-properties-grid", |ui| {
            ui.label(self.t(Text::SupportLevel));
            layout::property_cell(ui, |ui| {
                ui.add_enabled_ui(self.busy.is_none(), |ui| {
                    egui::ComboBox::from_id_salt("support-level")
                        .selected_text(match selected_level {
                            SupportLevel::Light => self.t(Text::Light),
                            SupportLevel::Medium => self.t(Text::Medium),
                            SupportLevel::Heavy => self.t(Text::Heavy),
                        })
                        .show_ui(ui, |ui| {
                            for (level, label) in [
                                (SupportLevel::Light, self.t(Text::Light)),
                                (SupportLevel::Medium, self.t(Text::Medium)),
                                (SupportLevel::Heavy, self.t(Text::Heavy)),
                            ] {
                                ui.selectable_value(
                                    &mut selected_level,
                                    level,
                                    RichText::new(label).color(theme::TEXT),
                                );
                            }
                        })
                        .response
                        .on_hover_text(self.t(Text::SupportLevelHint));
                });
            });
            ui.end_row();
            ui.label(self.t(Text::SupportCount));
            layout::property_cell(ui, |ui| {
                ui.label(support_count.to_string());
            });
            ui.end_row();
        });
        if selected_level != self.support_level {
            self.change_support_level(selected_level, ctx);
        }
        self.support_preset_controls(ui);
        self.support_region_controls(ui);

        ui.add_enabled_ui(self.busy.is_none(), |ui| {
            let mut global = self.scene.support_profile();
            if support_profile_editor(ui, "global-support-parameters", language, &mut global) {
                let regenerate = self.scene.selected_model().is_some_and(|model| {
                    model
                        .supports
                        .iter()
                        .any(|support| support.origin == SupportOrigin::Auto)
                });
                if self.scene.set_support_profile(global) {
                    self.invalidate_job();
                    if regenerate {
                        self.start_support_generation(ctx);
                    }
                }
            }
        });

        if let Some(selection) = self.selected_support {
            if let Some(existing_parameters) = self
                .scene
                .model(selection.model_id)
                .and_then(|model| {
                    model
                        .supports
                        .iter()
                        .find(|support| support.id == selection.support_id)
                })
                .map(|support| support.parameters)
            {
                let mut override_enabled = existing_parameters.is_some();
                let original_enabled = override_enabled;
                ui.checkbox(
                    &mut override_enabled,
                    localized(
                        language,
                        "Custom settings for selected contact",
                        "Свои настройки выбранного контакта",
                    ),
                );
                if override_enabled != original_enabled {
                    let parameters = override_enabled.then(|| self.scene.support_profile());
                    self.scene.set_support_parameters(
                        selection.model_id,
                        selection.support_id,
                        parameters,
                    );
                    self.invalidate_job();
                }
                if override_enabled {
                    let mut parameters =
                        existing_parameters.unwrap_or_else(|| self.scene.support_profile());
                    if support_profile_editor(
                        ui,
                        "selected-support-parameters",
                        language,
                        &mut parameters,
                    ) {
                        self.scene.set_support_parameters(
                            selection.model_id,
                            selection.support_id,
                            Some(parameters),
                        );
                        self.invalidate_job();
                    }
                }
            }
        }

        layout::property_grid(ui, "support-authoring-grid", |ui| {
            ui.label(localized(language, "Authoring", "Создание"));
            layout::property_cell(ui, |ui| {
                let previous = self.support_authoring;
                egui::ComboBox::from_id_salt("support-authoring-mode")
                    .selected_text(support_authoring_text(self.support_authoring, language))
                    .show_ui(ui, |ui| {
                        for mode in [
                            viewport::SupportAuthoringMode::Single,
                            viewport::SupportAuthoringMode::Freehand,
                            viewport::SupportAuthoringMode::Contour,
                            viewport::SupportAuthoringMode::TwoPoint,
                        ] {
                            ui.selectable_value(
                                &mut self.support_authoring,
                                mode,
                                support_authoring_text(mode, language),
                            );
                        }
                    });
                if previous != self.support_authoring {
                    self.two_point_start = None;
                }
            });
            ui.end_row();
            ui.label(localized(language, "Symmetry", "Симметрия"));
            layout::property_cell(ui, |ui| {
                egui::ComboBox::from_id_salt("support-symmetry")
                    .selected_text(match self.support_symmetry {
                        None => localized(language, "Off", "Выкл."),
                        Some(lumislice_supports::SymmetryAxis::X) => "X",
                        Some(lumislice_supports::SymmetryAxis::Y) => "Y",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.support_symmetry,
                            None,
                            localized(language, "Off", "Выкл."),
                        );
                        ui.selectable_value(
                            &mut self.support_symmetry,
                            Some(lumislice_supports::SymmetryAxis::X),
                            "X",
                        );
                        ui.selectable_value(
                            &mut self.support_symmetry,
                            Some(lumislice_supports::SymmetryAxis::Y),
                            "Y",
                        );
                    });
            });
            ui.end_row();
        });
        if self.manual_supports {
            ui.label(
                RichText::new(match self.support_authoring {
                    viewport::SupportAuthoringMode::Single => localized(
                        language,
                        "Click the model to add; click a contact to remove",
                        "Нажмите на модель для добавления; нажмите на контакт для удаления",
                    ),
                    viewport::SupportAuthoringMode::Freehand => localized(
                        language,
                        "Drag across the model surface",
                        "Проведите по поверхности модели",
                    ),
                    viewport::SupportAuthoringMode::Contour => localized(
                        language,
                        "Drag a closed outline around the supported area",
                        "Обведите область, которую нужно поддержать",
                    ),
                    viewport::SupportAuthoringMode::TwoPoint => localized(
                        language,
                        "Choose two contacts to connect them",
                        "Выберите два контакта для соединения",
                    ),
                })
                .color(theme::MUTED)
                .small(),
            );
        }

        let full_width = Some(egui::vec2(ui.available_width(), 26.0));
        let manual_response = if self.manual_supports {
            theme::selected_button(
                ui,
                self.t(Text::ManualSupports),
                self.command_enabled(Command::ManualSupports),
                full_width,
            )
        } else {
            theme::secondary_button(
                ui,
                self.t(Text::ManualSupports),
                self.command_enabled(Command::ManualSupports),
                full_width,
            )
        };
        if manual_response
            .on_hover_text(self.t(Text::ManualSupportsHint))
            .clicked()
        {
            self.execute_command(Command::ManualSupports, ctx);
        }
        if command_button(
            ui,
            ToolbarTool::Supports,
            self.t(Text::GenerateAutoSupports),
            self.command_enabled(Command::Supports),
            egui::vec2(ui.available_width(), 26.0),
            false,
        )
        .on_hover_text(self.t(Text::GenerateAutoSupportsHint))
        .clicked()
        {
            self.start_support_generation(ctx);
        }
        self.support_activity_controls(ui);
        if theme::secondary_button(
            ui,
            self.t(Text::ClearSupports),
            support_count > 0 && self.busy.is_none(),
            Some(egui::vec2(ui.available_width(), 26.0)),
        )
        .on_hover_text(self.t(Text::ClearSupportsHint))
        .clicked()
        {
            if let Some(id) = self.scene.selected() {
                if self.scene.clear_supports(id) {
                    self.selected_support = None;
                    self.two_point_start = None;
                    self.invalidate_job();
                }
            }
        }
    }

    fn view_tools_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if theme::secondary_button(
            ui,
            self.t(Text::DetectCollisions),
            self.busy.is_none() && self.scene.models().len() >= 2,
            Some(egui::vec2(ui.available_width(), 26.0)),
        )
        .on_hover_text(self.t(Text::DetectCollisionsHint))
        .clicked()
        {
            self.start_collision_detection(ctx);
        }
        if let Some(report) = &self.collision_report {
            ui.label(format!(
                "{}: {}",
                self.t(Text::CollisionPairs),
                report.pairs.len()
            ));
            if report.pairs.is_empty() {
                ui.label(RichText::new(self.t(Text::NoCollisions)).color(theme::MUTED));
            }
            for pair in report.pairs.iter().take(30) {
                let name = |id| {
                    self.scene
                        .model(id)
                        .map_or_else(|| "—".into(), |model| model.name.clone())
                };
                let kind = match pair.kind {
                    crate::collision::CollisionKind::Surface => Text::SurfaceIntersection,
                    crate::collision::CollisionKind::Containment => Text::Containment,
                };
                ui.label(
                    RichText::new(format!(
                        "{} / {} · {}",
                        name(pair.first),
                        name(pair.second),
                        self.t(kind)
                    ))
                    .color(theme::TEXT),
                );
                if pair.kind == crate::collision::CollisionKind::Surface {
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            self.t(Text::IntersectingTrianglePairs),
                            pair.triangle_pairs
                        ))
                        .color(theme::MUTED)
                        .small(),
                    );
                } else if let Some(contained) = pair.contained {
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            self.t(Text::ContainedModel),
                            name(contained)
                        ))
                        .color(theme::MUTED)
                        .small(),
                    );
                }
            }
        }
        ui.separator();
        let previous_kind = self.measurement.kind();
        let mut kind = previous_kind;
        layout::property_grid(ui, "measurement-grid", |ui| {
            ui.label(self.t(Text::Measurement));
            layout::property_cell(ui, |ui| {
                egui::ComboBox::from_id_salt("measurement-kind")
                    .selected_text(measurement_kind_text(kind, self.language))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut kind, None, self.t(Text::MeasurementOff));
                        for value in MeasurementKind::ALL {
                            ui.selectable_value(
                                &mut kind,
                                Some(value),
                                measurement_kind_text(Some(value), self.language),
                            );
                        }
                    });
            });
            ui.end_row();
        });
        if kind != previous_kind {
            self.drain_placement = false;
            self.base_face_placement = false;
            self.measurement.set_kind(kind);
            if kind.is_some() {
                self.manual_supports = false;
                self.selected_support = None;
            }
        }
        if let Some(kind) = self.measurement.kind() {
            ui.label(
                RichText::new(match kind {
                    MeasurementKind::PointPoint => self.t(Text::PointPointHint),
                    MeasurementKind::PointPlane => self.t(Text::PointPlaneHint),
                    MeasurementKind::PlanePlane => self.t(Text::PlanePlaneHint),
                })
                .color(theme::MUTED)
                .small(),
            );
            ui.label(format!(
                "{}: {}/2",
                self.t(Text::PickedPoints),
                self.measurement.samples().len()
            ));
            if let Some(result) = self.measurement.result() {
                match result.value {
                    MeasurementValue::PointPoint { distance_mm, delta } => {
                        ui.label(format!("{}: {distance_mm:.3} mm", self.t(Text::Distance)));
                        ui.label(
                            RichText::new(format!(
                                "ΔX {:.3} · ΔY {:.3} · ΔZ {:.3} mm",
                                delta[0], delta[1], delta[2]
                            ))
                            .color(theme::MUTED),
                        );
                    }
                    MeasurementValue::PointPlane {
                        distance_mm,
                        projected,
                    } => {
                        ui.label(format!("{}: {distance_mm:.3} mm", self.t(Text::Distance)));
                        ui.label(
                            RichText::new(format!(
                                "{}: [{:.3}, {:.3}, {:.3}]",
                                self.t(Text::ProjectedPoint),
                                projected[0],
                                projected[1],
                                projected[2]
                            ))
                            .color(theme::MUTED),
                        );
                    }
                    MeasurementValue::PlanePlane {
                        angle_degrees,
                        distance_mm,
                    } => {
                        ui.label(format!("{}: {angle_degrees:.2}°", self.t(Text::PlaneAngle)));
                        if let Some(distance) = distance_mm {
                            ui.label(format!("{}: {distance:.3} mm", self.t(Text::Distance)));
                        } else {
                            ui.label(
                                RichText::new(self.t(Text::PlanesNotParallel)).color(theme::MUTED),
                            );
                        }
                    }
                }
            }
            if theme::secondary_button(
                ui,
                self.t(Text::ClearMeasurement),
                !self.measurement.samples().is_empty(),
                Some(egui::vec2(ui.available_width(), 24.0)),
            )
            .clicked()
            {
                self.measurement.clear();
            }
        }
    }

    fn update_section_caps(&mut self, models: &[SceneModel], preview: bool, ctx: &egui::Context) {
        if !self.section.enabled || !self.section.capped {
            self.section.clear_caps();
            self.section_computed = None;
            return;
        }
        let key = (self.section.signature(), self.revision, preview);
        if self.section_computed == Some(key) {
            return;
        }
        self.section.clear_caps();
        if self.section_pending == Some(key) || self.section_worker_rx.is_some() {
            return;
        }
        let mut worker_section = self.section.clone();
        let models = models.to_vec();
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let caps = worker_section.caps_for_models(&models).clone();
            let _ = sender.send(WorkerResult::SectionCaps { key, caps });
            ctx.request_repaint();
        });
        self.section_worker_rx = Some(receiver);
        self.section_pending = Some(key);
    }

    fn poll_section_worker(&mut self) {
        let Some(receiver) = self.section_worker_rx.as_ref() else {
            return;
        };
        let result = receiver.try_recv();
        let Ok(WorkerResult::SectionCaps { key, caps }) = result else {
            if matches!(result, Err(TryRecvError::Disconnected)) {
                self.section_worker_rx = None;
                self.section_pending = None;
            }
            return;
        };
        if self.section_pending == Some(key) {
            self.section.install_caps(key.0, caps);
            self.section_computed = Some(key);
        }
        self.section_worker_rx = None;
        self.section_pending = None;
    }

    fn section_controls(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(self.t(Text::SectionHint))
                .color(theme::MUTED)
                .small(),
        );
        let was_enabled = self.section.enabled;
        let enabled_label = self.t(Text::SectionEnable);
        ui.checkbox(&mut self.section.enabled, enabled_label);
        if self.section.enabled && !was_enabled {
            self.view_mode.select(ViewMode::Model, false);
            self.center_section_on_selection();
        }
        let previous_axis = self.section.axis;
        egui::ComboBox::from_id_salt("section-axis")
            .selected_text(format!("{:?}", self.section.axis))
            .show_ui(ui, |ui| {
                for axis in [
                    viewport::SectionAxis::X,
                    viewport::SectionAxis::Y,
                    viewport::SectionAxis::Z,
                ] {
                    ui.selectable_value(&mut self.section.axis, axis, format!("{axis:?}"));
                }
            });
        if previous_axis != self.section.axis {
            self.center_section_on_selection();
        }
        ui.add_enabled_ui(self.section.enabled, |ui| {
            ui.label(self.t(Text::SectionPosition));
            ui.add(
                egui::DragValue::new(&mut self.section.position_mm)
                    .range(-10000.0..=10000.0)
                    .speed(0.1),
            );
            let flip_label = self.t(Text::SectionFlip);
            let capped_label = self.t(Text::SectionCapped);
            ui.checkbox(&mut self.section.flipped, flip_label);
            ui.checkbox(&mut self.section.capped, capped_label);
        });
    }

    fn center_section_on_selection(&mut self) {
        let Some(model) = self
            .scene
            .selected_model()
            .or_else(|| self.scene.models().first())
        else {
            return;
        };
        let (lo, hi) = model.world_bounds();
        let axis = match self.section.axis {
            viewport::SectionAxis::X => 0,
            viewport::SectionAxis::Y => 1,
            viewport::SectionAxis::Z => 2,
        };
        self.section.position_mm = (lo[axis] + hi[axis]) * 0.5;
    }

    fn viewport_settings_controls(&mut self, ui: &mut egui::Ui) {
        self.section_controls(ui);
        ui.separator();
        layout::property_grid(ui, "viewport-colors-grid", |ui| {
            viewport_color_row(
                ui,
                self.t(Text::BackgroundColor),
                &mut self.view_settings.background_color,
            );
            viewport_color_row(
                ui,
                self.t(Text::PlatformColor),
                &mut self.view_settings.platform_color,
            );
            viewport_color_row(
                ui,
                self.t(Text::GridColor),
                &mut self.view_settings.grid_color,
            );
            viewport_color_row(
                ui,
                self.t(Text::ModelColor),
                &mut self.view_settings.model_color,
            );
        });
        layout::property_grid(ui, "viewport-lighting-grid", |ui| {
            ui.label(self.t(Text::ShowGrid));
            layout::property_cell(ui, |ui| {
                ui.checkbox(&mut self.view_settings.show_grid, "");
            });
            ui.end_row();
            ui.label(self.t(Text::GridSpacing));
            layout::property_cell(ui, |ui| {
                ui.add_enabled(
                    self.view_settings.show_grid,
                    egui::DragValue::new(&mut self.view_settings.grid_spacing_mm)
                        .range(0.5..=100.0)
                        .speed(0.5)
                        .fixed_decimals(1),
                );
            });
            ui.end_row();
            ui.label(self.t(Text::LightingDirection));
            layout::property_cell(ui, |ui| {
                ui.horizontal(|ui| {
                    for (axis, value) in self.view_settings.light_direction.iter_mut().enumerate() {
                        ui.label(["X", "Y", "Z"][axis]);
                        ui.add(
                            egui::DragValue::new(value)
                                .range(-1.0..=1.0)
                                .speed(0.05)
                                .fixed_decimals(2),
                        );
                    }
                });
            });
            ui.end_row();
            ui.label(self.t(Text::LightingIntensity));
            layout::property_cell(ui, |ui| {
                ui.add(
                    egui::Slider::new(&mut self.view_settings.light_intensity, 0.05..=2.0)
                        .fixed_decimals(2),
                );
            });
            ui.end_row();
        });
        self.view_settings = self.view_settings.clone().sanitized();
        if theme::secondary_button(
            ui,
            self.t(Text::ResetViewportSettings),
            true,
            Some(egui::vec2(ui.available_width(), 24.0)),
        )
        .on_hover_text(self.t(Text::ResetViewportSettingsHint))
        .clicked()
        {
            self.view_settings = viewport::ViewSettings::default();
        }
    }

    fn overhang_controls(&mut self, ui: &mut egui::Ui) {
        let show_overhangs = self.t(Text::ShowOverhangs);
        if ui
            .checkbox(&mut self.overhangs_enabled, show_overhangs)
            .on_hover_text(self.t(Text::ShowOverhangsHint))
            .changed()
        {
            self.invalidate_highlights();
        }
        layout::property_grid(ui, "overhang-properties-grid", |ui| {
            ui.label(self.t(Text::OverhangAngle));
            let changed = layout::property_cell(ui, |ui| {
                ui.add_enabled(
                    self.overhangs_enabled,
                    egui::DragValue::new(&mut self.overhang_angle_degrees)
                        .range(0.0..=89.0)
                        .speed(1.0)
                        .fixed_decimals(0),
                )
                .on_hover_text(self.t(Text::OverhangAngleHint))
                .changed()
            })
            .inner;
            ui.end_row();
            if changed {
                self.invalidate_highlights();
            }
        });
        if self.overhangs_enabled && self.highlight_busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(self.t(Text::DetectingOverhangs)).color(theme::MUTED));
            });
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        } else if self.overhangs_enabled && !self.scene.models().is_empty() {
            let mut overhangs = 0_usize;
            let mut islands = 0_usize;
            let mut suction_faces = 0_usize;
            for faces in self.overhang_highlights.values() {
                overhangs += faces
                    .iter()
                    .filter(|face| **face == FaceHighlight::Overhang)
                    .count();
                islands += faces
                    .iter()
                    .filter(|face| **face == FaceHighlight::Island)
                    .count();
                suction_faces += faces
                    .iter()
                    .filter(|face| **face == FaceHighlight::Suction)
                    .count();
            }
            ui.label(format!("{}: {overhangs}", self.t(Text::Overhangs)));
            ui.label(format!("{}: {islands}", self.t(Text::Islands)));
            ui.label(format!(
                "{}: {suction_faces}",
                self.t(Text::SuctionCavities)
            ));
        }
    }

    fn select_parameter_job(&mut self, index: usize) {
        let Some(parameter_job) = self.parameter_jobs.get(index) else {
            return;
        };
        self.selected_parameter_job = index;
        self.estimate = Some(PrintEstimate::from_job(&parameter_job.job));
        self.job = Some(parameter_job.job.clone());
        self.layer_selection = LayerSelection::default();
        self.layer_texture = None;
        self.layer_texture_number = None;
        self.mini_view = None;
        self.mini_texture = None;
        self.mini_texture_number = None;
        self.set_workspace_tab(WorkspaceTab::Preview);
    }

    fn output_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let previous_scope = self.slice_scope;
        let active_label = self.t(Text::ActiveModel);
        let all_label = self.t(Text::AllModels);
        let scope_hint = self.t(Text::SliceScopeHint);
        layout::property_grid(ui, "slice-scope-grid", |ui| {
            ui.label(self.t(Text::SliceScope));
            layout::property_cell(ui, |ui| {
                egui::ComboBox::from_id_salt("slice-scope")
                    .selected_text(match self.slice_scope {
                        SliceScope::Active => active_label,
                        SliceScope::All => all_label,
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.slice_scope,
                            SliceScope::Active,
                            RichText::new(active_label).color(theme::TEXT),
                        )
                        .on_hover_text(scope_hint);
                        ui.selectable_value(
                            &mut self.slice_scope,
                            SliceScope::All,
                            RichText::new(all_label).color(theme::TEXT),
                        )
                        .on_hover_text(scope_hint);
                    })
                    .response
                    .on_hover_text(scope_hint);
            });
            ui.end_row();
        });
        if previous_scope != self.slice_scope {
            self.invalidate_job();
        }
        if command_button(
            ui,
            ToolbarTool::Slice,
            self.t(Text::Slice),
            self.command_enabled(Command::Slice),
            egui::vec2(ui.available_width(), 28.0),
            true,
        )
        .on_hover_text(format!("{}\nCtrl+Enter", self.t(Text::SliceHint)))
        .clicked()
        {
            self.start_slicing(ctx);
        }
        if theme::secondary_button(
            ui,
            self.t(Text::LayerPreview),
            self.job.is_some(),
            Some(egui::vec2(ui.available_width(), 26.0)),
        )
        .on_hover_text(self.t(Text::LayerPreviewHint))
        .clicked()
        {
            self.set_workspace_tab(WorkspaceTab::Preview);
        }
        self.export_controls(ui, ctx);
    }

    fn export_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.output_format_controls(ui);
        let format = self
            .export_output()
            .unwrap_or_else(|_| engine::OutputFormat::native(self.printer()));
        if self.parameter_jobs.len() > 1 {
            let mut selected = self.selected_parameter_job;
            ui.label(self.t(Text::PrintJobs));
            egui::ComboBox::from_id_salt("parameter-jobs")
                .selected_text(&self.parameter_jobs[self.selected_parameter_job].name)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for (index, parameter_job) in self.parameter_jobs.iter().enumerate() {
                        ui.selectable_value(
                            &mut selected,
                            index,
                            format!(
                                "{} · {} {} · {} {}",
                                parameter_job.name,
                                parameter_job.model_ids.len(),
                                self.t(Text::Models),
                                parameter_job.job.layers.len(),
                                self.t(Text::Layers)
                            ),
                        );
                    }
                });
            if selected != self.selected_parameter_job {
                self.select_parameter_job(selected);
            }
        }
        let export_label = format!(
            "{} .{}",
            self.t(Text::Export),
            format.extension().to_ascii_uppercase()
        );
        let export_hint = if self.export_output().is_ok() {
            format!("{}\nCtrl+E", self.t(Text::ExportHint))
        } else {
            format!(
                "{}: .{}",
                self.t(Text::UnsupportedExportHint),
                format.extension()
            )
        };
        if command_button(
            ui,
            ToolbarTool::Export,
            &export_label,
            self.command_enabled(Command::Export),
            egui::vec2(ui.available_width(), 26.0),
            false,
        )
        .on_hover_text(export_hint)
        .clicked()
        {
            self.start_export(ctx);
        }
        if theme::secondary_button(
            ui,
            self.t(Text::SeparateModels),
            self.busy.is_none() && !self.scene.models().is_empty(),
            Some(egui::vec2(ui.available_width(), 26.0)),
        )
        .on_hover_text(self.t(Text::SeparateModelsHint))
        .clicked()
        {
            self.open_separate_models_export();
        }
        if let Some(job) = &self.job {
            ui.label(format!("{}: {}", self.t(Text::Layers), job.layers.len()));
        }
        if let Some(operation) = self.busy {
            ui.add_space(4.0);
            match (operation, self.slice_progress) {
                (Operation::Slice, Some((completed, total))) if total > 0 => {
                    let progress = completed as f32 / total as f32;
                    ui.add(
                        egui::ProgressBar::new(progress)
                            .desired_width(ui.available_width())
                            .text(format!("{}: {completed}/{total}", self.t(Text::Slice))),
                    );
                }
                (Operation::Supports, Some((completed, total))) if total > 0 => {
                    let progress = completed as f32 / total as f32;
                    ui.add(
                        egui::ProgressBar::new(progress)
                            .desired_width(ui.available_width())
                            .text(format!("{}: {completed}/{total}", self.t(Text::Supports))),
                    );
                }
                _ => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(self.t(Text::Working));
                    });
                }
            }
            if operation == Operation::Supports
                && theme::secondary_button(ui, self.t(Text::Cancel), true, None).clicked()
            {
                if let Some(cancel) = &self.support_cancel {
                    cancel.store(true, Ordering::Relaxed);
                    self.status = self.t(Text::Cancelling).to_owned();
                }
            }
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }

    fn layer_preview_view(&mut self, ui: &mut egui::Ui) -> egui::Rect {
        let available = ui.available_size().max(egui::vec2(240.0, 240.0));
        let (rect, _) = ui.allocate_exact_size(available, egui::Sense::hover());
        ui.painter().rect_filled(rect, 6.0, theme::FIELD);
        let Some(job) = self.job.as_ref() else {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                self.t(Text::NoLayerPreview),
                egui::TextStyle::Body.resolve(ui.style()),
                theme::MUTED,
            );
            return rect;
        };
        let layer_count = job.layers.len();
        let Some(mut number) = self.layer_selection.number(layer_count) else {
            return rect;
        };
        let max_layer = u32::try_from(layer_count).unwrap_or(u32::MAX);
        let slider_rect =
            egui::Rect::from_min_max(egui::pos2(rect.right() - 86.0, rect.top()), rect.max);
        let selected = &job.layers[self.layer_selection.index(layer_count).unwrap_or(0)];
        let (mut layer_z, width, height) =
            (selected.z_mm, selected.image.width, selected.image.height);
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(slider_rect)
                .layout(egui::Layout::top_down(egui::Align::Center)),
            |ui| {
                ui.add_space(12.0);
                ui.label(RichText::new(self.t(Text::LayerNumber)).color(theme::TEXT));
                ui.label(
                    RichText::new(format!("{number}/{layer_count}"))
                        .color(theme::TEXT)
                        .strong(),
                );
                ui.add(
                    egui::DragValue::new(&mut number)
                        .range(1..=max_layer)
                        .fixed_decimals(0),
                )
                .on_hover_text(self.t(Text::LayerSliderHint));
                let slider_height = (rect.height() - 160.0).max(80.0);
                ui.spacing_mut().slider_width = slider_height;
                ui.add_sized(
                    [30.0, slider_height],
                    egui::Slider::new(&mut number, 1..=max_layer)
                        .vertical()
                        .show_value(false),
                )
                .on_hover_text(self.t(Text::LayerSliderHint));
                layer_z = job.layers[number.saturating_sub(1) as usize].z_mm;
                ui.label(RichText::new(format!("Z {layer_z:.3} mm")).color(theme::TEXT));
                ui.label(
                    RichText::new(format!("{width} × {height} px"))
                        .color(theme::MUTED)
                        .small(),
                );
            },
        );
        self.layer_selection.set_number(number, layer_count);
        let number = self.layer_selection.number(layer_count).unwrap_or(1);
        let index = self.layer_selection.index(layer_count).unwrap_or(0);
        if self.layer_texture_number != Some(number)
            || self.layer_texture_revision != self.layer_edit_revision
        {
            let image = {
                let job = self.job.as_ref().unwrap();
                let layer = &job.layers[index];
                let reference = self.matching_reference_layer(index, layer);
                crate::layer_preview::layer_color_image_compared(
                    layer,
                    reference,
                    self.layer_view.reference_mode,
                )
            };
            self.layer_texture = image.map(|image| {
                ui.ctx().load_texture(
                    format!(
                        "layer-preview-{}-{}",
                        self.revision, self.layer_edit_revision
                    ),
                    image,
                    egui::TextureOptions::NEAREST,
                )
            });
            self.layer_texture_number = Some(number);
            self.layer_texture_revision = self.layer_edit_revision;
        }
        let tools_and_image = layer_image_area(rect);
        let toolbar_rect = egui::Rect::from_min_size(
            tools_and_image.left_top(),
            egui::vec2(tools_and_image.width(), 100.0),
        );
        self.layer_toolbar(ui, toolbar_rect, index);
        let image_area = egui::Rect::from_min_max(
            tools_and_image.left_top() + egui::vec2(0.0, 104.0),
            tools_and_image.max,
        );
        let response = ui.interact(
            image_area,
            ui.scope_id().with("layer-image-canvas"),
            egui::Sense::click_and_drag(),
        );
        if response.hovered() {
            let scroll = ui.input(|input| input.smooth_scroll_delta.y);
            if scroll != 0.0 {
                let zoom = self.layer_view.zoom * (scroll * 0.002).exp();
                self.layer_view.zoom = zoom.clamp(0.1, 16.0);
            }
        }
        if (self.layer_view.tool == LayerTool::Pan
            && response.dragged_by(egui::PointerButton::Primary))
            || response.dragged_by(egui::PointerButton::Middle)
        {
            self.layer_view.pan += response.drag_delta();
        }
        if let Some(center) = self.pending_layer_center.take() {
            let centered_view = LayerView {
                pan: egui::Vec2::ZERO,
                ..self.layer_view.clone()
            };
            let unshifted =
                crate::layer_tools::image_rect(image_area, width, height, &centered_view);
            let point = unshifted.left_top()
                + egui::vec2(
                    center[0] / width.max(1) as f32 * unshifted.width(),
                    center[1] / height.max(1) as f32 * unshifted.height(),
                );
            self.layer_view.pan = image_area.center() - point;
        }
        let native_rect =
            crate::layer_tools::image_rect(image_area, width, height, &self.layer_view);
        self.handle_layer_canvas(&response, native_rect, index);
        if let Some(texture) = &self.layer_texture {
            ui.painter().image(
                texture.id(),
                native_rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
                egui::Color32::WHITE,
            );
            ui.painter().rect_stroke(
                native_rect,
                0.0,
                egui::Stroke::new(1.0, theme::BORDER),
                egui::StrokeKind::Outside,
            );
            let issue = self.selected_layer_issue.and_then(|selected| {
                self.layer_issues
                    .as_ref()?
                    .issues
                    .get(selected)
                    .filter(|issue| issue.layer == number)
            });
            if let Some(issue) = issue {
                let to_screen = |x: f32, y: f32| {
                    native_rect.left_top()
                        + egui::vec2(
                            x / width.max(1) as f32 * native_rect.width(),
                            y / height.max(1) as f32 * native_rect.height(),
                        )
                };
                let highlight = egui::Rect::from_min_max(
                    to_screen(issue.bounds_px[0] as f32, issue.bounds_px[1] as f32),
                    to_screen(
                        issue.bounds_px[2] as f32 + 1.0,
                        issue.bounds_px[3] as f32 + 1.0,
                    ),
                );
                let elapsed = self
                    .layer_issue_flash_started
                    .map_or(0.0, |started| started.elapsed().as_secs_f32());
                let alpha = (160.0 + 80.0 * (elapsed * 8.0).sin()).round() as u8;
                ui.painter().rect_stroke(
                    highlight.expand(2.0),
                    2.0,
                    egui::Stroke::new(
                        2.0,
                        egui::Color32::from_rgba_unmultiplied(255, 135, 125, alpha),
                    ),
                    egui::StrokeKind::Outside,
                );
                if elapsed < 2.0 {
                    ui.ctx().request_repaint_after(Duration::from_millis(40));
                }
            }
        } else {
            ui.painter().text(
                image_area.center(),
                egui::Align2::CENTER_CENTER,
                self.t(Text::LayerImageInvalid),
                egui::TextStyle::Body.resolve(ui.style()),
                theme::MUTED,
            );
        }
        let pointer = ui.input(|input| input.pointer.hover_pos());
        let pixel = pointer
            .and_then(|pointer| crate::layer_tools::pixel_at(native_rect, pointer, width, height));
        let inspection = if let Some(pixel) = pixel {
            let gray = self.job.as_ref().and_then(|job| {
                job.layers[index]
                    .image
                    .pixels
                    .get((pixel[1] * width + pixel[0]) as usize)
            });
            format!(
                "X {}, Y {} · {}: {}",
                pixel[0],
                pixel[1],
                self.t(Text::LayerGrayValue),
                gray.map_or_else(|| "—".into(), |value| value.to_string())
            )
        } else {
            self.t(Text::LayerPixelOutside).to_owned()
        };
        ui.painter().text(
            image_area.left_bottom() + egui::vec2(6.0, -6.0),
            egui::Align2::LEFT_BOTTOM,
            inspection,
            egui::FontId::proportional(13.0),
            theme::TEXT,
        );
        if self.layer_view.reference_mode != ReferenceMode::Off
            && self
                .matching_reference_layer(index, &self.job.as_ref().unwrap().layers[index])
                .is_none()
        {
            ui.painter().text(
                image_area.center_top() + egui::vec2(0.0, 6.0),
                egui::Align2::CENTER_TOP,
                self.t(Text::LayerReferenceMissing),
                egui::FontId::proportional(13.0),
                theme::ACCENT,
            );
        }
        if let (Some(pointer), Some(pixel)) = (pointer, pixel) {
            self.draw_layer_magnifier(ui, pointer, index, pixel);
        }
        self.layer_caption(ui, rect, number, layer_count);
        self.layer_mini_view(ui, rect, number, layer_z);
        rect
    }

    fn matching_reference_layer(
        &self,
        index: usize,
        layer: &lumislice_core::Layer,
    ) -> Option<&lumislice_core::Layer> {
        let reference = self.layer_reference.as_deref()?.layers.get(index)?;
        (reference.image.width == layer.image.width && reference.image.height == layer.image.height)
            .then_some(reference)
    }

    fn layer_toolbar(&mut self, ui: &mut egui::Ui, rect: egui::Rect, layer: usize) {
        let idle = self.busy.is_none();
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.add_enabled_ui(idle, |ui| {
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            for (tool, text) in [
                                (LayerTool::Inspect, Text::LayerInspect),
                                (LayerTool::Pan, Text::LayerPan),
                                (LayerTool::Brush, Text::LayerBrush),
                                (LayerTool::Erase, Text::LayerErase),
                                (LayerTool::Fill, Text::LayerFill),
                                (LayerTool::Line, Text::LayerLine),
                                (LayerTool::Rectangle, Text::LayerRectangle),
                            ] {
                                if ui
                                    .selectable_label(self.layer_view.tool == tool, self.t(text))
                                    .clicked()
                                {
                                    self.layer_view.tool = tool;
                                }
                            }
                            let mut zoom = self.layer_view.zoom_percent();
                            if ui
                                .add(
                                    egui::DragValue::new(&mut zoom)
                                        .range(10.0..=1600.0)
                                        .speed(5.0)
                                        .suffix("%")
                                        .fixed_decimals(0),
                                )
                                .on_hover_text(self.t(Text::LayerZoom))
                                .changed()
                            {
                                self.layer_view.set_zoom_percent(zoom);
                            }
                            if ui.button(self.t(Text::LayerFit)).clicked() {
                                self.layer_view.reset();
                            }
                            let magnifier_label = self.t(Text::LayerMagnifier);
                            ui.checkbox(&mut self.layer_view.magnifier, magnifier_label);
                            if ui
                                .add_enabled(
                                    self.layer_editor.can_undo(layer),
                                    egui::Button::new(self.t(Text::LayerUndoEdit)),
                                )
                                .clicked()
                            {
                                self.undo();
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            if matches!(
                                self.layer_view.tool,
                                LayerTool::Brush
                                    | LayerTool::Erase
                                    | LayerTool::Fill
                                    | LayerTool::Line
                                    | LayerTool::Rectangle
                            ) {
                                ui.label(self.t(Text::LayerBrushRadius));
                                ui.add(
                                    egui::DragValue::new(&mut self.layer_view.brush_radius)
                                        .range(0..=64),
                                );
                            }
                            if matches!(self.layer_view.tool, LayerTool::Brush | LayerTool::Erase) {
                                let was_enabled = self.layer_view.stroke_replay;
                                let replay_label = self.t(Text::LayerStrokeReplay);
                                if ui
                                    .checkbox(&mut self.layer_view.stroke_replay, replay_label)
                                    .changed()
                                    && !was_enabled
                                {
                                    self.layer_view.stroke_from = layer as u32 + 1;
                                    self.layer_view.stroke_to = layer as u32 + 1;
                                }
                                if self.layer_view.stroke_replay {
                                    ui.label(self.t(Text::LayerStrokeRange));
                                    let layer_count =
                                        self.job.as_ref().map_or(1, |job| job.layers.len()) as u32;
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut self.layer_view.stroke_from)
                                                .range(1..=layer_count),
                                        )
                                        .changed()
                                    {
                                        self.layer_view.stroke_to = self
                                            .layer_view
                                            .stroke_to
                                            .max(self.layer_view.stroke_from);
                                    }
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut self.layer_view.stroke_to)
                                                .range(1..=layer_count),
                                        )
                                        .changed()
                                    {
                                        self.layer_view.stroke_from = self
                                            .layer_view
                                            .stroke_from
                                            .min(self.layer_view.stroke_to);
                                    }
                                }
                            }
                            if matches!(
                                self.layer_view.tool,
                                LayerTool::Brush
                                    | LayerTool::Fill
                                    | LayerTool::Line
                                    | LayerTool::Rectangle
                            ) {
                                ui.label(self.t(Text::LayerGrayValue));
                                ui.add(
                                    egui::DragValue::new(&mut self.layer_view.brush_value)
                                        .range(0..=255),
                                );
                            }
                            if ui.button(self.t(Text::LayerReferenceLoad)).clicked() {
                                self.open_layer_reference();
                            }
                            if self.layer_reference.is_some()
                                && ui.button(self.t(Text::LayerReferenceClear)).clicked()
                            {
                                self.layer_reference = None;
                                self.layer_reference_name.clear();
                                self.layer_texture_number = None;
                            }
                            let previous = self.layer_view.reference_mode;
                            egui::ComboBox::from_id_salt("layer-reference-mode")
                                .selected_text(self.t(match self.layer_view.reference_mode {
                                    ReferenceMode::Off => Text::LayerReferenceOff,
                                    ReferenceMode::Parity => Text::LayerReferenceParity,
                                    ReferenceMode::Difference => Text::LayerReferenceDifference,
                                }))
                                .show_ui(ui, |ui| {
                                    for (mode, text) in [
                                        (ReferenceMode::Off, Text::LayerReferenceOff),
                                        (ReferenceMode::Parity, Text::LayerReferenceParity),
                                        (ReferenceMode::Difference, Text::LayerReferenceDifference),
                                    ] {
                                        let mode_label = self.t(text);
                                        ui.selectable_value(
                                            &mut self.layer_view.reference_mode,
                                            mode,
                                            mode_label,
                                        );
                                    }
                                });
                            if previous != self.layer_view.reference_mode {
                                self.layer_texture_number = None;
                            }
                            if !self.layer_reference_name.is_empty() {
                                ui.label(
                                    RichText::new(&self.layer_reference_name)
                                        .color(theme::MUTED)
                                        .small(),
                                );
                            }
                        });
                    });
                });
            },
        );
    }

    fn import_layer_png_range(&mut self) {
        let paths = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .pick_files();
        let Some(paths) = paths else {
            return;
        };
        let Some(job) = self.job.as_ref() else {
            return;
        };
        let from = self.layer_png_from.saturating_sub(1) as usize;
        let to = self.layer_png_to.saturating_sub(1) as usize;
        match crate::layer_io::read_png_range(job, from, to, &paths) {
            Ok(images) => {
                self.pending_layer_png_import = Some(PendingLayerPngImport { from, images });
            }
            Err(error) => self.set_error(error),
        }
    }

    fn layer_png_confirmation(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_layer_png_import.as_ref() else {
            return;
        };
        let from = pending.from + 1;
        let to = pending.from + pending.images.len();
        let mut decision = None;
        egui::Window::new(localized(
            self.language,
            "Replace layer pixels?",
            "Заменить пиксели слоёв?",
        ))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.label(localized(
                self.language,
                "PNG import will replace the selected layer range. You can undo this edit.",
                "Импорт PNG заменит выбранный диапазон слоёв. Это изменение можно отменить.",
            ));
            ui.label(format!("{}: {from}–{to}", self.t(Text::LayerStrokeRange)));
            ui.horizontal(|ui| {
                if ui
                    .button(localized(self.language, "Replace layers", "Заменить слои"))
                    .clicked()
                {
                    decision = Some(true);
                }
                if ui.button(self.t(Text::Cancel)).clicked() {
                    decision = Some(false);
                }
            });
        });
        let Some(approved) = decision else {
            return;
        };
        let pending = self
            .pending_layer_png_import
            .take()
            .and_then(|pending| pending.approved(approved));
        let Some(pending) = pending else {
            return;
        };
        let Some(job) = self.job.as_mut() else {
            return;
        };
        match self
            .layer_editor
            .replace_range(Arc::make_mut(job), pending.from, &pending.images)
        {
            Ok(true) => self.finish_layer_edit(Text::LayerImportDone),
            Ok(false) => {}
            Err(error) => self.set_error(error),
        }
    }

    fn export_layer_png_range(&mut self) {
        let Some(folder) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        let Some(job) = self.job.as_ref() else {
            return;
        };
        let from = self.layer_png_from.saturating_sub(1) as usize;
        let to = self.layer_png_to.saturating_sub(1) as usize;
        match crate::layer_io::write_png_range(job, from, to, &folder) {
            Ok(paths) => {
                self.status = format!(
                    "{}: {} PNG · {}",
                    self.t(Text::ExportDone),
                    paths.len(),
                    display_path(&folder)
                );
                self.status_is_error = false;
            }
            Err(error) => self.set_error(error),
        }
    }

    fn open_layer_reference(&mut self) {
        let path = rfd::FileDialog::new()
            .add_filter(
                self.t(Text::SlicedFiles),
                lumislice_fileformats::inspect::SLICED_FILE_EXTENSIONS,
            )
            .pick_file();
        let Some(path) = path else {
            return;
        };
        match lumislice_fileformats::inspect::read_path(&path) {
            Ok(inspected) => {
                self.layer_reference = Some(Arc::new(inspected.job));
                self.layer_reference_name = path.display().to_string();
                if self.layer_view.reference_mode == ReferenceMode::Off {
                    self.layer_view.reference_mode = ReferenceMode::Parity;
                }
                self.layer_texture_number = None;
            }
            Err(error) => self.set_error(error.to_string()),
        }
    }

    fn handle_layer_canvas(
        &mut self,
        response: &egui::Response,
        image_rect: egui::Rect,
        layer: usize,
    ) {
        let tool = self.layer_view.tool;
        if tool == LayerTool::Fill && response.clicked_by(egui::PointerButton::Primary) {
            if let Some(point) = response
                .interact_pointer_pos()
                .and_then(|pointer| self.layer_pixel(image_rect, pointer))
            {
                let job = Arc::make_mut(self.job.as_mut().unwrap());
                match self
                    .layer_editor
                    .fill(job, layer, point, self.layer_view.brush_value)
                {
                    Ok(true) => self.finish_layer_edit(Text::LayerEditDone),
                    Ok(false) => {}
                    Err(error) => self.set_error(error),
                }
            }
            return;
        }
        if !matches!(
            tool,
            LayerTool::Brush | LayerTool::Erase | LayerTool::Line | LayerTool::Rectangle
        ) || self.job.is_none()
        {
            return;
        }
        let value = if tool == LayerTool::Erase {
            0
        } else {
            self.layer_view.brush_value
        };
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(point) = response
                .interact_pointer_pos()
                .and_then(|pointer| self.layer_pixel(image_rect, pointer))
            {
                let radius = self.layer_view.brush_radius;
                let job = Arc::make_mut(self.job.as_mut().unwrap());
                let result = match tool {
                    LayerTool::Line => self.layer_editor.begin_shape(
                        job,
                        layer,
                        point,
                        radius,
                        value,
                        LayerShape::Line,
                    ),
                    LayerTool::Rectangle => self.layer_editor.begin_shape(
                        job,
                        layer,
                        point,
                        radius,
                        value,
                        LayerShape::Rectangle,
                    ),
                    _ => self
                        .layer_editor
                        .begin_stroke(job, layer, point, radius, value),
                };
                match result {
                    Ok(true) => self.layer_texture_number = None,
                    Ok(false) => {}
                    Err(error) => self.set_error(error),
                }
            }
        }
        if response.dragged_by(egui::PointerButton::Primary) && self.layer_editor.is_drawing() {
            if let Some(point) = response
                .interact_pointer_pos()
                .and_then(|pointer| self.layer_pixel(image_rect, pointer))
            {
                let job = Arc::make_mut(self.job.as_mut().unwrap());
                match self.layer_editor.continue_stroke(job, point) {
                    Ok(true) => self.layer_texture_number = None,
                    Ok(false) => {}
                    Err(error) => self.set_error(error),
                }
            }
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) && self.layer_editor.is_drawing()
        {
            self.finish_layer_stroke();
        }
        if response.clicked_by(egui::PointerButton::Primary) && !self.layer_editor.is_drawing() {
            if let Some(point) = response
                .interact_pointer_pos()
                .and_then(|pointer| self.layer_pixel(image_rect, pointer))
            {
                let radius = self.layer_view.brush_radius;
                let job = Arc::make_mut(self.job.as_mut().unwrap());
                let result = match tool {
                    LayerTool::Line => self.layer_editor.begin_shape(
                        job,
                        layer,
                        point,
                        radius,
                        value,
                        LayerShape::Line,
                    ),
                    LayerTool::Rectangle => self.layer_editor.begin_shape(
                        job,
                        layer,
                        point,
                        radius,
                        value,
                        LayerShape::Rectangle,
                    ),
                    _ => self
                        .layer_editor
                        .begin_stroke(job, layer, point, radius, value),
                };
                match result {
                    Ok(_) => self.finish_layer_stroke(),
                    Err(error) => self.set_error(error),
                }
            }
        }
    }

    fn finish_layer_stroke(&mut self) {
        let (from, to) = if self.layer_view.stroke_replay {
            (
                self.layer_view.stroke_from.saturating_sub(1) as usize,
                self.layer_view.stroke_to.saturating_sub(1) as usize,
            )
        } else {
            let layer = self
                .job
                .as_ref()
                .and_then(|job| self.layer_selection.index(job.layers.len()))
                .unwrap_or(0);
            (layer, layer)
        };
        let job = Arc::make_mut(self.job.as_mut().unwrap());
        match self.layer_editor.end_stroke_range(job, from, to) {
            Ok(true) => self.finish_layer_edit(Text::LayerEditDone),
            Ok(false) => {}
            Err(error) => self.set_error(error),
        }
    }

    fn layer_pixel(&self, image_rect: egui::Rect, pointer: egui::Pos2) -> Option<[u32; 2]> {
        let layer = self.job.as_ref()?.layers.get(
            self.layer_selection
                .index(self.job.as_ref()?.layers.len())?,
        )?;
        crate::layer_tools::pixel_at(image_rect, pointer, layer.image.width, layer.image.height)
    }

    fn draw_layer_magnifier(
        &self,
        ui: &egui::Ui,
        pointer: egui::Pos2,
        index: usize,
        pixel: [u32; 2],
    ) {
        if !self.layer_view.magnifier {
            return;
        }
        let layer = &self.job.as_ref().unwrap().layers[index];
        let reference = self.matching_reference_layer(index, layer);
        let Some(image) = crate::layer_tools::magnifier_image(
            layer,
            reference,
            self.layer_view.reference_mode,
            pixel,
            6,
        ) else {
            return;
        };
        let cell = 8.0;
        let size = egui::vec2(image.width() as f32, image.height() as f32) * cell;
        let magnifier = egui::Rect::from_center_size(pointer + egui::vec2(88.0, -88.0), size);
        let painter = ui.painter();
        painter.rect_filled(magnifier, 2.0, theme::PANEL);
        for (index, color) in image.pixels().iter().enumerate() {
            let x = index % image.width();
            let y = index / image.width();
            let cell_rect = egui::Rect::from_min_size(
                magnifier.left_top() + egui::vec2(x as f32 * cell, y as f32 * cell),
                egui::vec2(cell, cell),
            );
            painter.rect_filled(cell_rect, 0.0, *color);
        }
        painter.rect_stroke(
            magnifier,
            2.0,
            egui::Stroke::new(1.0, theme::ACCENT),
            egui::StrokeKind::Outside,
        );
    }

    /// Plain-language banner above the layer image: says what the picture is.
    fn layer_caption(&self, ui: &egui::Ui, rect: egui::Rect, number: u32, layer_count: usize) {
        let banner = egui::Rect::from_min_size(
            rect.left_top() + egui::vec2(60.0, 8.0),
            egui::vec2(
                (rect.width() - 60.0 - 94.0).max(120.0),
                LAYER_BANNER_HEIGHT - 8.0,
            ),
        );
        let painter = ui.painter();
        painter.rect_filled(banner, 6.0, theme::PANEL);
        painter.rect_stroke(
            banner,
            6.0,
            egui::Stroke::new(1.0, theme::BORDER),
            egui::StrokeKind::Inside,
        );
        let title = self
            .t(Text::LayerOfTotal)
            .replace("{n}", &number.to_string())
            .replace("{total}", &layer_count.to_string());
        let title_galley = painter.layout(
            title,
            egui::FontId::proportional(18.0),
            theme::ACCENT,
            banner.width() - 24.0,
        );
        let title_height = title_galley.size().y;
        painter.galley(
            banner.left_top() + egui::vec2(12.0, 6.0),
            title_galley,
            theme::ACCENT,
        );
        let detail = painter.layout(
            self.t(Text::LayerExplain).to_owned(),
            egui::FontId::proportional(14.0),
            theme::TEXT,
            banner.width() - 24.0,
        );
        painter.galley(
            banner.left_top() + egui::vec2(12.0, 8.0 + title_height),
            detail,
            theme::TEXT,
        );
    }

    /// Small 3D inset: the model with supports and a band at the current slice height.
    fn layer_mini_view(&mut self, ui: &egui::Ui, rect: egui::Rect, number: u32, slice_z: f32) {
        if self.job_is_imported {
            return;
        }
        if self.mini_view.is_none() {
            let mut triangles = Vec::new();
            let mut supports = Vec::new();
            for model in self.scene.models() {
                triangles.extend(model.world_mesh().tris);
                for support in model.world_supports() {
                    let radius = support
                        .parameters
                        .unwrap_or_else(|| self.scene.support_profile())
                        .pillar_diameter_mm
                        * 0.5;
                    supports.push(crate::mini_view::Support {
                        position: support.position,
                        radius_mm: radius,
                    });
                }
            }
            self.mini_view = Some(Box::new(crate::mini_view::MiniView::render(
                &triangles, &supports,
            )));
            self.mini_texture_number = None;
        }
        let Some(view) = self.mini_view.as_deref() else {
            return;
        };
        if self.mini_texture_number != Some(number) {
            let image = view.color_image(slice_z);
            match &mut self.mini_texture {
                Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                None => {
                    self.mini_texture = Some(ui.ctx().load_texture(
                        "layer-mini-view",
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
            self.mini_texture_number = Some(number);
        }
        let Some(texture) = &self.mini_texture else {
            return;
        };
        let size = egui::vec2(
            MINI_VIEW_WIDTH,
            MINI_VIEW_WIDTH * crate::mini_view::HEIGHT as f32 / crate::mini_view::WIDTH as f32,
        );
        let panel = egui::Rect::from_min_size(
            egui::pos2(
                rect.right() - 94.0 - size.x - 8.0,
                rect.top() + LAYER_BANNER_HEIGHT + 4.0,
            ),
            egui::vec2(size.x, size.y + 28.0),
        );
        let painter = ui.painter();
        painter.rect_filled(panel, 6.0, theme::PANEL);
        painter.rect_stroke(
            panel,
            6.0,
            egui::Stroke::new(1.0, theme::BORDER),
            egui::StrokeKind::Inside,
        );
        painter.text(
            panel.center_top() + egui::vec2(0.0, 6.0),
            egui::Align2::CENTER_TOP,
            self.t(Text::LayerMiniViewTitle),
            egui::FontId::proportional(13.0),
            theme::MUTED,
        );
        let image_rect = egui::Rect::from_min_size(panel.left_top() + egui::vec2(0.0, 28.0), size);
        painter.image(
            texture.id(),
            image_rect,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        // Semi-transparent slab at the slice height, drawn over the footprint of the model.
        let [[x0, y0], [x1, y1]] = view.footprint;
        let margin = 2.0;
        let to_screen = |point: [f32; 3]| {
            let projected = view.project_world(point);
            image_rect.left_top()
                + egui::vec2(
                    projected[0] / crate::mini_view::WIDTH as f32 * size.x,
                    projected[1] / crate::mini_view::HEIGHT as f32 * size.y,
                )
        };
        let quad = vec![
            to_screen([x0 - margin, y0 - margin, slice_z]),
            to_screen([x1 + margin, y0 - margin, slice_z]),
            to_screen([x1 + margin, y1 + margin, slice_z]),
            to_screen([x0 - margin, y1 + margin, slice_z]),
        ];
        painter.add(egui::Shape::convex_polygon(
            quad,
            egui::Color32::from_rgba_unmultiplied(0xD9, 0xA4, 0x41, 70),
            egui::Stroke::new(1.5, theme::ACCENT),
        ));
    }

    fn viewport_toolbar(&mut self, ui: &mut egui::Ui, viewport_rect: egui::Rect) {
        if self.workspace_tab != WorkspaceTab::Prepare {
            return;
        }
        let ctx = ui.ctx().clone();
        let toolbar_rect = egui::Rect::from_min_size(
            viewport_rect.left_top() + egui::vec2(10.0, 10.0),
            egui::vec2(40.0, (viewport_rect.height() - 20.0).min(370.0)),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(toolbar_rect)
                .layout(egui::Layout::top_down(egui::Align::Center)),
            |ui| {
                egui::Frame::NONE
                    .fill(theme::PANEL)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(4))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                        for tool in VIEWPORT_TOOLS {
                            let enabled = self.view_mode == ViewMode::Model
                                && self.command_enabled(tool.command());
                            let selected = match tool {
                                ToolbarTool::Move => {
                                    self.transform_mode == viewport::GizmoMode::Move
                                }
                                ToolbarTool::Rotate => {
                                    self.transform_mode == viewport::GizmoMode::Rotate
                                }
                                ToolbarTool::Scale => {
                                    self.transform_mode == viewport::GizmoMode::Scale
                                }
                                _ => false,
                            };
                            let response = self.viewport_tool_button(ui, tool, enabled, selected);
                            if response.clicked() {
                                if tool == ToolbarTool::Rotate90 {
                                    self.rotate_flyout_open = !self.rotate_flyout_open;
                                } else {
                                    self.rotate_flyout_open = false;
                                    self.execute_command(tool.command(), &ctx);
                                }
                            }
                            if tool == ToolbarTool::Scale {
                                ui.separator();
                            }
                        }
                    });
            },
        );
        if self.rotate_flyout_open && self.view_mode == ViewMode::Model {
            let position = viewport_rect.left_top() + egui::vec2(54.0, 178.0);
            egui::Area::new(egui::Id::unique("rotate-90-flyout"))
                .order(egui::Order::Foreground)
                .fixed_pos(position)
                .show(&ctx, |ui| {
                    egui::Frame::NONE
                        .fill(theme::PANEL)
                        .stroke(egui::Stroke::new(1.0, theme::ACCENT))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::same(4))
                        .show(ui, |ui| {
                            for (axis, label) in
                                ["X +90°", "Y +90°", "Z +90°"].into_iter().enumerate()
                            {
                                if theme::secondary_button(ui, label, true, None)
                                    .on_hover_text(self.t(Text::Rotate90Hint))
                                    .clicked()
                                {
                                    self.execute_command(Command::Rotate90(axis), &ctx);
                                    self.rotate_flyout_open = false;
                                }
                            }
                        });
                });
        }
    }

    fn viewport_tool_button(
        &mut self,
        ui: &mut egui::Ui,
        tool: ToolbarTool,
        enabled: bool,
        selected: bool,
    ) -> egui::Response {
        let size = Some(egui::vec2(30.0, 30.0));
        let response = if selected {
            theme::selected_button(ui, "", enabled, size)
        } else {
            theme::secondary_button(ui, "", enabled, size)
        };
        let mut hint = format!("{}\n{}", self.t(tool.label()), self.t(tool.hint()));
        if !tool.shortcut().is_empty() {
            hint.push('\n');
            hint.push_str(tool.shortcut());
        }
        let response = response.on_hover_text(hint);
        let color = if enabled {
            theme::TEXT
        } else {
            theme::DISABLED_TEXT
        };
        icons::paint(ui.painter(), tool, response.rect, color);
        response
    }

    fn visible_printers(&self) -> Vec<usize> {
        self.printers
            .iter()
            .enumerate()
            .filter(|(_, printer)| {
                self.selected_vendor == 0
                    || printer.vendor == self.vendors[self.selected_vendor - 1]
            })
            .map(|(index, _)| index)
            .collect()
    }

    fn start_calibration(&mut self, ctx: &egui::Context) {
        let Some(output) = self.calibration_output.clone() else {
            self.set_error(self.t(Text::CalibrationOutput).into());
            return;
        };
        let exposures = self
            .calibration_exposures
            .split(',')
            .map(|value| {
                value
                    .trim()
                    .parse::<f32>()
                    .map_err(|_| self.t(Text::CalibrationExposures).to_owned())
            })
            .collect::<Result<Vec<_>, _>>();
        let exposures = match exposures {
            Ok(exposures) => exposures,
            Err(error) => {
                self.set_error(error);
                return;
            }
        };
        let mut config = self.calibration_config.clone();
        config.exposures_s = exposures;
        let printer = self.printer().clone();
        let settings = self.print_profile.settings().clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = crate::calibration::write(&output, &printer, &settings, &config)
                .map(|paths| WorkerResult::CalibrationExported {
                    files: paths.len(),
                    path: output,
                })
                .unwrap_or_else(|error| WorkerResult::Failed { error });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::Calibration);
        self.status = self.t(Text::Working).to_owned();
        self.status_is_error = false;
    }

    fn calibration_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.show_calibration {
            return;
        }
        let mut open = self.show_calibration;
        let ctx = ui.ctx().clone();
        let mut generate = false;
        egui::Window::new(self.t(Text::Calibration))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ui, |ui| {
                layout::property_grid(ui, "calibration-grid", |ui| {
                    for (label, value) in [
                        ("X, mm", &mut self.calibration_config.width_mm),
                        ("Y, mm", &mut self.calibration_config.depth_mm),
                        ("Z, mm", &mut self.calibration_config.height_mm),
                    ] {
                        ui.label(label);
                        layout::property_cell(ui, |ui| {
                            ui.add(egui::DragValue::new(value).range(0.1..=100.0).speed(0.5));
                        });
                        ui.end_row();
                    }
                    ui.label(self.t(Text::CalibrationExposures));
                    layout::property_cell(ui, |ui| {
                        ui.text_edit_singleline(&mut self.calibration_exposures);
                    });
                    ui.end_row();
                    ui.label(self.t(Text::CalibrationOutput));
                    layout::property_cell(ui, |ui| {
                        let label = self
                            .calibration_output
                            .as_deref()
                            .map(display_path)
                            .unwrap_or_else(|| "-".into());
                        if ui.button(label).clicked() {
                            self.calibration_output = rfd::FileDialog::new().pick_folder();
                        }
                    });
                    ui.end_row();
                });
                if theme::primary_button(
                    ui,
                    self.t(Text::GenerateCalibration),
                    self.busy.is_none() && self.calibration_output.is_some(),
                    None,
                )
                .clicked()
                {
                    generate = true;
                }
            });
        self.show_calibration = open;
        if generate {
            self.start_calibration(&ctx);
        }
    }

    fn network_descriptor(&self) -> crate::network::NetworkPrinterDescriptor {
        crate::network::NetworkPrinterDescriptor::http_json_v1(
            self.network_printer_id.clone(),
            self.network_printer_name.clone(),
        )
    }

    fn start_network_discovery(&mut self, ctx: &egui::Context) {
        let address = self.network_address.clone();
        let port = self.network_discovery_port;
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = crate::network::discover(&address, port, Duration::from_millis(800))
                .map(|printers| WorkerResult::NetworkDiscovered { printers })
                .unwrap_or_else(|error| WorkerResult::Failed {
                    error: error.to_string(),
                });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::Network);
    }

    fn start_network_status(&mut self, ctx: &egui::Context) {
        let descriptor = self.network_descriptor();
        let address = self.network_address.clone();
        let port = self.network_port;
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = crate::network::connect(descriptor, address, port)
                .and_then(|printer| printer.status())
                .map(|status| WorkerResult::NetworkStatus { status })
                .unwrap_or_else(|error| WorkerResult::Failed {
                    error: error.to_string(),
                });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::Network);
    }

    fn start_network_upload(&mut self, ctx: &egui::Context) {
        let Some(job) = self.job.clone() else {
            return;
        };
        let descriptor = self.network_descriptor();
        let address = self.network_address.clone();
        let port = self.network_port;
        let machine = self.printer().clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let client = crate::network::connect(descriptor, address, port)?;
                let unique = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|error| std::io::Error::other(error.to_string()))?
                    .as_nanos();
                let path = std::env::temp_dir().join(format!(
                    "lumislice-network-{}-{unique}.{}",
                    std::process::id(),
                    engine::OutputFormat::native(&machine).extension()
                ));
                engine::export_native(&job, &machine, &path)
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
                let result = crate::network::upload_file(client.as_ref(), &path);
                let _ = std::fs::remove_file(path);
                result.map(|receipt| WorkerResult::NetworkUploaded { receipt })
            })()
            .unwrap_or_else(|error: crate::network::NetworkError| {
                WorkerResult::Failed {
                    error: error.to_string(),
                }
            });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.worker_rx = Some(receiver);
        self.busy = Some(Operation::Network);
    }

    fn network_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.show_network {
            return;
        }
        let mut open = self.show_network;
        let ctx = ui.ctx().clone();
        let mut action = None;
        egui::Window::new(self.t(Text::NetworkPrinting))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ui, |ui| {
                ui.label(RichText::new(self.t(Text::NetworkPrintingHint)).color(theme::MUTED));
                layout::property_grid(ui, "network-grid", |ui| {
                    ui.label(self.t(Text::NetworkPrinterId));
                    layout::property_cell(ui, |ui| {
                        ui.text_edit_singleline(&mut self.network_printer_id);
                    });
                    ui.end_row();
                    ui.label(self.t(Text::PrinterName));
                    layout::property_cell(ui, |ui| {
                        ui.text_edit_singleline(&mut self.network_printer_name);
                    });
                    ui.end_row();
                    ui.label(self.t(Text::NetworkHost));
                    layout::property_cell(ui, |ui| {
                        ui.text_edit_singleline(&mut self.network_address);
                    });
                    ui.end_row();
                    ui.label(self.t(Text::NetworkPort));
                    layout::property_cell(ui, |ui| {
                        ui.add(egui::DragValue::new(&mut self.network_port).range(1..=65535));
                        ui.add(
                            egui::DragValue::new(&mut self.network_discovery_port)
                                .range(1..=65535)
                                .prefix("UDP "),
                        );
                    });
                    ui.end_row();
                    ui.label(self.t(Text::NetworkProtocol));
                    layout::property_cell(ui, |ui| {
                        ui.label("HTTP JSON v1");
                    });
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            self.busy.is_none(),
                            egui::Button::new(self.t(Text::Discover)),
                        )
                        .clicked()
                    {
                        action = Some(0);
                    }
                    if ui
                        .add_enabled(
                            self.busy.is_none(),
                            egui::Button::new(self.t(Text::Monitor)),
                        )
                        .clicked()
                    {
                        action = Some(1);
                    }
                    if ui
                        .add_enabled(
                            self.busy.is_none() && self.job.is_some(),
                            egui::Button::new(self.t(Text::Upload)),
                        )
                        .clicked()
                    {
                        action = Some(2);
                    }
                });
                if !self.network_status.is_empty() {
                    ui.label(RichText::new(&self.network_status).color(theme::TEXT));
                }
            });
        self.show_network = open;
        match action {
            Some(0) => self.start_network_discovery(&ctx),
            Some(1) => self.start_network_status(&ctx),
            Some(2) => self.start_network_upload(&ctx),
            _ => {}
        }
    }

    fn poll_generation(&mut self) {
        self.generation.poll();
        let Some(completed) = self.generation.take_completed() else {
            return;
        };
        match insert_generated_model(&mut self.scene, &completed, self.plate_mm) {
            Ok(_) => {
                self.invalidate_job();
                self.status = self.t(Text::GenerationComplete).to_owned();
                self.status_is_error = false;
            }
            Err(error) => {
                self.generation.fail_import(error.clone());
                self.set_error(error);
            }
        }
    }

    fn command_palette(&mut self, ctx: &egui::Context) {
        if !self.show_command_palette {
            return;
        }
        let mut open = self.show_command_palette;
        let mut selected = None;
        let mut matching = Vec::new();
        let mut navigated = false;
        egui::Window::new(self.t(Text::CommandPalette))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 120.0))
            .show(ctx, |ui| {
                let (direction, execute) = ui.input_mut(|input| {
                    let direction =
                        if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                            Some(false)
                        } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                            Some(true)
                        } else {
                            None
                        };
                    let execute = input.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                    (direction, execute)
                });
                ui.set_min_width(440.0);
                let palette_hint = self.t(Text::CommandPaletteHint);
                let search = ui.add(
                    egui::TextEdit::singleline(&mut self.command_palette_query)
                        .id(egui::Id::unique("command-palette-search"))
                        .hint_text(palette_hint)
                        .desired_width(ui.available_width()),
                );
                if !search.has_focus() {
                    search.request_focus();
                }
                if search.changed() {
                    self.command_palette_selected = 0;
                }
                let query = self.command_palette_query.trim().to_lowercase();
                matching = Command::INVENTORY
                    .iter()
                    .copied()
                    .filter(|command| {
                        palette_query_matches(
                            &query,
                            &self.command_label(*command),
                            self.t(command.hint()),
                        )
                    })
                    .collect();
                if let Some(reverse) = direction {
                    self.command_palette_selected =
                        palette_selection(self.command_palette_selected, matching.len(), reverse);
                    navigated = true;
                } else {
                    self.command_palette_selected = self
                        .command_palette_selected
                        .min(matching.len().saturating_sub(1));
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .show(ui, |ui| {
                        for (index, command) in matching.iter().copied().enumerate() {
                            let label = self.command_label(command);
                            let response = ui
                                .add_enabled(
                                    self.command_enabled(command),
                                    egui::Button::selectable(
                                        index == self.command_palette_selected,
                                        label,
                                    )
                                    .shortcut_text(self.shortcuts.shortcut(command)),
                                )
                                .on_hover_text(self.command_hint(command, command.hint()));
                            if navigated && index == self.command_palette_selected {
                                response.scroll_to_me(None);
                            }
                            if response.clicked() {
                                selected = Some(command);
                            }
                        }
                    });
                if matching.is_empty() {
                    ui.label(RichText::new(self.t(Text::NoMatchingCommands)).color(theme::MUTED));
                }
                if execute {
                    if let Some(command) = matching.get(self.command_palette_selected).copied() {
                        selected = Some(command);
                    }
                }
            });
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            open = false;
        }
        self.show_command_palette = open;
        if let Some(command) = selected {
            self.show_command_palette = false;
            self.command_palette_selected = 0;
            self.execute_command(command, ctx);
        }
    }

    fn shortcut_map(&mut self, ctx: &egui::Context) {
        if !self.show_shortcuts {
            self.shortcut_capture = None;
            return;
        }
        if let Some(command) = self.shortcut_capture {
            let captured = ctx.input(|input| {
                input.events.iter().find_map(|event| match event {
                    egui::Event::Key {
                        key,
                        modifiers,
                        pressed: true,
                        ..
                    } if *key == egui::Key::Escape => Some(Err(())),
                    egui::Event::Key {
                        key,
                        modifiers,
                        pressed: true,
                        ..
                    } => crate::shortcuts::KeyBinding::from_input(*key, *modifiers).map(Ok),
                    _ => None,
                })
            });
            match captured {
                Some(Ok(binding)) => {
                    self.shortcut_error = self.shortcuts.rebind(command, binding).err();
                    self.shortcut_capture = None;
                }
                Some(Err(())) => {
                    self.shortcut_capture = None;
                    self.shortcut_error = None;
                }
                None => {}
            }
        }
        let mut open = self.show_shortcuts;
        egui::Window::new(self.t(Text::ShortcutMap))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 80.0))
            .show(ctx, |ui| {
                ui.set_min_width(590.0);
                ui.label(format!(
                    "{} · {}",
                    self.t(Text::CommandPalette),
                    self.shortcuts.shortcut(Command::OpenPalette)
                ));
                if self.shortcut_capture.is_some() {
                    ui.label(
                        RichText::new(localized(
                            self.language,
                            "Press a key combination; Esc cancels",
                            "Нажмите сочетание клавиш; Esc отменяет",
                        ))
                        .color(theme::ACCENT),
                    );
                }
                if let Some(error) = &self.shortcut_error {
                    ui.label(RichText::new(error).color(egui::Color32::from_rgb(255, 135, 125)));
                }
                if ui
                    .button(localized(
                        self.language,
                        "Reset shortcuts to defaults",
                        "Сбросить сочетания клавиш",
                    ))
                    .clicked()
                {
                    self.shortcuts.reset();
                    self.shortcut_capture = None;
                    self.shortcut_error = None;
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(480.0)
                    .show(ui, |ui| {
                        for command in Command::INVENTORY {
                            ui.horizontal(|ui| {
                                ui.label(self.command_label(*command));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .button(localized(self.language, "Rebind", "Изменить"))
                                            .clicked()
                                        {
                                            self.shortcut_capture = Some(*command);
                                            self.shortcut_error = None;
                                        }
                                        if ui
                                            .button(localized(self.language, "Clear", "Очистить"))
                                            .clicked()
                                        {
                                            self.shortcuts.clear(*command);
                                            self.shortcut_capture = None;
                                            self.shortcut_error = None;
                                        }
                                        ui.label(
                                            RichText::new(self.shortcuts.shortcut(*command))
                                                .color(theme::MUTED),
                                        );
                                    },
                                );
                            });
                        }
                    });
            });
        self.show_shortcuts = open;
        if !open {
            self.shortcut_capture = None;
        }
    }

    fn about(&mut self, ui: &mut egui::Ui) {
        if !self.show_about {
            return;
        }
        let mut open = self.show_about;
        let license_label = self.t(Text::AboutLicense).to_owned();
        let support_heading = self.t(Text::AboutSupport).to_owned();
        let support_network = self.t(Text::AboutSupportNetwork).to_owned();
        let support_note = self.t(Text::AboutSupportNote).to_owned();
        let copy_label = self.t(Text::Copy).to_owned();
        let copied_label = self.t(Text::Copied).to_owned();

        egui::Window::new("MEAIS Lumislice")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(450.0)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    if let Some(texture) = &self.splash_texture {
                        ui.add(
                            egui::Image::new(texture).fit_to_exact_size(egui::vec2(420.0, 236.0)),
                        );
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("MEAIS Lumislice")
                            .size(26.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    ui.label(
                        RichText::new(branding::display_version())
                            .size(16.0)
                            .color(theme::MUTED),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{license_label}:"))
                                .color(theme::MUTED),
                        );
                        ui.hyperlink_to(
                            RichText::new(branding::LICENSE_NAME)
                                .strong()
                                .color(theme::ACCENT),
                            branding::LICENSE_URL,
                        );
                        ui.add_space(8.0);
                        if let Some(badge) = &self.declauded_texture {
                            let resp = ui
                                .add(
                                    egui::Image::new(badge)
                                        .fit_to_exact_size(egui::vec2(94.0, 20.0))
                                        .sense(egui::Sense::click()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(branding::DECLAUDED_URL);
                            if resp.clicked() {
                                ui.ctx()
                                    .open_url(egui::OpenUrl::new_tab(branding::DECLAUDED_URL));
                            }
                        }
                    });
                });

                ui.add_space(10.0);
                egui::Frame::new()
                    .fill(theme::FIELD)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_min_width(410.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&support_heading)
                                    .strong()
                                    .color(theme::TEXT),
                            );
                            ui.label(
                                RichText::new(&support_network)
                                    .small()
                                    .color(theme::ACCENT),
                            );
                        });
                        ui.add_space(6.0);
                        let recently_copied = self
                            .support_copied_at
                            .is_some_and(|at| at.elapsed() < Duration::from_secs(2));
                        if recently_copied {
                            ui.ctx().request_repaint_after(Duration::from_millis(250));
                        }
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(branding::SUPPORT_WALLET)
                                    .monospace()
                                    .color(theme::TEXT),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let btn_text = if recently_copied {
                                        RichText::new(&copied_label)
                                            .strong()
                                            .color(theme::BACKGROUND)
                                    } else {
                                        RichText::new(&copy_label)
                                            .strong()
                                            .color(theme::TEXT)
                                    };
                                    let btn = if recently_copied {
                                        egui::Button::new(btn_text)
                                            .fill(theme::ACCENT)
                                            .stroke(egui::Stroke::new(1.0, theme::ACCENT))
                                    } else {
                                        egui::Button::new(btn_text)
                                            .fill(theme::ACCENT_DARK)
                                            .stroke(egui::Stroke::new(1.0, theme::ACCENT))
                                    };
                                    if ui.add(btn).clicked() {
                                        ui.ctx().copy_text(branding::SUPPORT_WALLET.to_owned());
                                        self.support_copied_at = Some(Instant::now());
                                    }
                                },
                            );
                        });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&support_note)
                                .small()
                                .color(theme::MUTED),
                        );
                    });
            });
        self.show_about = open;
    }
}

fn measurement_kind_text(kind: Option<MeasurementKind>, language: Language) -> &'static str {
    let text = match kind {
        None => Text::MeasurementOff,
        Some(MeasurementKind::PointPoint) => Text::PointPoint,
        Some(MeasurementKind::PointPlane) => Text::PointPlane,
        Some(MeasurementKind::PlanePlane) => Text::PlanePlane,
    };
    text.get(language)
}

fn viewport_color_row(ui: &mut egui::Ui, label: &str, color: &mut [u8; 3]) {
    ui.label(label);
    layout::property_cell(ui, |ui| {
        ui.color_edit_button_srgb(color);
    });
    ui.end_row();
}

impl eframe::App for LumisliceApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_worker(ui.ctx());
        self.poll_section_worker();
        self.poll_agent_ipc(ui.ctx());
        self.poll_overhang_worker();
        self.poll_generation();
        if self.splash_started.elapsed() < self.splash_duration {
            self.splash(ui);
            return;
        }
        self.handle_close_request(ui.ctx());
        self.handle_dropped_files(ui.ctx());
        self.handle_shortcuts(ui.ctx());
        self.update_window_title(ui.ctx());
        self.ensure_overhang_detection(ui.ctx());
        self.menu_bar(ui);
        self.toolbar(ui);
        layout::status_bar().show(ui, |ui| {
            ui.horizontal(|ui| {
                let hint = match self.view_mode {
                    ViewMode::Model if self.manual_supports => Text::ManualViewportHint,
                    ViewMode::Model if self.measurement.active() => Text::MeasurementViewportHint,
                    ViewMode::Model => Text::ViewportHint,
                    ViewMode::Layers => Text::LayerEditHint,
                };
                ui.label(RichText::new(self.t(hint)).color(theme::MUTED).small());
                ui.separator();
                if let Some(model) = self.scene.selected_model() {
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            self.t(Text::SupportCount),
                            model.supports.len()
                        ))
                        .color(theme::TEXT),
                    );
                    ui.separator();
                }
                let warning_color = egui::Color32::from_rgb(255, 135, 125);
                if !self.out_of_bounds.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "{} · {}",
                            self.t(Text::OutsideBuildVolume),
                            self.t(Text::SliceBlockedOutside)
                        ))
                        .color(warning_color),
                    );
                    ui.separator();
                }
                let color = if self.status_is_error {
                    warning_color
                } else {
                    theme::TEXT
                };
                ui.label(RichText::new(&self.status).color(color));
                ui.separator();
                if ui.button(self.t(Text::AgentControl)).clicked() {
                    self.show_agent_settings = true;
                }
                if let Some(ipc) = &self.agent_ipc {
                    let active = ipc.is_active();
                    ui.label(
                        RichText::new(self.t(if active {
                            Text::AgentActive
                        } else {
                            Text::AgentInactive
                        }))
                        .color(if active {
                            theme::ACCENT
                        } else {
                            theme::MUTED
                        }),
                    );
                    if active && ui.button(self.t(Text::DisconnectAgent)).clicked() {
                        ipc.disconnect();
                    }
                }
                if self.busy == Some(Operation::Slice) {
                    if let Some((completed, total)) = self.slice_progress {
                        if total > 0 {
                            ui.label(RichText::new(format!("{completed}/{total}")).color(color));
                        }
                    }
                }
                if let Some(estimate) = self.estimate {
                    ui.separator();
                    ui.label(
                        RichText::new(compact_estimate(
                            &estimate,
                            self.print_profile.settings(),
                            self.language,
                        ))
                        .color(theme::TEXT)
                        .small(),
                    );
                }
            });
        });
        self.models_sidebar(ui);
        self.controls(ui);
        egui::CentralPanel::default().show(ui, |ui| {
            let viewport_rect = match self.view_mode {
                ViewMode::Model => {
                    let machine = self.machine_profile();
                    let previewing = self.cut_preview.is_some();
                    let section_models = self
                        .cut_preview
                        .as_ref()
                        .map_or(&self.scene, |preview| &preview.scene)
                        .models()
                        .to_vec();
                    self.update_section_caps(&section_models, previewing, ui.ctx());
                    let section_caps = self.section.caps().clone();
                    let viewport_scene = self
                        .cut_preview
                        .as_ref()
                        .map_or(&self.scene, |preview| &preview.scene);
                    let mut event = viewport::show(
                        ui,
                        viewport_scene,
                        &machine,
                        &self.out_of_bounds,
                        &self.overhang_highlights,
                        &mut self.orbit,
                        self.transform_mode,
                        &mut self.gizmo_state,
                        &mut self.support_mesh_cache,
                        self.manual_supports,
                        self.support_authoring,
                        self.selected_support,
                        viewport::ViewportOptions {
                            collision_highlights: &self.collision_highlights,
                            measurement: &self.measurement,
                            settings: &self.view_settings,
                            select_base_face: self.base_face_placement,
                            thickness_heatmap: &self.thickness_heatmap,
                            selected_drain: self.selected_drain,
                            paint_support_regions: self.support_region_painting,
                            clipping: &self.section,
                            section_caps: &section_caps,
                        },
                    );
                    if self.busy.is_some() || self.cut_preview.is_some() {
                        event.selected = None;
                        event.transform = None;
                        event.base_face_hit = None;
                        event.support_added = None;
                        event.support_stroke.clear();
                        event.support_marker_clicked = None;
                        event.support_removed = None;
                        event.support_moved = None;
                        event.drain_selected = None;
                        event.drain_moved = None;
                        event.drain_drag_finished = false;
                        event.region_stroke.clear();
                    }
                    if let Some(selection) = event.drain_selected {
                        self.select_drain(selection);
                    }
                    if let Some(edit) = event.drain_moved {
                        if let Some(model) = self.scene.model(edit.selection.model_id) {
                            self.selected_drain = Some(edit.selection);
                            self.drain_center = model.local_point(edit.position);
                            self.drain_drag_active = true;
                        }
                    }
                    if event.drain_drag_finished && self.drain_drag_active {
                        if let Some(selection) = self.selected_drain {
                            self.start_mesh_operation(
                                Operation::DrainEdit(selection.drain_index),
                                ui.ctx(),
                            );
                        }
                    }
                    if !event.region_stroke.is_empty() {
                        self.apply_region_stroke(&event.region_stroke);
                    }
                    if let Some(selection) = event.support_selected {
                        self.selected_support = Some(selection);
                    }
                    if let Some(hit) = event.base_face_hit {
                        self.base_face_placement = false;
                        self.select_model_with_modifiers(hit.model_id, false, false);
                        match self
                            .scene
                            .place_face_on_plate(hit.model_id, hit.triangle_index)
                        {
                            Ok(_) => {
                                self.invalidate_job();
                                self.status = self.t(Text::BaseFacePlaced).to_owned();
                                self.status_is_error = false;
                            }
                            Err(error) => self.set_error(error),
                        }
                    }
                    if let Some(hit) = event.measurement_hit {
                        if self.drain_placement {
                            if let Some(model_id) = hit.model_id.or_else(|| self.scene.selected()) {
                                if let Some(model) = self.scene.model(model_id) {
                                    self.drain_center = model.local_point(hit.position);
                                    let normal_tip = [
                                        hit.position[0] + hit.normal[0],
                                        hit.position[1] + hit.normal[1],
                                        hit.position[2] + hit.normal[2],
                                    ];
                                    let local_tip = model.local_point(normal_tip);
                                    let local = self.drain_center;
                                    let mut direction = [
                                        local[0] - local_tip[0],
                                        local[1] - local_tip[1],
                                        local[2] - local_tip[2],
                                    ];
                                    let length = direction
                                        .iter()
                                        .map(|value| value * value)
                                        .sum::<f32>()
                                        .sqrt();
                                    if length > f32::EPSILON {
                                        direction = direction.map(|value| value / length);
                                    }
                                    self.drain_direction = direction;
                                    self.scene.select(model_id);
                                    self.selected_drain = None;
                                }
                            }
                            self.drain_placement = false;
                            self.measurement.set_kind(None);
                            self.status = self.t(Text::DrainPositionSet).to_owned();
                            self.status_is_error = false;
                        } else {
                            self.measurement.push(hit);
                        }
                    }
                    if let Some(selection) = event.selected {
                        if self.scene.selected() != Some(selection.id) {
                            self.selected_drain = None;
                            self.selected_support_region = None;
                            self.drain_drag_active = false;
                        }
                        if selection.keep_selection {
                            if self.scene.activate_selected(selection.id)
                                && self.slice_scope == SliceScope::Active
                            {
                                self.invalidate_job();
                            }
                        } else {
                            self.select_model_with_modifiers(
                                selection.id,
                                selection.ctrl,
                                selection.shift,
                            );
                        }
                    }
                    if let Some(edit) = event.transform {
                        let changed = self
                            .scene
                            .model(edit.id)
                            .is_some_and(|model| model.transform != edit.transform);
                        if changed {
                            let result = self
                                .scene
                                .set_active_transform_coalesced(edit.id, edit.transform);
                            if let Err(error) = result {
                                self.set_error(error);
                            } else {
                                self.invalidate_job();
                            }
                        }
                    }
                    if let Some(edit) = event.support_added {
                        self.author_surface_point(edit);
                    }
                    if !event.support_stroke.is_empty() {
                        self.author_stroke(&event.support_stroke);
                    }
                    if let Some(target) = event.support_marker_clicked {
                        if let Some((start, mirror_start)) = self.two_point_start.take() {
                            if start.model_id == target.model_id && start != target {
                                let mut pairs = vec![(start.support_id, target.support_id)];
                                if let (Some(mirror_start), Some(mirror_target)) =
                                    (mirror_start, self.symmetry_partner(target))
                                {
                                    pairs.push((mirror_start.support_id, mirror_target.support_id));
                                }
                                if self.scene.link_support_pairs(start.model_id, &pairs) {
                                    self.invalidate_job();
                                }
                            }
                        } else {
                            let mirror = self.symmetry_partner(target);
                            self.two_point_start = Some((target, mirror));
                            self.selected_support = Some(target);
                        }
                    }
                    if let Some(selection) = event.support_removed {
                        if self
                            .scene
                            .remove_support(selection.model_id, selection.support_id)
                        {
                            self.selected_support = None;
                            self.invalidate_job();
                        }
                    }
                    if let Some(edit) = event.support_moved {
                        let selection = edit.selection;
                        let local = self
                            .scene
                            .model(selection.model_id)
                            .map(|model| model.local_point(edit.position));
                        if let Some(local) = local {
                            if self.scene.move_support(
                                selection.model_id,
                                selection.support_id,
                                local,
                            ) {
                                self.invalidate_job();
                            }
                        }
                    }
                    event.rect
                }
                ViewMode::Layers => self.layer_preview_view(ui),
            };
            self.viewport_toolbar(ui, viewport_rect);
        });
        self.custom_printer_dialog(ui);
        self.custom_resin_dialog(ui);
        self.platform_rename_dialog(ui);
        self.calibration_dialog(ui);
        self.network_dialog(ui);
        self.separate_models_export_dialog(ui);
        self.cut_preview_dialog(ui.ctx());
        self.generation.show(ui.ctx(), self.language);
        self.command_palette(ui.ctx());
        self.shortcut_map(ui.ctx());
        self.layer_png_confirmation(ui.ctx());
        self.agent_control_windows(ui.ctx());
        self.about(ui);
        self.persist_preferences();
    }
}

fn insert_generated_model(
    scene: &mut Scene,
    completed: &crate::generation::CompletedGeneration,
    plate_mm: [f32; 2],
) -> Result<ModelId, String> {
    let mut mesh = crate::mesh_io::load_model(&completed.mesh)?;
    crate::generation::scale_mesh_to_height(&mut mesh, completed.height_mm)?;
    Ok(scene.add_model(
        completed.name.clone(),
        Some(completed.mesh.clone()),
        Arc::new(mesh),
        plate_mm,
    ))
}

/// Shows a path relative to the home folder as `~/...`, which is shorter and tidier for users.
fn display_path(path: &std::path::Path) -> String {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    if let Some(home) = home {
        if let Ok(relative) = path.strip_prefix(&home) {
            return std::path::Path::new("~")
                .join(relative)
                .display()
                .to_string();
        }
    }
    path.display().to_string()
}

const LAYER_BANNER_HEIGHT: f32 = 66.0;
const MINI_VIEW_WIDTH: f32 = 250.0;

fn layer_image_area(viewport: egui::Rect) -> egui::Rect {
    // Leave room for the toolbar, the caption banner on top, and the 3D inset plus slider on the right.
    egui::Rect::from_min_max(
        egui::pos2(
            viewport.left() + 60.0,
            viewport.top() + LAYER_BANNER_HEIGHT + 4.0,
        ),
        egui::pos2(
            (viewport.right() - 94.0 - MINI_VIEW_WIDTH - 16.0).max(viewport.left() + 61.0),
            viewport.bottom() - 4.0,
        ),
    )
}

fn workspace_after_job_invalidation(tab: WorkspaceTab) -> WorkspaceTab {
    match tab {
        WorkspaceTab::Preview => WorkspaceTab::Prepare,
        WorkspaceTab::Prepare | WorkspaceTab::Print => tab,
    }
}

fn estimate_rows(
    estimate: &PrintEstimate,
    settings: &PrintSettings,
    language: Language,
) -> Vec<(&'static str, String)> {
    let (volume_unit, weight_unit) = match language {
        Language::Russian => ("мл", "г"),
        Language::English => ("ml", "g"),
    };
    vec![
        (
            Text::PrintTime.get(language),
            format_duration(estimate.print_time_s, language),
        ),
        (Text::Layers.get(language), estimate.layer_count.to_string()),
        (
            Text::ResinVolume.get(language),
            format!("{:.2} {volume_unit}", estimate.resin_volume_ml),
        ),
        (
            Text::ResinWeight.get(language),
            format!("{:.2} {weight_unit}", estimate.resin_weight_g),
        ),
        (
            Text::ResinCost.get(language),
            format!(
                "{:.2} {}",
                settings.resin_cost(estimate.resin_volume_ml),
                settings.resin_currency
            ),
        ),
        (
            Text::SupportVolume.get(language),
            format!("{:.2} {volume_unit}", estimate.support_volume_ml),
        ),
    ]
}

fn compact_estimate(
    estimate: &PrintEstimate,
    settings: &PrintSettings,
    language: Language,
) -> String {
    let volume_unit = match language {
        Language::Russian => "мл",
        Language::English => "ml",
    };
    format!(
        "{}: {} · {} · {:.2} {volume_unit} · {:.2} {}",
        Text::Layers.get(language),
        estimate.layer_count,
        format_duration(estimate.print_time_s, language),
        estimate.resin_volume_ml,
        settings.resin_cost(estimate.resin_volume_ml),
        settings.resin_currency
    )
}

fn format_duration(seconds: f64, language: Language) -> String {
    let total_seconds = seconds.max(0.0).round() as u64;
    let hours = total_seconds / 3600;
    let minutes = total_seconds % 3600 / 60;
    let seconds = total_seconds % 60;
    match (language, hours, minutes) {
        (Language::Russian, hours, _) if hours > 0 => format!("{hours} ч {minutes:02} мин"),
        (Language::Russian, 0, minutes) if minutes > 0 => {
            format!("{minutes} мин {seconds:02} с")
        }
        (Language::Russian, 0, 0) => format!("{seconds} с"),
        (Language::English, hours, _) if hours > 0 => format!("{hours} h {minutes:02} min"),
        (Language::English, 0, minutes) if minutes > 0 => {
            format!("{minutes} min {seconds:02} s")
        }
        (Language::English, 0, 0) => format!("{seconds} s"),
        _ => unreachable!(),
    }
}

fn label_face_text(face: LabelFace) -> Text {
    match face {
        LabelFace::Top => Text::FaceTop,
        LabelFace::Bottom => Text::FaceBottom,
        LabelFace::Front => Text::FaceFront,
        LabelFace::Back => Text::FaceBack,
        LabelFace::Left => Text::FaceLeft,
        LabelFace::Right => Text::FaceRight,
    }
}

fn printer_mask_controls(
    ui: &mut egui::Ui,
    draft: &mut CustomPrinterProfile,
    texture: &mut Option<egui::TextureHandle>,
    erase: &mut bool,
    language: Language,
) -> Result<(), String> {
    ui.label(RichText::new(Text::PrinterMask.get(language)).color(theme::TEXT));
    ui.checkbox(&mut draft.mask.enabled, Text::PrinterMask.get(language));
    let mut import = false;
    let mut invert = false;
    let mut reset = false;
    ui.horizontal(|ui| {
        import = ui.button(Text::ImportMask.get(language)).clicked();
        invert = ui.button(Text::Invert.get(language)).clicked();
        reset = ui.button(Text::ResetMask.get(language)).clicked();
    });
    if import {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .pick_file()
        {
            draft.mask = crate::printer_mask::PrinterMask::import_png(
                &path,
                draft.resolution[0],
                draft.resolution[1],
            )?;
            *texture = None;
        }
    }
    if invert || reset {
        let resolution_changed =
            draft.mask.width != draft.resolution[0] || draft.mask.height != draft.resolution[1];
        if draft.mask.pixels.is_empty() || resolution_changed {
            draft.mask =
                crate::printer_mask::PrinterMask::new(draft.resolution[0], draft.resolution[1])?;
        } else if invert {
            draft.mask.invert();
        } else {
            draft.mask.reset();
        }
        draft.mask.enabled = true;
        *texture = None;
    }
    if draft.mask.pixels.is_empty() {
        ui.label(Text::MaskResolution.get(language));
        return Ok(());
    }
    draft
        .mask
        .validate(draft.resolution[0], draft.resolution[1])?;
    let width = draft.mask.width as usize;
    let height = draft.mask.height as usize;
    if texture.is_none() {
        *texture = Some(ui.ctx().load_texture(
            "custom-printer-mask",
            egui::ColorImage::from_gray([width, height], &draft.mask.pixels),
            egui::TextureOptions::NEAREST,
        ));
    }
    ui.horizontal(|ui| {
        if ui
            .selectable_label(!*erase, Text::Paint.get(language))
            .clicked()
        {
            *erase = false;
        }
        if ui
            .selectable_label(*erase, Text::Erase.get(language))
            .clicked()
        {
            *erase = true;
        }
        ui.label(format!(
            "{}: {}x{}",
            Text::Resolution.get(language),
            draft.mask.width,
            draft.mask.height
        ));
    });
    let available = ui.available_width().max(64.0);
    let scale = (available / draft.mask.width as f32)
        .min(320.0 / draft.mask.height as f32)
        .min(1.0);
    let size = egui::vec2(
        (draft.mask.width as f32 * scale).max(1.0),
        (draft.mask.height as f32 * scale).max(1.0),
    );
    let response = ui.add(
        egui::Image::new((texture.as_ref().unwrap().id(), size))
            .sense(egui::Sense::click_and_drag()),
    );
    let mut changed = false;
    if (response.clicked() || response.dragged()) && draft.mask.enabled {
        if let Some(position) = response.interact_pointer_pos() {
            let normalized = (position - response.rect.min) / response.rect.size();
            let x = (normalized.x * draft.mask.width as f32)
                .floor()
                .clamp(0.0, draft.mask.width.saturating_sub(1) as f32) as u32;
            let y = (normalized.y * draft.mask.height as f32)
                .floor()
                .clamp(0.0, draft.mask.height.saturating_sub(1) as f32) as u32;
            draft.mask.set(x, y, *erase)?;
            changed = true;
        }
    }
    if changed {
        texture.as_mut().unwrap().set(
            egui::ColorImage::from_gray([width, height], &draft.mask.pixels),
            egui::TextureOptions::NEAREST,
        );
    }
    Ok(())
}

fn vector_fields(
    ui: &mut egui::Ui,
    values: &mut [f32; 3],
    range: std::ops::RangeInclusive<f32>,
    speed: f32,
    hint: &str,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        for (axis, label) in ["X", "Y", "Z"].into_iter().enumerate() {
            changed |= ui
                .add(
                    egui::DragValue::new(&mut values[axis])
                        .prefix(format!("{label} "))
                        .range(range.clone())
                        .speed(speed)
                        .fixed_decimals(2),
                )
                .on_hover_text(hint)
                .changed();
        }
    });
    changed
}

fn settings_change_requires_new_layers(before: &PrintSettings, after: &PrintSettings) -> bool {
    before.layer_height_mm != after.layer_height_mm
        || before.variable_layers != after.variable_layers
        || before.anti_alias_level != after.anti_alias_level
        || before.slicer_backend != after.slicer_backend
        || before.blur_level != after.blur_level
        || before.xy_compensation_mm != after.xy_compensation_mm
        || before.morphology != after.morphology
        || before.morphology_radius_px != after.morphology_radius_px
        || before.adaptive_layers != after.adaptive_layers
        || before.model_overrides != after.model_overrides
        || before.grayscale != after.grayscale
        || before.printer_mask != after.printer_mask
}

fn advanced_layer_controls(
    ui: &mut egui::Ui,
    settings: &mut PrintSettings,
    models: &[SceneModel],
    selected_model: Option<ModelId>,
    language: Language,
) {
    ui.separator();
    ui.label(RichText::new(Text::VariableLayers.get(language)).color(theme::TEXT));
    ui.checkbox(
        &mut settings.adaptive_layers.enabled,
        Text::AdaptiveLayers.get(language),
    );
    if settings.adaptive_layers.enabled {
        ui.horizontal(|ui| {
            ui.label(Text::AdaptiveMinHeight.get(language));
            ui.add(
                egui::DragValue::new(&mut settings.adaptive_layers.min_height_mm)
                    .range(
                        crate::print_settings::MIN_LAYER_HEIGHT_MM
                            ..=crate::print_settings::MAX_LAYER_HEIGHT_MM,
                    )
                    .speed(0.005)
                    .fixed_decimals(3),
            );
        });
        ui.horizontal(|ui| {
            ui.label(Text::AdaptiveMaxHeight.get(language));
            ui.add(
                egui::DragValue::new(&mut settings.adaptive_layers.max_height_mm)
                    .range(
                        crate::print_settings::MIN_LAYER_HEIGHT_MM
                            ..=crate::print_settings::MAX_LAYER_HEIGHT_MM,
                    )
                    .speed(0.005)
                    .fixed_decimals(3),
            );
        });
        ui.horizontal(|ui| {
            ui.label(Text::AreaChangeThreshold.get(language));
            ui.add(
                egui::DragValue::new(&mut settings.adaptive_layers.area_change_threshold_mm2)
                    .range(0.001..=1_000_000.0)
                    .speed(0.1)
                    .fixed_decimals(3),
            );
        });
    }
    let mut remove = None;
    for (index, entry) in settings.variable_layers.iter_mut().enumerate() {
        ui.horizontal_wrapped(|ui| {
            ui.label(Text::FromLayer.get(language));
            ui.add(egui::DragValue::new(&mut entry.from_layer).range(1..=1_000_000));
            ui.add(
                egui::DragValue::new(&mut entry.layer_height_mm)
                    .range(
                        crate::print_settings::MIN_LAYER_HEIGHT_MM
                            ..=crate::print_settings::MAX_LAYER_HEIGHT_MM,
                    )
                    .speed(0.005)
                    .fixed_decimals(3),
            );
            if ui.small_button("-").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        settings.variable_layers.remove(index);
    }
    if ui.button(Text::AddVariableLayer.get(language)).clicked() {
        let from_layer = settings
            .variable_layers
            .last()
            .map_or(1, |entry| entry.from_layer.saturating_add(1));
        settings.variable_layers.push(VariableLayerHeight {
            from_layer,
            layer_height_mm: settings.layer_height_mm,
        });
    }
    ui.label(RichText::new(Text::LayerEdits.get(language)).color(theme::TEXT));
    let mut remove = None;
    for (index, edit) in settings.layer_edits.iter_mut().enumerate() {
        ui.horizontal_wrapped(|ui| {
            ui.label(Text::LayerNumber.get(language));
            ui.add(egui::DragValue::new(&mut edit.layer).range(1..=1_000_000));
            let mut exposure_enabled = edit.exposure_s.is_some();
            if ui
                .checkbox(&mut exposure_enabled, Text::Exposure.get(language))
                .changed()
            {
                edit.exposure_s = exposure_enabled.then_some(settings.exposure_s);
            }
            if exposure_enabled {
                let mut exposure = edit.exposure_s.unwrap_or(settings.exposure_s);
                if ui
                    .add(
                        egui::DragValue::new(&mut exposure)
                            .range(f32::EPSILON..=crate::print_settings::MAX_EXPOSURE_S)
                            .speed(0.1),
                    )
                    .changed()
                {
                    edit.exposure_s = Some(exposure);
                }
            }
            let mut pwm_enabled = edit.light_pwm.is_some();
            if ui
                .checkbox(&mut pwm_enabled, Text::LightPwm.get(language))
                .changed()
            {
                edit.light_pwm = pwm_enabled.then_some(settings.light_pwm);
            }
            if pwm_enabled {
                let mut pwm = edit.light_pwm.unwrap_or(settings.light_pwm);
                if ui
                    .add(egui::DragValue::new(&mut pwm).range(1..=255))
                    .changed()
                {
                    edit.light_pwm = Some(pwm);
                }
            }
            if ui.small_button("-").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        settings.layer_edits.remove(index);
    }
    if ui.button(Text::AddLayerEdit.get(language)).clicked() {
        let layer = settings
            .layer_edits
            .last()
            .map_or(1, |edit| edit.layer.saturating_add(1));
        settings.layer_edits.push(LayerEdit {
            layer,
            exposure_s: Some(settings.exposure_s),
            light_pwm: None,
        });
    }
    ui.separator();
    ui.label(RichText::new(Text::ModelOverrides.get(language)).color(theme::TEXT));
    let Some(model_id) = selected_model else {
        ui.label(Text::NoModel.get(language));
        return;
    };
    if let Some(model) = models.iter().find(|model| model.id == model_id) {
        ui.label(&model.name);
    }
    let mut enabled = settings
        .model_overrides
        .iter()
        .any(|override_| override_.model_id == model_id);
    if ui
        .checkbox(&mut enabled, Text::UseModelOverride.get(language))
        .changed()
    {
        if enabled {
            settings
                .model_overrides
                .push(crate::print_settings::ModelParameterOverride {
                    model_id,
                    layer_height_mm: None,
                    exposure_s: Some(settings.exposure_s),
                    light_pwm: None,
                });
        } else {
            settings
                .model_overrides
                .retain(|override_| override_.model_id != model_id);
        }
    }
    let Some(index) = settings
        .model_overrides
        .iter()
        .position(|override_| override_.model_id == model_id)
    else {
        return;
    };
    let override_ = &mut settings.model_overrides[index];
    ui.horizontal_wrapped(|ui| {
        let mut height_enabled = override_.layer_height_mm.is_some();
        if ui
            .checkbox(&mut height_enabled, Text::LayerHeight.get(language))
            .changed()
        {
            override_.layer_height_mm = height_enabled.then_some(settings.layer_height_mm);
        }
        if height_enabled {
            let mut height = override_
                .layer_height_mm
                .unwrap_or(settings.layer_height_mm);
            if ui
                .add(
                    egui::DragValue::new(&mut height)
                        .range(
                            crate::print_settings::MIN_LAYER_HEIGHT_MM
                                ..=crate::print_settings::MAX_LAYER_HEIGHT_MM,
                        )
                        .speed(0.005)
                        .fixed_decimals(3),
                )
                .changed()
            {
                override_.layer_height_mm = Some(height);
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        let mut exposure_enabled = override_.exposure_s.is_some();
        if ui
            .checkbox(&mut exposure_enabled, Text::Exposure.get(language))
            .changed()
        {
            override_.exposure_s = exposure_enabled.then_some(settings.exposure_s);
        }
        if exposure_enabled {
            let mut exposure = override_.exposure_s.unwrap_or(settings.exposure_s);
            if ui
                .add(
                    egui::DragValue::new(&mut exposure)
                        .range(f32::EPSILON..=crate::print_settings::MAX_EXPOSURE_S)
                        .speed(0.1),
                )
                .changed()
            {
                override_.exposure_s = Some(exposure);
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        let mut pwm_enabled = override_.light_pwm.is_some();
        if ui
            .checkbox(&mut pwm_enabled, Text::LightPwm.get(language))
            .changed()
        {
            override_.light_pwm = pwm_enabled.then_some(settings.light_pwm);
        }
        if pwm_enabled {
            let mut pwm = override_.light_pwm.unwrap_or(settings.light_pwm);
            if ui
                .add(egui::DragValue::new(&mut pwm).range(1..=255))
                .changed()
            {
                override_.light_pwm = Some(pwm);
            }
        }
    });
}

fn float_print_field(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    speed: f32,
    decimals: usize,
    hint: &str,
) {
    ui.label(RichText::new(label).color(theme::TEXT));
    layout::property_value(
        ui,
        egui::DragValue::new(value)
            .range(range)
            .speed(speed)
            .fixed_decimals(decimals),
    )
    .on_hover_text(hint);
    ui.end_row();
}

fn integer_print_field(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    hint: &str,
) {
    ui.label(RichText::new(label).color(theme::TEXT));
    layout::property_value(ui, egui::DragValue::new(value).range(range).speed(1.0))
        .on_hover_text(hint);
    ui.end_row();
}

fn lattice_pattern_text(
    pattern: lumislice_core::LatticePattern,
    language: Language,
) -> &'static str {
    match pattern {
        lumislice_core::LatticePattern::ThreeAxis => {
            localized(language, "Three-axis", "Трёхосевая")
        }
        lumislice_core::LatticePattern::Bcc => localized(language, "BCC", "ОЦК (BCC)"),
        lumislice_core::LatticePattern::Fcc => localized(language, "FCC", "ГЦК (FCC)"),
    }
}

fn orientation_objective_text(
    objective: crate::orient::OrientationObjective,
    language: Language,
) -> &'static str {
    use crate::orient::OrientationObjective;
    match objective {
        OrientationObjective::Balanced => localized(language, "Balanced", "Сбалансированная"),
        OrientationObjective::SupportArea => localized(
            language,
            "Minimum support area",
            "Минимум площади поддержек",
        ),
        OrientationObjective::MinimumHeight => {
            localized(language, "Minimum height", "Минимальная высота")
        }
        OrientationObjective::MinimumCrossSection => {
            localized(language, "Minimum cross-section", "Минимальное сечение")
        }
        OrientationObjective::ProtectedFace => localized(
            language,
            "Preserve protected face",
            "Сохранить защищённую грань",
        ),
        OrientationObjective::Weighted => {
            localized(language, "Custom weights", "Пользовательские веса")
        }
        OrientationObjective::SupportAware => {
            localized(language, "Support-aware", "С учётом поддержек")
        }
    }
}

fn layer_issue_kind_en(kind: crate::layer_analysis::LayerIssueKind) -> &'static str {
    match kind {
        crate::layer_analysis::LayerIssueKind::Island => "Island",
        crate::layer_analysis::LayerIssueKind::ResinTrap => "Resin trap",
        crate::layer_analysis::LayerIssueKind::EmptyLayer => "Empty layer",
        crate::layer_analysis::LayerIssueKind::BuildAreaEdge => "Touches build-area edge",
    }
}

fn layer_issue_kind_ru(kind: crate::layer_analysis::LayerIssueKind) -> &'static str {
    match kind {
        crate::layer_analysis::LayerIssueKind::Island => "Остров",
        crate::layer_analysis::LayerIssueKind::ResinTrap => "Западня для смолы",
        crate::layer_analysis::LayerIssueKind::EmptyLayer => "Пустой слой",
        crate::layer_analysis::LayerIssueKind::BuildAreaEdge => "Касание края области печати",
    }
}

fn localized(language: Language, english: &'static str, russian: &'static str) -> &'static str {
    match language {
        Language::Russian => russian,
        Language::English => english,
    }
}

fn support_authoring_text(
    mode: viewport::SupportAuthoringMode,
    language: Language,
) -> &'static str {
    match mode {
        viewport::SupportAuthoringMode::Single => {
            localized(language, "Single contact", "Один контакт")
        }
        viewport::SupportAuthoringMode::Freehand => {
            localized(language, "Freehand", "Свободная линия")
        }
        viewport::SupportAuthoringMode::Contour => localized(language, "Contour", "Контур"),
        viewport::SupportAuthoringMode::TwoPoint => {
            localized(language, "Two-point link", "Две точки")
        }
    }
}

fn support_profile_editor(
    ui: &mut egui::Ui,
    id: &'static str,
    language: Language,
    profile: &mut SupportProfile,
) -> bool {
    let mut changed = false;
    egui::CollapsingHeader::new(localized(
        language,
        "Support parameters",
        "Параметры поддержек",
    ))
    .id_salt(id)
    .default_open(true)
    .show(ui, |ui| {
        layout::property_grid(ui, id, |ui| {
            ui.label(Text::SupportStructure.get(language));
            layout::property_cell(ui, |ui| {
                egui::ComboBox::from_id_salt((id, "structure"))
                    .selected_text(match profile.structure {
                        SupportStructure::Pillars => Text::Pillars.get(language),
                        SupportStructure::Branches => Text::Branches.get(language),
                        SupportStructure::Tree => Text::Tree.get(language),
                    })
                    .show_ui(ui, |ui| {
                        for (structure, label) in [
                            (SupportStructure::Pillars, Text::Pillars.get(language)),
                            (SupportStructure::Branches, Text::Branches.get(language)),
                            (SupportStructure::Tree, Text::Tree.get(language)),
                        ] {
                            changed |= ui
                                .selectable_value(&mut profile.structure, structure, label)
                                .changed();
                        }
                    });
            });
            ui.end_row();
            ui.label(Text::Crosslinks.get(language));
            changed |= layout::property_cell(ui, |ui| {
                ui.add_enabled(
                    profile.structure != SupportStructure::Pillars,
                    egui::Checkbox::new(&mut profile.crosslinks, ""),
                )
                .changed()
            })
            .inner;
            ui.end_row();
            for (label, value, range, speed, decimals) in [
                (
                    localized(language, "Contact diameter, mm", "Диаметр контакта, мм"),
                    &mut profile.contact_diameter_mm,
                    0.05..=10.0,
                    0.05,
                    2,
                ),
                (
                    localized(language, "Contact depth, mm", "Глубина контакта, мм"),
                    &mut profile.contact_depth_mm,
                    0.0..=3.0,
                    0.05,
                    2,
                ),
                (
                    localized(language, "Tip diameter, mm", "Диаметр наконечника, мм"),
                    &mut profile.contact_tip_diameter_mm,
                    0.05..=10.0,
                    0.05,
                    2,
                ),
                (
                    localized(language, "Tip length, mm", "Длина наконечника, мм"),
                    &mut profile.contact_tip_length_mm,
                    0.05..=20.0,
                    0.1,
                    2,
                ),
                (
                    localized(language, "Pillar diameter, mm", "Диаметр стойки, мм"),
                    &mut profile.pillar_diameter_mm,
                    0.1..=15.0,
                    0.1,
                    2,
                ),
                (
                    localized(language, "Raft area, %", "Площадь основания, %"),
                    &mut profile.raft_area_ratio_percent,
                    0.0..=500.0,
                    5.0,
                    0,
                ),
                (
                    localized(language, "Raft wall, mm", "Стенка основания, мм"),
                    &mut profile.raft_thickness_mm,
                    0.0..=10.0,
                    0.05,
                    2,
                ),
                (
                    localized(language, "Raft height, mm", "Высота основания, мм"),
                    &mut profile.raft_height_mm,
                    0.0..=10.0,
                    0.1,
                    2,
                ),
                (
                    localized(language, "Density, %", "Плотность, %"),
                    &mut profile.density_percent,
                    0.0..=100.0,
                    1.0,
                    0,
                ),
                (
                    localized(language, "Contact spacing, mm", "Шаг контактов, мм"),
                    &mut profile.xy_contact_spacing_mm,
                    0.1..=50.0,
                    0.1,
                    1,
                ),
                (
                    localized(language, "Overhang angle, °", "Угол нависания, °"),
                    &mut profile.overhang_angle_degrees,
                    1.0..=89.0,
                    1.0,
                    0,
                ),
                (
                    localized(language, "Model clearance, mm", "Зазор от модели, мм"),
                    &mut profile.model_clearance_mm,
                    0.0..=10.0,
                    0.1,
                    2,
                ),
                (
                    localized(language, "Branch spacing, mm", "Шаг ветвей, мм"),
                    &mut profile.branch_spacing_mm,
                    0.5..=100.0,
                    0.5,
                    1,
                ),
                (
                    localized(language, "Branch diameter, mm", "Диаметр ветви, мм"),
                    &mut profile.branch_diameter_mm,
                    0.1..=15.0,
                    0.05,
                    2,
                ),
                (
                    localized(language, "Branch angle, °", "Угол ветви, °"),
                    &mut profile.branch_angle_degrees,
                    5.0..=85.0,
                    1.0,
                    0,
                ),
            ] {
                ui.label(label);
                changed |= layout::property_cell(ui, |ui| {
                    ui.add(
                        egui::DragValue::new(value)
                            .range(range)
                            .speed(speed)
                            .fixed_decimals(decimals),
                    )
                    .changed()
                })
                .inner;
                ui.end_row();
            }
        });
    });
    changed
}

fn support_regeneration_target(
    scene: &Scene,
    current: SupportLevel,
    selected: SupportLevel,
) -> Option<ModelId> {
    if current == selected {
        return None;
    }
    let model = scene.selected_model()?;
    model
        .supports
        .iter()
        .any(|support| support.origin == SupportOrigin::Auto)
        .then_some(model.id)
}

fn resin_variant_base(base: &str, layer_height_mm: f32) -> String {
    format!("{base} - {layer_height_mm:.3} mm")
}

#[cfg(test)]
fn run_support_generation(
    id: ModelId,
    mesh: Mesh,
    regions: Vec<crate::support_regions::SupportRegion>,
    level: SupportLevel,
    profile: SupportProfile,
    machine: lumislice_core::MachineProfile,
    layer_height: f32,
) -> WorkerResult {
    run_support_generation_with_control(
        id,
        mesh,
        regions,
        level,
        profile,
        machine,
        layer_height,
        |_, _| {},
        || false,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_support_generation_with_control(
    id: ModelId,
    mesh: Mesh,
    regions: Vec<crate::support_regions::SupportRegion>,
    level: SupportLevel,
    profile: SupportProfile,
    machine: lumislice_core::MachineProfile,
    layer_height: f32,
    progress: impl Fn(u32, u32) + Sync,
    cancelled: impl Fn() -> bool + Sync,
) -> WorkerResult {
    crate::support_regions::automatic_supports_with_regions_control(
        &mesh,
        &regions,
        profile,
        &machine,
        layer_height,
        progress,
        cancelled,
    )
    .map(|contacts| WorkerResult::SupportsGenerated {
        id,
        contacts,
        level,
    })
    .unwrap_or_else(|error| {
        let error = if error.ends_with(lumislice_supports::SUPPORT_GENERATION_CANCELLED) {
            lumislice_supports::SUPPORT_GENERATION_CANCELLED.to_owned()
        } else {
            error
        };
        WorkerResult::Failed { error }
    })
}

fn command_button(
    ui: &mut egui::Ui,
    tool: ToolbarTool,
    label: &str,
    enabled: bool,
    min_size: egui::Vec2,
    primary: bool,
) -> egui::Response {
    let text = format!("       {label}");
    let response = if primary {
        theme::primary_button(ui, &text, enabled, Some(min_size))
    } else {
        theme::secondary_button(ui, text, enabled, Some(min_size))
    };
    let color = if enabled {
        theme::TEXT
    } else {
        theme::DISABLED_TEXT
    };
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(response.rect.left() + 17.0, response.rect.center().y),
        egui::vec2(20.0, 20.0),
    );
    icons::paint(ui.painter(), tool, icon_rect, color);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn support_aware_objective_has_english_and_russian_labels() {
        assert_eq!(
            orientation_objective_text(
                crate::orient::OrientationObjective::SupportAware,
                Language::English
            ),
            "Support-aware"
        );
        assert_eq!(
            orientation_objective_text(
                crate::orient::OrientationObjective::SupportAware,
                Language::Russian
            ),
            "С учётом поддержек"
        );
    }

    fn cube_at(origin: [f32; 3], size: f32) -> Mesh {
        let [x, y, z] = origin;
        let a = [x, y, z];
        let b = [x + size, y, z];
        let c = [x + size, y + size, z];
        let d = [x, y + size, z];
        let e = [x, y, z + size];
        let f = [x + size, y, z + size];
        let g = [x + size, y + size, z + size];
        let h = [x, y + size, z + size];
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

    fn apply_support_result(scene: &mut Scene, result: WorkerResult) {
        match result {
            WorkerResult::SupportsGenerated {
                id,
                contacts,
                level,
            } => {
                assert!(scene.regenerate_auto_supports_with_regions_from_world(id, contacts, level))
            }
            WorkerResult::Failed { error } => panic!("support generation failed: {error}"),
            _ => panic!("unexpected worker result"),
        }
    }

    fn diameter_at_height(mesh: &Mesh, center: [f32; 3], z: f32) -> f32 {
        let radii: Vec<f32> = mesh
            .tris
            .iter()
            .flatten()
            .filter(|point| (point[2] - z).abs() < 0.0001)
            .map(|point| (point[0] - center[0]).hypot(point[1] - center[1]))
            .collect();
        assert!(!radii.is_empty(), "no geometry at z={z}");
        2.0 * radii.into_iter().fold(0.0_f32, f32::max)
    }

    #[test]
    fn invalidating_preview_layers_restores_the_prepare_workspace() {
        assert_eq!(
            workspace_after_job_invalidation(WorkspaceTab::Preview),
            WorkspaceTab::Prepare
        );
        for tab in [WorkspaceTab::Prepare, WorkspaceTab::Print] {
            assert_eq!(workspace_after_job_invalidation(tab), tab);
        }
    }

    #[test]
    fn light_profile_regeneration_preserves_manual_supports_and_builds_light_geometry() {
        let mut mesh = cube_at([0.0, 0.0, 0.0], 4.0);
        mesh.tris.extend(cube_at([0.0, 0.0, 6.0], 1.0).tris);
        let mut scene = Scene::default();
        let id = scene.add_model("Floating cube".into(), None, Arc::new(mesh), [50.0, 50.0]);

        let medium = run_support_generation(
            id,
            scene.selected_model().unwrap().world_mesh(),
            Vec::new(),
            SupportLevel::Medium,
            SupportProfile::load(SupportLevel::Medium).unwrap(),
            PrinterDatabase::built_in().unwrap().printers()[0].machine_profile(),
            0.05,
        );
        apply_support_result(&mut scene, medium);
        let manual_id = scene
            .add_support(id, [3.0, 3.0, 0.0], SupportLevel::Heavy)
            .unwrap();
        let manual_before = scene
            .selected_model()
            .unwrap()
            .supports
            .iter()
            .find(|support| support.id == manual_id)
            .copied()
            .unwrap();

        assert_eq!(
            support_regeneration_target(&scene, SupportLevel::Medium, SupportLevel::Light),
            Some(id)
        );
        assert_eq!(
            support_regeneration_target(&scene, SupportLevel::Light, SupportLevel::Light),
            None
        );
        let light = run_support_generation(
            id,
            scene.selected_model().unwrap().world_mesh(),
            Vec::new(),
            SupportLevel::Light,
            SupportProfile::load(SupportLevel::Light).unwrap(),
            PrinterDatabase::built_in().unwrap().printers()[0].machine_profile(),
            0.05,
        );
        apply_support_result(&mut scene, light);

        let model = scene.selected_model().unwrap();
        let manual_after = model
            .supports
            .iter()
            .find(|support| support.id == manual_id)
            .copied()
            .unwrap();
        assert_eq!(manual_after, manual_before);
        assert!(model.supports.iter().any(|support| {
            support.origin == SupportOrigin::Auto && support.level == SupportLevel::Light
        }));
        assert!(model.supports.iter().all(|support| {
            support.origin == SupportOrigin::Manual || support.level == SupportLevel::Light
        }));

        let automatic = model
            .world_supports()
            .into_iter()
            .find(|support| support.origin == SupportOrigin::Auto)
            .unwrap();
        let geometry = lumislice_supports::add_support_points_on_platform(
            &cube_at([100.0, 100.0, 0.0], 1.0),
            &[lumislice_supports::SupportPoint::new(
                automatic.position,
                automatic.level,
            )],
            0.0,
        )
        .unwrap();
        let light_profile = SupportProfile::load(SupportLevel::Light).unwrap();
        assert_eq!(light_profile.pillar_diameter_mm, 0.8);
        assert_eq!(light_profile.contact_diameter_mm, 0.5);
        assert_eq!(light_profile.contact_tip_length_mm, 2.0);
        let tip_start = automatic.position[2] - light_profile.contact_tip_length_mm;
        let tip_end = automatic.position[2] + 0.5;
        let pillar_diameter = diameter_at_height(&geometry, automatic.position, tip_start);
        let tip_diameter = diameter_at_height(&geometry, automatic.position, tip_end);
        assert!((pillar_diameter - 0.8).abs() < 0.0002);
        assert!((tip_diameter - 0.5).abs() < 0.0002);
        assert!((tip_end - tip_start - 2.5).abs() < 0.0001);
    }

    #[test]
    fn support_generation_cancellation_returns_without_contacts() {
        let result = run_support_generation_with_control(
            1,
            cube_at([0.0, 0.0, 0.0], 4.0),
            Vec::new(),
            SupportLevel::Medium,
            SupportProfile::default(),
            PrinterDatabase::built_in().unwrap().printers()[0].machine_profile(),
            0.05,
            |_, _| {},
            || true,
        );
        match result {
            WorkerResult::Failed { error } => {
                assert_eq!(error, lumislice_supports::SUPPORT_GENERATION_CANCELLED)
            }
            _ => panic!("cancelled support generation returned a result"),
        }
    }

    #[test]
    fn support_generation_applies_blockers_and_enforcer_profiles() {
        let mut mesh = cube_at([0.0, 0.0, 0.0], 4.0);
        mesh.tris.extend(cube_at([0.0, 0.0, 6.0], 1.0).tris);
        let triangle_count = mesh.tris.len() as u32;
        let machine = PrinterDatabase::built_in().unwrap().printers()[0].machine_profile();
        let profile = SupportProfile::load(SupportLevel::Heavy).unwrap();
        let region = |kind, preset_name, profile| crate::support_regions::SupportRegion {
            id: 1,
            name: "Painted".into(),
            kind,
            preset_name,
            profile,
            triangles: (0..triangle_count).collect(),
        };
        let blocked = run_support_generation(
            1,
            mesh.clone(),
            vec![region(
                crate::support_regions::SupportRegionKind::Blocker,
                "Middle".into(),
                profile,
            )],
            SupportLevel::Medium,
            profile,
            machine.clone(),
            0.05,
        );
        match blocked {
            WorkerResult::SupportsGenerated { contacts, .. } => assert!(contacts.is_empty()),
            WorkerResult::Failed { error } => panic!("support generation failed: {error}"),
            _ => panic!("unexpected worker result"),
        }

        let heavy = profile;
        let enforced = run_support_generation(
            1,
            mesh,
            vec![region(
                crate::support_regions::SupportRegionKind::Enforcer,
                "Heavy".into(),
                heavy,
            )],
            SupportLevel::Medium,
            profile,
            machine,
            0.05,
        );
        match enforced {
            WorkerResult::SupportsGenerated { contacts, .. } => {
                assert!(!contacts.is_empty());
                assert!(contacts
                    .iter()
                    .all(|contact| contact.parameters == Some(heavy)));
            }
            WorkerResult::Failed { error } => panic!("support generation failed: {error}"),
            _ => panic!("unexpected worker result"),
        }
    }

    #[test]
    fn png_import_images_are_released_only_after_approval() {
        let pending = || PendingLayerPngImport {
            from: 2,
            images: vec![lumislice_core::LayerImage::new(8, 6)],
        };
        assert!(pending().approved(false).is_none());
        let approved = pending().approved(true).unwrap();
        assert_eq!(approved.from, 2);
        assert_eq!(approved.images.len(), 1);
    }

    #[test]
    fn layer_image_sits_below_the_caption_and_left_of_the_mini_view_and_slider() {
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0));
        let image = layer_image_area(viewport);
        assert!(image.top() >= LAYER_BANNER_HEIGHT);
        assert!(image.bottom() <= viewport.bottom());
        // Slider column (94 px) and the 3D inset must not overlap the image.
        assert!(image.right() <= viewport.right() - 94.0 - MINI_VIEW_WIDTH);
        assert!(image.width() > 400.0);
    }

    #[test]
    fn estimate_has_layer_count_bottle_cost_and_a_separate_support_volume_row() {
        let printers = PrinterDatabase::built_in().unwrap();
        let printer = printers.get("elegoo-mars-3-pro").unwrap();
        let mut settings = PrintSettings::from_profiles(printer, None);
        settings.resin_density_g_ml = 1.2;
        settings.resin_bottle_price = 90.0;
        settings.resin_bottle_volume_ml = 750.0;
        settings.resin_currency = "EUR".into();
        let estimate = PrintEstimate {
            print_time_s: 65.0,
            layer_count: 40,
            resin_volume_ml: 250.0,
            support_volume_ml: 25.0,
            resin_weight_g: 300.0,
            resin_cost: 999.0,
        };

        let rows = estimate_rows(&estimate, &settings, Language::Russian);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].0, "Время печати");
        assert_eq!(rows[1], ("Количество слоёв", "40".into()));
        assert_eq!(rows[2], ("Объём смолы", "250.00 мл".into()));
        assert_eq!(rows[3], ("Вес", "300.00 г".into()));
        assert_eq!(rows[4], ("Стоимость", "30.00 EUR".into()));
        assert_eq!(rows[5], ("Объём поддержек", "25.00 мл".into()));

        let compact = compact_estimate(&estimate, &settings, Language::Russian);
        assert!(compact.contains("40"));
        assert!(compact.contains("250.00 мл"));
        assert!(compact.contains("30.00 EUR"));
    }

    #[test]
    fn generated_import_adds_one_undoable_model_and_preserves_the_scene() {
        let mut scene = Scene::default();
        let original = scene.add_model(
            "Existing".into(),
            None,
            Arc::new(Mesh {
                tris: vec![[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]],
            }),
            [100.0, 100.0],
        );
        let generated = crate::generation::CompletedGeneration {
            mesh: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl"),
            height_mm: 100.0,
            name: "Generated".into(),
        };
        let generated_id = insert_generated_model(&mut scene, &generated, [100.0, 100.0]).unwrap();
        assert_eq!(scene.models().len(), 2);
        assert!(scene.model(original).is_some());
        assert_eq!(scene.model(generated_id).unwrap().mesh.bounds().1[2], 100.0);
        assert!(scene.undo());
        assert_eq!(scene.models().len(), 1);
        assert!(scene.model(original).is_some());
        assert!(scene.model(generated_id).is_none());
    }

    #[test]
    fn resin_variant_generated_id_is_ascii() {
        let id = resin_variant_base("resin-602ef459", 0.05);
        assert_eq!(id, "resin-602ef459 - 0.050 mm");
        assert!(id.is_ascii());
    }
}
