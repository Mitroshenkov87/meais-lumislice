use lumislice_core::PrinterDatabase;
use lumislice_fileformats::{anycubic, ctb, ctb_encrypted, profile};
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[test]
fn sample_cube_produces_valid_ctb_v4() {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let output_path = std::env::temp_dir().join(format!(
        "lumislice-cube-{}-{unique}.ctb",
        std::process::id()
    ));

    let result = Command::new(env!("CARGO_BIN_EXE_lumislice"))
        .current_dir(workspace)
        .arg("assets/cube.stl")
        .arg(&output_path)
        .args([
            "--resolution-x",
            "64",
            "--resolution-y",
            "64",
            "--display-mm-x",
            "12.8",
            "--display-mm-y",
            "12.8",
            "--machine-z",
            "20",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "CLI failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("Layers: 200"));

    let bytes = fs::read(&output_path).unwrap();
    assert_eq!(read_u32(&bytes, 0), ctb::MAGIC_CTB_V4);
    assert_eq!(read_u32(&bytes, 0x64), 0);
    assert_eq!(read_u32(&bytes, 4), 4);
    let layer_count = read_u32(&bytes, 0x44);
    assert!(layer_count > 0);
    assert_eq!(layer_count, 200);

    let table_offset = read_u32(&bytes, 0x40) as usize;
    for layer_index in 0..layer_count as usize {
        let entry = table_offset + layer_index * 36;
        let data_offset = read_u32(&bytes, entry + 12) as usize;
        let data_len = read_u32(&bytes, entry + 16) as usize;
        let encoded = &bytes[data_offset..data_offset + data_len];
        let decoded = ctb::decode_rle(encoded, 64 * 64).unwrap();
        assert!(
            decoded.iter().any(|&pixel| pixel == 0xFF),
            "layer {layer_index} is empty"
        );
    }

    let last_entry = table_offset + (layer_count as usize - 1) * 36;
    let last_z = f32::from_le_bytes(bytes[last_entry..last_entry + 4].try_into().unwrap());
    assert_eq!(last_z, 10.0);

    for (header_field, width, height) in [(0x48, 200, 125), (0x3C, 400, 300)] {
        let preview_offset = read_u32(&bytes, header_field) as usize;
        assert_eq!(read_u32(&bytes, preview_offset), width);
        assert_eq!(read_u32(&bytes, preview_offset + 4), height);
        let image_offset = read_u32(&bytes, preview_offset + 8) as usize;
        let image_len = read_u32(&bytes, preview_offset + 12) as usize;
        assert_eq!(image_offset, preview_offset + 32);
        let preview = ctb::decode_preview_rle(
            &bytes[image_offset..image_offset + image_len],
            width,
            height,
        )
        .unwrap();
        assert!(preview.iter().any(|&pixel| pixel != 0));
        assert!(preview.iter().any(|&pixel| pixel == 0));
    }

    fs::remove_file(output_path).unwrap();
}

fn workspace_and_temp(extension: &str) -> (PathBuf, PathBuf) {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let output = std::env::temp_dir().join(format!(
        "lumislice-printer-{}-{unique}.{extension}",
        std::process::id()
    ));
    (workspace, output)
}

fn run_cli(workspace: &PathBuf, output: &PathBuf, profile_args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_lumislice"))
        .current_dir(workspace)
        .arg("assets/cube.stl")
        .arg(output)
        .args(profile_args)
        .output()
        .unwrap()
}

#[test]
fn printer_profile_writes_matching_encrypted_ctb_and_imports_back() {
    let database = PrinterDatabase::built_in().unwrap();
    let printer = database.get("elegoo-mars-2").unwrap();
    let (workspace, encrypted_path) = workspace_and_temp("ctb");
    let result = run_cli(
        &workspace,
        &encrypted_path,
        &["--printer", "ELEGOO_mars 2", "--layer-height", "10"],
    );
    assert!(
        result.status.success(),
        "CLI failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );

    let bytes = fs::read(&encrypted_path).unwrap();
    assert_eq!(read_u32(&bytes, 0), ctb_encrypted::MAGIC_CTB_ENCRYPTED);
    let job = ctb_encrypted::read(
        &bytes,
        &ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
    )
    .unwrap();
    assert_eq!(job.resolution, (printer.resolution_x, printer.resolution_y));
    assert_eq!(job.display_mm, (printer.display_mm_x, printer.display_mm_y));
    assert_eq!(job.machine_z_mm, printer.build_height_mm);
    assert_eq!(job.machine_name, printer.full_name());

    let (workspace, imported_path) = workspace_and_temp("ctb");
    let result = run_cli(
        &workspace,
        &imported_path,
        &[
            "--printer-file",
            encrypted_path.to_str().unwrap(),
            "--format",
            "ctb",
        ],
    );
    assert!(
        result.status.success(),
        "import CLI failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let imported = profile::read_machine_profile(&fs::read(&imported_path).unwrap()).unwrap();
    assert_eq!(imported.resolution, job.resolution);
    assert_eq!(imported.display_mm, job.display_mm);
    assert_eq!(imported.build_height_mm, job.machine_z_mm);
    assert_eq!(imported.format_version, Some(4));
    assert_eq!(imported.encryption_required, Some(false));

    fs::remove_file(encrypted_path).unwrap();
    fs::remove_file(imported_path).unwrap();
}

#[test]
fn list_printers_filters_by_vendor() {
    let result = Command::new(env!("CARGO_BIN_EXE_lumislice"))
        .args(["--list-printers", "Elegoo"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let stdout = String::from_utf8(result.stdout).unwrap();
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines.len(), 26);
    assert!(lines.iter().all(|line| line.starts_with("Elegoo\t")));
    assert!(stdout.contains("Mars 5 Ultra\telegoo-mars-5-ultra"));
}

#[test]
fn version_flag_prints_application_version() {
    let result = Command::new(env!("CARGO_BIN_EXE_lumislice"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        "lumislice 10.11.0\n"
    );
}

#[test]
fn hollow_cube_slices_after_drain_hole_subtraction() {
    let (workspace, output_path) = workspace_and_temp("ctb");
    let result = run_cli(
        &workspace,
        &output_path,
        &[
            "--hollow",
            "--wall-thickness",
            "2",
            "--drain-hole-diameter",
            "5",
            "--infill-density",
            "30",
            "--resolution-x",
            "64",
            "--resolution-y",
            "64",
            "--display-mm-x",
            "12.8",
            "--display-mm-y",
            "12.8",
            "--machine-z",
            "20",
            "--layer-height",
            "0.25",
        ],
    );
    assert!(
        result.status.success(),
        "hollow CLI failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );

    let bytes = fs::read(&output_path).unwrap();
    assert_eq!(read_u32(&bytes, 0), ctb::MAGIC_CTB_V4);
    let layer_count = read_u32(&bytes, 0x44);
    assert_eq!(layer_count, 40);
    let table_offset = read_u32(&bytes, 0x40) as usize;
    for layer_index in 0..layer_count as usize {
        let entry = table_offset + layer_index * 36;
        let data_offset = read_u32(&bytes, entry + 12) as usize;
        let data_len = read_u32(&bytes, entry + 16) as usize;
        let decoded =
            ctb::decode_rle(&bytes[data_offset..data_offset + data_len], 64 * 64).unwrap();
        assert!(decoded.iter().any(|&pixel| pixel == 0xFF));
    }
    fs::remove_file(output_path).unwrap();
}

#[test]
fn anycubic_profile_writes_native_pm4u_archive() {
    let (workspace, output_path) = workspace_and_temp("pm4u");
    let result = run_cli(
        &workspace,
        &output_path,
        &[
            "--printer",
            "Anycubic Photon Mono 4 Ultra",
            "--resolution-x",
            "64",
            "--resolution-y",
            "64",
            "--display-mm-x",
            "12.8",
            "--display-mm-y",
            "12.8",
            "--machine-z",
            "20",
            "--layer-height",
            "0.25",
        ],
    );
    assert!(
        result.status.success(),
        "PM4U CLI failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let bytes = fs::read(&output_path).unwrap();
    assert_eq!(&bytes[..2], b"PK");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert_eq!(archive.len(), 46);
    let mut settings = String::new();
    archive
        .by_name("anycubic_photon_resins.pwsp")
        .unwrap()
        .read_to_string(&mut settings)
        .unwrap();
    assert!(settings.contains("\"key_suffix\": \"pm4u\""));
    assert!(settings.contains("\"res_x\": 64"));
    let mut layer = Vec::new();
    archive
        .by_name("layer_images/layer_0.pw0Img")
        .unwrap()
        .read_to_end(&mut layer)
        .unwrap();
    let pixels = anycubic::decode_pw0_rle(&layer, 64 * 64).unwrap();
    assert!(pixels.iter().any(|pixel| *pixel != 0));
    fs::remove_file(output_path).unwrap();
}

fn write_cube_stl(file: &mut dyn Write, size: f32, z: f32) {
    let a = [0.0, 0.0, z];
    let b = [size, 0.0, z];
    let c = [size, size, z];
    let d = [0.0, size, z];
    let e = [0.0, 0.0, z + size];
    let f = [size, 0.0, z + size];
    let g = [size, size, z + size];
    let h = [0.0, size, z + size];
    let triangles = [
        [a, c, b],
        [a, d, c],
        [e, f, g],
        [e, g, h],
        [a, b, f],
        [a, f, e],
        [b, c, g],
        [b, g, f],
        [c, d, h],
        [c, h, g],
        [d, a, e],
        [d, e, h],
    ];
    for triangle in triangles {
        writeln!(file, "facet normal 0 0 0").unwrap();
        writeln!(file, "outer loop").unwrap();
        for vertex in triangle {
            writeln!(file, "vertex {} {} {}", vertex[0], vertex[1], vertex[2]).unwrap();
        }
        writeln!(file, "endloop").unwrap();
        writeln!(file, "endfacet").unwrap();
    }
}

#[test]
fn overhang_with_medium_supports_slices_to_valid_ctb() {
    let (_, stl_path) = workspace_and_temp("stl");
    let (workspace, output_path) = workspace_and_temp("ctb");
    let mut file = fs::File::create(&stl_path).unwrap();
    writeln!(file, "solid overhang").unwrap();
    write_cube_stl(&mut file, 4.0, 0.0);
    write_cube_stl(&mut file, 1.0, 6.0);
    writeln!(file, "endsolid overhang").unwrap();
    drop(file);

    let result = Command::new(env!("CARGO_BIN_EXE_lumislice"))
        .current_dir(&workspace)
        .arg(&stl_path)
        .arg(&output_path)
        .args([
            "--supports",
            "medium",
            "--resolution-x",
            "64",
            "--resolution-y",
            "64",
            "--display-mm-x",
            "12.8",
            "--display-mm-y",
            "12.8",
            "--machine-z",
            "20",
            "--layer-height",
            "0.25",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "supports CLI failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );

    let bytes = fs::read(&output_path).unwrap();
    assert_eq!(read_u32(&bytes, 0), ctb::MAGIC_CTB_V4);
    let layer_count = read_u32(&bytes, 0x44);
    assert_eq!(layer_count, 28);
    let table_offset = read_u32(&bytes, 0x40) as usize;
    for layer_index in 0..layer_count as usize {
        let entry = table_offset + layer_index * 36;
        let data_offset = read_u32(&bytes, entry + 12) as usize;
        let data_len = read_u32(&bytes, entry + 16) as usize;
        let decoded =
            ctb::decode_rle(&bytes[data_offset..data_offset + data_len], 64 * 64).unwrap();
        assert!(decoded.iter().any(|&pixel| pixel == 0xFF));
    }

    fs::remove_file(stl_path).unwrap();
    fs::remove_file(output_path).unwrap();
}

#[test]
fn obj_and_advanced_options_run_through_the_real_cli_binary() {
    let (workspace, output_path) = workspace_and_temp("ctb");
    let (_, obj_path) = workspace_and_temp("obj");
    fs::write(
        &obj_path,
        "v 0 0 0\nv 10 0 0\nv 10 10 0\nv 0 10 0\nv 0 0 10\nv 10 0 10\nv 10 10 10\nv 0 10 10\nf 1 3 2\nf 1 4 3\nf 5 6 7\nf 5 7 8\nf 1 2 6\nf 1 6 5\nf 2 3 7\nf 2 7 6\nf 3 4 8\nf 3 8 7\nf 4 1 5\nf 4 5 8\n",
    )
    .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_lumislice"))
        .current_dir(workspace)
        .arg(&obj_path)
        .arg(&output_path)
        .args([
            "--resolution-x",
            "64",
            "--resolution-y",
            "64",
            "--display-mm-x",
            "30",
            "--display-mm-y",
            "30",
            "--machine-z",
            "20",
            "--layer-height",
            "0.1",
            "--bottom-layers",
            "1",
            "--anti-alias-level",
            "4",
            "--variable-layer",
            "3:0.2",
            "--layer-exposure",
            "2:8",
            "--layer-pwm",
            "2:120",
            "--rest-before-lift",
            "0.4",
            "--lift-height-2",
            "1.5",
            "--format",
            "ctb-encrypted",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "advanced CLI failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let job = ctb_encrypted::read(
        &fs::read(&output_path).unwrap(),
        &ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
    )
    .unwrap();
    fs::remove_file(output_path).unwrap();
    fs::remove_file(obj_path).unwrap();
    assert_eq!(job.anti_alias_level, 4);
    assert_eq!(job.layers[2].z_mm, 0.4);
    assert_eq!(job.layers[1].params.exposure_s, 8.0);
    assert_eq!(job.layers[1].params.light_pwm, 120);
    assert_eq!(job.layers[2].params.rest_before_lift_s, 0.4);
    assert_eq!(job.layers[2].params.lift_height_2_mm, 1.5);
    assert!(job.layers.iter().any(|layer| {
        layer
            .image
            .pixels
            .to_vec()
            .iter()
            .any(|pixel| *pixel != 0 && *pixel != 255)
    }));
}

#[test]
fn control_json_flag_emits_machine_readable_success_and_errors() {
    let result = Command::new(env!("CARGO_BIN_EXE_lumislice"))
        .args(["control", "session.info", "--json"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let value: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["result"]["backend"], "headless");
    assert!(result.stderr.is_empty());

    let result = Command::new(env!("CARGO_BIN_EXE_lumislice"))
        .args(["control", "not.registered", "--json"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    let value: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(value["ok"], false);
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Unknown control operation"));
}
