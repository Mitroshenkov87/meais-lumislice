use crate::engine;
use crate::print_settings::{
    LayerEdit, MorphologyOperation, PrintSettings, ProjectPrintProfile, VariableLayerHeight,
};
use crate::scene::Scene;
use lumislice_core::{Printer, ResinDatabase};
use lumislice_supports::{SupportLevel, SupportStructure};
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsOverrides {
    pub exposure_s: Option<f32>,
    pub bottom_exposure_s: Option<f32>,
    pub bottom_layers: Option<u32>,
    pub transition_layers: Option<u32>,
    pub lift_height_mm: Option<f32>,
    pub lift_speed_mm_min: Option<f32>,
    pub retract_speed_mm_min: Option<f32>,
    pub bottom_lift_height_mm: Option<f32>,
    pub bottom_lift_speed_mm_min: Option<f32>,
    pub bottom_retract_speed_mm_min: Option<f32>,
    pub light_off_delay_s: Option<f32>,
    pub anti_alias_level: Option<u32>,
    pub blur_level: Option<u32>,
    pub slicer_backend: Option<lumislice_slice::SlicerBackend>,
    pub xy_compensation_mm: Option<f32>,
    pub morphology: Option<MorphologyOperation>,
    pub morphology_radius_px: Option<u32>,
    pub light_pwm: Option<u16>,
    pub bottom_light_pwm: Option<u16>,
    pub rest_before_lift_s: Option<f32>,
    pub rest_after_lift_s: Option<f32>,
    pub lift_height_2_mm: Option<f32>,
    pub lift_speed_2_mm_min: Option<f32>,
    pub retract_height_2_mm: Option<f32>,
    pub retract_speed_2_mm_min: Option<f32>,
    pub resin_density_g_ml: Option<f32>,
    pub resin_cost_per_kg: Option<f32>,
    pub variable_layers: Vec<VariableLayerHeight>,
    pub layer_edits: Vec<LayerEdit>,
}

impl SettingsOverrides {
    pub fn apply(&self, settings: &mut PrintSettings) {
        macro_rules! apply {
            ($($field:ident),+ $(,)?) => {
                $(if let Some(value) = self.$field {
                    settings.$field = value;
                })+
            };
        }
        apply!(
            exposure_s,
            bottom_exposure_s,
            bottom_layers,
            transition_layers,
            lift_height_mm,
            lift_speed_mm_min,
            retract_speed_mm_min,
            bottom_lift_height_mm,
            bottom_lift_speed_mm_min,
            bottom_retract_speed_mm_min,
            light_off_delay_s,
            anti_alias_level,
            blur_level,
            slicer_backend,
            xy_compensation_mm,
            morphology,
            morphology_radius_px,
            light_pwm,
            bottom_light_pwm,
            rest_before_lift_s,
            rest_after_lift_s,
            lift_height_2_mm,
            lift_speed_2_mm_min,
            retract_height_2_mm,
            retract_speed_2_mm_min,
            resin_density_g_ml,
        );
        if let Some(cost) = self.resin_cost_per_kg {
            settings.resin_bottle_price = cost * settings.resin_density_g_ml;
        }
        if !self.variable_layers.is_empty() {
            settings.variable_layers = self.variable_layers.clone();
            settings
                .variable_layers
                .sort_by_key(|entry| entry.from_layer);
        }
        if !self.layer_edits.is_empty() {
            settings.layer_edits = self.layer_edits.clone();
            settings.layer_edits.sort_by_key(|edit| edit.layer);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub models: Vec<PathBuf>,
    pub inspect: Option<PathBuf>,
    pub printer: String,
    pub platform: Option<String>,
    pub lay_flat: bool,
    pub auto_orient: bool,
    pub orientation: crate::orient::OrientationSettings,
    pub supports: Option<SupportLevel>,
    pub support_structure: Option<SupportStructure>,
    pub support_overhang_angle_degrees: Option<f32>,
    pub crosslinks: bool,
    pub hollow: bool,
    pub drain: bool,
    pub slice: bool,
    pub export: Option<PathBuf>,
    pub layer_height_mm: Option<f32>,
    pub wall_thickness_mm: Option<f32>,
    pub infill_density_percent: f32,
    pub drain_diameter_mm: Option<f32>,
    pub resin: Option<String>,
    pub format: Option<engine::OutputFormat>,
    pub encryption_material: Option<PathBuf>,
    pub settings: SettingsOverrides,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            models: Vec::new(),
            inspect: None,
            printer: String::new(),
            platform: None,
            lay_flat: false,
            auto_orient: false,
            orientation: crate::orient::OrientationSettings::default(),
            supports: None,
            support_structure: None,
            support_overhang_angle_degrees: None,
            crosslinks: false,
            hollow: false,
            drain: true,
            slice: false,
            export: None,
            layer_height_mm: None,
            wall_thickness_mm: None,
            infill_density_percent: 0.0,
            drain_diameter_mm: None,
            resin: None,
            format: None,
            encryption_material: None,
            settings: SettingsOverrides::default(),
        }
    }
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
    pub orientation_support: Option<crate::orient::SupportEstimate>,
    pub slicer_backend: Option<lumislice_slice::SlicerBackend>,
    pub gpu_adapter: Option<String>,
    pub gpu_fallback: Option<String>,
    pub output: Option<(PathBuf, usize)>,
}

pub fn is_headless(args: &[OsString]) -> bool {
    const FLAGS: &[&str] = &[
        "--printer",
        "--platform",
        "--lay-flat",
        "--auto-orient",
        "--orientation-objective",
        "--supports",
        "--support-structure",
        "--support-overhang-angle",
        "--crosslinks",
        "--hollow",
        "--slice",
        "--export",
        "--layer-height",
        "--drain-hole-diameter",
        "--no-drain",
        "--wall-thickness",
        "--infill-density",
        "--resin",
        "--exposure",
        "--bottom-exposure",
        "--bottom-layers",
        "--transition-layers",
        "--lift-height",
        "--lift-speed",
        "--retract-speed",
        "--light-off-delay",
        "--anti-alias-level",
        "--blur-level",
        "--slicer",
        "--xy-compensation",
        "--morphology",
        "--morphology-radius",
        "--light-pwm",
        "--bottom-light-pwm",
        "--rest-before-lift",
        "--rest-after-lift",
        "--lift-height-2",
        "--lift-speed-2",
        "--retract-height-2",
        "--retract-speed-2",
        "--variable-layer",
        "--layer-exposure",
        "--layer-pwm",
        "--format",
        "--encryption-material",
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
    let mut platform = None;
    let mut lay_flat = false;
    let mut auto_orient = false;
    let mut orientation = crate::orient::OrientationSettings::default();
    let mut supports = None;
    let mut support_structure = None;
    let mut support_overhang_angle_degrees = None;
    let mut crosslinks = false;
    let mut hollow = false;
    let mut slice = false;
    let mut export = None;
    let mut layer_height_mm = None;
    let mut wall_thickness_mm = None;
    let mut infill_density_percent = 0.0;
    let mut infill_density_set = false;
    let mut drain_diameter_mm = None;
    let mut drain = true;
    let mut resin = None;
    let mut format = None;
    let mut encryption_material = None;
    let mut settings = SettingsOverrides::default();
    let mut index = 0;
    while index < args.len() {
        let argument = args[index]
            .to_str()
            .ok_or_else(|| "options must be valid UTF-8".to_owned())?;
        let (name, inline_value) = argument
            .split_once('=')
            .map_or((argument, None), |(name, value)| (name, Some(value)));
        match name {
            "--lay-flat" | "--auto-orient" | "--hollow" | "--slice" | "--no-drain"
            | "--crosslinks" => {
                if inline_value.is_some() {
                    return Err(format!("{name} does not take a value"));
                }
                match name {
                    "--lay-flat" => lay_flat = true,
                    "--auto-orient" => auto_orient = true,
                    "--hollow" => hollow = true,
                    "--slice" => slice = true,
                    "--no-drain" => drain = false,
                    "--crosslinks" => crosslinks = true,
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
            "--platform" => {
                platform = Some(
                    value
                        .into_string()
                        .map_err(|_| "--platform requires a valid UTF-8 id or name".to_owned())?,
                );
            }
            "--orientation-objective" => {
                let value = value
                    .to_str()
                    .ok_or_else(|| "--orientation-objective requires valid UTF-8".to_owned())?;
                orientation.objective = value.parse()?;
                auto_orient = true;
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
            "--support-structure" => {
                let value = value.to_str().ok_or_else(|| {
                    "--support-structure requires pillars, branches, or tree".to_owned()
                })?;
                support_structure = Some(
                    value
                        .parse()
                        .map_err(|error: lumislice_core::Error| error.to_string())?,
                );
            }
            "--support-overhang-angle" => {
                let angle = nonnegative_number(name, &value)?;
                if angle >= 90.0 {
                    return Err("--support-overhang-angle must be between 0 and 90 degrees".into());
                }
                support_overhang_angle_degrees = Some(angle);
            }
            "--export" => {
                if value.is_empty() {
                    return Err("--export requires a non-empty output path".into());
                }
                export = Some(PathBuf::from(value));
            }
            "--layer-height" | "--wall-thickness" | "--drain-hole-diameter" => {
                let number = value
                    .to_str()
                    .ok_or_else(|| format!("{name} requires a number"))?
                    .parse::<f32>()
                    .map_err(|_| format!("{name} requires a number"))?;
                if !number.is_finite() || number <= 0.0 {
                    return Err(format!("{name} must be a finite number greater than zero"));
                }
                match name {
                    "--layer-height" => layer_height_mm = Some(number),
                    "--wall-thickness" => wall_thickness_mm = Some(number),
                    _ => drain_diameter_mm = Some(number),
                }
            }
            "--infill-density" => {
                let number = nonnegative_number(name, &value)?;
                if number > 100.0 {
                    return Err("--infill-density must be between 0 and 100".into());
                }
                infill_density_percent = number;
                infill_density_set = true;
            }
            "--resin" => {
                resin = Some(
                    value
                        .into_string()
                        .map_err(|_| "--resin requires a valid UTF-8 id".to_owned())?,
                );
            }
            "--format" => {
                let value = value
                    .to_str()
                    .ok_or_else(|| "--format requires valid UTF-8".to_owned())?;
                format = Some(parse_output_format(value)?);
            }
            "--encryption-material" => encryption_material = Some(PathBuf::from(value)),
            "--exposure" => settings.exposure_s = Some(positive_number(name, &value)?),
            "--bottom-exposure" => {
                settings.bottom_exposure_s = Some(positive_number(name, &value)?)
            }
            "--bottom-layers" => settings.bottom_layers = Some(parse_number(name, &value)?),
            "--transition-layers" => settings.transition_layers = Some(parse_number(name, &value)?),
            "--lift-height" => settings.lift_height_mm = Some(nonnegative_number(name, &value)?),
            "--lift-speed" => settings.lift_speed_mm_min = Some(nonnegative_number(name, &value)?),
            "--retract-speed" => {
                settings.retract_speed_mm_min = Some(nonnegative_number(name, &value)?)
            }
            "--light-off-delay" => {
                settings.light_off_delay_s = Some(nonnegative_number(name, &value)?)
            }
            "--anti-alias-level" => settings.anti_alias_level = Some(parse_number(name, &value)?),
            "--blur-level" => settings.blur_level = Some(parse_number(name, &value)?),
            "--slicer" => settings.slicer_backend = Some(parse_number(name, &value)?),
            "--xy-compensation" => settings.xy_compensation_mm = Some(parse_number(name, &value)?),
            "--morphology" => {
                settings.morphology = Some(parse_morphology(name, &value)?);
            }
            "--morphology-radius" => {
                settings.morphology_radius_px = Some(parse_number(name, &value)?)
            }
            "--light-pwm" => settings.light_pwm = Some(parse_number(name, &value)?),
            "--bottom-light-pwm" => settings.bottom_light_pwm = Some(parse_number(name, &value)?),
            "--rest-before-lift" => {
                settings.rest_before_lift_s = Some(nonnegative_number(name, &value)?)
            }
            "--rest-after-lift" => {
                settings.rest_after_lift_s = Some(nonnegative_number(name, &value)?)
            }
            "--lift-height-2" => {
                settings.lift_height_2_mm = Some(nonnegative_number(name, &value)?)
            }
            "--lift-speed-2" => {
                settings.lift_speed_2_mm_min = Some(nonnegative_number(name, &value)?)
            }
            "--retract-height-2" => {
                settings.retract_height_2_mm = Some(nonnegative_number(name, &value)?)
            }
            "--retract-speed-2" => {
                settings.retract_speed_2_mm_min = Some(nonnegative_number(name, &value)?)
            }
            "--variable-layer" => {
                let (layer, height) = parse_layer_value(name, &value)?;
                settings.variable_layers.push(VariableLayerHeight {
                    from_layer: layer,
                    layer_height_mm: positive_number(name, &height)?,
                });
            }
            "--layer-exposure" | "--layer-pwm" => {
                let (layer, raw) = parse_layer_value(name, &value)?;
                let edit = settings
                    .layer_edits
                    .iter_mut()
                    .find(|edit| edit.layer == layer);
                if name == "--layer-exposure" {
                    let exposure = positive_number(name, &raw)?;
                    if let Some(edit) = edit {
                        edit.exposure_s = Some(exposure);
                    } else {
                        settings.layer_edits.push(LayerEdit {
                            layer,
                            exposure_s: Some(exposure),
                            light_pwm: None,
                        });
                    }
                } else {
                    let pwm = parse_number(name, &raw)?;
                    if let Some(edit) = edit {
                        edit.light_pwm = Some(pwm);
                    } else {
                        settings.layer_edits.push(LayerEdit {
                            layer,
                            exposure_s: None,
                            light_pwm: Some(pwm),
                        });
                    }
                }
            }
            _ => return Err(format!("unknown headless option: {name}")),
        }
        index += 1;
    }
    if inspect.is_some()
        && (!models.is_empty()
            || printer.is_some()
            || platform.is_some()
            || lay_flat
            || auto_orient
            || supports.is_some()
            || support_structure.is_some()
            || support_overhang_angle_degrees.is_some()
            || crosslinks
            || hollow
            || slice
            || export.is_some()
            || layer_height_mm.is_some()
            || wall_thickness_mm.is_some()
            || infill_density_set
            || drain_diameter_mm.is_some()
            || !drain
            || resin.is_some()
            || format.is_some()
            || encryption_material.is_some()
            || settings != SettingsOverrides::default())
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
        platform,
        lay_flat,
        auto_orient,
        orientation,
        supports,
        support_structure,
        support_overhang_angle_degrees,
        crosslinks,
        hollow,
        drain,
        slice,
        export,
        layer_height_mm,
        wall_thickness_mm,
        infill_density_percent,
        drain_diameter_mm,
        resin,
        format,
        encryption_material,
        settings,
    })
}

fn parse_number<T: std::str::FromStr>(name: &str, value: &OsString) -> Result<T, String> {
    value
        .to_str()
        .ok_or_else(|| format!("{name} requires valid UTF-8"))?
        .parse()
        .map_err(|_| format!("invalid value for {name}"))
}

fn positive_number(name: &str, value: &OsString) -> Result<f32, String> {
    let number = nonnegative_number(name, value)?;
    if number == 0.0 {
        Err(format!("{name} must be greater than zero"))
    } else {
        Ok(number)
    }
}

fn nonnegative_number(name: &str, value: &OsString) -> Result<f32, String> {
    let number: f32 = parse_number(name, value)?;
    if number.is_finite() && number >= 0.0 {
        Ok(number)
    } else {
        Err(format!("{name} must be a finite non-negative number"))
    }
}

fn parse_layer_value(name: &str, value: &OsString) -> Result<(u32, OsString), String> {
    let value = value
        .to_str()
        .ok_or_else(|| format!("{name} requires layer:value"))?;
    let (layer, value) = value
        .split_once(':')
        .ok_or_else(|| format!("{name} requires layer:value"))?;
    let layer = layer
        .parse::<u32>()
        .map_err(|_| format!("{name} requires a positive layer number"))?;
    if layer == 0 || value.is_empty() {
        return Err(format!("{name} requires a positive layer number and value"));
    }
    Ok((layer, OsString::from(value)))
}

fn parse_morphology(name: &str, value: &OsString) -> Result<MorphologyOperation, String> {
    match value.to_str() {
        Some("none") => Ok(MorphologyOperation::None),
        Some("erode") => Ok(MorphologyOperation::Erode),
        Some("dilate") => Ok(MorphologyOperation::Dilate),
        _ => Err(format!("{name} requires none, erode, or dilate")),
    }
}

fn parse_output_format(value: &str) -> Result<engine::OutputFormat, String> {
    if value.is_empty() {
        return Err("--format requires a non-empty output suffix".into());
    }
    Ok(engine::OutputFormat::parse(value))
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
            orientation_support: None,
            slicer_backend: None,
            gpu_adapter: None,
            gpu_fallback: None,
            output: None,
        });
    }
    let database = crate::custom_printer::database_with_custom()?;
    let printer = match database.lookup(&config.printer) {
        Ok(printer) => printer.clone(),
        Err(error)
            if config
                .models
                .iter()
                .any(|path| crate::project::is_project_path(path)) =>
        {
            database
                .printers()
                .first()
                .cloned()
                .ok_or_else(|| error.to_string())?
        }
        Err(error) => return Err(error.to_string()),
    };
    run_with_printer(config, &printer)
}

pub fn run_with_printer(config: &Config, printer: &Printer) -> Result<Report, String> {
    let project_paths: Vec<_> = config
        .models
        .iter()
        .filter(|path| crate::project::is_project_path(path))
        .collect();
    if project_paths.len() > 1 {
        return Err("headless mode accepts at most one project".into());
    }
    let mut loaded_project = project_paths
        .first()
        .map(|path| crate::project::load(path))
        .transpose()?;
    if let Some(loaded) = loaded_project.as_mut() {
        loaded.select(config.platform.as_deref())?;
    } else if config.platform.is_some() {
        return Err("--platform requires a project opened with --open".into());
    }
    let project_platform = loaded_project
        .as_ref()
        .map(|loaded| loaded.active().clone());
    let printer = project_platform
        .as_ref()
        .map_or_else(|| printer.clone(), |platform| platform.printer.clone());
    if config.export.is_some() {
        let format = config
            .format
            .clone()
            .unwrap_or_else(|| engine::OutputFormat::native(&printer));
        crate::output::validate_printer_output(&printer, &format)
            .map_err(|error| error.to_string())?;
    }

    let mut scene = Scene::default();
    for path in &config.models {
        if crate::project::is_project_path(path) {
            scene = project_platform
                .as_ref()
                .expect("project was loaded")
                .scene
                .clone();
        } else {
            engine::load_model_into_scene(&mut scene, &printer, path.clone())?;
        }
    }
    let mut orientation = None;
    if config.auto_orient {
        let ids: Vec<_> = scene.models().iter().map(|model| model.id).collect();
        for id in ids {
            scene.select(id);
            orientation = scene.auto_orient_selected_with_settings(
                Some(printer.machine_profile().build_volume_mm()),
                config.orientation,
            )?;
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
        let mesh = engine::hollow_model_with_infill(
            &model.mesh,
            config.wall_thickness_mm.unwrap_or(2.0),
            config.infill_density_percent,
            config.drain,
            config.drain_diameter_mm.unwrap_or(5.0),
        )?;
        if !scene.replace_mesh(active, std::sync::Arc::new(mesh)) {
            return Err("The selected model no longer exists".into());
        }
    }
    if let Some(level) = config.supports {
        let world_mesh = scene
            .model(active)
            .ok_or_else(|| "The selected model no longer exists".to_owned())?
            .world_mesh();
        let layer_height = config
            .layer_height_mm
            .unwrap_or_else(|| startup_layer_height(&printer));
        let mut profile =
            lumislice_supports::SupportProfile::load(level).map_err(|error| error.to_string())?;
        if let Some(angle) = config.support_overhang_angle_degrees {
            profile.overhang_angle_degrees = angle;
            scene.set_support_profile(profile);
        }
        let contacts = engine::automatic_supports_with_profile_and_machine(
            &world_mesh,
            profile,
            &printer.machine_profile(),
            layer_height,
        )?;
        if !scene.regenerate_auto_supports_from_world(active, contacts, level) {
            return Err("The selected model no longer exists".into());
        }
    }

    let resins = ResinDatabase::built_in().map_err(|error| error.to_string())?;
    let custom_resins = crate::custom_resin::profiles_path()
        .map(|path| crate::custom_resin::load(&path))
        .transpose()?
        .unwrap_or_default();
    let custom_resin_profiles = custom_resins
        .iter()
        .map(|profile| profile.resin())
        .collect::<Result<Vec<_>, _>>()?;
    let resin = resins
        .profiles()
        .iter()
        .chain(custom_resin_profiles.iter())
        .find(|resin| {
            config
                .resin
                .as_ref()
                .map_or_else(|| resin.matches_printer(&printer), |id| &resin.id == id)
        });
    if config.resin.is_some() && resin.is_none() {
        return Err(format!(
            "unknown resin profile: {}",
            config.resin.as_deref().unwrap_or_default()
        ));
    }
    let profile = ProjectPrintProfile::new(&printer, resin);
    let custom_settings = config.resin.as_ref().and_then(|id| {
        custom_resins
            .iter()
            .find(|custom| &custom.name == id)
            .map(|custom| custom.settings.clone())
    });
    let mut settings = if let Some(settings) = custom_settings {
        settings
    } else if config.resin.is_some() {
        profile.settings().clone()
    } else if let Some(platform) = &project_platform {
        platform.print_profile.settings().clone()
    } else {
        profile.settings().clone()
    };
    if let Some(layer_height) = config.layer_height_mm {
        settings.layer_height_mm = layer_height;
    }
    config.settings.apply(&mut settings);
    settings.validate_with_layer_height_limit(printer.build_height_mm)?;
    if config.export.is_some() {
        let format = config
            .format
            .clone()
            .unwrap_or_else(|| engine::OutputFormat::native(&printer));
        crate::output::validate_output_settings(&printer, &format, &settings)?;
    }
    let support_structure = config.support_structure.unwrap_or_else(|| {
        project_platform
            .as_ref()
            .map_or(SupportStructure::Pillars, |platform| {
                platform.supports.structure
            })
    });
    let crosslinks = config.crosslinks
        || project_platform
            .as_ref()
            .is_some_and(|platform| platform.supports.crosslinks);
    let mut support_parameters = if let Some(level) = config.supports {
        lumislice_supports::SupportProfile::load(level).map_err(|error| error.to_string())?
    } else {
        scene.support_profile()
    };
    support_parameters.structure = support_structure;
    support_parameters.crosslinks = crosslinks;
    let models = if project_platform
        .as_ref()
        .is_some_and(|platform| platform.slice_active_only)
    {
        scene
            .selected_model()
            .cloned()
            .into_iter()
            .collect::<Vec<_>>()
    } else {
        scene.models().to_vec()
    };
    let outcome = engine::slice_models_outcome_with_options_and_progress(
        &models,
        &printer.machine_profile(),
        &settings,
        engine::SliceOptions {
            support_structure,
            crosslinks,
            support_parameters: Some(support_parameters),
        },
        |_, _| {},
    )?;
    let job = outcome.job;
    let output = match &config.export {
        Some(path) => {
            let format = config
                .format
                .clone()
                .unwrap_or_else(|| engine::OutputFormat::native(&printer));
            let mut path = path.clone();
            if path.extension().is_none() {
                path.set_extension(format.extension());
            }
            let material = config
                .encryption_material
                .as_ref()
                .map(|path| {
                    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
                    lumislice_fileformats::ctb_encrypted::EncryptionMaterial::from_bytes(&bytes)
                        .map_err(|error| error.to_string())
                })
                .transpose()?;
            let bytes =
                engine::export_with_options(&job, &printer, &path, &format, material.as_ref())?;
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
        orientation_support: orientation.and_then(|orientation| orientation.support_estimate),
        slicer_backend: Some(outcome.backend),
        gpu_adapter: outcome.gpu_adapter,
        gpu_fallback: outcome.gpu_fallback,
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
    if let Some(estimate) = report.orientation_support {
        println!(
            "Estimated supports: {} contacts, {:.1} mm³, {} visible, {} protected",
            estimate.contact_count,
            estimate.volume_mm3,
            estimate.visible_contact_count,
            estimate.protected_contact_count
        );
    }
    println!("Support points: {}", report.support_points);
    println!("Layers: {}", report.layers);
    if let Some(backend) = report.slicer_backend {
        println!("Slicer backend: {backend}");
    }
    if let Some(adapter) = &report.gpu_adapter {
        println!("GPU adapter: {adapter}");
    }
    if let Some(reason) = &report.gpu_fallback {
        println!("GPU fallback: {reason}");
    }
    if let Some((path, bytes)) = &report.output {
        println!("Output size: {bytes} bytes");
        println!("Output: {}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_core::PrinterDatabase;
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
    fn parses_slicer_backend() {
        let config = parse_args(args(&[
            "--open",
            "model.stl",
            "--printer",
            "elegoo-mars-3-pro",
            "--slice",
            "--slicer",
            "cpu",
        ]))
        .unwrap();
        assert_eq!(
            config.settings.slicer_backend,
            Some(lumislice_slice::SlicerBackend::Cpu)
        );
        assert!(parse_args(args(&[
            "--open",
            "model.stl",
            "--printer",
            "elegoo-mars-3-pro",
            "--slice",
            "--slicer",
            "invalid",
        ]))
        .is_err());
    }

    #[test]
    fn parses_support_aware_orientation_objective() {
        let config = parse_args(args(&[
            "--open",
            "model.stl",
            "--printer",
            "elegoo-mars-3-pro",
            "--slice",
            "--orientation-objective",
            "support-aware",
        ]))
        .unwrap();
        assert!(config.auto_orient);
        assert_eq!(
            config.orientation.objective,
            crate::orient::OrientationObjective::SupportAware
        );
        assert!(parse_args(args(&[
            "--open",
            "model.stl",
            "--printer",
            "elegoo-mars-3-pro",
            "--slice",
            "--orientation-objective",
            "invalid",
        ]))
        .is_err());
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
    fn parses_advanced_print_and_export_settings() {
        let config = parse_args(args(&[
            "--open",
            "cube.obj",
            "--printer",
            "anycubic-photon-mono-4-ultra",
            "--slice",
            "--anti-alias-level",
            "4",
            "--support-structure",
            "pillars",
            "--support-overhang-angle",
            "55",
            "--variable-layer",
            "3:0.1",
            "--layer-exposure",
            "2:7.5",
            "--layer-pwm",
            "2:120",
            "--rest-before-lift",
            "0.4",
            "--xy-compensation",
            "0.05",
            "--morphology",
            "erode",
            "--morphology-radius",
            "2",
            "--lift-height-2",
            "1.5",
            "--format",
            "pm4u",
        ]))
        .unwrap();
        assert_eq!(config.settings.anti_alias_level, Some(4));
        assert_eq!(config.support_structure, Some(SupportStructure::Pillars));
        assert_eq!(config.support_overhang_angle_degrees, Some(55.0));
        assert_eq!(config.settings.variable_layers[0].from_layer, 3);
        assert_eq!(config.settings.variable_layers[0].layer_height_mm, 0.1);
        assert_eq!(config.settings.layer_edits[0].exposure_s, Some(7.5));
        assert_eq!(config.settings.layer_edits[0].light_pwm, Some(120));
        assert_eq!(config.settings.rest_before_lift_s, Some(0.4));
        assert_eq!(config.settings.xy_compensation_mm, Some(0.05));
        assert_eq!(config.settings.morphology, Some(MorphologyOperation::Erode));
        assert_eq!(config.settings.morphology_radius_px, Some(2));
        assert_eq!(config.settings.lift_height_2_mm, Some(1.5));
        assert_eq!(config.format, Some(engine::OutputFormat::Anycubic("pm4u")));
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
            infill_density_percent: 30.0,
            drain: true,
            slice: true,
            export: Some(output.with_extension("")),
            layer_height_mm: Some(0.25),
            drain_diameter_mm: None,
            ..Config::default()
        };
        let report = run_with_printer(&config, &small_printer()).unwrap();
        assert_eq!(report.models, 1);
        assert!(report.support_points > 0);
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
    fn custom_printer_selected_format_slices_and_reads_back() {
        let output = output_path("ctb");
        let profile = crate::custom_printer::CustomPrinterProfile {
            id: "custom-ctb".into(),
            name: "Small custom CTB".into(),
            build_volume_mm: [30.0, 30.0, 20.0],
            resolution: [64, 64],
            pixel_size_um: 468.75,
            output_format: "ctb".into(),
            ..crate::custom_printer::CustomPrinterProfile::default()
        };
        let printer = profile.printer().unwrap();
        let config = Config {
            models: vec![cube()],
            printer: profile.id.clone(),
            lay_flat: true,
            slice: true,
            export: Some(output.clone()),
            layer_height_mm: Some(0.25),
            ..Config::default()
        };
        let report = run_with_printer(&config, &printer).unwrap();
        assert_eq!(report.layers, 40);
        let bytes = std::fs::read(&output).unwrap();
        let decoded = lumislice_fileformats::ctb::read(&bytes).unwrap();
        std::fs::remove_file(output).unwrap();
        assert_eq!(decoded.resolution, (64, 64));
        assert_eq!(decoded.layers.len(), 40);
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
            ..Config::default()
        };
        let report = run_with_printer(&config, &printer).unwrap();
        assert_eq!(report.layers, 40);
        let bytes = std::fs::read(&output).unwrap();
        std::fs::remove_file(output).unwrap();
        assert!(bytes.starts_with(b"PK"));
    }

    #[test]
    fn compatible_cbddlp_export_can_be_inspected_without_slicing_options() {
        let output = output_path("cbddlp");
        let mut printer = PrinterDatabase::built_in()
            .unwrap()
            .get("elegoo-mars")
            .unwrap()
            .clone();
        printer.resolution_x = 64;
        printer.resolution_y = 64;
        printer.display_mm_x = 30.0;
        printer.display_mm_y = 30.0;
        printer.build_height_mm = 20.0;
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
            format: Some(engine::OutputFormat::Cbddlp),
            ..Config::default()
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
        printer.file_format = "cxline".into();
        let config = Config {
            models: vec![std::env::temp_dir().join("lumislice-file-that-does-not-exist.stl")],
            inspect: None,
            printer: "small".into(),
            lay_flat: false,
            auto_orient: false,
            supports: None,
            hollow: false,
            slice: true,
            export: Some(output_path("cxline")),
            layer_height_mm: None,
            drain_diameter_mm: None,
            ..Config::default()
        };
        let error = run_with_printer(&config, &printer).unwrap_err();
        assert!(error.contains(".cxline export is unavailable"));
        assert!(error.contains("writer is not implemented"));
        assert!(!error.contains("No such file"));
    }

    #[test]
    fn undeclared_and_unregistered_alternates_are_blocked_before_model_loading() {
        let database = PrinterDatabase::built_in().unwrap();
        for (printer_id, format, expected) in [
            (
                "elegoo-mars-3-pro",
                engine::OutputFormat::Cbddlp,
                "not declared",
            ),
            (
                "pionext-d158",
                engine::OutputFormat::parse("cxline"),
                "writer is not implemented",
            ),
        ] {
            let config = Config {
                models: vec![std::env::temp_dir().join("lumislice-file-that-does-not-exist.stl")],
                printer: printer_id.into(),
                slice: true,
                export: Some(output_path("unused")),
                format: Some(format),
                ..Config::default()
            };
            let error = run_with_printer(&config, database.get(printer_id).unwrap()).unwrap_err();
            assert!(error.contains(expected), "{printer_id}: {error}");
            assert!(!error.contains("No such file"));
        }
    }

    #[test]
    fn inspection_rejects_slicing_options() {
        assert!(parse_args(args(&["--inspect", "job.ctb", "--open", "cube.stl"])).is_err());
        assert!(
            parse_args(args(&["--inspect", "job.ctb", "--infill-density", "30"])).is_err()
        );
        assert!(parse_args(args(&["--inspect", "job.ctb", "--infill-density", "0"])).is_err());
    }

    #[test]
    fn infill_density_defaults_to_zero_and_parses_explicit_30() {
        assert_eq!(Config::default().infill_density_percent, 0.0);
        let base = ["--open", "cube.stl", "--printer", "elegoo-mars-3-pro", "--slice"];
        let default_config = parse_args(args(&base)).unwrap();
        assert_eq!(default_config.infill_density_percent, 0.0);

        let mut explicit = base.to_vec();
        explicit.extend(["--infill-density", "30"]);
        let explicit_config = parse_args(args(&explicit)).unwrap();
        assert_eq!(explicit_config.infill_density_percent, 30.0);
    }

    #[test]
    fn project_platform_selection_uses_saved_profiles_and_defaults_to_active() {
        use crate::platform::{Platform, Platforms};
        use std::sync::Arc;

        let mut first = {
            let printer = small_printer();
            let profile = ProjectPrintProfile::from_parts(
                &printer,
                None,
                PrintSettings::from_profiles(&printer, None),
            );
            Platform::new(4, "Fine".into(), printer, profile)
        };
        first.print_profile.settings_mut().layer_height_mm = 0.1;
        let mesh = Arc::new(lumislice_slice::stl::load_stl(cube()).unwrap());
        first
            .scene
            .add_model("Fine cube".into(), None, mesh.clone(), [30.0, 30.0]);

        let mut second = {
            let printer = small_printer();
            let profile = ProjectPrintProfile::from_parts(
                &printer,
                None,
                PrintSettings::from_profiles(&printer, None),
            );
            Platform::new(8, "Fast".into(), printer, profile)
        };
        second.print_profile.settings_mut().layer_height_mm = 0.25;
        second.print_profile.settings_mut().exposure_s = 7.5;
        second
            .scene
            .add_model("Fast cube".into(), None, mesh, [30.0, 30.0]);
        let platforms = Platforms::from_parts(vec![first, second], 4).unwrap();
        let project = output_path("lmsproj");
        crate::project::save_platforms(&project, &platforms).unwrap();

        let config = Config {
            models: vec![project.clone()],
            printer: "project".into(),
            slice: true,
            ..Config::default()
        };
        let report = run_with_printer(&config, &small_printer()).unwrap();
        assert_eq!(report.layers, 100);

        let output = output_path("ctb");
        let config = Config {
            models: vec![project.clone()],
            printer: "project".into(),
            platform: Some("Fast".into()),
            slice: true,
            export: Some(output.clone()),
            ..Config::default()
        };
        let report = run_with_printer(&config, &small_printer()).unwrap();
        assert_eq!(report.layers, 40);
        let bytes = std::fs::read(&output).unwrap();
        let job = lumislice_fileformats::ctb_encrypted::read(
            &bytes,
            &lumislice_fileformats::ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
        )
        .unwrap();
        assert_eq!(job.normal.exposure_s, 7.5);
        assert_eq!(job.layers.len(), 40);

        let config = Config {
            platform: Some("8".into()),
            export: None,
            ..config
        };
        assert_eq!(
            run_with_printer(&config, &small_printer()).unwrap().layers,
            40
        );
        let invalid = Config {
            platform: Some("missing".into()),
            ..config
        };
        assert!(run_with_printer(&invalid, &small_printer())
            .unwrap_err()
            .contains("unknown project platform"));
        std::fs::remove_file(output).unwrap();
        std::fs::remove_file(project).unwrap();
    }

    #[test]
    fn legacy_project_headless_defaults_to_its_only_platform() {
        let printer = small_printer();
        let mut scene = Scene::default();
        engine::load_model_into_scene(&mut scene, &printer, cube()).unwrap();
        let mut settings = PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        let project = output_path("lmsproj");
        crate::project::save(
            &project,
            &scene,
            &printer,
            None,
            &settings,
            crate::project::HollowingSettings::default(),
            SupportLevel::Medium,
            SupportStructure::Pillars,
            scene.support_profile(),
            false,
        )
        .unwrap();
        let config = Config {
            models: vec![project.clone()],
            printer: "project".into(),
            slice: true,
            ..Config::default()
        };
        assert_eq!(run_with_printer(&config, &printer).unwrap().layers, 40);
        std::fs::remove_file(project).unwrap();
    }

    #[test]
    fn parses_platform_selection() {
        let config = parse_args(args(&[
            "--open",
            "project.lmsproj",
            "--printer",
            "project",
            "--platform",
            "Platform 2",
            "--slice",
        ]))
        .unwrap();
        assert_eq!(config.platform.as_deref(), Some("Platform 2"));
        assert!(parse_args(args(&["--inspect", "job.ctb", "--platform", "1"])).is_err());
    }
}
