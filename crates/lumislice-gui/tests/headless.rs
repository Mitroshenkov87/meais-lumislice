use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn cube() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl")
}

fn output_path() -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "lumislice-gui-process-{}-{unique}",
        std::process::id()
    ))
}

#[test]
fn headless_binary_runs_without_a_display_and_returns_success() {
    let output = output_path();
    let result = Command::new(env!("CARGO_BIN_EXE_lumislice-gui"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .arg("--open")
        .arg(cube())
        .args([
            "--printer",
            "elegoo-mars-3-pro",
            "--lay-flat",
            "--supports",
            "light",
            "--slice",
            "--layer-height",
            "0.3",
            "--export",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(stdout.contains("Printer: Elegoo Mars 3 Pro"));
    assert!(stdout.contains("Layers: 34"));
    let output = output.with_extension("ctb");
    assert!(output.is_file());
    std::fs::remove_file(output).unwrap();
}

#[test]
fn headless_binary_exports_a_declared_alternate_format() {
    let output = output_path();
    let result = Command::new(env!("CARGO_BIN_EXE_lumislice-gui"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .arg("--open")
        .arg(cube())
        .args([
            "--printer",
            "elegoo-mars",
            "--lay-flat",
            "--slice",
            "--layer-height",
            "10",
            "--format",
            "cbddlp",
            "--export",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let output = output.with_extension("cbddlp");
    let inspected = lumislice_fileformats::inspect::read_path(&output).unwrap();
    std::fs::remove_file(output).unwrap();
    assert_eq!(inspected.format, "cbddlp");
    assert_eq!(inspected.job.layers.len(), 1);
}

#[test]
fn headless_binary_returns_nonzero_for_unknown_printer() {
    let result = Command::new(env!("CARGO_BIN_EXE_lumislice-gui"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .arg("--open")
        .arg(cube())
        .args([
            "--printer",
            "not-a-printer",
            "--slice",
            "--layer-height",
            "0.3",
        ])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("unknown printer"));
}

#[test]
fn headless_binary_selects_a_project_platform_and_exports_its_job() {
    use lumislice_core::PrinterDatabase;
    use lumislice_gui::platform::{Platform, Platforms};
    use lumislice_gui::print_settings::{PrintSettings, ProjectPrintProfile};
    use lumislice_gui::{engine, project, scene::Scene};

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

    let make_platform = |id, name: &str| {
        let profile = ProjectPrintProfile::from_parts(
            &printer,
            None,
            PrintSettings::from_profiles(&printer, None),
        );
        Platform::new(id, name.into(), printer.clone(), profile)
    };
    let mut fine = make_platform(2, "Fine");
    fine.print_profile.settings_mut().layer_height_mm = 0.1;
    let mut fast = make_platform(7, "Fast");
    fast.printer.resolution_x = 32;
    fast.printer.id = "fast-project-printer".into();
    fast.print_profile.printer_id = fast.printer.id.clone();
    fast.print_profile.settings_mut().layer_height_mm = 0.25;
    fast.print_profile.settings_mut().exposure_s = 7.5;
    for platform in [&mut fine, &mut fast] {
        let mut scene = Scene::default();
        engine::load_model_into_scene(&mut scene, &printer, cube()).unwrap();
        platform.scene = scene;
    }
    let project_path = output_path().with_extension("lmsproj");
    project::save_platforms(
        &project_path,
        &Platforms::from_parts(vec![fine, fast], 2).unwrap(),
    )
    .unwrap();

    let output = output_path();
    let selected = Command::new(env!("CARGO_BIN_EXE_lumislice-gui"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .arg("--open")
        .arg(&project_path)
        .args([
            "--printer",
            "project-printer",
            "--platform",
            "Fast",
            "--slice",
            "--export",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        selected.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&selected.stdout),
        String::from_utf8_lossy(&selected.stderr)
    );
    assert!(String::from_utf8_lossy(&selected.stdout).contains("Layers: 40"));
    let output = output.with_extension("ctb");
    let inspected = lumislice_fileformats::inspect::read_path(&output).unwrap();
    assert_eq!(inspected.job.layers.len(), 40);
    assert_eq!(inspected.job.normal.exposure_s, 7.5);
    assert_eq!(inspected.job.resolution, (32, 64));

    let default_active = Command::new(env!("CARGO_BIN_EXE_lumislice-gui"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .arg("--open")
        .arg(&project_path)
        .args(["--printer", "project-printer", "--slice"])
        .output()
        .unwrap();
    assert!(default_active.status.success());
    assert!(String::from_utf8_lossy(&default_active.stdout).contains("Layers: 100"));

    std::fs::remove_file(output).unwrap();
    std::fs::remove_file(project_path).unwrap();
}
