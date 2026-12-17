use lumislice_core::{MachineProfile, PrinterDatabase, PrinterDefaults};
use lumislice_supports::{
    add_advanced_supports_with_profile, add_support_points_with_profile,
    auto_support_points_with_profile, auto_support_points_with_profile_and_machine,
    build_support_network_with_profile, ContactKind, SupportLevel, SupportPoint, SupportProfile,
    SupportStructure,
};
use lumislice_workflow::mesh_io;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Instant;

const USAGE: &str = "Usage: lumislice bench-supports <model> [--printer id] [--level light|medium|heavy] [--layer-height mm] [--structure pillars|branches|tree] [--skip-layer-islands] [--world] [--geometry]";

#[derive(Debug, PartialEq)]
struct BenchConfig {
    model: PathBuf,
    printer: Option<String>,
    level: SupportLevel,
    layer_height: f32,
    structure: SupportStructure,
    skip_layer_islands: bool,
    world: bool,
    geometry: bool,
}

impl BenchConfig {
    fn parse(arguments: &[String]) -> Result<Option<Self>, String> {
        if arguments.is_empty()
            || arguments
                .iter()
                .any(|argument| argument == "--help" || argument == "-h")
        {
            return Ok(None);
        }
        let mut config = Self {
            model: PathBuf::from(&arguments[0]),
            printer: None,
            level: SupportLevel::Medium,
            layer_height: 0.05,
            structure: SupportStructure::Pillars,
            skip_layer_islands: false,
            world: false,
            geometry: false,
        };
        let mut index = 1;
        while index < arguments.len() {
            match arguments[index].as_str() {
                "--printer" => {
                    config.printer = Some(value(arguments, index)?.to_owned());
                    index += 2;
                }
                "--level" => {
                    config.level = SupportLevel::from_str(value(arguments, index)?)
                        .map_err(|error| error.to_string())?;
                    index += 2;
                }
                "--layer-height" => {
                    config.layer_height = value(arguments, index)?
                        .parse()
                        .map_err(|_| "--layer-height requires a number".to_owned())?;
                    if !config.layer_height.is_finite() || config.layer_height <= 0.0 {
                        return Err("--layer-height must be positive".into());
                    }
                    index += 2;
                }
                "--structure" => {
                    config.structure = SupportStructure::from_str(value(arguments, index)?)
                        .map_err(|error| error.to_string())?;
                    index += 2;
                }
                "--skip-layer-islands" => {
                    config.skip_layer_islands = true;
                    index += 1;
                }
                "--world" => {
                    config.world = true;
                    index += 1;
                }
                "--geometry" => {
                    config.geometry = true;
                    index += 1;
                }
                option => {
                    return Err(format!(
                        "unknown bench-supports option: {option}\n\n{USAGE}"
                    ))
                }
            }
        }
        Ok(Some(config))
    }
}

fn value(arguments: &[String], index: usize) -> Result<&str, String> {
    arguments
        .get(index + 1)
        .map(String::as_str)
        .ok_or_else(|| format!("missing value after {}", arguments[index]))
}

pub fn run(arguments: &[String]) -> Result<(), String> {
    let Some(config) = BenchConfig::parse(arguments)? else {
        println!("{USAGE}");
        return Ok(());
    };
    let mut profile = SupportProfile::load(config.level).map_err(|error| error.to_string())?;
    profile.structure = config.structure;
    let machine = benchmark_machine(config.printer.as_deref())?;

    let started = Instant::now();
    let mut mesh = mesh_io::load_model(&config.model)?;
    if config.world {
        let mut scene = lumislice_workflow::scene::Scene::default();
        let id = scene.add_model(
            "Support benchmark".into(),
            Some(config.model.clone()),
            std::sync::Arc::new(mesh),
            machine.display_mm.into(),
        );
        scene.select(id);
        scene.drop_selected_on_plate()?;
        mesh = scene.selected_model().unwrap().world_mesh();
    }
    println!("Model: {}", config.model.display());
    println!("Triangles: {}", mesh.tris.len());
    println!(
        "Printer: {} ({}×{})",
        machine.name, machine.resolution.0, machine.resolution.1
    );
    println!("Load: {:.3} s", started.elapsed().as_secs_f64());

    let started = Instant::now();
    let contacts = if config.skip_layer_islands {
        auto_support_points_with_profile(&mesh, profile, config.layer_height)
    } else {
        auto_support_points_with_profile_and_machine(&mesh, profile, &machine, config.layer_height)
    }
    .map_err(|error| error.to_string())?;
    println!(
        "Contact generation: {:.3} s ({} contacts, layer islands: {})",
        started.elapsed().as_secs_f64(),
        contacts.len(),
        !config.skip_layer_islands
    );
    let island_count = contacts
        .iter()
        .filter(|contact| contact.kind == ContactKind::Island)
        .count();
    let mut minimum_distance = f32::INFINITY;
    let mut close_pairs = 0_usize;
    let mut close_within_layer = 0_usize;
    let mut close_within_mm = 0_usize;
    let mut same_xy = 0_usize;
    for (index, left) in contacts.iter().enumerate() {
        for right in &contacts[index + 1..] {
            let distance =
                (left.position[0] - right.position[0]).hypot(left.position[1] - right.position[1]);
            minimum_distance = minimum_distance.min(distance);
            if distance < 0.5 {
                close_pairs += 1;
                let dz = (left.position[2] - right.position[2]).abs();
                close_within_layer += usize::from(dz <= 0.1);
                close_within_mm += usize::from(dz <= 1.0);
            }
            same_xy += usize::from(distance < 0.0001);
        }
    }
    println!(
        "Contact mix: {island_count} islands, {} overhangs; minimum XY distance: {minimum_distance:.4} mm; pairs below 0.5 mm: {close_pairs}",
        contacts.len() - island_count
    );
    println!("Close-pair Z separation: <=0.1 mm: {close_within_layer}, <=1 mm: {close_within_mm}; same XY pairs: {same_xy}");

    let points: Vec<_> = contacts
        .iter()
        .map(|contact| SupportPoint::new(contact.position, config.level))
        .collect();
    let platform_z = mesh.bounds().0[2];
    let started = Instant::now();
    let network = build_support_network_with_profile(&mesh, &points, platform_z, profile)
        .map_err(|error| error.to_string())?;
    println!(
        "Routing: {:.3} s ({} segments, {} rejected)",
        started.elapsed().as_secs_f64(),
        network.segments.len(),
        network.rejected_contacts.len()
    );

    if config.geometry {
        let started = Instant::now();
        let supported = if config.structure == SupportStructure::Pillars {
            add_support_points_with_profile(&mesh, &points, platform_z, profile)
        } else {
            add_advanced_supports_with_profile(&mesh, &points, platform_z, profile)
        }
        .map_err(|error| error.to_string())?;
        println!(
            "Geometry: {:.3} s ({} output triangles)",
            started.elapsed().as_secs_f64(),
            supported.tris.len()
        );
    }
    Ok(())
}

fn benchmark_machine(printer: Option<&str>) -> Result<MachineProfile, String> {
    if let Some(id) = printer {
        let database = PrinterDatabase::built_in().map_err(|error| error.to_string())?;
        return database
            .printers()
            .iter()
            .find(|printer| printer.id == id)
            .map(|printer| printer.machine_profile())
            .ok_or_else(|| format!("unknown printer: {id}"));
    }
    Ok(MachineProfile {
        name: "Support benchmark".into(),
        resolution: (2560, 1440),
        display_mm: (120.96, 68.04),
        build_height_mm: 160.0,
        mirror: "LCD_mirror".into(),
        file_format: "ctb".into(),
        format_version: Some(4),
        encryption_required: Some(false),
        defaults: PrinterDefaults::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_support_benchmark_options() {
        let config = BenchConfig::parse(&args(&[
            "model.stl",
            "--printer",
            "elegoo-mars-3-pro",
            "--level",
            "heavy",
            "--layer-height",
            "0.1",
            "--structure",
            "tree",
            "--skip-layer-islands",
            "--world",
            "--geometry",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(config.printer.as_deref(), Some("elegoo-mars-3-pro"));
        assert_eq!(config.level, SupportLevel::Heavy);
        assert_eq!(config.layer_height, 0.1);
        assert_eq!(config.structure, SupportStructure::Tree);
        assert!(config.skip_layer_islands);
        assert!(config.world);
        assert!(config.geometry);
        assert!(BenchConfig::parse(&args(&["model.stl", "--layer-height", "0"])).is_err());
        assert!(BenchConfig::parse(&args(&["model.stl", "--unknown"])).is_err());
        assert!(BenchConfig::parse(&[]).unwrap().is_none());
    }
}
