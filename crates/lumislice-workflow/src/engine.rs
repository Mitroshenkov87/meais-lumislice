use crate::scene::{ModelId, Scene, SceneModel};
use lumislice_core::{Layer, MachineProfile, PrintJob, Printer};
use lumislice_fileformats::{anycubic, cbddlp, ctb, ctb_encrypted};
use lumislice_slice::{rasterize, slice_at_z, Mesh};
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Ctb,
    CtbEncrypted,
    Cbddlp,
    Anycubic(&'static str),
    Unsupported(String),
}

impl OutputFormat {
    pub fn native(printer: &Printer) -> Self {
        match printer.file_format.as_str() {
            "ctb" => {
                if printer.encryption_required == Some(true) || printer.format_version >= Some(5) {
                    Self::CtbEncrypted
                } else {
                    Self::Ctb
                }
            }
            "cbddlp" => Self::Cbddlp,
            "pm4u" => Self::Anycubic("pm4u"),
            "pm7" => Self::Anycubic("pm7"),
            "pm7m" => Self::Anycubic("pm7m"),
            "pwsz" => Self::Anycubic("pwsz"),
            "pp1" => Self::Anycubic("pp1"),
            "pp1m" => Self::Anycubic("pp1m"),
            format => Self::Unsupported(format.to_owned()),
        }
    }

    pub fn extension(&self) -> &str {
        match self {
            Self::Ctb | Self::CtbEncrypted => "ctb",
            Self::Cbddlp => "cbddlp",
            Self::Anycubic(extension) => extension,
            Self::Unsupported(extension) => extension,
        }
    }

    pub fn is_supported(&self) -> bool {
        !matches!(self, Self::Unsupported(_))
    }
}

pub fn hollow_model(
    mesh: &Mesh,
    wall_thickness_mm: f32,
    drain: bool,
    drain_diameter_mm: f32,
) -> Result<Mesh, String> {
    let hollow =
        lumislice_mesh_ops::hollow(mesh, wall_thickness_mm).map_err(|error| error.to_string())?;
    if drain {
        lumislice_mesh_ops::drain_holes(&hollow, drain_diameter_mm, &[])
            .map_err(|error| error.to_string())
    } else {
        Ok(hollow)
    }
}

pub fn automatic_supports(
    mesh: &Mesh,
    level: lumislice_supports::SupportLevel,
    layer_height_mm: f32,
) -> Result<Vec<lumislice_supports::ContactPoint>, String> {
    lumislice_supports::auto_support_points(mesh, level, layer_height_mm)
        .map_err(|error| error.to_string())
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
    mut progress: impl FnMut(u32, u32),
) -> Result<PrintJob, String> {
    settings.validate_with_layer_height_limit(machine.build_height_mm)?;
    if models.is_empty() {
        return Err("There are no models to slice".into());
    }
    let mut model_triangles = Vec::new();
    let mut triangles = Vec::new();
    let mut has_supports = false;
    for model in models {
        let world_mesh = model.world_mesh();
        model_triangles.extend(world_mesh.tris.iter().copied());
        let supports: Vec<_> = model
            .world_supports()
            .into_iter()
            .map(|support| lumislice_supports::SupportPoint {
                position: support.position,
                level: support.level,
            })
            .collect();
        has_supports |= !supports.is_empty();
        let world_mesh =
            lumislice_supports::add_support_points_on_platform(&world_mesh, &supports, 0.0)
                .map_err(|error| error.to_string())?;
        triangles.extend(world_mesh.tris);
    }
    let model_mesh = Mesh {
        tris: model_triangles,
    };
    let mesh = Mesh { tris: triangles };
    let (lo, hi) = mesh.bounds();
    let build_volume = machine.build_volume_mm();
    if (0..3).any(|axis| {
        lo[axis] < -BOUNDS_EPSILON_MM || hi[axis] > build_volume[axis] + BOUNDS_EPSILON_MM
    }) {
        return Err("A model exceeds the selected printer's build volume".into());
    }
    let mut layer_ranges = Vec::new();
    let mut z_bottom = 0.0_f32;
    while z_bottom < hi[2] {
        let index = u32::try_from(layer_ranges.len() + 1)
            .map_err(|_| "The scene height produces too many layers".to_owned())?;
        let height = settings.layer_height_for(index);
        let z_top = (z_bottom + height).min(hi[2]);
        if !z_top.is_finite() || z_top <= z_bottom {
            return Err("The variable layer schedule does not advance in Z".into());
        }
        layer_ranges.push((z_top, (z_bottom + z_top) * 0.5, z_top - z_bottom));
        z_bottom = z_top;
    }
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
    let compute_layer = |index: u32| -> (Layer, f64) {
        let (z_top, z_middle, height_mm) = layer_ranges[(index - 1) as usize];
        let segments = slice_at_z(mesh_index.for_layer(index), z_middle);
        let mut image = rasterize_with_settings(&segments, machine, px_per_mm, settings);
        drop(segments);
        let mut support_pixels = 0_u64;
        if let Some(model_index) = &model_index {
            let model_segments = slice_at_z(model_index.for_layer(index), z_middle);
            let model_image =
                rasterize_with_settings(&model_segments, machine, px_per_mm, settings);
            support_pixels = image.nonzero().saturating_sub(model_image.nonzero());
        }
        image.pixels.compress();
        (
            Layer {
                image,
                z_mm: z_top,
                params: settings.params_for_layer(index),
            },
            pixel_area_mm2 * support_pixels as f64 * f64::from(height_mm) / 1000.0,
        )
    };
    let threads = slice_worker_count(machine, settings, layer_count);
    let next_layer = std::sync::atomic::AtomicU32::new(1);
    let mut slots: Vec<Option<Layer>> = Vec::new();
    slots.resize_with(layer_count as usize, || None);
    let mut support_volume_ml = 0.0_f64;
    std::thread::scope(|scope| -> Result<(), String> {
        let (sender, receiver) = std::sync::mpsc::channel::<(u32, (Layer, f64))>();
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
        let mut last_report = std::time::Instant::now();
        // `recv` ends with an error once every worker has finished (or one
        // panicked and dropped its sender); missing layers are checked below.
        while let Ok((index, (layer, volume))) = receiver.recv() {
            support_volume_ml += volume;
            slots[(index - 1) as usize] = Some(layer);
            completed += 1;
            if last_report.elapsed() >= std::time::Duration::from_millis(100) {
                progress(completed, layer_count);
                last_report = std::time::Instant::now();
            }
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
    let samples = if settings.anti_alias_level == 1 { 2 } else { 5 };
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
    let level = settings.anti_alias_level;
    let mut image = if level == 1 {
        rasterize(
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
                let sample = rasterize(
                    segments,
                    machine.resolution.0,
                    machine.resolution.1,
                    [
                        offset(x_sample) / px_per_mm[0],
                        offset(y_sample) / px_per_mm[1],
                    ],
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
    blur_image(&mut image, settings.blur_level);
    image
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
    export_with_options(job, path, &OutputFormat::native(printer), None)
}

pub fn export_with_options(
    job: &PrintJob,
    path: &Path,
    format: &OutputFormat,
    encryption_material: Option<&ctb_encrypted::EncryptionMaterial>,
) -> Result<usize, String> {
    if encryption_material.is_some() && !matches!(format, OutputFormat::CtbEncrypted) {
        return Err("Encryption material is only valid for encrypted CTB output".into());
    }
    let bytes = match format {
        OutputFormat::Ctb => ctb::write(job),
        OutputFormat::CtbEncrypted => {
            let default_material;
            let material = match encryption_material {
                Some(material) => material,
                None => {
                    default_material = ctb_encrypted::EncryptionMaterial::uvtools_compatible();
                    &default_material
                }
            };
            ctb_encrypted::write(job, material)
        }
        OutputFormat::Cbddlp => {
            if job.layers.iter().any(|layer| layer.params.has_extended_motion()) {
                return Err(
                    "CBDDLP export does not support rest-time, two-stage motion, or PWM settings; use CTB or an Anycubic archive"
                        .into(),
                );
            }
            cbddlp::write(job)
        }
        OutputFormat::Anycubic(extension) => anycubic::write(job, extension),
        OutputFormat::Unsupported(extension) => {
            return Err(format!("The native .{extension} writer is not implemented"))
        }
    }
    .map_err(|error| error.to_string())?;
    std::fs::write(path, &bytes).map_err(|error| error.to_string())?;
    Ok(bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Scene;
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
        let decoded = ctb_encrypted::read(
            &bytes,
            &ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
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
        assert_eq!(
            OutputFormat::native(&printer),
            OutputFormat::Unsupported("goo".into())
        );
        printer.file_format = "ctb".into();
        printer.format_version = Some(5);
        assert_eq!(OutputFormat::native(&printer), OutputFormat::CtbEncrypted);
    }
}
