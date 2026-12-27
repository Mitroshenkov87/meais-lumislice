mod bench;
mod bench_supports;
mod control;
mod mcp;

use lumislice_core::{MachineProfile, Printer, PrinterDatabase, PrinterDefaults};
use lumislice_fileformats::{output::OutputFormat, profile};
use lumislice_workflow::headless;
use std::env;
use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;

const USAGE: &str =
    "Usage: lumislice <input.stl|input.obj|input.3mf|input.lmsproj> <output> [options]
       lumislice bench-slice <input.stl|input.obj|input.3mf> [printer/geometry options]
       lumislice bench-supports <input.stl|input.obj|input.3mf> [support options]
       lumislice mcp --backend headless [--project path]
       lumislice mcp --backend gui [--endpoint path] [--read-only]
       lumislice control <operation> [JSON arguments] [--backend headless|gui] [--project path]
                       [--endpoint path] [--read-only] [--wait-ms n] [--approve] [--json]

Options:
  --layer-height <mm>     Layer height (default: 0.05)
  --exposure <seconds>    Normal layer exposure (default: 2.5)
  --bottom-exposure <s>   Bottom layer exposure (default: 30)
  --bottom-layers <n>     Number of bottom layers (default: 5)
  --anti-alias-level <n>  Grayscale AA sampling level, 1-16 (default: 1)
  --slicer <backend>      Slicer backend: auto, cpu, or gpu (default: auto)
  --blur-level <n>        Layer blur radius, 0-16 (default: 0)
  --xy-compensation <mm>  Positive shrinks and negative expands layers, -10 to 10
  --morphology <mode>     none, erode, or dilate (default: none)
  --morphology-radius <n> Morphology radius in pixels, 0-16 (default: 0)
  --transition-layers <n> Bottom-to-normal transition layer count
  --variable-layer <n:mm> Use a new layer height starting at layer n
  --layer-exposure <n:s>  Override exposure for one layer
  --layer-pwm <n:1-255>   Override light PWM for one layer
  --light-pwm <1-255>     Normal-layer light PWM (default: 255)
  --bottom-light-pwm <n>  Bottom-layer light PWM (default: 255)
  --rest-before-lift <s>  Rest after exposure, before lifting
  --rest-after-lift <s>   Rest after lifting, before retracting
  --lift-height-2 <mm>    Second-stage lift distance
  --lift-speed-2 <mm/min> Second-stage lift speed
  --retract-height-2 <mm> Second-stage retract distance
  --retract-speed-2 <mm/min>
                          Second-stage retract speed
  --resin <id>            Built-in or custom resin profile
  --resin-density <g/ml>  Resin density (default: 1.1)
  --resin-cost-per-kg <n> Resin price per kilogram (default: 30)
  --resolution-x <px>     Display width (default: 2560)
  --resolution-y <px>     Display height (default: 1440)
  --display-mm-x <mm>     Physical display width (default: 120.96)
  --display-mm-y <mm>     Physical display height (default: 68.04)
  --machine-z <mm>        Maximum build height (default: 160)
  --printer <model>       Fill machine geometry, print defaults, and output format
  --printer-file <path>   Read a machine profile from a .ctb or .cbddlp file
  --hollow                Hollow the model before slicing
  --wall-thickness <mm>   Hollow wall thickness (default: 2.0)
  --drain-hole-diameter <mm>
                          Vertical drain-hole diameter (default: 5.0)
  --infill-density <%>    Lattice density when hollowing; 0 leaves it empty (default: 0)
  --orientation-objective <objective>
                          Auto-orient: balanced, support_area, minimum_height,
                          minimum_cross_section, protected_face, weighted, support_aware
  --supports <light|medium|heavy>
                          Add supports before slicing
  --support-structure <pillars|branches|tree>
                          Support network style (default: pillars)
  --support-overhang-angle <degrees>
                          Support downward faces within this angle from vertical, 0-90
  --crosslinks            Connect neighboring advanced support trunks
  --list-printers [vendor]
                          List printer vendor, model, and id
  --format <suffix>        Declared output format (default: printer profile or ctb)
  --encryption-material <path>
                          Optional 52-byte key/IV/layer-seed override for
                          ctb-encrypted; UVtools-compatible derivation is default
  --version               Print application version
  -h, --help              Show this help";

#[derive(Debug)]
struct Config {
    input: PathBuf,
    output: PathBuf,
    layer_height: f32,
    exposure: f32,
    bottom_exposure: f32,
    bottom_layers: u32,
    anti_alias_level: u32,
    resin_density_g_ml: f32,
    resin_cost_per_kg: f32,
    resolution_x: u32,
    resolution_y: u32,
    display_mm_x: f32,
    display_mm_y: f32,
    machine_z: f32,
    lift_height_mm: f32,
    lift_speed_mm_min: f32,
    retract_speed_mm_min: f32,
    light_off_delay_s: f32,
    machine_name: String,
    hollow: bool,
    wall_thickness_mm: f32,
    drain_holes: bool,
    drain_hole_diameter_mm: f32,
    infill_density_percent: f32,
    orientation: Option<lumislice_workflow::orient::OrientationObjective>,
    supports: Option<lumislice_supports::SupportLevel>,
    support_structure: lumislice_supports::SupportStructure,
    support_overhang_angle_degrees: Option<f32>,
    crosslinks: bool,
    format: OutputFormat,
    encryption_material: Option<PathBuf>,
    printer: Option<Printer>,
    imported_machine: Option<MachineProfile>,
    resin: Option<String>,
    advanced: headless::SettingsOverrides,
    explicit: headless::SettingsOverrides,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            input: PathBuf::new(),
            output: PathBuf::new(),
            layer_height: 0.05,
            exposure: 2.5,
            bottom_exposure: 30.0,
            bottom_layers: 5,
            anti_alias_level: 1,
            resin_density_g_ml: 1.1,
            resin_cost_per_kg: 30.0,
            resolution_x: 2560,
            resolution_y: 1440,
            display_mm_x: 120.96,
            display_mm_y: 68.04,
            machine_z: 160.0,
            lift_height_mm: 6.0,
            lift_speed_mm_min: 60.0,
            retract_speed_mm_min: 150.0,
            light_off_delay_s: 0.5,
            machine_name: "Lumislice CLI".into(),
            hollow: false,
            wall_thickness_mm: 2.0,
            drain_holes: false,
            drain_hole_diameter_mm: 5.0,
            infill_density_percent: 0.0,
            orientation: None,
            supports: None,
            support_structure: lumislice_supports::SupportStructure::Pillars,
            support_overhang_angle_degrees: None,
            crosslinks: false,
            format: OutputFormat::Ctb,
            encryption_material: None,
            printer: None,
            imported_machine: None,
            resin: None,
            advanced: headless::SettingsOverrides::default(),
            explicit: headless::SettingsOverrides::default(),
        }
    }
}

#[derive(Default)]
struct ArgumentOverrides {
    printer: Option<String>,
    printer_file: Option<PathBuf>,
    layer_height: Option<f32>,
    exposure: Option<f32>,
    bottom_exposure: Option<f32>,
    bottom_layers: Option<u32>,
    anti_alias_level: Option<u32>,
    resin_density_g_ml: Option<f32>,
    resin_cost_per_kg: Option<f32>,
    resolution_x: Option<u32>,
    resolution_y: Option<u32>,
    display_mm_x: Option<f32>,
    display_mm_y: Option<f32>,
    machine_z: Option<f32>,
    hollow: bool,
    wall_thickness_mm: Option<f32>,
    drain_holes: bool,
    drain_hole_diameter_mm: Option<f32>,
    infill_density_percent: Option<f32>,
    orientation: Option<lumislice_workflow::orient::OrientationObjective>,
    supports: Option<lumislice_supports::SupportLevel>,
    support_structure: Option<lumislice_supports::SupportStructure>,
    support_overhang_angle_degrees: Option<f32>,
    crosslinks: bool,
    format: Option<OutputFormat>,
    encryption_material: Option<PathBuf>,
    resin: Option<String>,
    advanced: headless::SettingsOverrides,
}

fn main() {
    let mut arguments = env::args().skip(1);
    let control_json = arguments.next().as_deref() == Some("control")
        && arguments.any(|argument| argument == "--json");
    if let Err(error) = run() {
        if control_json {
            eprintln!(
                "{}",
                serde_json::json!({"ok": false, "error": {"message": error.to_string()}})
            );
        } else {
            eprintln!("error: {error}");
        }
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = env::args().skip(1).collect();
    if arguments
        .first()
        .is_some_and(|argument| argument == "bench-slice")
    {
        return bench::run(&arguments[1..]).map_err(|error| io::Error::other(error).into());
    }
    if arguments
        .first()
        .is_some_and(|argument| argument == "bench-supports")
    {
        return bench_supports::run(&arguments[1..])
            .map_err(|error| io::Error::other(error).into());
    }
    if arguments.first().is_some_and(|argument| argument == "mcp") {
        return mcp::run(&arguments[1..]).map_err(|error| io::Error::other(error).into());
    }
    if arguments
        .first()
        .is_some_and(|argument| argument == "control")
    {
        return control::run(&arguments[1..]).map_err(|error| io::Error::other(error).into());
    }
    if arguments
        .first()
        .is_some_and(|argument| argument == "--version")
    {
        println!("lumislice {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if arguments
        .first()
        .is_some_and(|argument| argument == "--list-printers")
    {
        if arguments.len() > 2 {
            return Err(invalid_input("--list-printers accepts at most one vendor").into());
        }
        list_printers(arguments.get(1))?;
        return Ok(());
    }
    let config = match parse_args(arguments).map_err(invalid_input)? {
        Some(config) => config,
        None => {
            println!("{USAGE}");
            return Ok(());
        }
    };

    run_shared(config).map_err(|error| io::Error::other(error).into())
}

fn run_shared(config: Config) -> Result<(), String> {
    let mut printer = match (config.printer, config.imported_machine) {
        (Some(printer), _) => printer,
        (None, Some(machine)) => printer_from_machine(machine),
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
    };
    printer.resolution_x = config.resolution_x;
    printer.resolution_y = config.resolution_y;
    printer.display_mm_x = config.display_mm_x;
    printer.display_mm_y = config.display_mm_y;
    printer.build_height_mm = config.machine_z;
    let resin_selected = config.resin.is_some();
    let mut settings = config.advanced;
    settings.exposure_s = if resin_selected {
        config.explicit.exposure_s
    } else {
        Some(config.exposure)
    };
    settings.bottom_exposure_s = if resin_selected {
        config.explicit.bottom_exposure_s
    } else {
        Some(config.bottom_exposure)
    };
    settings.bottom_layers = Some(config.bottom_layers);
    settings.anti_alias_level = Some(config.anti_alias_level);
    settings.resin_density_g_ml = if resin_selected {
        config.explicit.resin_density_g_ml
    } else {
        Some(config.resin_density_g_ml)
    };
    settings.resin_cost_per_kg = if resin_selected {
        config.explicit.resin_cost_per_kg
    } else {
        Some(config.resin_cost_per_kg)
    };
    if !resin_selected {
        settings.lift_height_mm = Some(config.lift_height_mm);
        settings.lift_speed_mm_min = Some(config.lift_speed_mm_min);
        settings.retract_speed_mm_min = Some(config.retract_speed_mm_min);
        settings.light_off_delay_s = Some(config.light_off_delay_s);
    }
    let mut orientation = lumislice_workflow::orient::OrientationSettings::default();
    if let Some(objective) = config.orientation {
        orientation.objective = objective;
    }
    let shared = headless::Config {
        models: vec![config.input],
        printer: config.machine_name,
        lay_flat: true,
        auto_orient: config.orientation.is_some(),
        orientation,
        supports: config.supports,
        support_structure: Some(config.support_structure),
        support_overhang_angle_degrees: config.support_overhang_angle_degrees,
        crosslinks: config.crosslinks,
        hollow: config.hollow,
        drain: config.drain_holes,
        slice: true,
        export: Some(config.output),
        layer_height_mm: Some(config.layer_height),
        wall_thickness_mm: Some(config.wall_thickness_mm),
        infill_density_percent: config.infill_density_percent,
        drain_diameter_mm: Some(config.drain_hole_diameter_mm),
        resin: config.resin,
        format: Some(config.format),
        encryption_material: config.encryption_material,
        settings,
        ..headless::Config::default()
    };
    let report = headless::run_with_printer(&shared, &printer)?;
    headless::print_report(&report);
    Ok(())
}

fn printer_from_machine(machine: MachineProfile) -> Printer {
    Printer {
        id: "imported-printer".into(),
        vendor: "Imported".into(),
        model: machine.name,
        resolution_x: machine.resolution.0,
        resolution_y: machine.resolution.1,
        display_mm_x: machine.display_mm.0,
        display_mm_y: machine.display_mm.1,
        build_height_mm: machine.build_height_mm,
        mirror: machine.mirror,
        file_format: machine.file_format,
        format_version: machine.format_version,
        encryption_required: machine.encryption_required,
        format_note: "Imported sliced-file machine profile".into(),
        source: "user".into(),
        source_url: None,
        note: None,
        defaults: machine.defaults,
    }
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Option<Config>, String> {
    let mut overrides = ArgumentOverrides::default();
    let mut positional = Vec::new();
    let mut args = args.into_iter();
    let mut options = true;

    while let Some(argument) = args.next() {
        if options && matches!(argument.as_str(), "-h" | "--help") {
            return Ok(None);
        }
        if options && argument == "--" {
            options = false;
            continue;
        }
        if options && argument == "--hollow" {
            overrides.hollow = true;
            continue;
        }
        if options && argument == "--crosslinks" {
            overrides.crosslinks = true;
            continue;
        }
        if options && argument.starts_with("--") {
            let (name, inline_value) = argument
                .split_once('=')
                .map_or((argument.as_str(), None), |(name, value)| {
                    (name, Some(value))
                });
            let value = match inline_value {
                Some(value) => value.to_owned(),
                None => args
                    .next()
                    .ok_or_else(|| format!("missing value for {name}"))?,
            };
            match name {
                "--layer-height" => overrides.layer_height = Some(positive_f32(name, &value)?),
                "--exposure" => overrides.exposure = Some(positive_f32(name, &value)?),
                "--bottom-exposure" => {
                    overrides.bottom_exposure = Some(positive_f32(name, &value)?)
                }
                "--bottom-layers" => overrides.bottom_layers = Some(parse_value(name, &value)?),
                "--anti-alias-level" => {
                    let level = positive_u32(name, &value)?;
                    if level > 16 {
                        return Err(format!("{name} must be between 1 and 16"));
                    }
                    overrides.anti_alias_level = Some(level);
                }
                "--blur-level" => overrides.advanced.blur_level = Some(parse_value(name, &value)?),
                "--slicer" => {
                    overrides.advanced.slicer_backend =
                        Some(value.parse().map_err(|error: String| {
                            format!("{name} requires auto, cpu, or gpu: {error}")
                        })?)
                }
                "--xy-compensation" => {
                    overrides.advanced.xy_compensation_mm = Some(parse_value(name, &value)?)
                }
                "--morphology" => {
                    overrides.advanced.morphology = Some(match value.as_str() {
                        "none" => lumislice_workflow::print_settings::MorphologyOperation::None,
                        "erode" => lumislice_workflow::print_settings::MorphologyOperation::Erode,
                        "dilate" => lumislice_workflow::print_settings::MorphologyOperation::Dilate,
                        _ => return Err(format!("{name} requires none, erode, or dilate")),
                    });
                }
                "--morphology-radius" => {
                    overrides.advanced.morphology_radius_px = Some(parse_value(name, &value)?)
                }
                "--transition-layers" => {
                    overrides.advanced.transition_layers = Some(parse_value(name, &value)?)
                }
                "--lift-height" => {
                    overrides.advanced.lift_height_mm = Some(nonnegative_f32(name, &value)?)
                }
                "--lift-speed" => {
                    overrides.advanced.lift_speed_mm_min = Some(nonnegative_f32(name, &value)?)
                }
                "--retract-speed" => {
                    overrides.advanced.retract_speed_mm_min = Some(nonnegative_f32(name, &value)?)
                }
                "--light-off-delay" => {
                    overrides.advanced.light_off_delay_s = Some(nonnegative_f32(name, &value)?)
                }
                "--light-pwm" => overrides.advanced.light_pwm = Some(parse_value(name, &value)?),
                "--bottom-light-pwm" => {
                    overrides.advanced.bottom_light_pwm = Some(parse_value(name, &value)?)
                }
                "--rest-before-lift" => {
                    overrides.advanced.rest_before_lift_s = Some(nonnegative_f32(name, &value)?)
                }
                "--rest-after-lift" => {
                    overrides.advanced.rest_after_lift_s = Some(nonnegative_f32(name, &value)?)
                }
                "--lift-height-2" => {
                    overrides.advanced.lift_height_2_mm = Some(nonnegative_f32(name, &value)?)
                }
                "--lift-speed-2" => {
                    overrides.advanced.lift_speed_2_mm_min = Some(nonnegative_f32(name, &value)?)
                }
                "--retract-height-2" => {
                    overrides.advanced.retract_height_2_mm = Some(nonnegative_f32(name, &value)?)
                }
                "--retract-speed-2" => {
                    overrides.advanced.retract_speed_2_mm_min = Some(nonnegative_f32(name, &value)?)
                }
                "--variable-layer" => {
                    let (layer, height) = layer_value(name, &value)?;
                    overrides.advanced.variable_layers.push(
                        lumislice_workflow::print_settings::VariableLayerHeight {
                            from_layer: layer,
                            layer_height_mm: positive_f32(name, height)?,
                        },
                    );
                }
                "--layer-exposure" | "--layer-pwm" => {
                    let (layer, raw) = layer_value(name, &value)?;
                    let edit = overrides
                        .advanced
                        .layer_edits
                        .iter_mut()
                        .find(|edit| edit.layer == layer);
                    if name == "--layer-exposure" {
                        let exposure = positive_f32(name, raw)?;
                        if let Some(edit) = edit {
                            edit.exposure_s = Some(exposure);
                        } else {
                            overrides.advanced.layer_edits.push(
                                lumislice_workflow::print_settings::LayerEdit {
                                    layer,
                                    exposure_s: Some(exposure),
                                    light_pwm: None,
                                },
                            );
                        }
                    } else {
                        let pwm = parse_value(name, raw)?;
                        if let Some(edit) = edit {
                            edit.light_pwm = Some(pwm);
                        } else {
                            overrides.advanced.layer_edits.push(
                                lumislice_workflow::print_settings::LayerEdit {
                                    layer,
                                    exposure_s: None,
                                    light_pwm: Some(pwm),
                                },
                            );
                        }
                    }
                }
                "--resin" => overrides.resin = Some(value),
                "--resin-density" => {
                    overrides.resin_density_g_ml = Some(positive_f32(name, &value)?)
                }
                "--resin-cost-per-kg" => {
                    overrides.resin_cost_per_kg = Some(positive_f32(name, &value)?)
                }
                "--resolution-x" => overrides.resolution_x = Some(positive_u32(name, &value)?),
                "--resolution-y" => overrides.resolution_y = Some(positive_u32(name, &value)?),
                "--display-mm-x" => overrides.display_mm_x = Some(positive_f32(name, &value)?),
                "--display-mm-y" => overrides.display_mm_y = Some(positive_f32(name, &value)?),
                "--machine-z" => overrides.machine_z = Some(positive_f32(name, &value)?),
                "--wall-thickness" => {
                    overrides.wall_thickness_mm = Some(positive_f32(name, &value)?)
                }
                "--drain-hole-diameter" => {
                    overrides.drain_holes = true;
                    overrides.drain_hole_diameter_mm = Some(positive_f32(name, &value)?);
                }
                "--infill-density" => {
                    overrides.infill_density_percent = Some(percentage_f32(name, &value)?)
                }
                "--orientation-objective" => {
                    overrides.orientation = Some(value.parse()?);
                }
                "--supports" => {
                    overrides.supports = Some(
                        value
                            .parse()
                            .map_err(|error: lumislice_core::Error| error.to_string())?,
                    );
                }
                "--support-structure" => {
                    overrides.support_structure = Some(
                        value
                            .parse()
                            .map_err(|error: lumislice_core::Error| error.to_string())?,
                    );
                }
                "--support-overhang-angle" => {
                    let angle = value
                        .parse::<f32>()
                        .map_err(|_| "--support-overhang-angle requires a number".to_owned())?;
                    if !angle.is_finite() || !(0.0..90.0).contains(&angle) {
                        return Err(
                            "--support-overhang-angle must be between 0 and 90 degrees".into()
                        );
                    }
                    overrides.support_overhang_angle_degrees = Some(angle);
                }
                "--printer" => overrides.printer = Some(value),
                "--printer-file" => overrides.printer_file = Some(PathBuf::from(value)),
                "--format" => {
                    if value.is_empty() {
                        return Err("--format requires a non-empty output suffix".into());
                    }
                    overrides.format = Some(OutputFormat::parse(&value));
                }
                "--encryption-material" => {
                    overrides.encryption_material = Some(PathBuf::from(value));
                }
                _ => return Err(format!("unknown option: {name}\n\n{USAGE}")),
            }
        } else {
            positional.push(argument);
        }
    }

    if positional.len() != 2 {
        return Err(format!("expected an input STL and output path\n\n{USAGE}"));
    }
    let mut config = Config {
        input: PathBuf::from(&positional[0]),
        output: PathBuf::from(&positional[1]),
        ..Config::default()
    };
    resolve_profiles(&mut config, overrides)?;
    Ok(Some(config))
}

fn resolve_profiles(config: &mut Config, overrides: ArgumentOverrides) -> Result<(), String> {
    let explicit = headless::SettingsOverrides {
        exposure_s: overrides.exposure,
        bottom_exposure_s: overrides.bottom_exposure,
        bottom_layers: overrides.bottom_layers,
        anti_alias_level: overrides.anti_alias_level,
        resin_density_g_ml: overrides.resin_density_g_ml,
        resin_cost_per_kg: overrides.resin_cost_per_kg,
        ..headless::SettingsOverrides::default()
    };
    if overrides.printer.is_some() && overrides.printer_file.is_some() {
        return Err("--printer and --printer-file cannot be used together".into());
    }
    let mut profile = None;
    let mut machine_name = None;
    if let Some(query) = &overrides.printer {
        let database = lumislice_workflow::custom_printer::database_with_custom()?;
        let printer = database.lookup(query).map_err(|error| error.to_string())?;
        profile = Some(printer.machine_profile());
        machine_name = Some(printer.full_name());
        config.printer = Some(printer.clone());
    } else if let Some(path) = &overrides.printer_file {
        let bytes = fs::read(path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        profile = Some(profile::read_machine_profile(&bytes).map_err(|error| error.to_string())?);
        machine_name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned());
        config.imported_machine = profile.clone();
    }

    if let Some(profile) = &profile {
        apply_profile(config, profile);
        config.format = match overrides.format {
            Some(format) => format,
            None => output_format_for_profile(profile)?,
        };
    } else if let Some(format) = overrides.format {
        config.format = format;
    }
    if let Some(machine_name) = machine_name {
        config.machine_name = machine_name;
    }

    if let Some(value) = overrides.layer_height {
        config.layer_height = value;
    }
    if let Some(value) = overrides.exposure {
        config.exposure = value;
    }
    if let Some(value) = overrides.bottom_exposure {
        config.bottom_exposure = value;
    }
    if let Some(value) = overrides.bottom_layers {
        config.bottom_layers = value;
    }
    if let Some(value) = overrides.anti_alias_level {
        config.anti_alias_level = value;
    }
    if let Some(value) = overrides.resin_density_g_ml {
        config.resin_density_g_ml = value;
    }
    if let Some(value) = overrides.resin_cost_per_kg {
        config.resin_cost_per_kg = value;
    }
    if let Some(value) = overrides.resolution_x {
        config.resolution_x = value;
    }
    if let Some(value) = overrides.resolution_y {
        config.resolution_y = value;
    }
    if let Some(value) = overrides.display_mm_x {
        config.display_mm_x = value;
    }
    if let Some(value) = overrides.display_mm_y {
        config.display_mm_y = value;
    }
    if let Some(value) = overrides.machine_z {
        config.machine_z = value;
    }
    if overrides.hollow {
        config.hollow = true;
    }
    if let Some(value) = overrides.wall_thickness_mm {
        config.wall_thickness_mm = value;
    }
    if overrides.drain_holes {
        config.drain_holes = true;
    }
    if let Some(value) = overrides.drain_hole_diameter_mm {
        config.drain_hole_diameter_mm = value;
    }
    if let Some(value) = overrides.infill_density_percent {
        config.infill_density_percent = value;
    }
    config.orientation = overrides.orientation;
    if overrides.supports.is_some() {
        config.supports = overrides.supports;
    }
    if let Some(value) = overrides.support_structure {
        config.support_structure = value;
    }
    if overrides.support_overhang_angle_degrees.is_some() {
        config.support_overhang_angle_degrees = overrides.support_overhang_angle_degrees;
    }
    if overrides.crosslinks {
        config.crosslinks = true;
    }
    if overrides.encryption_material.is_some() {
        config.encryption_material = overrides.encryption_material;
    }
    config.resin = overrides.resin;
    config.advanced = overrides.advanced;
    config.explicit = explicit;
    Ok(())
}

fn apply_profile(config: &mut Config, profile: &MachineProfile) {
    config.resolution_x = profile.resolution.0;
    config.resolution_y = profile.resolution.1;
    config.display_mm_x = profile.display_mm.0;
    config.display_mm_y = profile.display_mm.1;
    config.machine_z = profile.build_height_mm;
    apply_defaults(config, &profile.defaults);
}

fn apply_defaults(config: &mut Config, defaults: &PrinterDefaults) {
    if let Some(value) = defaults.default_layer_height_mm {
        config.layer_height = value;
    }
    if let Some(value) = defaults.default_exposure_s {
        config.exposure = value;
    }
    if let Some(value) = defaults.default_bottom_exposure_s {
        config.bottom_exposure = value;
    }
    if let Some(value) = defaults.default_bottom_layers {
        config.bottom_layers = value;
    }
    if let Some(value) = defaults.default_lift_height_mm {
        config.lift_height_mm = value;
    }
    if let Some(value) = defaults.default_lift_speed_mm_min {
        config.lift_speed_mm_min = value;
    }
    if let Some(value) = defaults.default_retract_speed_mm_min {
        config.retract_speed_mm_min = value;
    }
    if let Some(value) = defaults.default_light_off_delay_s {
        config.light_off_delay_s = value;
    }
    if let Some(value) = defaults.default_resin_density_g_ml {
        config.resin_density_g_ml = value;
    }
    if let Some(value) = defaults.default_resin_cost_per_kg {
        config.resin_cost_per_kg = value;
    }
}

fn output_format_for_profile(profile: &MachineProfile) -> Result<OutputFormat, String> {
    let format = OutputFormat::from_profile(profile);
    format
        .ensure_supported()
        .map_err(|error| error.to_string())?;
    Ok(format)
}

fn list_printers(vendor: Option<&String>) -> Result<(), Box<dyn Error>> {
    let database = PrinterDatabase::built_in()?;
    let mut printers: Vec<_> = match vendor {
        Some(vendor) => database.by_vendor(vendor).collect(),
        None => database.printers().iter().collect(),
    };
    printers.sort_by(|left, right| {
        left.vendor
            .cmp(&right.vendor)
            .then_with(|| left.model.cmp(&right.model))
            .then_with(|| left.id.cmp(&right.id))
    });
    if printers.is_empty() {
        let mut vendors: Vec<_> = database
            .printers()
            .iter()
            .map(|printer| printer.vendor.as_str())
            .collect();
        vendors.sort_unstable();
        vendors.dedup();
        return Err(invalid_input(format!(
            "unknown printer vendor; available vendors: {}",
            vendors.join(", ")
        ))
        .into());
    }
    for printer in printers {
        println!("{}\t{}\t{}", printer.vendor, printer.model, printer.id);
    }
    Ok(())
}

fn parse_value<T>(name: &str, value: &str) -> Result<T, String>
where
    T: std::str::FromStr,
{
    value
        .parse()
        .map_err(|_| format!("invalid value for {name}: {value}"))
}

fn positive_f32(name: &str, value: &str) -> Result<f32, String> {
    let value: f32 = parse_value(name, value)?;
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(format!("{name} must be a finite number greater than zero"))
    }
}

fn nonnegative_f32(name: &str, value: &str) -> Result<f32, String> {
    let value: f32 = parse_value(name, value)?;
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(format!("{name} must be a finite non-negative number"))
    }
}

fn layer_value<'a>(name: &str, value: &'a str) -> Result<(u32, &'a str), String> {
    let (layer, value) = value
        .split_once(':')
        .ok_or_else(|| format!("{name} requires layer:value"))?;
    let layer = positive_u32(name, layer)?;
    if value.is_empty() {
        return Err(format!("{name} requires layer:value"));
    }
    Ok((layer, value))
}

fn percentage_f32(name: &str, value: &str) -> Result<f32, String> {
    let value: f32 = parse_value(name, value)?;
    if value.is_finite() && (0.0..=100.0).contains(&value) {
        Ok(value)
    } else {
        Err(format!("{name} must be between 0 and 100"))
    }
}

fn positive_u32(name: &str, value: &str) -> Result<u32, String> {
    let value: u32 = parse_value(name, value)?;
    if value > 0 {
        Ok(value)
    } else {
        Err(format!("{name} must be greater than zero"))
    }
}

fn invalid_input(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_defaults_and_all_options() {
        let defaults = parse_args(["in.stl".into(), "out.ctb".into()])
            .unwrap()
            .unwrap();
        assert_eq!(defaults.layer_height, 0.05);
        assert_eq!(defaults.format, OutputFormat::Ctb);

        let configured = parse_args([
            "in.stl".into(),
            "out.cbddlp".into(),
            "--layer-height=0.1".into(),
            "--exposure".into(),
            "3".into(),
            "--bottom-exposure".into(),
            "25".into(),
            "--bottom-layers".into(),
            "4".into(),
            "--anti-alias-level".into(),
            "4".into(),
            "--resin-density".into(),
            "1.2".into(),
            "--resin-cost-per-kg".into(),
            "35".into(),
            "--resolution-x".into(),
            "64".into(),
            "--resolution-y".into(),
            "32".into(),
            "--display-mm-x".into(),
            "16".into(),
            "--display-mm-y".into(),
            "8".into(),
            "--machine-z".into(),
            "20".into(),
            "--format".into(),
            "cbddlp".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(configured.layer_height, 0.1);
        assert_eq!(configured.exposure, 3.0);
        assert_eq!(configured.bottom_exposure, 25.0);
        assert_eq!(configured.bottom_layers, 4);
        assert_eq!(configured.anti_alias_level, 4);
        assert_eq!(configured.resin_density_g_ml, 1.2);
        assert_eq!(configured.resin_cost_per_kg, 35.0);
        assert_eq!(configured.resolution_x, 64);
        assert_eq!(configured.resolution_y, 32);
        assert_eq!(configured.display_mm_x, 16.0);
        assert_eq!(configured.display_mm_y, 8.0);
        assert_eq!(configured.machine_z, 20.0);
        assert_eq!(configured.format, OutputFormat::Cbddlp);
    }

    #[test]
    fn encrypted_ctb_uses_self_contained_default() {
        let configured = parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--format".into(),
            "ctb-encrypted".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(configured.format, OutputFormat::CtbEncrypted);
        assert_eq!(configured.encryption_material, None);
    }

    #[test]
    fn printer_profile_fills_defaults_and_explicit_flags_win() {
        let configured = parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--resolution-x".into(),
            "64".into(),
            "--printer".into(),
            "ELEGOO_mars 2".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(configured.resolution_x, 64);
        assert_eq!(configured.resolution_y, 2560);
        assert_eq!(configured.display_mm_x, 82.62);
        assert_eq!(configured.display_mm_y, 130.56);
        assert_eq!(configured.machine_z, 150.0);
        assert_eq!(configured.exposure, 2.5);
        assert_eq!(configured.bottom_exposure, 35.0);
        assert_eq!(configured.lift_height_mm, 5.0);
        assert_eq!(configured.format, OutputFormat::CtbEncrypted);
        assert_eq!(configured.machine_name, "Elegoo Mars 2");

        let configured = parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--printer".into(),
            "Elegoo Mars 2".into(),
            "--format".into(),
            "ctb".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(configured.format, OutputFormat::Ctb);

        let compatible = parse_args([
            "in.stl".into(),
            "out.cbddlp".into(),
            "--printer".into(),
            "Elegoo Mars".into(),
            "--format".into(),
            "cbddlp".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(compatible.format, OutputFormat::Cbddlp);
    }

    #[test]
    fn native_format_accepts_registered_writers_and_blocks_unimplemented() {
        let native = parse_args([
            "in.stl".into(),
            "out.pm5".into(),
            "--printer".into(),
            "Anycubic Photon Mono M5".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(native.format, OutputFormat::AnycubicBinary("pm5"));

        let native = parse_args([
            "in.stl".into(),
            "out.crmaslice".into(),
            "--printer".into(),
            "Carima DM400".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(native.format, OutputFormat::Crmaslice);

        let error = parse_args([
            "in.stl".into(),
            "out.cxline".into(),
            "--printer".into(),
            "PioNext D158".into(),
        ])
        .unwrap_err();
        assert!(error.contains(".cxline"));

        let configured = parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--printer".into(),
            "Anycubic Photon Mono M5".into(),
            "--format".into(),
            "ctb".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(configured.format, OutputFormat::Ctb);
    }

    #[test]
    fn parses_slicer_backend() {
        let config = parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--slicer".into(),
            "gpu".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(
            config.advanced.slicer_backend,
            Some(lumislice_slice::SlicerBackend::Gpu)
        );
        let error = parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--slicer".into(),
            "software".into(),
        ]);
        assert!(error.is_err());
    }

    #[test]
    fn hollowing_options_are_parsed() {
        let configured = parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--hollow".into(),
            "--wall-thickness".into(),
            "2.5".into(),
            "--drain-hole-diameter".into(),
            "4".into(),
            "--infill-density".into(),
            "35".into(),
            "--supports".into(),
            "medium".into(),
        ])
        .unwrap()
        .unwrap();
        assert!(configured.hollow);
        assert!(configured.drain_holes);
        assert_eq!(configured.wall_thickness_mm, 2.5);
        assert_eq!(configured.drain_hole_diameter_mm, 4.0);
        assert_eq!(configured.infill_density_percent, 35.0);

        let default_hollow = parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--hollow".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(default_hollow.infill_density_percent, 0.0);

        let explicit_30 = parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--hollow".into(),
            "--infill-density".into(),
            "30".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(explicit_30.infill_density_percent, 30.0);
        assert_eq!(
            configured.supports,
            Some(lumislice_supports::SupportLevel::Medium)
        );
    }

    #[test]
    fn support_aware_orientation_objective_is_parsed() {
        let config = parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--orientation-objective".into(),
            "support-aware".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(
            config.orientation,
            Some(lumislice_workflow::orient::OrientationObjective::SupportAware)
        );
        assert!(parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--orientation-objective".into(),
            "invalid".into(),
        ])
        .is_err());
    }

    #[test]
    fn advanced_support_options_are_parsed() {
        let configured = parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--supports".into(),
            "medium".into(),
            "--support-structure".into(),
            "tree".into(),
            "--support-overhang-angle".into(),
            "60".into(),
            "--crosslinks".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(
            configured.support_structure,
            lumislice_supports::SupportStructure::Tree
        );
        assert!(configured.crosslinks);
        assert_eq!(configured.support_overhang_angle_degrees, Some(60.0));
    }

    #[test]
    fn standalone_and_gui_headless_pipelines_produce_equivalent_jobs() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let cli_output = std::env::temp_dir().join(format!(
            "lumislice-cli-equivalent-{}-{unique}.ctb",
            std::process::id()
        ));
        let gui_output = std::env::temp_dir().join(format!(
            "lumislice-gui-equivalent-{}-{unique}.ctb",
            std::process::id()
        ));
        let machine = MachineProfile {
            name: "Equivalent test".into(),
            resolution: (64, 64),
            display_mm: (30.0, 30.0),
            build_height_mm: 20.0,
            mirror: "LCD_mirror".into(),
            file_format: "ctb".into(),
            format_version: Some(5),
            encryption_required: Some(true),
            defaults: PrinterDefaults::default(),
        };
        let mut config = Config {
            input: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl"),
            output: cli_output.clone(),
            layer_height: 0.1,
            exposure: 3.0,
            bottom_exposure: 30.0,
            bottom_layers: 1,
            anti_alias_level: 4,
            resolution_x: 64,
            resolution_y: 64,
            display_mm_x: 30.0,
            display_mm_y: 30.0,
            machine_z: 20.0,
            machine_name: "Equivalent test".into(),
            imported_machine: Some(machine.clone()),
            format: OutputFormat::CtbEncrypted,
            ..Config::default()
        };
        config.advanced.variable_layers.push(
            lumislice_workflow::print_settings::VariableLayerHeight {
                from_layer: 3,
                layer_height_mm: 0.2,
            },
        );
        config
            .advanced
            .layer_edits
            .push(lumislice_workflow::print_settings::LayerEdit {
                layer: 2,
                exposure_s: Some(8.0),
                light_pwm: Some(120),
            });
        config.advanced.light_pwm = Some(220);
        config.advanced.rest_before_lift_s = Some(0.4);
        config.advanced.rest_after_lift_s = Some(0.6);
        config.advanced.lift_height_2_mm = Some(1.5);
        config.advanced.lift_speed_2_mm_min = Some(45.0);

        let mut reference_settings = config.advanced.clone();
        reference_settings.exposure_s = Some(config.exposure);
        reference_settings.bottom_exposure_s = Some(config.bottom_exposure);
        reference_settings.bottom_layers = Some(config.bottom_layers);
        reference_settings.anti_alias_level = Some(config.anti_alias_level);
        reference_settings.resin_density_g_ml = Some(config.resin_density_g_ml);
        reference_settings.resin_cost_per_kg = Some(config.resin_cost_per_kg);
        reference_settings.lift_height_mm = Some(config.lift_height_mm);
        reference_settings.lift_speed_mm_min = Some(config.lift_speed_mm_min);
        reference_settings.retract_speed_mm_min = Some(config.retract_speed_mm_min);
        reference_settings.light_off_delay_s = Some(config.light_off_delay_s);
        let reference = headless::Config {
            models: vec![config.input.clone()],
            printer: config.machine_name.clone(),
            lay_flat: true,
            slice: true,
            export: Some(gui_output.clone()),
            layer_height_mm: Some(config.layer_height),
            wall_thickness_mm: Some(config.wall_thickness_mm),
            drain_diameter_mm: Some(config.drain_hole_diameter_mm),
            format: Some(OutputFormat::CtbEncrypted),
            settings: reference_settings,
            ..headless::Config::default()
        };
        run_shared(config).unwrap();
        headless::run_with_printer(&reference, &printer_from_machine(machine)).unwrap();
        let material =
            lumislice_fileformats::ctb_encrypted::EncryptionMaterial::uvtools_compatible();
        let cli_job = lumislice_fileformats::ctb_encrypted::read(
            &std::fs::read(&cli_output).unwrap(),
            &material,
        )
        .unwrap();
        let gui_job = lumislice_fileformats::ctb_encrypted::read(
            &std::fs::read(&gui_output).unwrap(),
            &material,
        )
        .unwrap();
        std::fs::remove_file(cli_output).unwrap();
        std::fs::remove_file(gui_output).unwrap();
        assert_eq!(cli_job.layers.len(), gui_job.layers.len());
        assert_eq!(cli_job.anti_alias_level, 4);
        for (cli, gui) in cli_job.layers.iter().zip(&gui_job.layers) {
            assert_eq!(cli.z_mm, gui.z_mm);
            assert_eq!(cli.params, gui.params);
            assert_eq!(cli.image.pixels, gui.image.pixels);
        }
        assert_eq!(cli_job.layers[2].z_mm, 0.4);
        assert_eq!(cli_job.layers[1].params.exposure_s, 8.0);
        assert_eq!(cli_job.layers[1].params.light_pwm, 120);
    }

    #[test]
    fn parses_advanced_cli_settings() {
        let config = parse_args([
            "in.obj".into(),
            "out.pm4u".into(),
            "--variable-layer".into(),
            "3:0.1".into(),
            "--layer-exposure".into(),
            "2:7.5".into(),
            "--layer-pwm".into(),
            "2:120".into(),
            "--rest-before-lift".into(),
            "0.4".into(),
            "--xy-compensation".into(),
            "0.05".into(),
            "--morphology".into(),
            "erode".into(),
            "--morphology-radius".into(),
            "2".into(),
            "--format".into(),
            "pm4u".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(config.advanced.variable_layers[0].from_layer, 3);
        assert_eq!(config.advanced.layer_edits[0].exposure_s, Some(7.5));
        assert_eq!(config.advanced.layer_edits[0].light_pwm, Some(120));
        assert_eq!(config.advanced.rest_before_lift_s, Some(0.4));
        assert_eq!(config.advanced.xy_compensation_mm, Some(0.05));
        assert_eq!(
            config.advanced.morphology,
            Some(lumislice_workflow::print_settings::MorphologyOperation::Erode)
        );
        assert_eq!(config.advanced.morphology_radius_px, Some(2));
        assert_eq!(config.format, OutputFormat::Anycubic("pm4u"));
    }

    #[test]
    fn rejects_invalid_arguments() {
        assert!(parse_args(Vec::<String>::new()).is_err());
        assert!(parse_args(["in.stl".into(), "out.ctb".into(), "--bad".into()]).is_err());
        assert!(parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--layer-height".into(),
            "0".into()
        ])
        .is_err());
        assert!(parse_args([
            "in.stl".into(),
            "out.ctb".into(),
            "--anti-alias-level".into(),
            "17".into()
        ])
        .is_err());
    }
}
