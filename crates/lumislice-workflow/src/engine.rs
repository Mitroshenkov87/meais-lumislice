use crate::scene::{ModelId, Scene, SceneModel};
use lumislice_core::{Layer, MachineProfile, PrintJob, Printer};
use lumislice_fileformats::{ctb_encrypted, output};
use lumislice_slice::{
    gpu::GpuSlicer, rasterize, rasterize_nonzero, slice_at_z, slice_at_z_oriented, Mesh,
    OrientedSeg, SlicerBackend,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const BOUNDS_EPSILON_MM: f32 = 0.0001;

pub fn load_model_into_scene(
    scene: &mut Scene,
    printer: &Printer,
    path: PathBuf,
) -> Result<ModelId, String> {
    let mesh = crate::mesh_io::load_model(&path)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Model".into());
    let plate = [printer.display_mm_x, printer.display_mm_y];
    Ok(scene.add_model(name, Some(path), Arc::new(mesh), plate))
}

pub use lumislice_fileformats::output::OutputFormat;

pub fn analyze_model(mesh: &Mesh) -> lumislice_mesh_ops::MeshReport {
    lumislice_mesh_ops::analyze_mesh(mesh)
}

#[allow(dead_code)]
pub fn repair_model(
    mesh: &Mesh,
    options: lumislice_mesh_ops::RepairOptions,
) -> Result<(Mesh, lumislice_mesh_ops::RepairReport), String> {
    lumislice_mesh_ops::repair_mesh(mesh, options).map_err(|error| error.to_string())
}

#[allow(dead_code)]
pub fn scale_model_to_height(mesh: &Mesh, target_mm: f32) -> Result<(Mesh, f32), String> {
    lumislice_mesh_ops::scale_to_height(mesh, target_mm).map_err(|error| error.to_string())
}

pub fn model_thickness(
    mesh: &Mesh,
    options: lumislice_mesh_ops::ThicknessOptions,
) -> Result<lumislice_mesh_ops::ThicknessReport, String> {
    lumislice_mesh_ops::check_wall_thickness(mesh, options).map_err(|error| error.to_string())
}

pub fn prepare_model(
    mesh: &Mesh,
    options: lumislice_mesh_ops::PrepOptions,
) -> Result<(Mesh, lumislice_mesh_ops::PrepReport), String> {
    lumislice_mesh_ops::prepare_generated_mesh(mesh, options).map_err(|error| error.to_string())
}

pub fn export_prepared_model(mesh: &Mesh, path: &Path) -> Result<usize, String> {
    crate::mesh_io::save_model(mesh, path)
}

pub fn hollow_model(
    mesh: &Mesh,
    wall_thickness_mm: f32,
    drain: bool,
    drain_diameter_mm: f32,
) -> Result<Mesh, String> {
    hollow_model_with_infill(mesh, wall_thickness_mm, 0.0, drain, drain_diameter_mm)
}

pub fn hollow_model_with_infill(
    mesh: &Mesh,
    wall_thickness_mm: f32,
    infill_density_percent: f32,
    drain: bool,
    drain_diameter_mm: f32,
) -> Result<Mesh, String> {
    hollow_model_with_options(
        mesh,
        lumislice_mesh_ops::HollowingOptions {
            wall_thickness_mm,
            infill_density_percent,
            drain,
            drain_hole_diameter_mm: drain_diameter_mm,
            ..lumislice_mesh_ops::HollowingOptions::default()
        },
    )
}

pub fn hollow_model_with_options(
    mesh: &Mesh,
    options: lumislice_mesh_ops::HollowingOptions,
) -> Result<Mesh, String> {
    lumislice_mesh_ops::hollow_with_options(mesh, options).map_err(|error| error.to_string())
}

pub fn evaluate_hollowing_recipe(
    mesh: &Mesh,
    recipe: &crate::project::HollowingRecipe,
) -> Result<Mesh, String> {
    let settings = recipe.settings;
    let mut result = hollow_model_with_options(
        mesh,
        lumislice_mesh_ops::HollowingOptions {
            wall_thickness_mm: settings.wall_thickness_mm,
            infill_density_percent: settings.infill_density_percent,
            infill_pattern: settings.infill_pattern,
            infill_cell_size_mm: settings.infill_cell_size_mm,
            drain: settings.drain,
            drain_hole_diameter_mm: settings.drain_diameter_mm,
        },
    )?;
    for drain in &recipe.drains {
        result = drain_model(
            &result,
            drain.diameter_mm,
            lumislice_mesh_ops::DirectedDrainHole::new(
                drain.center_mm,
                drain.direction_xyz,
                drain.length_mm,
            ),
        )?;
    }
    Ok(result)
}

pub fn drain_model(
    mesh: &Mesh,
    diameter_mm: f32,
    hole: lumislice_mesh_ops::DirectedDrainHole,
) -> Result<Mesh, String> {
    lumislice_mesh_ops::drain_holes_directed(mesh, diameter_mm, &[hole])
        .map_err(|error| error.to_string())
}

pub fn automatic_supports(
    mesh: &Mesh,
    level: lumislice_supports::SupportLevel,
    layer_height_mm: f32,
) -> Result<Vec<lumislice_supports::ContactPoint>, String> {
    lumislice_supports::auto_support_points(mesh, level, layer_height_mm)
        .map_err(|error| error.to_string())
}

pub fn automatic_supports_with_profile(
    mesh: &Mesh,
    profile: lumislice_supports::SupportProfile,
    layer_height_mm: f32,
) -> Result<Vec<lumislice_supports::ContactPoint>, String> {
    lumislice_supports::auto_support_points_with_profile(mesh, profile, layer_height_mm)
        .map_err(|error| error.to_string())
}

pub fn automatic_supports_with_profile_and_machine(
    mesh: &Mesh,
    profile: lumislice_supports::SupportProfile,
    machine: &MachineProfile,
    layer_height_mm: f32,
) -> Result<Vec<lumislice_supports::ContactPoint>, String> {
    automatic_supports_with_profile_and_machine_control(
        mesh,
        profile,
        machine,
        layer_height_mm,
        |_, _| {},
        || false,
    )
}

pub fn automatic_supports_with_profile_and_machine_control(
    mesh: &Mesh,
    profile: lumislice_supports::SupportProfile,
    machine: &MachineProfile,
    layer_height_mm: f32,
    progress: impl Fn(u32, u32) + Sync,
    cancelled: impl Fn() -> bool + Sync,
) -> Result<Vec<lumislice_supports::ContactPoint>, String> {
    lumislice_supports::auto_support_points_with_profile_and_machine_control(
        mesh,
        profile,
        machine,
        layer_height_mm,
        progress,
        cancelled,
    )
    .map_err(|error| error.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliceOptions {
    pub support_structure: lumislice_supports::SupportStructure,
    pub crosslinks: bool,
    pub support_parameters: Option<lumislice_supports::SupportProfile>,
}

impl Default for SliceOptions {
    fn default() -> Self {
        Self {
            support_structure: lumislice_supports::SupportStructure::Pillars,
            crosslinks: false,
            support_parameters: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SliceOutcome {
    pub job: PrintJob,
    pub backend: SlicerBackend,
    pub gpu_adapter: Option<String>,
    pub gpu_fallback: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ParameterJob {
    pub name: String,
    pub model_ids: Vec<crate::scene::ModelId>,
    pub job: Arc<PrintJob>,
    pub slicer_backend: Option<SlicerBackend>,
    pub gpu_adapter: Option<String>,
    pub gpu_fallback: Option<String>,
}

pub fn slice_parameter_jobs_with_options_and_progress(
    models: &[SceneModel],
    machine: &MachineProfile,
    settings: &crate::print_settings::PrintSettings,
    options: SliceOptions,
    mut progress: impl FnMut(u32, u32),
) -> Result<Vec<ParameterJob>, String> {
    if settings.model_overrides.is_empty() {
        let outcome = slice_models_outcome_with_options_and_progress(
            models, machine, settings, options, progress,
        )?;
        return Ok(vec![ParameterJob {
            name: "All models".into(),
            model_ids: models.iter().map(|model| model.id).collect(),
            job: Arc::new(outcome.job),
            slicer_backend: Some(outcome.backend),
            gpu_adapter: outcome.gpu_adapter,
            gpu_fallback: outcome.gpu_fallback,
        }]);
    }
    let mut jobs = Vec::new();
    let unoverridden: Vec<_> = models
        .iter()
        .filter(|model| {
            !settings
                .model_overrides
                .iter()
                .any(|override_| override_.model_id == model.id)
        })
        .cloned()
        .collect();
    if !unoverridden.is_empty() {
        let mut base = settings.clone();
        base.model_overrides.clear();
        let outcome = slice_models_outcome_with_options_and_progress(
            &unoverridden,
            machine,
            &base,
            options,
            &mut progress,
        )?;
        jobs.push(ParameterJob {
            name: "Default parameters".into(),
            model_ids: unoverridden.iter().map(|model| model.id).collect(),
            job: Arc::new(outcome.job),
            slicer_backend: Some(outcome.backend),
            gpu_adapter: outcome.gpu_adapter,
            gpu_fallback: outcome.gpu_fallback,
        });
    }
    for override_ in settings
        .model_overrides
        .iter()
        .filter(|override_| models.iter().any(|model| model.id == override_.model_id))
    {
        let model = models
            .iter()
            .find(|model| model.id == override_.model_id)
            .unwrap();
        let mut overridden = settings.clone();
        overridden.model_overrides.clear();
        if let Some(height) = override_.layer_height_mm {
            overridden.layer_height_mm = height;
        }
        if let Some(exposure) = override_.exposure_s {
            overridden.exposure_s = exposure;
        }
        if let Some(pwm) = override_.light_pwm {
            overridden.light_pwm = pwm;
        }
        let outcome = slice_models_outcome_with_options_and_progress(
            std::slice::from_ref(model),
            machine,
            &overridden,
            options,
            &mut progress,
        )?;
        jobs.push(ParameterJob {
            name: model.name.clone(),
            model_ids: vec![model.id],
            job: Arc::new(outcome.job),
            slicer_backend: Some(outcome.backend),
            gpu_adapter: outcome.gpu_adapter,
            gpu_fallback: outcome.gpu_fallback,
        });
    }
    Ok(jobs)
}

pub fn export_parameter_jobs(
    jobs: &[ParameterJob],
    printer: &Printer,
    output_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    if jobs.is_empty() {
        return Err("There are no sliced parameter jobs to export".into());
    }
    std::fs::create_dir_all(output_dir).map_err(|error| error.to_string())?;
    let format = OutputFormat::native(printer);
    let extension = format.extension();
    jobs.iter()
        .enumerate()
        .map(|(index, parameter_job)| {
            let name: String = parameter_job
                .name
                .chars()
                .map(|character| {
                    if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                        character
                    } else {
                        '_'
                    }
                })
                .collect();
            let path = output_dir.join(format!("{:02}-{}.{}", index + 1, name, extension));
            export_native(&parameter_job.job, printer, &path)?;
            Ok(path)
        })
        .collect()
}

pub fn slice_models(
    models: &[SceneModel],
    machine: &MachineProfile,
    settings: &crate::print_settings::PrintSettings,
) -> Result<PrintJob, String> {
    slice_models_with_progress(models, machine, settings, |_, _| {})
}

pub fn slice_models_with_progress(
    models: &[SceneModel],
    machine: &MachineProfile,
    settings: &crate::print_settings::PrintSettings,
    progress: impl FnMut(u32, u32),
) -> Result<PrintJob, String> {
    slice_models_with_options_and_progress(
        models,
        machine,
        settings,
        SliceOptions::default(),
        progress,
    )
}

pub fn slice_models_with_options_and_progress(
    models: &[SceneModel],
    machine: &MachineProfile,
    settings: &crate::print_settings::PrintSettings,
    options: SliceOptions,
    progress: impl FnMut(u32, u32),
) -> Result<PrintJob, String> {
    slice_models_outcome_with_options_and_progress(models, machine, settings, options, progress)
        .map(|outcome| outcome.job)
}

pub fn slice_models_outcome_with_options_and_progress(
    models: &[SceneModel],
    machine: &MachineProfile,
    settings: &crate::print_settings::PrintSettings,
    options: SliceOptions,
    mut progress: impl FnMut(u32, u32),
) -> Result<SliceOutcome, String> {
    match settings.slicer_backend {
        SlicerBackend::Cpu => slice_models_once(models, machine, settings, options, None, progress)
            .map(|job| SliceOutcome {
                job,
                backend: SlicerBackend::Cpu,
                gpu_adapter: None,
                gpu_fallback: None,
            }),
        SlicerBackend::Gpu => {
            let gpu = GpuSlicer::new().map_err(|error| {
                format!("GPU slicing was requested but is unavailable: {error}")
            })?;
            let adapter = gpu_adapter_name(&gpu);
            slice_models_once(models, machine, settings, options, Some(&gpu), progress).map(|job| {
                SliceOutcome {
                    job,
                    backend: SlicerBackend::Gpu,
                    gpu_adapter: Some(adapter),
                    gpu_fallback: None,
                }
            })
        }
        SlicerBackend::Auto => match GpuSlicer::new() {
            Ok(gpu) => {
                let adapter = gpu_adapter_name(&gpu);
                match slice_models_once(
                    models,
                    machine,
                    settings,
                    options,
                    Some(&gpu),
                    &mut progress,
                ) {
                    Ok(job) => Ok(SliceOutcome {
                        job,
                        backend: SlicerBackend::Gpu,
                        gpu_adapter: Some(adapter),
                        gpu_fallback: None,
                    }),
                    Err(error) => {
                        let mut cpu_settings = settings.clone();
                        cpu_settings.slicer_backend = SlicerBackend::Cpu;
                        let job = slice_models_once(
                            models,
                            machine,
                            &cpu_settings,
                            options,
                            None,
                            progress,
                        )?;
                        Ok(SliceOutcome {
                            job,
                            backend: SlicerBackend::Cpu,
                            gpu_adapter: Some(adapter),
                            gpu_fallback: Some(error),
                        })
                    }
                }
            }
            Err(error) => {
                let job = slice_models_once(models, machine, settings, options, None, progress)?;
                Ok(SliceOutcome {
                    job,
                    backend: SlicerBackend::Cpu,
                    gpu_adapter: None,
                    gpu_fallback: Some(error.to_string()),
                })
            }
        },
    }
}

fn gpu_adapter_name(gpu: &GpuSlicer) -> String {
    let info = gpu.adapter_info();
    format!("{} ({})", info.name, info.backend)
}

fn slice_models_once(
    models: &[SceneModel],
    machine: &MachineProfile,
    settings: &crate::print_settings::PrintSettings,
    options: SliceOptions,
    gpu: Option<&GpuSlicer>,
    mut progress: impl FnMut(u32, u32),
) -> Result<PrintJob, String> {
    settings.validate_with_layer_height_limit(machine.build_height_mm)?;
    settings
        .printer_mask
        .validate(machine.resolution.0, machine.resolution.1)?;
    if models.is_empty() {
        return Err("There are no models to slice".into());
    }
    let mut model_triangles = Vec::new();
    let mut triangles = Vec::new();
    let mut has_supports = false;
    let mut use_nonzero_fill = false;
    for model in models {
        let world_mesh = model.world_mesh();
        model_triangles.extend(world_mesh.tris.iter().copied());
        let world_supports = model.world_supports();
        let supports: Vec<_> = world_supports
            .iter()
            .enumerate()
            .map(|(index, support)| lumislice_supports::SupportPoint {
                position: support.position,
                level: support.level,
                parameters: support.parameters,
                link_to: support.link_to.and_then(|target| {
                    world_supports
                        .iter()
                        .position(|candidate| candidate.id == target)
                        .filter(|target| *target != index)
                }),
            })
            .collect();
        has_supports |= !supports.is_empty();
        let structure = options
            .support_parameters
            .map_or(options.support_structure, |profile| profile.structure);
        let crosslinks = options
            .support_parameters
            .map_or(options.crosslinks, |profile| profile.crosslinks);
        let plain_pillars = structure == lumislice_supports::SupportStructure::Pillars
            && !crosslinks
            && !supports.iter().any(|point| {
                point.link_to.is_some()
                    || point.parameters.is_some_and(|profile| {
                        profile.structure != lumislice_supports::SupportStructure::Pillars
                    })
            });
        if supports.is_empty() {
            triangles.extend(world_mesh.tris);
        } else if plain_pillars {
            let merged = if let Some(profile) = options.support_parameters {
                lumislice_supports::add_support_points_with_profile(
                    &world_mesh,
                    &supports,
                    0.0,
                    profile,
                )
            } else {
                lumislice_supports::add_support_points_on_platform(&world_mesh, &supports, 0.0)
            }
            .map_err(|error| error.to_string())?;
            triangles.extend(merged.tris);
        } else {
            // Advanced networks overlap heavily (tips, trunks, crosslinks, raft
            // rings): concatenate their closed shells and fill the combined
            // slice with nonzero winding instead of boolean-unioning them.
            // The CPU nonzero rasterizer is also used on GPU backends so even-odd
            // parity never punches holes where support shells overlap.
            let shells = if let Some(profile) = options.support_parameters {
                lumislice_supports::advanced_support_shells_with_profile(
                    &world_mesh,
                    &supports,
                    0.0,
                    profile,
                )
            } else {
                lumislice_supports::advanced_support_shells_on_platform(
                    &world_mesh,
                    &supports,
                    0.0,
                    lumislice_supports::AdvancedSupportOptions {
                        structure,
                        crosslinks,
                        ..lumislice_supports::AdvancedSupportOptions::default()
                    },
                )
            }
            .map_err(|error| error.to_string())?;
            triangles.extend(world_mesh.tris);
            triangles.extend(shells.tris);
            use_nonzero_fill = true;
        }
    }
    let model_mesh = Mesh {
        tris: model_triangles,
    };
    let mesh = Mesh { tris: triangles };
    let (lo, hi) = mesh.bounds();
    let (model_lo, _) = model_mesh.bounds();
    let build_volume = machine.build_volume_mm();
    // Branch tip segments can extend below platform_z; layers start at z = 0,
    // so only the model itself is required to stay above the plate in Z.
    let below_plate = if use_nonzero_fill { model_lo[2] } else { lo[2] };
    if below_plate < -BOUNDS_EPSILON_MM
        || lo[0] < -BOUNDS_EPSILON_MM
        || lo[1] < -BOUNDS_EPSILON_MM
        || (0..3).any(|axis| hi[axis] > build_volume[axis] + BOUNDS_EPSILON_MM)
    {
        return Err(format!(
            "A model exceeds the selected printer's build volume: bounds {lo:?} to {hi:?}"
        ));
    }
    let layer_ranges = build_layer_ranges(&mesh, hi[2], settings)?;
    if layer_ranges.is_empty() {
        return Err("The scene height produces an invalid layer count".into());
    }
    let layer_count = layer_ranges.len() as u32;
    let bottom = settings.bottom_params();
    let normal = settings.normal_params();
    let px_per_mm = [
        machine.resolution.0 as f32 / machine.display_mm.0,
        machine.resolution.1 as f32 / machine.display_mm.1,
    ];
    let layer_z = |index: u32| -> (f32, f32) {
        let (z_top, z_middle, _) = layer_ranges[(index - 1) as usize];
        (z_top, z_middle)
    };
    let mesh_index = ZChunks::new(&mesh, layer_count, &layer_z);
    let model_index = if has_supports {
        Some(ZChunks::new(&model_mesh, layer_count, &layer_z))
    } else {
        None
    };
    drop(mesh);
    drop(model_mesh);
    let pixel_area_mm2 = f64::from(machine.display_mm.0) * f64::from(machine.display_mm.1)
        / (f64::from(machine.resolution.0) * f64::from(machine.resolution.1));
    let compute_layer = |index: u32| -> Result<(Layer, f64), String> {
        let (z_top, z_middle, height_mm) = layer_ranges[(index - 1) as usize];
        let mut image = if use_nonzero_fill {
            let segments = slice_at_z_oriented(mesh_index.for_layer(index), z_middle);
            rasterize_nonzero_samples(&segments, machine, px_per_mm, settings)
        } else {
            let segments = slice_at_z(mesh_index.for_layer(index), z_middle);
            let image =
                rasterize_with_selected_backend(&segments, machine, px_per_mm, settings, gpu)?;
            drop(segments);
            image
        };
        let mut support_pixels = 0_u64;
        if let Some(model_index) = &model_index {
            let model_segments = slice_at_z(model_index.for_layer(index), z_middle);
            let model_image = rasterize_with_selected_backend(
                &model_segments,
                machine,
                px_per_mm,
                settings,
                gpu,
            )?;
            support_pixels = image.nonzero().saturating_sub(model_image.nonzero());
        }
        image.pixels.compress();
        Ok((
            Layer {
                image,
                z_mm: z_top,
                params: settings.params_for_layer(index),
            },
            pixel_area_mm2 * support_pixels as f64 * f64::from(height_mm) / 1000.0,
        ))
    };
    let threads = slice_worker_count(machine, settings, layer_count);
    let next_layer = std::sync::atomic::AtomicU32::new(1);
    let mut slots: Vec<Option<Layer>> = Vec::new();
    slots.resize_with(layer_count as usize, || None);
    let mut support_volume_ml = 0.0_f64;
    std::thread::scope(|scope| -> Result<(), String> {
        let (sender, receiver) = std::sync::mpsc::channel::<(u32, Result<(Layer, f64), String>)>();
        for _ in 0..threads {
            let compute_layer = &compute_layer;
            let next_layer = &next_layer;
            let sender = sender.clone();
            // Work stealing: each worker takes the next unsliced layer, so
            // uneven layers never leave threads idle. Finished layers are
            // compressed before they are sent, keeping memory bounded by
            // `threads` uncompressed rasters at a time.
            scope.spawn(move || loop {
                let index = next_layer.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if index > layer_count {
                    break;
                }
                if sender.send((index, compute_layer(index))).is_err() {
                    break;
                }
            });
        }
        drop(sender);
        let mut completed = 0_u32;
        let mut worker_error = None;
        let mut last_report = std::time::Instant::now();
        // `recv` ends with an error once every worker has finished (or one
        // panicked and dropped its sender); missing layers are checked below.
        while let Ok((index, result)) = receiver.recv() {
            match result {
                Ok((layer, volume)) => {
                    support_volume_ml += volume;
                    slots[(index - 1) as usize] = Some(layer);
                }
                Err(error) => worker_error = Some(error),
            }
            completed += 1;
            if last_report.elapsed() >= std::time::Duration::from_millis(100) {
                progress(completed, layer_count);
                last_report = std::time::Instant::now();
            }
        }
        if let Some(error) = worker_error {
            return Err(error);
        }
        Ok(())
    })?;
    let layers = slots
        .into_iter()
        .collect::<Option<Vec<Layer>>>()
        .ok_or_else(|| "Slicing stopped before every layer was finished".to_owned())?;
    progress(layer_count, layer_count);
    let modified_timestamp_minutes = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs()
        / 60;
    Ok(PrintJob {
        machine_name: machine.name.clone(),
        resolution: machine.resolution,
        display_mm: machine.display_mm,
        machine_z_mm: machine.build_height_mm,
        layer_height_mm: settings.layer_height_mm,
        bottom_layers: settings.bottom_layers,
        bottom,
        normal,
        transition_layers: settings.transition_layers,
        anti_alias_level: settings.anti_alias_level,
        blur_level: settings.blur_level,
        resin_density_g_ml: settings.resin_density_g_ml,
        resin_cost_per_kg: settings.resin_cost_per_kg(),
        support_volume_ml,
        modified_timestamp_minutes: u32::try_from(modified_timestamp_minutes)
            .map_err(|_| "The current timestamp is out of range".to_owned())?,
        layers,
    })
}

fn build_layer_ranges(
    mesh: &Mesh,
    top_z: f32,
    settings: &crate::print_settings::PrintSettings,
) -> Result<Vec<(f32, f32, f32)>, String> {
    let mut ranges = Vec::new();
    let mut z_bottom = 0.0_f32;
    while z_bottom < top_z {
        let index = u32::try_from(ranges.len() + 1)
            .map_err(|_| "The scene height produces too many layers".to_owned())?;
        let nominal = settings.layer_height_for(index);
        let height = if settings.adaptive_layers.enabled {
            adaptive_layer_height(mesh, z_bottom, top_z, settings)
        } else {
            nominal
        };
        let z_top = (z_bottom + height).min(top_z);
        if !z_top.is_finite() || z_top <= z_bottom {
            return Err("The variable layer schedule does not advance in Z".into());
        }
        ranges.push((z_top, (z_bottom + z_top) * 0.5, z_top - z_bottom));
        z_bottom = z_top;
    }
    Ok(ranges)
}

fn adaptive_layer_height(
    mesh: &Mesh,
    z_bottom: f32,
    top_z: f32,
    settings: &crate::print_settings::PrintSettings,
) -> f32 {
    let adaptive = settings.adaptive_layers;
    let remaining = top_z - z_bottom;
    let minimum = adaptive.min_height_mm.min(remaining);
    if remaining <= minimum {
        return remaining;
    }
    let maximum = adaptive.max_height_mm.min(remaining);
    let reference = cross_section_area_mm2(mesh, z_bottom + minimum * 0.5);
    let acceptable = |height: f32| {
        let area = cross_section_area_mm2(mesh, z_bottom + height * 0.5);
        (area - reference).abs() <= f64::from(adaptive.area_change_threshold_mm2)
    };
    if acceptable(maximum) {
        return maximum;
    }
    let mut low = minimum;
    let mut high = maximum;
    for _ in 0..7 {
        let candidate = (low + high) * 0.5;
        if acceptable(candidate) {
            low = candidate;
        } else {
            high = candidate;
        }
    }
    low
}

pub fn cross_section_area_mm2(mesh: &Mesh, z: f32) -> f64 {
    fn key(point: [f32; 2]) -> (i64, i64) {
        (
            (f64::from(point[0]) * 100_000.0).round() as i64,
            (f64::from(point[1]) * 100_000.0).round() as i64,
        )
    }

    let segments = slice_at_z(mesh, z);
    let mut by_endpoint: std::collections::HashMap<(i64, i64), Vec<usize>> =
        std::collections::HashMap::new();
    for (index, segment) in segments.iter().enumerate() {
        by_endpoint.entry(key(segment.a)).or_default().push(index);
        by_endpoint.entry(key(segment.b)).or_default().push(index);
    }
    let mut used = vec![false; segments.len()];
    let mut total = 0.0;
    for first in 0..segments.len() {
        if used[first] {
            continue;
        }
        used[first] = true;
        let start = key(segments[first].a);
        let mut current = key(segments[first].b);
        let mut points = vec![segments[first].a, segments[first].b];
        while current != start {
            let Some(next) = by_endpoint
                .get(&current)
                .and_then(|candidates| candidates.iter().copied().find(|index| !used[*index]))
            else {
                break;
            };
            used[next] = true;
            let segment = segments[next];
            let point = if key(segment.a) == current {
                segment.b
            } else {
                segment.a
            };
            points.push(point);
            current = key(point);
        }
        if current == start && points.len() >= 3 {
            let twice_area = (0..points.len())
                .map(|index| {
                    let a = points[index];
                    let b = points[(index + 1) % points.len()];
                    f64::from(a[0]) * f64::from(b[1]) - f64::from(a[1]) * f64::from(b[0])
                })
                .sum::<f64>();
            total += twice_area.abs() * 0.5;
        }
    }
    total
}

/// Triangles grouped by runs of layers, so slicing one layer only visits the
/// triangles near its height instead of the whole scene.
struct ZChunks {
    meshes: Vec<Mesh>,
}

const LAYERS_PER_CHUNK: u32 = 16;

impl ZChunks {
    fn new(mesh: &Mesh, layer_count: u32, layer_z: &impl Fn(u32) -> (f32, f32)) -> Self {
        let chunk_count = layer_count.div_ceil(LAYERS_PER_CHUNK).max(1) as usize;
        // Slicing heights covered by each chunk, widened slightly so a
        // triangle that touches a slicing plane is never left out.
        let ranges: Vec<(f32, f32)> = (0..chunk_count as u32)
            .map(|chunk| {
                let first = chunk * LAYERS_PER_CHUNK + 1;
                let last = ((chunk + 1) * LAYERS_PER_CHUNK).min(layer_count).max(first);
                let lo = layer_z(first).1;
                let hi = layer_z(last).1;
                let pad = (hi - lo).abs().max(1.0) * 1e-4 + 1e-4;
                (lo - pad, hi + pad)
            })
            .collect();
        let mut meshes = vec![Mesh::default(); chunk_count];
        for tri in &mesh.tris {
            let zmin = tri[0][2].min(tri[1][2]).min(tri[2][2]);
            let zmax = tri[0][2].max(tri[1][2]).max(tri[2][2]);
            if !zmin.is_finite() || !zmax.is_finite() {
                // Keep malformed triangles everywhere, slicing ignores them
                // the same way it did before.
                for chunk in &mut meshes {
                    chunk.tris.push(*tri);
                }
                continue;
            }
            let first = ranges.partition_point(|&(_, hi)| hi < zmin);
            for (chunk, &(lo, _)) in ranges.iter().enumerate().skip(first) {
                if lo > zmax {
                    break;
                }
                meshes[chunk].tris.push(*tri);
            }
        }
        for chunk in &mut meshes {
            chunk.tris.shrink_to_fit();
        }
        Self { meshes }
    }

    fn for_layer(&self, index: u32) -> &Mesh {
        let chunk = ((index.max(1) - 1) / LAYERS_PER_CHUNK) as usize;
        &self.meshes[chunk.min(self.meshes.len() - 1)]
    }
}

/// Number of slicing threads: one per core, but no more than available memory
/// allows. Each worker holds a few full-resolution rasters while it works.
fn slice_worker_count(
    machine: &MachineProfile,
    settings: &crate::print_settings::PrintSettings,
    layer_count: u32,
) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let pixels = u64::from(machine.resolution.0) * u64::from(machine.resolution.1);
    // Final image, an anti-aliasing sample, a 16-bit accumulator and the
    // model-only raster used for the support volume.
    let mut samples = if settings.anti_alias_level == 1 { 2 } else { 5 };
    if settings.xy_compensation_mm != 0.0 || settings.morphology_radius_px != 0 {
        samples += 4;
    }
    let per_worker = pixels * samples + 64 * 1024 * 1024;
    let budget = available_memory_bytes().map_or(u64::MAX, |available| available / 3);
    let by_memory = (budget / per_worker.max(1)).max(1);
    cores
        .min(usize::try_from(by_memory).unwrap_or(usize::MAX))
        .min(layer_count.max(1) as usize)
        .max(1)
}

#[cfg(target_os = "linux")]
fn available_memory_bytes() -> Option<u64> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = meminfo
        .lines()
        .find(|line| line.starts_with("MemAvailable:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}

#[cfg(not(target_os = "linux"))]
fn available_memory_bytes() -> Option<u64> {
    None
}

pub fn rasterize_with_settings(
    segments: &[lumislice_slice::Seg],
    machine: &MachineProfile,
    px_per_mm: [f32; 2],
    settings: &crate::print_settings::PrintSettings,
) -> lumislice_core::LayerImage {
    rasterize_samples(segments, machine, px_per_mm, settings, None)
        .expect("CPU rasterization is infallible")
}

fn rasterize_with_selected_backend(
    segments: &[lumislice_slice::Seg],
    machine: &MachineProfile,
    px_per_mm: [f32; 2],
    settings: &crate::print_settings::PrintSettings,
    gpu: Option<&GpuSlicer>,
) -> Result<lumislice_core::LayerImage, String> {
    rasterize_samples(segments, machine, px_per_mm, settings, gpu)
        .map_err(|error| error.to_string())
}

fn rasterize_samples(
    segments: &[lumislice_slice::Seg],
    machine: &MachineProfile,
    px_per_mm: [f32; 2],
    settings: &crate::print_settings::PrintSettings,
    gpu: Option<&GpuSlicer>,
) -> Result<lumislice_core::LayerImage, lumislice_slice::gpu::GpuError> {
    let level = settings.anti_alias_level;
    let image = if level == 1 {
        match gpu {
            Some(gpu) => gpu.rasterize(
                segments,
                machine.resolution.0,
                machine.resolution.1,
                [0.0, 0.0],
                px_per_mm,
            )?,
            None => rasterize(
                segments,
                machine.resolution.0,
                machine.resolution.1,
                [0.0, 0.0],
                px_per_mm,
            ),
        }
    } else {
        let sample_count = level * level;
        let mut accumulated = vec![0_u32; (machine.resolution.0 * machine.resolution.1) as usize];
        for y_sample in 0..level {
            for x_sample in 0..level {
                let offset = |sample: u32| (sample as f32 + 0.5) / level as f32 - 0.5;
                let origin = [
                    offset(x_sample) / px_per_mm[0],
                    offset(y_sample) / px_per_mm[1],
                ];
                let sample = match gpu {
                    Some(gpu) => gpu.rasterize(
                        segments,
                        machine.resolution.0,
                        machine.resolution.1,
                        origin,
                        px_per_mm,
                    )?,
                    None => rasterize(
                        segments,
                        machine.resolution.0,
                        machine.resolution.1,
                        origin,
                        px_per_mm,
                    ),
                };
                let sample = sample.pixels.as_raw().unwrap_or(&[]);
                for (sum, pixel) in accumulated.iter_mut().zip(sample) {
                    *sum += u32::from(*pixel);
                }
            }
        }
        lumislice_core::LayerImage {
            width: machine.resolution.0,
            height: machine.resolution.1,
            pixels: accumulated
                .into_iter()
                .map(|sum| ((sum + sample_count / 2) / sample_count) as u8)
                .collect::<Vec<u8>>()
                .into(),
        }
    };
    Ok(apply_layer_postprocessing(image, px_per_mm, settings))
}

fn rasterize_nonzero_samples(
    segments: &[OrientedSeg],
    machine: &MachineProfile,
    px_per_mm: [f32; 2],
    settings: &crate::print_settings::PrintSettings,
) -> lumislice_core::LayerImage {
    let level = settings.anti_alias_level;
    let image = if level == 1 {
        rasterize_nonzero(
            segments,
            machine.resolution.0,
            machine.resolution.1,
            [0.0, 0.0],
            px_per_mm,
        )
    } else {
        let sample_count = level * level;
        let mut accumulated = vec![0_u32; (machine.resolution.0 * machine.resolution.1) as usize];
        for y_sample in 0..level {
            for x_sample in 0..level {
                let offset = |sample: u32| (sample as f32 + 0.5) / level as f32 - 0.5;
                let origin = [
                    offset(x_sample) / px_per_mm[0],
                    offset(y_sample) / px_per_mm[1],
                ];
                let sample = rasterize_nonzero(
                    segments,
                    machine.resolution.0,
                    machine.resolution.1,
                    origin,
                    px_per_mm,
                );
                let sample = sample.pixels.as_raw().unwrap_or(&[]);
                for (sum, pixel) in accumulated.iter_mut().zip(sample) {
                    *sum += u32::from(*pixel);
                }
            }
        }
        lumislice_core::LayerImage {
            width: machine.resolution.0,
            height: machine.resolution.1,
            pixels: accumulated
                .into_iter()
                .map(|sum| ((sum + sample_count / 2) / sample_count) as u8)
                .collect::<Vec<u8>>()
                .into(),
        }
    };
    apply_layer_postprocessing(image, px_per_mm, settings)
}

fn apply_layer_postprocessing(
    mut image: lumislice_core::LayerImage,
    px_per_mm: [f32; 2],
    settings: &crate::print_settings::PrintSettings,
) -> lumislice_core::LayerImage {
    if settings.xy_compensation_mm != 0.0 {
        let operation = if settings.xy_compensation_mm > 0.0 {
            crate::print_settings::MorphologyOperation::Erode
        } else {
            crate::print_settings::MorphologyOperation::Dilate
        };
        let radius = settings.xy_compensation_mm.abs();
        morphology_image(
            &mut image,
            [
                (radius * px_per_mm[0]).round().max(0.0) as usize,
                (radius * px_per_mm[1]).round().max(0.0) as usize,
            ],
            operation,
        );
    }
    if settings.morphology_radius_px != 0 {
        let radius = settings.morphology_radius_px as usize;
        morphology_image(&mut image, [radius, radius], settings.morphology);
    }
    blur_image(&mut image, settings.blur_level);
    if !settings.grayscale.is_identity() {
        for pixel in image.pixels.raw_mut() {
            *pixel = settings.grayscale.map(*pixel);
        }
    }
    settings.printer_mask.apply(&mut image);
    image
}

fn morphology_image(
    image: &mut lumislice_core::LayerImage,
    radius: [usize; 2],
    operation: crate::print_settings::MorphologyOperation,
) {
    use crate::print_settings::MorphologyOperation;

    if operation == MorphologyOperation::None
        || image.width == 0
        || image.height == 0
        || radius == [0, 0]
    {
        return;
    }
    let width = image.width as usize;
    let height = image.height as usize;
    let pixels = image.pixels.raw_mut();
    let horizontal = morphology_axis(pixels, width, height, radius[0], true, operation);
    *pixels = morphology_axis(&horizontal, width, height, radius[1], false, operation);
}

fn morphology_axis(
    pixels: &[u8],
    width: usize,
    height: usize,
    radius: usize,
    horizontal: bool,
    operation: crate::print_settings::MorphologyOperation,
) -> Vec<u8> {
    use crate::print_settings::MorphologyOperation;
    use std::collections::VecDeque;

    if radius == 0 {
        return pixels.to_vec();
    }
    let line_length = if horizontal { width } else { height };
    let line_count = if horizontal { height } else { width };
    let mut output = vec![0_u8; pixels.len()];
    let padded_length = line_length + 2 * radius;
    for line in 0..line_count {
        let mut padded = vec![0_u8; padded_length];
        for (index, value) in padded.iter_mut().enumerate().skip(radius).take(line_length) {
            let source = if horizontal {
                line * width + index - radius
            } else {
                (index - radius) * width + line
            };
            *value = pixels[source];
        }
        let mut window = VecDeque::new();
        for index in 0..padded_length {
            let value = padded[index];
            while window.back().is_some_and(|previous: &usize| {
                let previous = padded[*previous];
                match operation {
                    MorphologyOperation::Erode => value <= previous,
                    MorphologyOperation::Dilate => value >= previous,
                    MorphologyOperation::None => unreachable!(),
                }
            }) {
                window.pop_back();
            }
            window.push_back(index);
            if index >= 2 * radius {
                let target = index - 2 * radius;
                while window.front().is_some_and(|previous| *previous < target) {
                    window.pop_front();
                }
                let value = padded[*window.front().unwrap()];
                let destination = if horizontal {
                    line * width + target
                } else {
                    target * width + line
                };
                output[destination] = value;
            }
        }
    }
    output
}

fn blur_image(image: &mut lumislice_core::LayerImage, radius: u32) {
    if radius == 0 || image.width == 0 || image.height == 0 {
        return;
    }
    let width = image.width as usize;
    let height = image.height as usize;
    let radius = radius as usize;
    let pixels = image.pixels.raw_mut();
    let mut horizontal = vec![0_u8; pixels.len()];
    for y in 0..height {
        let row = y * width;
        let mut sum = 0_u32;
        for x in 0..=radius.min(width - 1) {
            sum += u32::from(pixels[row + x]);
        }
        for x in 0..width {
            let start = x.saturating_sub(radius);
            let end = (x + radius + 1).min(width);
            horizontal[row + x] = (sum / (end - start) as u32) as u8;
            if x >= radius {
                sum -= u32::from(pixels[row + x - radius]);
            }
            if x + radius + 1 < width {
                sum += u32::from(pixels[row + x + radius + 1]);
            }
        }
    }
    for x in 0..width {
        let mut sum = 0_u32;
        for y in 0..=radius.min(height - 1) {
            sum += u32::from(horizontal[y * width + x]);
        }
        for y in 0..height {
            let start = y.saturating_sub(radius);
            let end = (y + radius + 1).min(height);
            pixels[y * width + x] = (sum / (end - start) as u32) as u8;
            if y >= radius {
                sum -= u32::from(horizontal[(y - radius) * width + x]);
            }
            if y + radius + 1 < height {
                sum += u32::from(horizontal[(y + radius + 1) * width + x]);
            }
        }
    }
}

pub fn native_export_path(mut path: PathBuf, printer: &Printer) -> PathBuf {
    if path.extension().is_none() {
        path.set_extension(OutputFormat::native(printer).extension());
    }
    path
}

pub fn export_native(job: &PrintJob, printer: &Printer, path: &Path) -> Result<usize, String> {
    export_with_options(job, printer, path, &OutputFormat::native(printer), None)
}

pub fn export_with_options(
    job: &PrintJob,
    printer: &Printer,
    path: &Path,
    format: &OutputFormat,
    encryption_material: Option<&ctb_encrypted::EncryptionMaterial>,
) -> Result<usize, String> {
    let bytes = output::write_with_options(job, printer, format, encryption_material)
        .map_err(|error| error.to_string())?;
    std::fs::write(path, &bytes).map_err(|error| error.to_string())?;
    Ok(bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Scene;
    use lumislice_fileformats::anycubic;
    use lumislice_supports::SupportLevel;
    use std::sync::Arc;

    fn small_printer() -> Printer {
        let database = lumislice_core::PrinterDatabase::built_in().unwrap();
        let mut printer = database.lookup("Elegoo Mars 3 Pro").unwrap().clone();
        printer.resolution_x = 64;
        printer.resolution_y = 64;
        printer.display_mm_x = 30.0;
        printer.display_mm_y = 30.0;
        printer.build_height_mm = 20.0;
        printer
    }

    fn cube() -> Arc<Mesh> {
        Arc::new(
            lumislice_slice::stl::load_stl(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl"),
            )
            .unwrap(),
        )
    }

    #[test]
    fn full_cpu_and_gpu_jobs_have_equivalent_binary_and_grayscale_layers() {
        let Ok(probe) = GpuSlicer::new() else {
            eprintln!("SKIP full engine GPU parity: no wgpu adapter");
            return;
        };
        drop(probe);
        let printer = small_printer();
        let machine = printer.machine_profile();
        let mut scene = Scene::default();
        scene.add_model(
            "Cube".into(),
            None,
            cube(),
            [printer.display_mm_x, printer.display_mm_y],
        );
        for level in [1, 3] {
            let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
            settings.layer_height_mm = 2.5;
            settings.anti_alias_level = level;
            settings.slicer_backend = SlicerBackend::Cpu;
            let cpu = slice_models_outcome_with_options_and_progress(
                scene.models(),
                &machine,
                &settings,
                SliceOptions::default(),
                |_, _| {},
            )
            .unwrap();
            settings.slicer_backend = SlicerBackend::Gpu;
            let gpu = slice_models_outcome_with_options_and_progress(
                scene.models(),
                &machine,
                &settings,
                SliceOptions::default(),
                |_, _| {},
            )
            .unwrap();
            assert_eq!(cpu.backend, SlicerBackend::Cpu);
            assert_eq!(gpu.backend, SlicerBackend::Gpu);
            assert_eq!(cpu.job.layers.len(), gpu.job.layers.len());
            let mut maximum_difference = 0_u8;
            for (cpu, gpu) in cpu.job.layers.iter().zip(&gpu.job.layers) {
                assert_eq!(cpu.z_mm, gpu.z_mm);
                for (cpu, gpu) in cpu
                    .image
                    .pixels
                    .to_vec()
                    .into_iter()
                    .zip(gpu.image.pixels.to_vec())
                {
                    maximum_difference = maximum_difference.max(cpu.abs_diff(gpu));
                }
            }
            let tolerance = if level == 1 { 0 } else { 1 };
            assert!(
                maximum_difference <= tolerance,
                "AA level {level}: maximum difference {maximum_difference}"
            );
        }
    }

    #[test]
    fn slices_scene_models_at_their_world_positions_and_exports_native_ctb() {
        let printer = small_printer();
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        let mut scene = Scene::default();
        scene.add_model(
            "Cube 1".into(),
            None,
            cube(),
            [printer.display_mm_x, printer.display_mm_y],
        );
        scene.add_model(
            "Cube 2".into(),
            None,
            cube(),
            [printer.display_mm_x, printer.display_mm_y],
        );
        scene
            .auto_arrange([printer.display_mm_x, printer.display_mm_y])
            .unwrap();
        let mut progress = Vec::new();
        let job = slice_models_with_progress(
            scene.models(),
            &printer.machine_profile(),
            &settings,
            |completed, total| progress.push((completed, total)),
        )
        .unwrap();
        assert_eq!(job.layers.len(), 40);
        // Progress is reported from the coordinating thread while the layer
        // workers run, so the number of reports is not tied to the layer count.
        assert!(!progress.is_empty());
        assert!(progress.windows(2).all(|pair| pair[0].0 <= pair[1].0));
        assert!(progress.iter().all(|&(_, total)| total == 40));
        assert_eq!(progress.last(), Some(&(40, 40)));
        assert_eq!(job.resolution, (64, 64));
        assert!(job.layers.iter().all(|layer| layer.image.nonzero() > 0));
        assert!(job.layers[20].image.nonzero() > 100);
        let output = std::env::temp_dir().join(format!("lumislice-gui-{}.ctb", std::process::id()));
        let written = export_native(&job, &printer, &output).unwrap();
        let bytes = std::fs::read(&output).unwrap();
        let profile = lumislice_fileformats::profile::read_machine_profile(&bytes).unwrap();
        std::fs::remove_file(output).unwrap();
        assert_eq!(written, bytes.len());
        assert_eq!(profile.resolution, (64, 64));
        assert_eq!(profile.display_mm, (30.0, 30.0));
    }

    #[test]
    fn stacked_scene_slices_models_and_plate_anchored_spacers() {
        let mut printer = small_printer();
        printer.display_mm_x = 14.0;
        printer.display_mm_y = 14.0;
        printer.build_height_mm = 30.0;
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        settings.bottom_layers = 1;
        let mut scene = Scene::default();
        scene.add_model("One".into(), None, cube(), [14.0, 14.0]);
        scene.add_model("Two".into(), None, cube(), [14.0, 14.0]);
        let report = scene
            .auto_pack_3d(
                [14.0, 14.0],
                30.0,
                crate::packing::StackOptions {
                    max_floors: 2,
                    ..crate::packing::StackOptions::default()
                },
            )
            .unwrap();
        assert_eq!(report.floor_count, 2);
        let job = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        assert_eq!(job.layers.len(), 100);
        assert!(job.layers[2].image.nonzero() > 0);
        assert!(job.layers[58].image.nonzero() > 0);
        assert!(job.layers[98].image.nonzero() > 0);
    }

    #[test]
    fn arbitrary_world_split_exports_and_reslices_after_undo_redo() {
        let printer = small_printer();
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        let mut scene = Scene::default();
        let id = scene.add_model(
            "Cube".into(),
            None,
            cube(),
            [printer.display_mm_x, printer.display_mm_y],
        );
        let mut transform = scene.model(id).unwrap().transform;
        transform.position = [15.0, 15.0, 0.0];
        transform.rotation_deg[2] = 30.0;
        transform.scale_percent = [120.0, 80.0, 100.0];
        scene.set_transform(id, transform).unwrap();
        let original_volume =
            lumislice_mesh_ops::to_manifold(&scene.model(id).unwrap().world_mesh())
                .unwrap()
                .volume();
        let parts = lumislice_mesh_ops::split(
            &scene.model(id).unwrap().world_mesh(),
            lumislice_mesh_ops::Plane::new([15.0, 15.0, 5.0], [1.0, 1.0, 0.3]),
        )
        .unwrap();
        let positive = parts.positive.clone();
        for part in [&parts.positive, &parts.negative] {
            let (lo, hi) = part.bounds();
            assert!(
                lo[0] > 0.0 && lo[1] > 0.0,
                "split part bounds {lo:?}..{hi:?}"
            );
        }
        scene
            .replace_world_geometry(
                id,
                vec![
                    ("Positive".into(), parts.positive),
                    ("Negative".into(), parts.negative),
                ],
                &[id],
            )
            .unwrap();
        let split_volume: f64 = scene
            .models()
            .iter()
            .map(|model| {
                lumislice_mesh_ops::to_manifold(&model.world_mesh())
                    .unwrap()
                    .volume()
            })
            .sum();
        assert!((split_volume - original_volume).abs() < 0.001);
        let path =
            std::env::temp_dir().join(format!("lumislice-world-split-{}.stl", std::process::id()));
        export_prepared_model(&positive, &path).unwrap();
        let loaded = crate::mesh_io::load_model(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let expected = lumislice_mesh_ops::to_manifold(&positive).unwrap().volume();
        let actual = lumislice_mesh_ops::to_manifold(&loaded).unwrap().volume();
        assert!((expected - actual).abs() < 0.001);
        let job = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        assert_eq!(job.layers.len(), 40);
        assert!(job.layers.iter().all(|layer| layer.image.nonzero() > 0));
        assert!(scene.undo());
        assert!(scene.redo());
        let resliced = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        assert_eq!(resliced.layers.len(), job.layers.len());
        assert_eq!(
            resliced
                .layers
                .iter()
                .map(|layer| layer.image.nonzero())
                .collect::<Vec<_>>(),
            job.layers
                .iter()
                .map(|layer| layer.image.nonzero())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn edited_settings_reach_sliced_layers_and_encrypted_export() {
        let printer = small_printer();
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        settings.exposure_s = 3.0;
        settings.bottom_exposure_s = 40.0;
        settings.bottom_layers = 2;
        settings.transition_layers = 2;
        settings.lift_height_mm = 7.0;
        settings.lift_speed_mm_min = 90.0;
        settings.retract_speed_mm_min = 220.0;
        settings.light_off_delay_s = 1.25;
        settings.anti_alias_level = 4;
        settings.blur_level = 1;
        let mut scene = Scene::default();
        scene.add_model(
            "Cube".into(),
            None,
            cube(),
            [printer.display_mm_x, printer.display_mm_y],
        );
        let job = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        assert_eq!(job.layer_height_mm, 0.25);
        assert_eq!(job.bottom_layers, 2);
        assert_eq!(job.transition_layers, 2);
        assert_eq!(job.anti_alias_level, 4);
        assert_eq!(job.blur_level, 1);
        assert_eq!(job.bottom.exposure_s, 40.0);
        assert_eq!(job.normal.exposure_s, 3.0);
        assert_eq!(job.normal.lift_height_mm, 7.0);
        assert_eq!(job.normal.lift_speed_mm_min, 90.0);
        assert_eq!(job.normal.retract_speed_mm_min, 220.0);
        assert_eq!(job.normal.light_off_delay_s, 1.25);
        assert_eq!(job.layers[0].params.exposure_s, 40.0);
        assert!((job.layers[2].params.exposure_s - 27.666_666).abs() < 0.0001);
        assert_eq!(job.layers[4].params.exposure_s, 3.0);

        let output =
            std::env::temp_dir().join(format!("lumislice-gui-settings-{}.ctb", std::process::id()));
        export_native(&job, &printer, &output).unwrap();
        let bytes = std::fs::read(&output).unwrap();
        let decoded = lumislice_fileformats::ctb_encrypted::read(
            &bytes,
            &lumislice_fileformats::ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
        )
        .unwrap();
        std::fs::remove_file(output).unwrap();
        assert_eq!(decoded.transition_layers, 2);
        assert_eq!(decoded.anti_alias_level, 4);
        assert_eq!(decoded.blur_level, 0);
        assert_eq!(decoded.bottom.exposure_s, 40.0);
        assert_eq!(decoded.normal.exposure_s, 3.0);
        assert_eq!(decoded.normal.lift_height_mm, 7.0);
        assert_eq!(decoded.normal.light_off_delay_s, 1.25);
    }

    #[test]
    fn anti_alias_level_controls_real_subpixel_grayscale() {
        let printer = small_printer();
        let mut machine = printer.machine_profile();
        machine.resolution = (1, 1);
        machine.display_mm = (1.0, 1.0);
        let segments = [
            lumislice_slice::Seg {
                a: [0.25, 0.0],
                b: [0.25, 1.0],
            },
            lumislice_slice::Seg {
                a: [0.85, 1.0],
                b: [0.85, 0.0],
            },
        ];
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.anti_alias_level = 1;
        let binary = rasterize_with_settings(&segments, &machine, [1.0, 1.0], &settings);
        assert!(binary
            .pixels
            .to_vec()
            .iter()
            .all(|pixel| matches!(pixel, 0 | 255)));
        settings.anti_alias_level = 4;
        let aa4 = rasterize_with_settings(&segments, &machine, [1.0, 1.0], &settings);
        assert!(aa4
            .pixels
            .to_vec()
            .iter()
            .any(|pixel| *pixel > 0 && *pixel < 255));
        settings.anti_alias_level = 8;
        let aa8 = rasterize_with_settings(&segments, &machine, [1.0, 1.0], &settings);
        assert_ne!(aa4.pixels, aa8.pixels);
    }

    #[test]
    fn variable_layers_edits_and_advanced_motion_reach_native_exports() {
        let printer = small_printer();
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.1;
        settings.variable_layers = vec![crate::print_settings::VariableLayerHeight {
            from_layer: 3,
            layer_height_mm: 0.2,
        }];
        settings.bottom_layers = 1;
        settings.bottom_exposure_s = 30.0;
        settings.exposure_s = 3.0;
        settings.layer_edits = vec![crate::print_settings::LayerEdit {
            layer: 2,
            exposure_s: Some(9.0),
            light_pwm: Some(120),
        }];
        settings.light_pwm = 220;
        settings.bottom_light_pwm = 230;
        settings.rest_before_lift_s = 0.4;
        settings.rest_after_lift_s = 0.6;
        settings.lift_height_2_mm = 1.5;
        settings.lift_speed_2_mm_min = 45.0;
        settings.retract_height_2_mm = 0.75;
        settings.retract_speed_2_mm_min = 80.0;
        let mut scene = Scene::default();
        let id = scene.add_model(
            "Cube".into(),
            None,
            cube(),
            [printer.display_mm_x, printer.display_mm_y],
        );
        let mut transform = scene.selected_model().unwrap().transform;
        transform.scale_percent = [10.0; 3];
        scene.set_transform(id, transform).unwrap();
        let job = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        let z: Vec<f32> = job.layers.iter().map(|layer| layer.z_mm).collect();
        assert_eq!(z, vec![0.1, 0.2, 0.4, 0.6, 0.8, 1.0]);
        assert_eq!(job.layers[1].params.exposure_s, 9.0);
        assert_eq!(job.layers[1].params.light_pwm, 120);
        assert_eq!(job.layers[2].params.light_pwm, 220);
        assert_eq!(job.layers[2].params.rest_before_lift_s, 0.4);
        assert_eq!(job.layers[2].params.lift_height_2_mm, 1.5);

        let ctb_path =
            std::env::temp_dir().join(format!("lumislice-advanced-{}.ctb", std::process::id()));
        export_native(&job, &printer, &ctb_path).unwrap();
        let decoded = ctb_encrypted::read(
            &std::fs::read(&ctb_path).unwrap(),
            &ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
        )
        .unwrap();
        std::fs::remove_file(&ctb_path).unwrap();
        assert_eq!(decoded.normal.light_pwm, 220);
        assert_eq!(decoded.bottom.light_pwm, 230);
        assert_eq!(decoded.normal.rest_before_lift_s, 0.4);
        assert_eq!(decoded.normal.rest_after_lift_s, 0.6);
        assert_eq!(decoded.normal.lift_height_2_mm, 1.5);
        assert_eq!(decoded.normal.lift_speed_2_mm_min, 45.0);
        assert_eq!(decoded.normal.retract_height_2_mm, 0.75);
        assert_eq!(decoded.normal.retract_speed_2_mm_min, 80.0);
        assert_eq!(decoded.layers[1].params.exposure_s, 9.0);
        assert_eq!(decoded.layers[1].params.light_pwm, 120);
        assert_eq!(decoded.layers[2].z_mm, 0.4);

        let mut anycubic_printer = printer.clone();
        anycubic_printer.file_format = "pm4u".into();
        anycubic_printer.format_version = None;
        anycubic_printer.encryption_required = None;
        let pm4u_path =
            std::env::temp_dir().join(format!("lumislice-advanced-{}.pm4u", std::process::id()));
        export_native(&job, &anycubic_printer, &pm4u_path).unwrap();
        let file = std::fs::File::open(&pm4u_path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut layers = String::new();
        std::io::Read::read_to_string(
            &mut archive.by_name("layers_controller.conf").unwrap(),
            &mut layers,
        )
        .unwrap();
        let layers: serde_json::Value = serde_json::from_str(&layers).unwrap();
        drop(archive);
        std::fs::remove_file(&pm4u_path).unwrap();
        let paras = layers["paras"].as_array().unwrap();
        assert!((paras[0]["layer_thickness"].as_f64().unwrap() - 0.1).abs() < 1e-6);
        assert!((paras[2]["layer_thickness"].as_f64().unwrap() - 0.2).abs() < 1e-6);
        assert!((paras[2]["layer_minheight"].as_f64().unwrap() - 0.2).abs() < 1e-6);
        assert_eq!(paras[1]["exposure_time"], 9.0);
        assert_eq!(paras[1]["light_pwm"], 120);
        assert!((paras[2]["wait_time_after_cure"].as_f64().unwrap() - 0.4).abs() < 1e-6);
        assert_eq!(paras[2]["zup_height2"], 1.5);
    }

    #[test]
    fn cbddlp_rejects_advanced_motion_instead_of_dropping_it() {
        let mut printer = small_printer();
        printer.file_format = "cbddlp".into();
        printer.format_version = None;
        printer.encryption_required = None;
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.1;
        settings.rest_before_lift_s = 1.0;
        let mut scene = Scene::default();
        scene.add_model("Cube".into(), None, cube(), [30.0, 30.0]);
        let job = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        let path = std::env::temp_dir().join(format!(
            "lumislice-unsupported-advanced-{}.cbddlp",
            std::process::id()
        ));
        let error = export_native(&job, &printer, &path).unwrap_err();
        assert!(error.contains("does not support"));
        assert!(!path.exists());
    }

    #[test]
    fn blur_is_applied_to_layer_pixels() {
        let mut image = lumislice_core::LayerImage {
            width: 5,
            height: 1,
            pixels: vec![0, 0, 255, 0, 0].into(),
        };
        blur_image(&mut image, 1);
        assert_eq!(image.pixels, vec![0, 85, 85, 85, 0]);
    }

    #[test]
    fn compensation_and_morphology_change_signed_layer_coverage() {
        let printer = small_printer();
        let mut machine = printer.machine_profile();
        machine.resolution = (3, 3);
        machine.display_mm = (3.0, 3.0);
        let segments = [
            lumislice_slice::Seg {
                a: [1.0, 0.0],
                b: [1.0, 3.0],
            },
            lumislice_slice::Seg {
                a: [2.0, 3.0],
                b: [2.0, 0.0],
            },
        ];
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        let source = rasterize_with_settings(&segments, &machine, [1.0, 1.0], &settings);
        assert!(source.nonzero() > 0 && source.nonzero() < 9);

        settings.xy_compensation_mm = 1.0;
        let compensated = rasterize_with_settings(&segments, &machine, [1.0, 1.0], &settings);
        assert_eq!(compensated.nonzero(), 0);

        settings.xy_compensation_mm = -1.0;
        let expanded = rasterize_with_settings(&segments, &machine, [1.0, 1.0], &settings);
        assert_eq!(expanded.nonzero(), 9);

        settings.xy_compensation_mm = 0.0;
        settings.morphology = crate::print_settings::MorphologyOperation::Dilate;
        settings.morphology_radius_px = 1;
        let dilated = rasterize_with_settings(&segments, &machine, [1.0, 1.0], &settings);
        assert_eq!(dilated.nonzero(), 9);
    }

    #[test]
    fn slicing_rejects_geometry_outside_the_plate() {
        let printer = small_printer();
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        let mut scene = Scene::default();
        let id = scene.add_model(
            "Cube".into(),
            None,
            cube(),
            [printer.display_mm_x, printer.display_mm_y],
        );
        let mut transform = scene.selected_model().unwrap().transform;
        transform.position[0] = -20.0;
        scene.set_transform(id, transform).unwrap();
        assert!(slice_models(scene.models(), &printer.machine_profile(), &settings).is_err());
    }

    #[test]
    fn slicing_rejects_geometry_above_the_build_volume() {
        let printer = small_printer();
        let machine = printer.machine_profile();
        let settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        let mut scene = Scene::default();
        let id = scene.add_model("Cube".into(), None, cube(), machine.display_mm.into());
        let mut transform = scene.selected_model().unwrap().transform;
        transform.position[2] = machine.build_height_mm;
        scene.set_transform(id, transform).unwrap();
        assert!(slice_models(scene.models(), &machine, &settings).is_err());
    }

    #[test]
    fn manual_and_auto_supports_are_merged_into_sliced_layers() {
        let printer = small_printer();
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        let mut scene = Scene::default();
        let id = scene.add_model(
            "Floating cube".into(),
            None,
            cube(),
            [printer.display_mm_x, printer.display_mm_y],
        );
        let mut transform = scene.selected_model().unwrap().transform;
        transform.position[2] = 5.0;
        scene.set_transform(id, transform).unwrap();
        let unsupported =
            slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        assert_eq!(unsupported.layers[2].image.nonzero(), 0);
        assert_eq!(unsupported.support_volume_ml, 0.0);

        let contact = lumislice_supports::ContactPoint {
            position: [2.0, 2.0, 0.0],
            kind: lumislice_supports::ContactKind::Island,
        };
        scene.regenerate_auto_supports(id, vec![contact], SupportLevel::Medium);
        scene.add_support(id, [8.0, 8.0, 0.0], SupportLevel::Heavy);
        let supported =
            slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        let pixels_near = |x_mm: f32, y_mm: f32| {
            let x = (x_mm / printer.display_mm_x * printer.resolution_x as f32) as i32;
            let y = (y_mm / printer.display_mm_y * printer.resolution_y as f32) as i32;
            let image = &supported.layers[2].image;
            (y - 2..=y + 2)
                .flat_map(|row| (x - 2..=x + 2).map(move |column| (row, column)))
                .filter(|(row, column)| {
                    *row >= 0
                        && *column >= 0
                        && *row < image.height as i32
                        && *column < image.width as i32
                })
                .map(|(row, column)| {
                    image.pixels[row as usize * image.width as usize + column as usize]
                })
                .filter(|pixel| *pixel > 0)
                .count()
        };
        assert!(pixels_near(12.0, 12.0) > 0, "auto support is missing");
        assert!(pixels_near(18.0, 18.0) > 0, "manual support is missing");
        assert!(supported.support_volume_ml > 0.0);
        let estimate = lumislice_core::PrintEstimate::from_job(&supported);
        assert_eq!(estimate.support_volume_ml, supported.support_volume_ml);
        assert!(estimate.support_volume_ml < estimate.resin_volume_ml);
    }

    #[test]
    fn prepared_fixture_exports_and_slices_to_ctb_v5_and_pm4u() {
        let artifact_dir = std::env::var_os("LUMISLICE_M2_ARTIFACT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::temp_dir().join(format!("lumislice-m2-fixtures-{}", std::process::id()))
            });
        let keep = std::env::var_os("LUMISLICE_M2_ARTIFACT_DIR").is_some();
        std::fs::create_dir_all(&artifact_dir).unwrap();
        let source = cube();
        let (repaired, _) = repair_model(&source, Default::default()).unwrap();
        let (scaled, scale_factor) = scale_model_to_height(&repaired, 20.0).unwrap();
        assert_eq!(scale_factor, 2.0);
        assert_eq!(scaled.bounds().1[2], 20.0);
        let (prepared, report) = prepare_model(
            &source,
            lumislice_mesh_ops::PrepOptions {
                target_height_mm: 20.0,
                hollow: None,
                thickness: lumislice_mesh_ops::ThicknessOptions {
                    max_samples: 1000,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .unwrap();
        assert!((report.after_bounds.size()[2] - 20.0).abs() < 0.001);
        assert_eq!(report.enclosed_cavity_count, 0);
        let mut reloaded = None;
        for extension in ["stl", "obj", "3mf"] {
            let path = artifact_dir.join(format!("prepared.{extension}"));
            assert!(export_prepared_model(&prepared, &path).unwrap() > 84);
            let mesh = crate::mesh_io::load_model(&path).unwrap();
            assert_eq!(mesh.tris.len(), prepared.tris.len());
            reloaded = Some(mesh);
        }

        let mut printer = small_printer();
        printer.display_mm_x = 150.0;
        printer.display_mm_y = 150.0;
        printer.build_height_mm = 150.0;
        printer.format_version = Some(5);
        printer.encryption_required = Some(true);
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.3;
        let mut scene = Scene::default();
        scene.add_model(
            "Prepared".into(),
            None,
            Arc::new(reloaded.unwrap()),
            [printer.display_mm_x, printer.display_mm_y],
        );
        let job = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        assert_eq!(job.layers.len(), 67);
        assert!(
            job.layers
                .iter()
                .filter(|layer| layer.image.nonzero() > 0)
                .count()
                >= 60
        );
        let ctb_path = artifact_dir.join("prepared-v5.ctb");
        export_native(&job, &printer, &ctb_path).unwrap();
        let ctb = std::fs::read(&ctb_path).unwrap();
        lumislice_fileformats::ctb_encrypted::read(
            &ctb,
            &lumislice_fileformats::ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
        )
        .unwrap();

        printer.file_format = "pm4u".into();
        printer.format_version = None;
        printer.encryption_required = None;
        let pm4u_path = artifact_dir.join("prepared.pm4u");
        export_native(&job, &printer, &pm4u_path).unwrap();
        assert!(std::fs::metadata(&pm4u_path).unwrap().len() > 1000);
        if !keep {
            for name in [
                "prepared.stl",
                "prepared.obj",
                "prepared.3mf",
                "prepared-v5.ctb",
                "prepared.pm4u",
            ] {
                std::fs::remove_file(artifact_dir.join(name)).unwrap();
            }
            std::fs::remove_dir(artifact_dir).unwrap();
        }
    }

    #[test]
    fn advanced_supports_from_editable_contacts_reach_the_layers() {
        let printer = small_printer();
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        let mut scene = Scene::default();
        let id = scene.add_model(
            "Floating cube".into(),
            None,
            cube(),
            [printer.display_mm_x, printer.display_mm_y],
        );
        let mut transform = scene.selected_model().unwrap().transform;
        transform.position[2] = 5.0;
        scene.set_transform(id, transform).unwrap();
        scene.add_support(id, [2.0, 2.0, 0.0], SupportLevel::Medium);
        scene.add_support(id, [8.0, 8.0, 0.0], SupportLevel::Medium);
        let job = slice_models_with_options_and_progress(
            scene.models(),
            &printer.machine_profile(),
            &settings,
            SliceOptions {
                support_structure: lumislice_supports::SupportStructure::Tree,
                crosslinks: true,
                support_parameters: None,
            },
            |_, _| {},
        )
        .unwrap();
        assert!(job.layers[2].image.nonzero() > 0);
        assert!(job.support_volume_ml > 0.0);
    }

    #[test]
    fn embossed_cyrillic_label_changes_the_actual_sliced_layers() {
        let printer = small_printer();
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        let mut scene = Scene::default();
        let id = scene.add_model("Cube".into(), None, cube(), [30.0, 30.0]);
        let plain = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        scene
            .add_label(
                id,
                crate::labels::LabelOptions {
                    text: "ЖЯ".into(),
                    height_mm: 2.0,
                    depth_mm: 0.5,
                    ..crate::labels::LabelOptions::default()
                },
            )
            .unwrap();
        let labeled = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        assert!(labeled.layers.len() > plain.layers.len());
        let plain_pixels: u64 = plain.layers.iter().map(|layer| layer.image.nonzero()).sum();
        let labeled_pixels: u64 = labeled
            .layers
            .iter()
            .map(|layer| layer.image.nonzero())
            .sum();
        assert_ne!(plain_pixels, labeled_pixels);
        assert!(labeled.layers[plain.layers.len()..]
            .iter()
            .any(|layer| layer.image.nonzero() > 0));
    }

    #[test]
    fn adaptive_schedule_uses_cross_section_area_and_default_remains_identical() {
        let printer = small_printer();
        let mut scene = Scene::default();
        let id = scene.add_model("Cube".into(), None, cube(), [30.0, 30.0]);
        let mut transform = scene.selected_model().unwrap().transform;
        transform.scale_percent = [10.0; 3];
        scene.set_transform(id, transform).unwrap();
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.1;
        let baseline = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        assert_eq!(baseline.layers.len(), 10);
        settings.adaptive_layers = crate::print_settings::AdaptiveLayerSettings {
            enabled: true,
            min_height_mm: 0.05,
            max_height_mm: 0.2,
            area_change_threshold_mm2: 1.0,
        };
        let adaptive = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        assert_eq!(adaptive.layers.len(), 5);
        assert!(adaptive
            .layers
            .iter()
            .all(|layer| (layer.z_mm * 10.0).round() as u32 % 2 == 0));
        assert!(cross_section_area_mm2(&scene.models()[0].world_mesh(), 0.5) > 0.9);
    }

    #[test]
    fn adaptive_schedule_refines_cross_section_changes() {
        let printer = small_printer();
        let mut scene = Scene::default();
        let lower = scene.add_model("Lower".into(), None, cube(), [30.0, 30.0]);
        let upper = scene.add_model("Upper".into(), None, cube(), [30.0, 30.0]);
        let mut transform = scene.model(lower).unwrap().transform;
        transform.scale_percent = [10.0, 10.0, 2.3];
        scene.set_transform(lower, transform).unwrap();
        let mut transform = scene.model(upper).unwrap().transform;
        transform.scale_percent = [30.0, 30.0, 7.7];
        transform.position[2] = 0.23;
        scene.set_transform(upper, transform).unwrap();
        assert!((cross_section_area_mm2(&scene.models()[0].world_mesh(), 0.1) - 1.0).abs() < 0.01);
        assert!((cross_section_area_mm2(&scene.models()[1].world_mesh(), 0.5) - 9.0).abs() < 0.01);
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.adaptive_layers = crate::print_settings::AdaptiveLayerSettings {
            enabled: true,
            min_height_mm: 0.025,
            max_height_mm: 0.1,
            area_change_threshold_mm2: 0.5,
        };
        let job = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        let heights: Vec<f32> = job
            .layers
            .iter()
            .enumerate()
            .map(|(index, layer)| {
                layer.z_mm
                    - index
                        .checked_sub(1)
                        .map_or(0.0, |previous| job.layers[previous].z_mm)
            })
            .collect();
        assert!(heights.iter().any(|height| *height < 0.09));
        assert!(heights.iter().skip(3).any(|height| *height > 0.09));
    }

    #[test]
    fn model_overrides_produce_named_conflict_jobs_with_native_exports() {
        let printer = small_printer();
        let mut scene = Scene::default();
        let first = scene.add_model("First".into(), None, cube(), [30.0, 30.0]);
        let second = scene.add_model("Second".into(), None, cube(), [30.0, 30.0]);
        for (id, x) in [(first, 7.0), (second, 21.0)] {
            let mut transform = scene.model(id).unwrap().transform;
            transform.scale_percent = [10.0; 3];
            transform.position[0] = x;
            scene.set_transform(id, transform).unwrap();
        }
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.1;
        settings.model_overrides = vec![crate::print_settings::ModelParameterOverride {
            model_id: second,
            layer_height_mm: Some(0.2),
            exposure_s: Some(9.0),
            light_pwm: Some(120),
        }];
        let jobs = slice_parameter_jobs_with_options_and_progress(
            scene.models(),
            &printer.machine_profile(),
            &settings,
            SliceOptions::default(),
            |_, _| {},
        )
        .unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].model_ids, [first]);
        assert_eq!(jobs[1].model_ids, [second]);
        assert_eq!(jobs[0].job.layers.len(), 10);
        assert_eq!(jobs[1].job.layers.len(), 5);
        assert_eq!(jobs[1].job.normal.exposure_s, 9.0);
        assert_eq!(jobs[1].job.normal.light_pwm, 120);
        let output =
            std::env::temp_dir().join(format!("lumislice-parameter-jobs-{}", std::process::id()));
        let paths = export_parameter_jobs(&jobs, &printer, &output).unwrap();
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().all(|path| path.is_file()));
        std::fs::remove_dir_all(output).unwrap();
    }

    #[test]
    fn grayscale_range_and_mask_survive_ctb_and_pm4u_pixel_readback() {
        let printer = small_printer();
        let mut scene = Scene::default();
        scene.add_model("Cube".into(), None, cube(), [30.0, 30.0]);
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        settings.anti_alias_level = 4;
        settings.grayscale = crate::print_settings::GrayscaleRange {
            min: 0,
            mid: 64,
            max: 200,
            gamma: 2.0,
            display_correction: 1.0,
        };
        settings.printer_mask = crate::printer_mask::PrinterMask::new(64, 64).unwrap();
        settings.printer_mask.set(32, 32, true).unwrap();
        let job = slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        let pixels = job.layers[0].image.pixels.to_vec();
        assert_eq!(pixels[32 * 64 + 32], 0);
        assert_eq!(pixels[32 * 64 + 31], 200);
        assert_eq!(settings.grayscale.map(128), 32);
        let midtone = pixels
            .iter()
            .position(|pixel| *pixel > 0 && *pixel < 200)
            .expect("gamma must reach anti-aliased midtone pixels");

        let ctb_path =
            std::env::temp_dir().join(format!("lumislice-gray-{}.ctb", std::process::id()));
        assert_eq!(OutputFormat::native(&printer), OutputFormat::CtbEncrypted);
        export_native(&job, &printer, &ctb_path).unwrap();
        let decoded = ctb_encrypted::read(
            &std::fs::read(&ctb_path).unwrap(),
            &ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
        )
        .unwrap();
        std::fs::remove_file(ctb_path).unwrap();
        assert_eq!(decoded.layers[0].image.pixels[32 * 64 + 32], 0);
        assert_eq!(decoded.layers[0].image.pixels[32 * 64 + 31], 201);
        assert!(
            decoded.layers[0].image.pixels[midtone].abs_diff(pixels[midtone]) <= 4,
            "gamma-adjusted midtone did not survive CTB readback"
        );

        let mut pm4u_printer = printer.clone();
        pm4u_printer.file_format = "pm4u".into();
        pm4u_printer.format_version = None;
        pm4u_printer.encryption_required = None;
        let pm4u_path =
            std::env::temp_dir().join(format!("lumislice-gray-{}.pm4u", std::process::id()));
        export_native(&job, &pm4u_printer, &pm4u_path).unwrap();
        let (decoded, _) = anycubic::read(&std::fs::read(&pm4u_path).unwrap()).unwrap();
        std::fs::remove_file(pm4u_path).unwrap();
        assert_eq!(decoded.layers[0].image.pixels[32 * 64 + 32], 0);
        assert_eq!(decoded.layers[0].image.pixels[32 * 64 + 31], 204);
        assert!(
            decoded.layers[0].image.pixels[midtone].abs_diff(pixels[midtone]) <= 8,
            "gamma-adjusted midtone did not survive PM4U readback: source={}, decoded={}",
            pixels[midtone],
            decoded.layers[0].image.pixels[midtone]
        );

        let mut cbddlp_printer = printer.clone();
        cbddlp_printer.file_format = "cbddlp".into();
        cbddlp_printer.format_version = None;
        cbddlp_printer.encryption_required = None;
        let cbddlp_path = std::env::temp_dir().join(format!(
            "lumislice-gray-unsupported-{}.cbddlp",
            std::process::id()
        ));
        settings.anti_alias_level = 1;
        let unsupported_job =
            slice_models(scene.models(), &printer.machine_profile(), &settings).unwrap();
        let error = export_native(&unsupported_job, &cbddlp_printer, &cbddlp_path).unwrap_err();
        assert!(error.contains("does not support grayscale"), "{error}");
        assert!(!cbddlp_path.exists());
    }

    #[test]
    fn default_grayscale_and_mask_are_pixel_identical() {
        let printer = small_printer();
        let machine = printer.machine_profile();
        let segments = [
            lumislice_slice::Seg {
                a: [10.0, 10.0],
                b: [20.0, 10.0],
            },
            lumislice_slice::Seg {
                a: [20.0, 10.0],
                b: [20.0, 20.0],
            },
            lumislice_slice::Seg {
                a: [20.0, 20.0],
                b: [10.0, 20.0],
            },
            lumislice_slice::Seg {
                a: [10.0, 20.0],
                b: [10.0, 10.0],
            },
        ];
        let settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        let actual = rasterize_with_settings(
            &segments,
            &machine,
            [
                machine.resolution.0 as f32 / machine.display_mm.0,
                machine.resolution.1 as f32 / machine.display_mm.1,
            ],
            &settings,
        );
        let expected = rasterize(
            &segments,
            machine.resolution.0,
            machine.resolution.1,
            [0.0, 0.0],
            [
                machine.resolution.0 as f32 / machine.display_mm.0,
                machine.resolution.1 as f32 / machine.display_mm.1,
            ],
        );
        assert_eq!(actual.pixels, expected.pixels);
        assert!(actual.nonzero() > 0);
        assert_eq!(settings.grayscale.map(173), 173);
    }

    #[test]
    fn native_output_format_tracks_the_printer_profile() {
        let mut printer = small_printer();
        printer.file_format = "pm4u".into();
        assert_eq!(
            OutputFormat::native(&printer),
            OutputFormat::Anycubic("pm4u")
        );
        printer.file_format = "cbddlp".into();
        assert_eq!(OutputFormat::native(&printer), OutputFormat::Cbddlp);
        printer.file_format = "goo".into();
        assert_eq!(OutputFormat::native(&printer), OutputFormat::Goo);
        printer.file_format = "crmaslice".into();
        assert_eq!(OutputFormat::native(&printer), OutputFormat::Crmaslice);
        printer.file_format = "ctb".into();
        printer.format_version = Some(5);
        assert_eq!(OutputFormat::native(&printer), OutputFormat::CtbEncrypted);
    }

    fn branch_test_box(lo: [f32; 3], hi: [f32; 3]) -> Vec<lumislice_slice::Tri> {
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
        let quad =
            |a: usize, b: usize, c: usize, d: usize| vec![[v[a], v[b], v[c]], [v[a], v[c], v[d]]];
        let mut tris = Vec::new();
        tris.extend(quad(0, 3, 2, 1));
        tris.extend(quad(4, 5, 6, 7));
        tris.extend(quad(0, 1, 5, 4));
        tris.extend(quad(1, 2, 6, 5));
        tris.extend(quad(2, 3, 7, 6));
        tris.extend(quad(3, 0, 4, 7));
        tris
    }

    #[test]
    fn branch_shell_supports_slice_complex_scene_with_aa_and_crosslinked_pillars() {
        let mut printer = small_printer();
        printer.resolution_x = 128;
        printer.resolution_y = 128;
        printer.display_mm_x = 45.0;
        printer.display_mm_y = 45.0;
        printer.build_height_mm = 30.0;
        let mut tris = branch_test_box([2.0, 2.0, 0.0], [5.0, 5.0, 12.0]);
        for i in 0..7 {
            for j in 0..7 {
                if i == 0 && j == 0 {
                    continue;
                }
                let cx = 4.0 + i as f32 * 5.2;
                let cy = 4.0 + j as f32 * 5.2;
                let bottom = 5.0 + (i % 3) as f32 * 1.5;
                tris.extend(branch_test_box(
                    [cx - 1.6, cy - 1.6, bottom],
                    [cx + 1.6, cy + 1.6, bottom + 5.0],
                ));
            }
        }
        assert_eq!(tris.len(), 12 + 48 * 12);
        let mesh = Arc::new(Mesh { tris });
        let mut scene = Scene::default();
        let id = scene.add_model(
            "Many islands".into(),
            None,
            mesh,
            [printer.display_mm_x, printer.display_mm_y],
        );
        scene.select(id);
        scene.drop_selected_on_plate().unwrap();
        let mut profile = lumislice_supports::SupportProfile::load(SupportLevel::Medium).unwrap();
        profile.structure = lumislice_supports::SupportStructure::Branches;
        profile.crosslinks = true;
        let world_mesh = scene.selected_model().unwrap().world_mesh();
        let contacts = automatic_supports_with_profile(&world_mesh, profile, 0.1).unwrap();
        assert!(
            contacts.len() >= 10,
            "expected many contacts: {}",
            contacts.len()
        );
        assert!(scene.regenerate_auto_supports_from_world(id, contacts, SupportLevel::Medium));

        let machine = printer.machine_profile();
        for anti_alias_level in [1, 4] {
            let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
            settings.layer_height_mm = 0.2;
            settings.anti_alias_level = anti_alias_level;
            settings.slicer_backend = SlicerBackend::Cpu;
            let started = std::time::Instant::now();
            let job = slice_models_with_options_and_progress(
                scene.models(),
                &machine,
                &settings,
                SliceOptions {
                    support_structure: lumislice_supports::SupportStructure::Branches,
                    crosslinks: true,
                    support_parameters: Some(profile),
                },
                |_, _| {},
            )
            .unwrap();
            assert!(job.layers.len() > 20);
            assert!(job.support_volume_ml > 0.0);
            assert!(job
                .layers
                .iter()
                .take(20)
                .any(|layer| layer.image.nonzero() > 0));
            assert!(started.elapsed() < std::time::Duration::from_secs(60));
        }

        let mut pillar_profile = profile;
        pillar_profile.structure = lumislice_supports::SupportStructure::Pillars;
        pillar_profile.crosslinks = true;
        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.3;
        settings.slicer_backend = SlicerBackend::Cpu;
        let crosslinked_pillars = slice_models_with_options_and_progress(
            scene.models(),
            &machine,
            &settings,
            SliceOptions {
                support_structure: lumislice_supports::SupportStructure::Pillars,
                crosslinks: true,
                support_parameters: Some(pillar_profile),
            },
            |_, _| {},
        )
        .unwrap();
        assert!(crosslinked_pillars.support_volume_ml > 0.0);
    }

    #[test]
    fn nonzero_combined_layers_preserve_vertical_hole_in_model() {
        let mut printer = small_printer();
        printer.resolution_x = 160;
        printer.resolution_y = 160;
        printer.display_mm_x = 40.0;
        printer.display_mm_y = 40.0;
        printer.build_height_mm = 30.0;
        let mut tris = branch_test_box([-6.0, -6.0, 4.0], [6.0, 6.0, 16.0]);
        tris.extend(
            branch_test_box([-3.0, -3.0, 6.0], [3.0, 3.0, 14.0])
                .into_iter()
                .map(|[a, b, c]| [a, c, b]),
        );
        let mut scene = Scene::default();
        let id = scene.add_model(
            "Hollow box".into(),
            None,
            Arc::new(Mesh { tris }),
            [printer.display_mm_x, printer.display_mm_y],
        );
        scene.select(id);
        scene.drop_selected_on_plate().unwrap();
        let (lo, hi) = scene.selected_model().unwrap().world_bounds();
        let center = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
        let world_mesh = scene.selected_model().unwrap().world_mesh();
        let mut profile = lumislice_supports::SupportProfile::load(SupportLevel::Medium).unwrap();
        profile.structure = lumislice_supports::SupportStructure::Branches;
        let contacts = automatic_supports_with_profile(&world_mesh, profile, 0.1).unwrap();
        assert!(scene.regenerate_auto_supports_from_world(id, contacts, SupportLevel::Medium));

        let mut settings = crate::print_settings::PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.5;
        settings.slicer_backend = SlicerBackend::Cpu;
        let job = slice_models_with_options_and_progress(
            scene.models(),
            &printer.machine_profile(),
            &settings,
            SliceOptions {
                support_structure: lumislice_supports::SupportStructure::Branches,
                crosslinks: false,
                support_parameters: Some(profile),
            },
            |_, _| {},
        )
        .unwrap();
        let layer = job.layers.iter().find(|layer| layer.z_mm >= 6.0).unwrap();
        let px_per_mm = printer.resolution_x as f32 / printer.display_mm_x;
        let pixel = |x: f32, y: f32| {
            let px = (x * px_per_mm) as u32;
            let py = (y * px_per_mm) as u32;
            layer.image.pixels[(py * layer.image.width + px) as usize]
        };
        assert_eq!(pixel(center[0], center[1]), 0, "hole must stay empty");
        assert!(
            pixel(center[0] + 4.5, center[1]) > 0,
            "ring wall must be filled"
        );
    }

    #[test]
    #[ignore = "large scorpion fixture; set LUMISLICE_SCORPION_STL and run --release --ignored"]
    fn scorpion_default_medium_branches_finish_well_under_two_minutes() {
        let path = std::env::var_os("LUMISLICE_SCORPION_STL")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(
                    "/workspace/bots/lumislice/test-models/scorpion-glam/scorpion-glam.stl",
                )
            });
        if !path.is_file() {
            return;
        }
        let machine = lumislice_core::MachineProfile {
            name: "Scorpion branch benchmark".into(),
            resolution: (2560, 1440),
            display_mm: (192.0, 120.0),
            build_height_mm: 160.0,
            mirror: "LCD_mirror".into(),
            file_format: "ctb".into(),
            format_version: Some(4),
            encryption_required: Some(false),
            defaults: lumislice_core::PrinterDefaults::default(),
        };
        let mesh = Arc::new(crate::mesh_io::load_model(&path).unwrap());
        let mut scene = Scene::default();
        let id = scene.add_model("Scorpion".into(), None, mesh, machine.display_mm.into());
        scene.select(id);
        scene.drop_selected_on_plate().unwrap();
        let world_mesh = scene.selected_model().unwrap().world_mesh();
        let mut profile = lumislice_supports::SupportProfile::load(SupportLevel::Medium).unwrap();
        profile.structure = lumislice_supports::SupportStructure::Branches;
        profile.crosslinks = true;
        let contacts =
            automatic_supports_with_profile_and_machine(&world_mesh, profile, &machine, 0.05)
                .unwrap();
        assert!(scene.regenerate_auto_supports_from_world(id, contacts, SupportLevel::Medium));
        let mut settings = crate::print_settings::PrintSettings::from_profiles(
            &Printer {
                id: "scorpion-bench".into(),
                vendor: "Bench".into(),
                model: "Bench".into(),
                resolution_x: machine.resolution.0,
                resolution_y: machine.resolution.1,
                display_mm_x: machine.display_mm.0,
                display_mm_y: machine.display_mm.1,
                build_height_mm: machine.build_height_mm,
                mirror: machine.mirror.clone(),
                file_format: "ctb".into(),
                format_version: Some(4),
                encryption_required: Some(false),
                format_note: String::new(),
                source: String::new(),
                source_url: None,
                note: None,
                defaults: lumislice_core::PrinterDefaults::default(),
            },
            None,
        );
        settings.layer_height_mm = 0.05;
        settings.slicer_backend = SlicerBackend::Auto;
        let started = std::time::Instant::now();
        let job = slice_models_with_options_and_progress(
            scene.models(),
            &machine,
            &settings,
            SliceOptions {
                support_structure: lumislice_supports::SupportStructure::Branches,
                crosslinks: true,
                support_parameters: Some(profile),
            },
            |_, _| {},
        )
        .unwrap();
        let elapsed = started.elapsed();
        println!(
            "Scorpion medium branches slice (auto backend): {:.2} s, {} layers",
            elapsed.as_secs_f64(),
            job.layers.len()
        );
        assert!(job.layers.len() > 100);
        assert!(elapsed < std::time::Duration::from_secs(120));
    }
}
