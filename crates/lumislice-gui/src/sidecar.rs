use serde_json::json;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
pub enum Sidecar {
    GenerationVulkan,
    StableDiffusionCpp,
}

impl Sidecar {
    fn file_name(self) -> &'static str {
        match self {
            Self::GenerationVulkan => {
                if cfg!(windows) {
                    "lumislice-gen-vulkan.exe"
                } else {
                    "lumislice-gen-vulkan"
                }
            }
            Self::StableDiffusionCpp => {
                if cfg!(windows) {
                    "sd-cli.exe"
                } else {
                    "sd-cli"
                }
            }
        }
    }

    fn report_name(self) -> &'static str {
        match self {
            Self::GenerationVulkan => "generation_vulkan",
            Self::StableDiffusionCpp => "stable_diffusion_cpp",
        }
    }
}

fn candidates(executable: &Path, sidecar: Sidecar) -> Vec<PathBuf> {
    let Some(bin_dir) = executable.parent() else {
        return Vec::new();
    };
    let mut paths = vec![bin_dir.join("generation").join(sidecar.file_name())];
    if let Some(prefix) = bin_dir.parent() {
        paths.push(
            prefix
                .join("lib")
                .join("lumislice")
                .join("generation")
                .join(sidecar.file_name()),
        );
    }
    paths
}

pub fn installed_sidecar(executable: &Path, sidecar: Sidecar) -> io::Result<PathBuf> {
    let candidates = candidates(executable, sidecar);
    if let Some(path) = candidates.iter().find(|path| path.is_file()) {
        return Ok(path.clone());
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "installed {} sidecar not found; searched {}",
            sidecar.file_name(),
            candidates
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    ))
}

pub fn write_report_if_requested(args: &[OsString]) -> Option<Result<(), String>> {
    if !args.iter().any(|arg| arg == "--sidecar-report") {
        return None;
    }
    let [flag, output] = args else {
        return Some(Err("usage: --sidecar-report <output.json>".to_owned()));
    };
    if flag != "--sidecar-report" || output.is_empty() {
        return Some(Err("usage: --sidecar-report <output.json>".to_owned()));
    }
    Some(write_report(Path::new(output)))
}

fn write_report(output: &Path) -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut report = json!({"schema": 1});
    for sidecar in [Sidecar::GenerationVulkan, Sidecar::StableDiffusionCpp] {
        let path = installed_sidecar(&executable, sidecar).map_err(|error| error.to_string())?;
        report[sidecar.report_name()] = json!(path);
    }
    let bytes = serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?;
    fs::write(output, bytes).map_err(|error| format!("{}: {error}", output.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("lumislice-sidecar-{}-{unique}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"fixture").unwrap();
    }

    #[test]
    fn discovers_portable_sidecars_relative_to_executable() {
        let temp = TestDir::new();
        let executable = temp.0.join("lumislice");
        touch(&executable);
        for sidecar in [Sidecar::GenerationVulkan, Sidecar::StableDiffusionCpp] {
            let expected = temp.0.join("generation").join(sidecar.file_name());
            touch(&expected);
            assert_eq!(installed_sidecar(&executable, sidecar).unwrap(), expected);
        }
    }

    #[test]
    fn discovers_linux_installed_sidecars_under_lib() {
        let temp = TestDir::new();
        let executable = temp.0.join("bin").join("lumislice");
        touch(&executable);
        for sidecar in [Sidecar::GenerationVulkan, Sidecar::StableDiffusionCpp] {
            let expected = temp
                .0
                .join("lib")
                .join("lumislice")
                .join("generation")
                .join(sidecar.file_name());
            touch(&expected);
            assert_eq!(installed_sidecar(&executable, sidecar).unwrap(), expected);
        }
    }

    #[test]
    fn missing_installed_sidecar_is_an_error() {
        let temp = TestDir::new();
        let executable = temp.0.join("lumislice");
        touch(&executable);
        let error = installed_sidecar(&executable, Sidecar::GenerationVulkan).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(error.to_string().contains("generation"));
    }

    #[test]
    fn report_option_requires_exactly_one_output() {
        assert!(write_report_if_requested(&[]).is_none());
        assert!(
            write_report_if_requested(&[OsString::from("--sidecar-report")])
                .unwrap()
                .is_err()
        );
        assert!(write_report_if_requested(&[
            OsString::from("--sidecar-report"),
            OsString::from("report.json"),
            OsString::from("extra")
        ])
        .unwrap()
        .is_err());
    }
}
