use crate::engine::{self, SliceOptions};
use crate::print_settings::PrintSettings;
use crate::scene::{ModelId, SceneModel};
use lumislice_core::{PrintEstimate, Printer};
use lumislice_fileformats::output::OutputFormat;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct ModelExport {
    pub bytes: usize,
    pub layers: usize,
    pub estimate: PrintEstimate,
}

#[derive(Clone, Debug)]
pub struct ModelExportResult {
    pub id: ModelId,
    pub name: String,
    pub path: PathBuf,
    pub result: Result<ModelExport, String>,
}

#[derive(Clone, Copy)]
pub struct SeparateExportOptions<'a> {
    pub folder: &'a Path,
    pub format: &'a OutputFormat,
    pub slice_options: SliceOptions,
}

pub fn supported_formats() -> Vec<OutputFormat> {
    vec![
        OutputFormat::Ctb,
        OutputFormat::CtbEncrypted,
        OutputFormat::Cbddlp,
        OutputFormat::Anycubic("pm4u"),
        OutputFormat::Anycubic("pm7"),
        OutputFormat::Anycubic("pm7m"),
        OutputFormat::Anycubic("pwsz"),
        OutputFormat::Anycubic("pp1"),
        OutputFormat::Anycubic("pp1m"),
    ]
}

pub fn export_models_separately(
    models: &[SceneModel],
    selected: &HashSet<ModelId>,
    printer: &Printer,
    settings: &PrintSettings,
    options: SeparateExportOptions<'_>,
) -> Result<Vec<ModelExportResult>, String> {
    options
        .format
        .ensure_supported()
        .map_err(|error| error.to_string())?;
    settings.validate()?;
    std::fs::create_dir_all(options.folder).map_err(|error| error.to_string())?;
    let paths = plan_paths(models, selected, options.folder, options.format.extension());
    let mut results = Vec::with_capacity(paths.len());
    for (model, path) in paths {
        let result = engine::slice_models_with_options_and_progress(
            std::slice::from_ref(model),
            &printer.machine_profile(),
            settings,
            options.slice_options,
            |_, _| {},
        )
        .and_then(|job| {
            let estimate = PrintEstimate::from_job(&job);
            let layers = job.layers.len();
            engine::export_with_options(&job, &path, options.format, None).map(|bytes| {
                ModelExport {
                    bytes,
                    layers,
                    estimate,
                }
            })
        });
        results.push(ModelExportResult {
            id: model.id,
            name: model.name.clone(),
            path,
            result,
        });
    }
    Ok(results)
}

pub fn plan_paths<'a>(
    models: &'a [SceneModel],
    selected: &HashSet<ModelId>,
    folder: &Path,
    extension: &str,
) -> Vec<(&'a SceneModel, PathBuf)> {
    let mut used = HashSet::new();
    models
        .iter()
        .filter(|model| selected.contains(&model.id))
        .map(|model| {
            let stem = safe_file_stem(&model.name);
            let mut suffix = 1_u32;
            let path = loop {
                let filename = if suffix == 1 {
                    format!("{stem}.{extension}")
                } else {
                    format!("{stem} ({suffix}).{extension}")
                };
                let path = folder.join(filename);
                let key = path.file_name().unwrap().to_string_lossy().to_lowercase();
                let is_new = used.insert(key);
                if !path.exists() && is_new {
                    break path;
                }
                suffix = suffix.saturating_add(1);
            };
            (model, path)
        })
        .collect()
}

pub fn safe_file_stem(name: &str) -> String {
    let mut stem: String = name
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
                )
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    stem = stem.trim().trim_matches('.').trim().to_owned();
    if stem.len() > 120 {
        let mut boundary = 120;
        while !stem.is_char_boundary(boundary) {
            boundary -= 1;
        }
        stem.truncate(boundary);
        stem = stem.trim_end().trim_end_matches('.').to_owned();
    }
    if stem.is_empty() || matches!(stem.as_str(), "." | "..") {
        stem = "model".into();
    }
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
            })
    {
        stem.insert(0, '_');
    }
    stem
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Scene;
    use lumislice_core::PrinterDatabase;
    use lumislice_slice::Mesh;
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn output_dir() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "lumislice-separate-export-{}-{unique}",
            std::process::id()
        ))
    }

    fn cube() -> Arc<Mesh> {
        Arc::new(
            lumislice_slice::stl::load_stl(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl"),
            )
            .unwrap(),
        )
    }

    fn printer() -> Printer {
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
        printer
    }

    #[test]
    fn filenames_preserve_unicode_and_avoid_duplicate_and_existing_paths() {
        assert_eq!(safe_file_stem("  Фигурка 🚀  "), "Фигурка 🚀");
        assert_eq!(safe_file_stem("a/b\\c:d"), "a_b_c_d");
        assert_eq!(safe_file_stem("..."), "model");
        assert_eq!(safe_file_stem("CON"), "_CON");

        let printer = printer();
        let mut scene = Scene::default();
        scene.add_model("Модель 🚀".into(), None, cube(), [30.0, 30.0]);
        scene.add_model("Модель 🚀".into(), None, cube(), [30.0, 30.0]);
        scene.add_model("модель 🚀".into(), None, cube(), [30.0, 30.0]);
        let selected = scene.models().iter().map(|model| model.id).collect();
        let folder = output_dir();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Модель 🚀.ctb"), []).unwrap();
        let paths = plan_paths(scene.models(), &selected, &folder, "ctb");
        let names: Vec<String> = paths
            .iter()
            .map(|(_, path)| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            vec![
                "Модель 🚀 (2).ctb",
                "Модель 🚀 (3).ctb",
                "модель 🚀 (4).ctb"
            ]
        );
        assert_eq!(printer.file_format, "ctb");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn selected_models_export_separately_and_failures_do_not_stop_other_files() {
        let printer = printer();
        let mut settings = PrintSettings::from_profiles(&printer, None);
        settings.layer_height_mm = 0.25;
        let mut scene = Scene::default();
        let first = scene.add_model("Первая".into(), None, cube(), [30.0, 30.0]);
        let second = scene.add_model("Second".into(), None, cube(), [30.0, 30.0]);
        let _third = scene.add_model("Skipped".into(), None, cube(), [30.0, 30.0]);
        let mut transform = scene.model(second).unwrap().transform;
        transform.position = [100.0, 100.0, 0.0];
        scene.set_transform(second, transform).unwrap();
        let selected = HashSet::from([first, second]);
        let folder = output_dir();
        let results = export_models_separately(
            scene.models(),
            &selected,
            &printer,
            &settings,
            SeparateExportOptions {
                folder: &folder,
                format: &OutputFormat::Ctb,
                slice_options: SliceOptions::default(),
            },
        )
        .unwrap();
        assert_eq!(results.len(), 2);
        assert!(results[0].result.is_ok());
        assert!(results[1].result.is_err());
        assert!(!folder.join("Skipped.ctb").exists());
        let success = results[0].result.as_ref().unwrap();
        assert_eq!(success.layers, 40);
        assert!(success.estimate.resin_volume_ml > 0.0);
        let inspected = lumislice_fileformats::inspect::read_path(&results[0].path).unwrap();
        assert_eq!(inspected.job.resolution, (64, 64));
        assert_eq!(inspected.job.layers.len(), success.layers);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
