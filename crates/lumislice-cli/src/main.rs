use lumislice_core::{
    Layer, LayerParams, MachineProfile, PrintJob, PrinterDatabase, PrinterDefaults,
};
use lumislice_fileformats::{anycubic, cbddlp, ctb, ctb_encrypted, profile};
use lumislice_slice::{rasterize, slice_at_z, stl};
use std::env;
use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const USAGE: &str = "Usage: lumislice <input.stl> <output> [options]

Options:
  --layer-height <mm>     Layer height (default: 0.05)
  --exposure <seconds>    Normal layer exposure (default: 2.5)
  --bottom-exposure <s>   Bottom layer exposure (default: 30)
  --bottom-layers <n>     Number of bottom layers (default: 5)
  --anti-alias-level <n>  CTB anti-alias level, 1-16 (default: 1)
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
  --infill-density <%>    Lattice density when hollowing; 0 leaves it empty (default: 30)
  --supports <light|medium|heavy>
                          Add supports before slicing
  --support-structure <pillars|branches|tree>
                          Support network style (default: pillars)
  --crosslinks            Connect neighboring advanced support trunks
  --list-printers [vendor]
                          List printer vendor, model, and id
  --format <ctb|ctb-encrypted|cbddlp|pm4u|pm7|pm7m|pwsz|pp1|pp1m>
                          Output format (default: printer profile or ctb)
  --encryption-material <path>
                          Optional 52-byte key/IV/layer-seed override for
                          ctb-encrypted; UVtools-compatible derivation is default
  --version               Print application version
  -h, --help              Show this help";

#[derive(Clone, Copy, Debug, PartialEq)]
enum OutputFormat {
    Ctb,
    CtbEncrypted,
    Cbddlp,
    Anycubic(&'static str),
}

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
    supports: Option<lumislice_supports::SupportLevel>,
    support_structure: lumislice_supports::SupportStructure,
    crosslinks: bool,
    format: OutputFormat,
    encryption_material: Option<PathBuf>,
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
            infill_density_percent: 30.0,
            supports: None,
            support_structure: lumislice_supports::SupportStructure::Pillars,
            crosslinks: false,
            format: OutputFormat::Ctb,
            encryption_material: None,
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
    supports: Option<lumislice_supports::SupportLevel>,
    support_structure: Option<lumislice_supports::SupportStructure>,
    crosslinks: bool,
    format: Option<OutputFormat>,
    encryption_material: Option<PathBuf>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = env::args().skip(1).collect();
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

    let mesh = stl::load_stl(&config.input)?;
    let mut mesh = prepare_mesh(mesh, &config)?;
    let (lo, hi) = mesh.bounds();
    let size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    if size[0] > config.display_mm_x || size[1] > config.display_mm_y {
        return Err(invalid_input(format!(
            "model footprint {:.3} x {:.3} mm exceeds build plate {:.3} x {:.3} mm",
            size[0], size[1], config.display_mm_x, config.display_mm_y
        ))
        .into());
    }
    if size[2] > config.machine_z {
        return Err(invalid_input(format!(
            "model height {:.3} mm exceeds machine Z {:.3} mm",
            size[2], config.machine_z
        ))
        .into());
    }

    let offset = [
        config.display_mm_x * 0.5 - (lo[0] + hi[0]) * 0.5,
        config.display_mm_y * 0.5 - (lo[1] + hi[1]) * 0.5,
        -lo[2],
    ];
    for tri in &mut mesh.tris {
        for vertex in tri {
            for axis in 0..3 {
                vertex[axis] += offset[axis];
            }
        }
    }

    let layer_count = (size[2] / config.layer_height).ceil();
    if !layer_count.is_finite() || layer_count <= 0.0 || layer_count > u32::MAX as f32 {
        return Err(invalid_input("model height produces an invalid layer count").into());
    }
    let layer_count = layer_count as u32;

    let normal = LayerParams {
        exposure_s: config.exposure,
        lift_height_mm: config.lift_height_mm,
        lift_speed_mm_min: config.lift_speed_mm_min,
        retract_speed_mm_min: config.retract_speed_mm_min,
        light_off_delay_s: config.light_off_delay_s,
    };
    let bottom = LayerParams {
        exposure_s: config.bottom_exposure,
        ..normal
    };
    let px_per_mm = [
        config.resolution_x as f32 / config.display_mm_x,
        config.resolution_y as f32 / config.display_mm_y,
    ];

    let mut layers = Vec::with_capacity(layer_count as usize);
    for index in 1..=layer_count {
        let z_top = (index as f32 * config.layer_height).min(size[2]);
        let z_bottom = (index - 1) as f32 * config.layer_height;
        let slice_z = (z_bottom + z_top) * 0.5;
        let segments = slice_at_z(&mesh, slice_z);
        let image = rasterize(
            &segments,
            config.resolution_x,
            config.resolution_y,
            [0.0, 0.0],
            px_per_mm,
        );
        layers.push(Layer {
            image,
            z_mm: z_top,
            params: if index <= config.bottom_layers {
                bottom
            } else {
                normal
            },
        });
    }

    let job = PrintJob {
        machine_name: config.machine_name.clone(),
        resolution: (config.resolution_x, config.resolution_y),
        display_mm: (config.display_mm_x, config.display_mm_y),
        machine_z_mm: config.machine_z,
        layer_height_mm: config.layer_height,
        bottom_layers: config.bottom_layers,
        bottom,
        normal,
        transition_layers: 0,
        anti_alias_level: config.anti_alias_level,
        blur_level: 0,
        resin_density_g_ml: config.resin_density_g_ml,
        resin_cost_per_kg: config.resin_cost_per_kg,
        support_volume_ml: 0.0,
        modified_timestamp_minutes: unix_timestamp_minutes()?,
        layers,
    };
    let bytes = match config.format {
        OutputFormat::Ctb => ctb::write(&job)?,
        OutputFormat::CtbEncrypted => {
            let material = match &config.encryption_material {
                Some(path) => {
                    let bytes = fs::read(path)?;
                    ctb_encrypted::EncryptionMaterial::from_bytes(&bytes)?
                }
                None => ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
            };
            ctb_encrypted::write(&job, &material)?
        }
        OutputFormat::Cbddlp => cbddlp::write(&job)?,
        OutputFormat::Anycubic(suffix) => anycubic::write(&job, suffix)?,
    };
    fs::write(&config.output, &bytes)?;

    println!("Printer: {}", config.machine_name);
    println!("Layers: {layer_count}");
    println!("Output size: {} bytes", bytes.len());
    println!("Output: {}", config.output.display());
    Ok(())
}

fn prepare_mesh(
    mut mesh: lumislice_slice::Mesh,
    config: &Config,
) -> Result<lumislice_slice::Mesh, Box<dyn Error>> {
    if mesh.tris.is_empty() {
        return Err(invalid_input("the input mesh has no triangles").into());
    }
    if config.hollow {
        mesh = lumislice_mesh_ops::hollow_with_options(
            &mesh,
            lumislice_mesh_ops::HollowingOptions {
                wall_thickness_mm: config.wall_thickness_mm,
                infill_density_percent: config.infill_density_percent,
                drain: config.drain_holes,
                drain_hole_diameter_mm: config.drain_hole_diameter_mm,
            },
        )?;
    } else if config.drain_holes {
        mesh = lumislice_mesh_ops::drain_holes(&mesh, config.drain_hole_diameter_mm, &[])?;
    }
    if let Some(level) = config.supports {
        if config.support_structure == lumislice_supports::SupportStructure::Pillars
            && !config.crosslinks
        {
            mesh = lumislice_supports::add_supports(&mesh, level)?;
        } else {
            let points: Vec<_> = lumislice_supports::auto_support_points(&mesh, level, 0.05)?
                .into_iter()
                .map(|contact| lumislice_supports::SupportPoint {
                    position: contact.position,
                    level,
                })
                .collect();
            mesh = lumislice_supports::add_advanced_supports_on_platform(
                &mesh,
                &points,
                mesh.bounds().0[2],
                lumislice_supports::AdvancedSupportOptions {
                    structure: config.support_structure,
                    crosslinks: config.crosslinks,
                    ..lumislice_supports::AdvancedSupportOptions::default()
                },
            )?;
        }
    }
    Ok(mesh)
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
                "--printer" => overrides.printer = Some(value),
                "--printer-file" => overrides.printer_file = Some(PathBuf::from(value)),
                "--format" => {
                    overrides.format = Some(match value.as_str() {
                        "ctb" => OutputFormat::Ctb,
                        "ctb-encrypted" => OutputFormat::CtbEncrypted,
                        "cbddlp" => OutputFormat::Cbddlp,
                        "pm4u" => OutputFormat::Anycubic("pm4u"),
                        "pm7" => OutputFormat::Anycubic("pm7"),
                        "pm7m" => OutputFormat::Anycubic("pm7m"),
                        "pwsz" => OutputFormat::Anycubic("pwsz"),
                        "pp1" => OutputFormat::Anycubic("pp1"),
                        "pp1m" => OutputFormat::Anycubic("pp1m"),
                        _ => return Err(format!("unsupported format: {value}")),
                    });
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
    if overrides.printer.is_some() && overrides.printer_file.is_some() {
        return Err("--printer and --printer-file cannot be used together".into());
    }
    let mut profile = None;
    let mut machine_name = None;
    if let Some(query) = &overrides.printer {
        let database = PrinterDatabase::built_in().map_err(|error| error.to_string())?;
        let printer = database.lookup(query).map_err(|error| error.to_string())?;
        profile = Some(printer.machine_profile());
        machine_name = Some(printer.full_name());
    } else if let Some(path) = &overrides.printer_file {
        let bytes = fs::read(path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        profile = Some(profile::read_machine_profile(&bytes).map_err(|error| error.to_string())?);
        machine_name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned());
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
    if overrides.supports.is_some() {
        config.supports = overrides.supports;
    }
    if let Some(value) = overrides.support_structure {
        config.support_structure = value;
    }
    if overrides.crosslinks {
        config.crosslinks = true;
    }
    if overrides.encryption_material.is_some() {
        config.encryption_material = overrides.encryption_material;
    }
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
    match profile.file_format.as_str() {
        "ctb" => {
            if profile.encryption_required == Some(true) || profile.format_version >= Some(5) {
                Ok(OutputFormat::CtbEncrypted)
            } else {
                Ok(OutputFormat::Ctb)
            }
        }
        "cbddlp" => Ok(OutputFormat::Cbddlp),
        "pm4u" => Ok(OutputFormat::Anycubic("pm4u")),
        "pm7" => Ok(OutputFormat::Anycubic("pm7")),
        "pm7m" => Ok(OutputFormat::Anycubic("pm7m")),
        "pwsz" => Ok(OutputFormat::Anycubic("pwsz")),
        "pp1" => Ok(OutputFormat::Anycubic("pp1")),
        "pp1m" => Ok(OutputFormat::Anycubic("pp1m")),
        format => Err(format!(
            "printer uses .{format} output; its binary Anycubic container is not implemented; choose --format ctb, ctb-encrypted, or cbddlp"
        )),
    }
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

fn unix_timestamp_minutes() -> io::Result<u32> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
        .as_secs();
    u32::try_from(seconds / 60)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "timestamp exceeds u32 minutes"))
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
    }

    #[test]
    fn native_format_requires_an_explicit_writable_format() {
        let error = parse_args([
            "in.stl".into(),
            "out.pm5".into(),
            "--printer".into(),
            "Anycubic Photon Mono M5".into(),
        ])
        .unwrap_err();
        assert!(error.contains(".pm5"));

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
        assert_eq!(
            configured.supports,
            Some(lumislice_supports::SupportLevel::Medium)
        );
    }

    #[test]
    fn infill_density_changes_the_actual_slice() {
        let mesh =
            stl::load_stl(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl"))
                .unwrap();
        let config = |density: &str| {
            parse_args([
                "in.stl".into(),
                "out.ctb".into(),
                "--hollow".into(),
                "--infill-density".into(),
                density.into(),
            ])
            .unwrap()
            .unwrap()
        };
        let empty = prepare_mesh(mesh.clone(), &config("0")).unwrap();
        let filled = prepare_mesh(mesh, &config("35")).unwrap();
        let pixels = |mesh: &lumislice_slice::Mesh| {
            rasterize(&slice_at_z(mesh, 5.0), 24, 24, [0.0, 0.0], [2.0, 2.0]).nonzero()
        };
        assert!(pixels(&filled) > pixels(&empty));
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
            "--crosslinks".into(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(
            configured.support_structure,
            lumislice_supports::SupportStructure::Tree
        );
        assert!(configured.crosslinks);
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
