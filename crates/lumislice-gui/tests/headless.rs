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
