use super::{parse_args, printer_from_machine, Config};
use lumislice_core::{PrintJob, Printer, PrinterDefaults};
use lumislice_slice::SlicerBackend;
use lumislice_workflow::{engine, mesh_io, print_settings::PrintSettings, scene::Scene};
use std::sync::Arc;
use std::time::Instant;

const BENCH_USAGE: &str = "Usage: lumislice bench-slice <model> [--printer id] [--layer-height mm] [--anti-alias-level n] [--resolution-x n] [--resolution-y n] [--display-mm-x mm] [--display-mm-y mm] [--machine-z mm]";

pub fn run(arguments: &[String]) -> Result<(), String> {
    if arguments.is_empty()
        || arguments
            .iter()
            .any(|argument| argument == "--help" || argument == "-h")
    {
        println!("{BENCH_USAGE}");
        return Ok(());
    }
    let mut parse_arguments = Vec::with_capacity(arguments.len() + 1);
    parse_arguments.push(arguments[0].clone());
    parse_arguments.push("bench-output-not-written.ctb".into());
    parse_arguments.extend_from_slice(&arguments[1..]);
    let config = parse_args(parse_arguments)?.ok_or_else(|| BENCH_USAGE.to_owned())?;
    if config.hollow
        || config.supports.is_some()
        || config.resin.is_some()
        || config.printer.is_none()
            && config.imported_machine.is_none()
            && config
                .input
                .extension()
                .is_some_and(|extension| extension == "lmsproj")
        || config.advanced.slicer_backend.is_some()
    {
        return Err(format!(
            "bench-slice accepts one unprepared mesh and printer/geometry/layer settings; --slicer and preparation/resin options are not applicable\n\n{BENCH_USAGE}"
        ));
    }
    let mut printer = printer_for_bench(&config);
    printer.resolution_x = config.resolution_x;
    printer.resolution_y = config.resolution_y;
    printer.display_mm_x = config.display_mm_x;
    printer.display_mm_y = config.display_mm_y;
    printer.build_height_mm = config.machine_z;
    let machine = printer.machine_profile();
    let mesh = mesh_io::load_model(&config.input)?;
    let triangle_count = mesh.tris.len();
    let mut scene = Scene::default();
    let id = scene.add_model(
        config
            .input
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Benchmark model".into()),
        Some(config.input.clone()),
        Arc::new(mesh),
        machine.display_mm.into(),
    );
    scene.select(id);
    scene.drop_selected_on_plate()?;
    let mut settings = PrintSettings::from_profiles(&printer, None);
    let mut overrides = config.advanced.clone();
    overrides.exposure_s = Some(config.exposure);
    overrides.bottom_exposure_s = Some(config.bottom_exposure);
    overrides.bottom_layers = Some(config.bottom_layers);
    overrides.anti_alias_level = Some(config.anti_alias_level);
    overrides.resin_density_g_ml = Some(config.resin_density_g_ml);
    overrides.resin_cost_per_kg = Some(config.resin_cost_per_kg);
    overrides.lift_height_mm = Some(config.lift_height_mm);
    overrides.lift_speed_mm_min = Some(config.lift_speed_mm_min);
    overrides.retract_speed_mm_min = Some(config.retract_speed_mm_min);
    overrides.light_off_delay_s = Some(config.light_off_delay_s);
    overrides.apply(&mut settings);
    settings.layer_height_mm = config.layer_height;

    println!("Model: {}", config.input.display());
    println!("Triangles: {triangle_count}");
    println!(
        "Resolution: {}×{}",
        machine.resolution.0, machine.resolution.1
    );
    println!("Anti-aliasing: {}", settings.anti_alias_level);

    settings.slicer_backend = SlicerBackend::Cpu;
    let started = Instant::now();
    let cpu = engine::slice_models_outcome_with_options_and_progress(
        scene.models(),
        &machine,
        &settings,
        engine::SliceOptions::default(),
        |_, _| {},
    )?;
    let cpu_seconds = started.elapsed().as_secs_f64();
    println!("CPU: {cpu_seconds:.3} s ({} layers)", cpu.job.layers.len());

    settings.slicer_backend = SlicerBackend::Gpu;
    let started = Instant::now();
    let gpu = match engine::slice_models_outcome_with_options_and_progress(
        scene.models(),
        &machine,
        &settings,
        engine::SliceOptions::default(),
        |_, _| {},
    ) {
        Ok(outcome) => outcome,
        Err(error) => {
            println!("GPU: skipped ({error})");
            return Ok(());
        }
    };
    let gpu_seconds = started.elapsed().as_secs_f64();
    println!("GPU: {gpu_seconds:.3} s ({} layers)", gpu.job.layers.len());
    if let Some(adapter) = gpu.gpu_adapter {
        println!("GPU adapter: {adapter}");
    }
    println!("Speed ratio (CPU / GPU): {:.2}×", cpu_seconds / gpu_seconds);
    let (different, maximum) = compare_layers(&cpu.job, &gpu.job)?;
    println!("Different pixels: {different}");
    println!("Maximum grayscale difference: {maximum}");
    Ok(())
}

fn printer_for_bench(config: &Config) -> Printer {
    match (&config.printer, &config.imported_machine) {
        (Some(printer), _) => printer.clone(),
        (None, Some(machine)) => printer_from_machine(machine.clone()),
        (None, None) => Printer {
            id: "cli-custom".into(),
            vendor: "CLI".into(),
            model: config.machine_name.clone(),
            resolution_x: config.resolution_x,
            resolution_y: config.resolution_y,
            display_mm_x: config.display_mm_x,
            display_mm_y: config.display_mm_y,
            build_height_mm: config.machine_z,
            mirror: "LCD_mirror".into(),
            file_format: "ctb".into(),
            format_version: Some(4),
            encryption_required: Some(false),
            format_note: "Standalone CLI machine geometry".into(),
            source: "user".into(),
            source_url: None,
            note: None,
            defaults: PrinterDefaults::default(),
        },
    }
}

fn compare_layers(cpu: &PrintJob, gpu: &PrintJob) -> Result<(usize, u8), String> {
    if cpu.layers.len() != gpu.layers.len() {
        return Err(format!(
            "CPU produced {} layers but GPU produced {}",
            cpu.layers.len(),
            gpu.layers.len()
        ));
    }
    let mut different = 0_usize;
    let mut maximum = 0_u8;
    for (cpu, gpu) in cpu.layers.iter().zip(&gpu.layers) {
        let cpu = cpu.image.pixels.to_vec();
        let gpu = gpu.image.pixels.to_vec();
        if cpu.len() != gpu.len() {
            return Err("CPU and GPU layer dimensions differ".into());
        }
        for (cpu, gpu) in cpu.into_iter().zip(gpu) {
            let difference = cpu.abs_diff(gpu);
            different += usize::from(difference != 0);
            maximum = maximum.max(difference);
        }
    }
    Ok((different, maximum))
}
