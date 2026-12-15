use crate::engine;
use crate::print_settings::{PrintSettings, ProjectPrintProfile};
use crate::scene::Scene;
use lumislice_core::{Printer, PrinterDatabase, ResinDatabase};
use lumislice_supports::SupportLevel;
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub models: Vec<PathBuf>,
    pub inspect: Option<PathBuf>,
    pub printer: String,
    pub lay_flat: bool,
    pub auto_orient: bool,
    pub supports: Option<SupportLevel>,
    pub hollow: bool,
    pub slice: bool,
    pub export: Option<PathBuf>,
    pub layer_height_mm: Option<f32>,
    pub drain_diameter_mm: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub printer: String,
    pub inspected_format: Option<String>,
    pub models: usize,
    pub support_points: usize,
    pub layers: usize,
    /// Rotation about X and Y chosen by `--auto-orient` (last model).
    pub orientation_deg: Option<[f32; 2]>,
    pub output: Option<(PathBuf, usize)>,
}

pub fn is_headless(args: &[OsString]) -> bool {
    const FLAGS: &[&str] = &[
        "--printer",
        "--lay-flat",
        "--auto-orient",
        "--supports",
        "--hollow",
        "--slice",
        "--export",
        "--layer-height",
        "--drain-hole-diameter",
        "--inspect",
    ];
    args.iter().any(|argument| {
        let argument = argument.to_string_lossy();
        FLAGS.iter().any(|flag| {
            argument
                .strip_prefix(flag)
                .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('='))
        })
    })
}

pub fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Config, String> {
    let args: Vec<OsString> = args.into_iter().collect();
    let mut models = Vec::new();
    let mut inspect = None;
    let mut printer = None;
    let mut lay_flat = false;
    let mut auto_orient = false;
    let mut supports = None;
    let mut hollow = false;
    let mut slice = false;
    let mut export = None;
    let mut layer_height_mm = None;
    let mut drain_diameter_mm = None;
    let mut index = 0;
    while index < args.len() {
        let argument = args[index]
            .to_str()
            .ok_or_else(|| "options must be valid UTF-8".to_owned())?;
        let (name, inline_value) = argument
            .split_once('=')
            .map_or((argument, None), |(name, value)| (name, Some(value)));
        match name {
            "--lay-flat" | "--auto-orient" | "--hollow" | "--slice" => {
                if inline_value.is_some() {
                    return Err(format!("{name} does not take a value"));
                }
                match name {
                    "--lay-flat" => lay_flat = true,
                    "--auto-orient" => auto_orient = true,
                    "--hollow" => hollow = true,
                    "--slice" => slice = true,
                    _ => unreachable!(),
                }
                index += 1;
                continue;
            }
            _ => {}
        }
        let value = match inline_value {
            Some(value) => OsString::from(value),
            None => {
                index += 1;
                args.get(index)
                    .cloned()
                    .ok_or_else(|| format!("missing value for {name}"))?
            }
        };
        match name {
            "--open" => {
                if value.is_empty() {
                    return Err("--open requires a non-empty model path".into());
                }
                models.push(PathBuf::from(value));
            }
            "--inspect" => {
                if value.is_empty() {
                    return Err("--inspect requires a non-empty sliced-file path".into());
                }
                inspect = Some(PathBuf::from(value));
            }
            "--printer" => {
                printer = Some(
                    value
                        .into_string()
                        .map_err(|_| "--printer requires a valid UTF-8 name".to_owned())?,
                );
            }
            "--supports" => {
                let value = value
                    .to_str()
                    .ok_or_else(|| "--supports requires light, medium, or heavy".to_owned())?;
                supports = Some(
                    value
                        .parse()
                        .map_err(|error: lumislice_core::Error| error.to_string())?,
                );
            }
            "--export" => {
                if value.is_empty() {
                    return Err("--export requires a non-empty output path".into());
                }
                export = Some(PathBuf::from(value));
            }
            "--layer-height" | "--drain-hole-diameter" => {
                let number = value
                    .to_str()
                    .ok_or_else(|| format!("{name} requires a number"))?
                    .parse::<f32>()
                    .map_err(|_| format!("{name} requires a number"))?;
                if !number.is_finite() || number <= 0.0 {
                    return Err(format!("{name} must be a finite number greater than zero"));
                }
                if name == "--layer-height" {
                    layer_height_mm = Some(number);
                } else {
                    drain_diameter_mm = Some(number);
                }
            }
            _ => return Err(format!("unknown headless option: {name}")),
        }
        index += 1;
    }
    if inspect.is_some()
        && (!models.is_empty()
            || printer.is_some()
            || lay_flat
            || auto_orient
            || supports.is_some()
            || hollow
            || slice
            || export.is_some()
            || layer_height_mm.is_some()
            || drain_diameter_mm.is_some())
    {
        return Err("--inspect cannot be combined with slicing options".into());
    }
    if inspect.is_none() {
        if models.is_empty() {
            return Err("headless mode requires --open <model>".into());
        }
        if !slice {
            return Err("headless mode requires --slice".into());
        }
    }
    let printer = if inspect.is_some() {
        String::new()
    } else {
        printer
            .filter(|printer| !printer.trim().is_empty())
            .ok_or_else(|| "headless mode requires --printer <id|name>".to_owned())?
    };
    Ok(Config {
        models,
        inspect,
        printer,
        lay_flat,
        auto_orient,
        supports,
        hollow,
        slice,
        export,
        layer_height_mm,
        drain_diameter_mm,
    })
}

pub fn run(config: &Config) -> Result<Report, String> {
    if let Some(path) = &config.inspect {
        let inspected =
            lumislice_fileformats::inspect::read_path(path).map_err(|error| error.to_string())?;
        return Ok(Report {
            printer: inspected.job.machine_name,
            inspected_format: Some(inspected.format),
            models: 0,
            support_points: 0,
            layers: inspected.job.layers.len(),
            orientation_deg: None,
            output: None,
        });
    }
    let database = PrinterDatabase::built_in().map_err(|error| error.to_string())?;
    let printer = database
        .lookup(&config.printer)
        .map_err(|error| error.to_string())?
        .clone();
    run_with_printer(config, &printer)
}

fn run_with_printer(config: &Config, printer: &Printer) -> Result<Report, String> {
    if config.export.is_some() {
        engine::OutputFormat::native(printer)
            .ensure_supported()
            .map_err(|error| error.to_string())?;
    }

    let mut scene = Scene::default();
    let mut project_settings: Option<PrintSettings> = None;
    for path in &config.models {
        if crate::project::is_project_path(path) {
            let loaded = crate::project::load(path)?;
            scene = loaded.scene;
            project_settings = Some(loaded.print_profile.settings().clone());
        } else {
            engine::load_model_into_scene(&mut scene, printer, path.clone())?;
        }
    }
    let mut orientation = None;
    if config.auto_orient {
        let ids: Vec<_> = scene.models().iter().map(|model| model.id).collect();
        for id in ids {
            scene.select(id);
            orientation =
                scene.auto_orient_selected(Some(printer.machine_profile().build_volume_mm()))?;
        }
    }
    if config.lay_flat {
        let ids: Vec<_> = scene.models().iter().map(|model| model.id).collect();
        for id in ids {
            scene.select(id);
            scene.drop_selected_on_plate()?;
        }
    }
    let active = scene
        .selected()
        .ok_or_else(|| "There are no models to process".to_owned())?;
    if config.hollow {
        let model = scene
            .model(active)
            .ok_or_else(|| "The selected model no longer exists".to_owned())?;
        let mesh = engine::hollow_model(
            &model.mesh,
            2.0,
            true,
            config.drain_diameter_mm.unwrap_or(5.0),
        )?;
        if !scene.replace_mesh(active, std::sync::Arc::new(mesh)) {
            return Err("The selected model no longer exists".into());
        }
    }
    if let Some(level) = config.supports {
        let model = scene
            .model(active)
            .ok_or_else(|| "The selected model no longer exists".to_owned())?;
        let layer_height = config
            .layer_height_mm
            .unwrap_or_else(|| startup_layer_height(printer));
        let contacts = engine::automatic_supports(&model.world_mesh(), level, layer_height)?;
        if !scene.regenerate_auto_supports_from_world(active, contacts, level) {
            return Err("The selected model no longer exists".into());
        }
    }

    let resins = ResinDatabase::built_in().map_err(|error| error.to_string())?;
    let resin = resins
        .profiles()
        .iter()
        .find(|resin| resin.matches_printer(printer));
    let profile = ProjectPrintProfile::new(printer, resin);
    let mut settings = project_settings.unwrap_or_else(|| profile.settings().clone());
    if let Some(layer_height) = config.layer_height_mm {
        settings.layer_height_mm = layer_height;
    }
    let job = engine::slice_models(scene.models(), &printer.machine_profile(), &settings)?;
    let output = match &config.export {
        Some(path) => {
            let path = engine::native_export_path(path.clone(), printer);
            let bytes = engine::export_native(&job, printer, &path)?;
            Some((path, bytes))
        }
        None => None,
    };
    Ok(Report {
        printer: printer.full_name(),
        inspected_format: None,
        models: scene.models().len(),
        support_points: scene
            .models()
            .iter()
            .map(|model| model.supports.len())
            .sum(),
        layers: job.layers.len(),
        orientation_deg: orientation.map(|orientation| orientation.rotation_deg),
        output,
    })
}

fn startup_layer_height(printer: &Printer) -> f32 {
    PrintSettings::from_profiles(printer, None).layer_height_mm
}

pub fn print_report(report: &Report) {
    println!("Printer: {}", report.printer);
    if let Some(format) = &report.inspected_format {
        println!("Inspected format: {}", format.to_ascii_uppercase());
    }
    println!("Models: {}", report.models);
    if let Some([x, y]) = report.orientation_deg {
        println!("Orientation: X {x:.1}°, Y {y:.1}°");
    }
    println!("Support points: {}", report.support_points);
    println!("Layers: {}", report.layers);
    if let Some((path, bytes)) = &report.output {
        println!("Output size: {bytes} bytes");
        println!("Output: {}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn output_path(extension: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "lumislice-headless-{}-{unique}.{extension}",
            std::process::id()
        ))
    }

    fn small_printer() -> Printer {
        let database = PrinterDatabase::built_in().unwrap();
        let mut printer = database.get("elegoo-mars-3-pro").unwrap().clone();
        printer.resolution_x = 64;
        printer.resolution_y = 64;
        printer.display_mm_x = 30.0;
        printer.display_mm_y = 30.0;
        printer.build_height_mm = 20.0;
        printer
    }

    fn cube() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl")
    }

    #[test]
    fn parses_the_complete_headless_chain() {
        let config = parse_args(args(&[
            "--open",
            "cube.stl",
            "--open=second.obj",
            "--printer",
            "elegoo-mars-3-pro",
            "--lay-flat",
            "--supports",
            "heavy",
            "--hollow",
            "--slice",
            "--export",
            "out.ctb",
            "--layer-height=0.1",
            "--drain-hole-diameter=10",
        ]))
        .unwrap();
        assert_eq!(
            config.models,
            vec![PathBuf::from("cube.stl"), PathBuf::from("second.obj")]
        );
        assert_eq!(config.printer, "elegoo-mars-3-pro");
        assert!(config.lay_flat && config.hollow && config.slice);
        assert_eq!(config.supports, Some(SupportLevel::Heavy));
        assert_eq!(config.export, Some(PathBuf::from("out.ctb")));
        assert_eq!(config.layer_height_mm, Some(0.1));
        assert_eq!(config.drain_diameter_mm, Some(10.0));
    }

    #[test]
    fn rejects_incomplete_or_invalid_headless_arguments() {
        assert!(parse_args(args(&["--open", "cube.stl", "--slice"])).is_err());
        assert!(parse_args(args(&[
            "--open",
            "cube.stl",
            "--printer",
            "elegoo-mars-3-pro",
            "--export",
            "out.ctb"
        ]))
        .is_err());
        assert!(parse_args(args(&[
            "--open",
            "cube.stl",
            "--printer",
            "elegoo-mars-3-pro",
            "--supports",
            "strong",
            "--slice"
        ]))
        .is_err());
        assert!(parse_args(args(&[
            "--open",
            "cube.stl",
            "--printer",
            "elegoo-mars-3-pro",
            "--slice",
            "--layer-height",
            "0"
        ]))
        .is_err());
    }

    #[test]
    fn executes_hollowing_supports_slicing_and_native_ctb_export() {
        let output = output_path("ctb");
        let config = Config {
            models: vec![cube()],
            inspect: None,
            printer: "small".into(),
            lay_flat: true,
            auto_orient: false,
            supports: Some(SupportLevel::Light),
            hollow: true,
            slice: true,
            export: Some(output.with_extension("")),
            layer_height_mm: Some(0.25),
            drain_diameter_mm: None,
        };
        let report = run_with_printer(&config, &small_printer()).unwrap();
        assert_eq!(report.models, 1);
        assert_eq!(report.layers, 40);
        let path = output.with_extension("");
        assert_eq!(report.output.unwrap().0, path.with_extension("ctb"));
        let bytes = std::fs::read(path.with_extension("ctb")).unwrap();
        let job = lumislice_fileformats::ctb_encrypted::read(
            &bytes,
            &lumislice_fileformats::ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
        )
        .unwrap();
        std::fs::remove_file(path.with_extension("ctb")).unwrap();
        assert_eq!(job.layers.len(), 40);
        assert_eq!(job.resolution, (64, 64));
        assert!(job.layers.iter().all(|layer| layer.image.nonzero() > 0));
    }

    #[test]
    fn executes_native_pm4u_export() {
        let output = output_path("pm4u");
        let mut printer = small_printer();
        printer.file_format = "pm4u".into();
        printer.format_version = None;
        printer.encryption_required = None;
        let config = Config {
            models: vec![cube()],
            inspect: None,
            printer: "small".into(),
            lay_flat: true,
            auto_orient: false,
            supports: None,
            hollow: false,
            slice: true,
            export: Some(output.clone()),
            layer_height_mm: Some(0.25),
            drain_diameter_mm: None,
        };
        let report = run_with_printer(&config, &printer).unwrap();
        assert_eq!(report.layers, 40);
        let bytes = std::fs::read(&output).unwrap();
        std::fs::remove_file(output).unwrap();
        assert!(bytes.starts_with(b"PK"));
    }

    #[test]
    fn inspects_exported_layers_without_a_printer_or_slicing_options() {
        let output = output_path("cbddlp");
        let mut printer = small_printer();
        printer.file_format = "cbddlp".into();
        let export = Config {
            models: vec![cube()],
            inspect: None,
            printer: "small".into(),
            lay_flat: true,
            auto_orient: false,
            supports: None,
            hollow: false,
            slice: true,
            export: Some(output.clone()),
            layer_height_mm: Some(0.25),
            drain_diameter_mm: None,
        };
        run_with_printer(&export, &printer).unwrap();
        let config = parse_args(args(&["--inspect", output.to_str().unwrap()])).unwrap();
        let report = run(&config).unwrap();
        std::fs::remove_file(output).unwrap();
        assert_eq!(report.inspected_format.as_deref(), Some("cbddlp"));
        assert_eq!(report.layers, 40);
    }

    #[test]
    fn unsupported_native_export_is_blocked_before_model_loading_or_slicing() {
        let mut printer = small_printer();
        printer.file_format = "fdg".into();
        let config = Config {
            models: vec![PathBuf::from("/tmp/lumislice-file-that-does-not-exist.stl")],
            inspect: None,
            printer: "small".into(),
            lay_flat: false,
            auto_orient: false,
            supports: None,
            hollow: false,
            slice: true,
            export: Some(output_path("fdg")),
            layer_height_mm: None,
            drain_diameter_mm: None,
        };
        let error = run_with_printer(&config, &printer).unwrap_err();
        assert!(error.contains(".fdg export is unavailable"));
        assert!(error.contains("writer is not implemented"));
        assert!(!error.contains("No such file"));
    }

    #[test]
    fn inspection_rejects_slicing_options() {
        assert!(parse_args(args(&["--inspect", "job.ctb", "--open", "cube.stl"])).is_err());
    }
}
