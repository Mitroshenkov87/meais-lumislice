use crate::{engine, print_settings::PrintSettings, scene::Scene};
use lumislice_core::{PrintJob, Printer};
use lumislice_slice::Mesh;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CalibrationConfig {
    pub width_mm: f32,
    pub depth_mm: f32,
    pub height_mm: f32,
    pub exposures_s: Vec<f32>,
}

impl Default for CalibrationConfig {
    fn default() -> Self {
        Self {
            width_mm: 10.0,
            depth_mm: 10.0,
            height_mm: 2.0,
            exposures_s: vec![1.5, 2.0, 2.5, 3.0, 3.5],
        }
    }
}

impl CalibrationConfig {
    pub fn validate(&self) -> Result<(), String> {
        for (name, value) in [
            ("calibration width", self.width_mm),
            ("calibration depth", self.depth_mm),
            ("calibration height", self.height_mm),
        ] {
            if !value.is_finite() || !(0.1..=100.0).contains(&value) {
                return Err(format!("{name} must be between 0.1 and 100 mm"));
            }
        }
        if self.exposures_s.is_empty() || self.exposures_s.len() > 32 {
            return Err("calibration requires between 1 and 32 exposure values".into());
        }
        if self
            .exposures_s
            .iter()
            .any(|value| !value.is_finite() || !(0.01..=600.0).contains(value))
        {
            return Err("calibration exposures must be between 0.01 and 600 seconds".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct CalibrationJob {
    pub exposure_s: f32,
    pub job: PrintJob,
}

#[derive(Debug, Serialize)]
struct CalibrationManifest<'a> {
    format_version: u32,
    printer_id: &'a str,
    layer_height_mm: f32,
    bottom_exposure_s: f32,
    bottom_layers: u32,
    tests: Vec<CalibrationManifestEntry>,
}

#[derive(Debug, Serialize)]
struct CalibrationManifestEntry {
    exposure_s: f32,
    file: String,
    layers: usize,
    bytes: usize,
}

pub fn generate(
    printer: &Printer,
    base_settings: &PrintSettings,
    config: &CalibrationConfig,
) -> Result<Vec<CalibrationJob>, String> {
    config.validate()?;
    base_settings.validate()?;
    let mesh = calibration_mesh(config)?;
    let mut scene = Scene::default();
    scene.add_model(
        "Exposure calibration".into(),
        None,
        Arc::new(mesh),
        [printer.display_mm_x, printer.display_mm_y],
    );
    config
        .exposures_s
        .iter()
        .map(|&exposure_s| {
            let mut settings = base_settings.clone();
            settings.exposure_s = exposure_s;
            settings.variable_layers.clear();
            settings.layer_edits.clear();
            let job = engine::slice_models(scene.models(), &printer.machine_profile(), &settings)?;
            Ok(CalibrationJob { exposure_s, job })
        })
        .collect()
}

pub fn write(
    output_dir: &Path,
    printer: &Printer,
    base_settings: &PrintSettings,
    config: &CalibrationConfig,
) -> Result<Vec<PathBuf>, String> {
    let jobs = generate(printer, base_settings, config)?;
    std::fs::create_dir_all(output_dir).map_err(|error| error.to_string())?;
    let mut paths = Vec::new();
    let mut entries = Vec::new();
    for (index, test) in jobs.into_iter().enumerate() {
        let stem = format!("exposure-{:02}-{:.2}s", index + 1, test.exposure_s).replace('.', "_");
        let file_name = format!(
            "{stem}.{}",
            engine::OutputFormat::native(printer).extension()
        );
        let path = output_dir.join(file_name);
        let bytes = engine::export_native(&test.job, printer, &path)?;
        entries.push(CalibrationManifestEntry {
            exposure_s: test.exposure_s,
            file: path.file_name().unwrap().to_string_lossy().into_owned(),
            layers: test.job.layers.len(),
            bytes,
        });
        paths.push(path);
    }
    let manifest = CalibrationManifest {
        format_version: 1,
        printer_id: &printer.id,
        layer_height_mm: base_settings.layer_height_mm,
        bottom_exposure_s: base_settings.bottom_exposure_s,
        bottom_layers: base_settings.bottom_layers,
        tests: entries,
    };
    let path = output_dir.join("calibration.json");
    let temporary = output_dir.join("calibration.json.tmp");
    let bytes = serde_json::to_vec_pretty(&manifest).map_err(|error| error.to_string())?;
    std::fs::write(&temporary, bytes).map_err(|error| error.to_string())?;
    std::fs::rename(temporary, &path).map_err(|error| error.to_string())?;
    paths.push(path);
    Ok(paths)
}

fn calibration_mesh(config: &CalibrationConfig) -> Result<Mesh, String> {
    let x = config.width_mm;
    let y = config.depth_mm;
    let z = config.height_mm;
    let vertices = [
        [0.0, 0.0, 0.0],
        [x, 0.0, 0.0],
        [x, y, 0.0],
        [0.0, y, 0.0],
        [0.0, 0.0, z],
        [x, 0.0, z],
        [x, y, z],
        [0.0, y, z],
    ];
    let faces = [
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [1, 2, 6],
        [1, 6, 5],
        [2, 3, 7],
        [2, 7, 6],
        [3, 0, 4],
        [3, 4, 7],
    ];
    Ok(Mesh {
        tris: faces
            .into_iter()
            .map(|face| face.map(|index| vertices[index]))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_one_native_job_per_exposure_and_a_manifest() {
        let mut printer = lumislice_core::PrinterDatabase::built_in()
            .unwrap()
            .get("elegoo-mars-3-pro")
            .unwrap()
            .clone();
        printer.resolution_x = 64;
        printer.resolution_y = 64;
        printer.display_mm_x = 30.0;
        printer.display_mm_y = 30.0;
        printer.build_height_mm = 20.0;
        let mut settings = PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        settings.bottom_layers = 1;
        let output = std::env::temp_dir().join(format!(
            "lumislice-calibration-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config = CalibrationConfig {
            exposures_s: vec![1.25, 3.5],
            ..CalibrationConfig::default()
        };
        let paths = write(&output, &printer, &settings, &config).unwrap();
        assert_eq!(paths.len(), 3);
        assert!(paths.iter().all(|path| path.is_file()));
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(output.join("calibration.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["tests"].as_array().unwrap().len(), 2);
        assert_eq!(manifest["tests"][0]["exposure_s"], 1.25);
        assert_eq!(manifest["tests"][1]["exposure_s"], 3.5);
        for (index, exposure) in [1.25, 3.5].into_iter().enumerate() {
            let bytes = std::fs::read(&paths[index]).unwrap();
            let job = lumislice_fileformats::ctb_encrypted::read(
                &bytes,
                &lumislice_fileformats::ctb_encrypted::EncryptionMaterial::uvtools_compatible(),
            )
            .unwrap();
            assert_eq!(job.normal.exposure_s, exposure);
            assert!(job.layers.iter().all(|layer| layer.image.nonzero() > 0));
        }
        std::fs::remove_dir_all(output).unwrap();
    }
}
