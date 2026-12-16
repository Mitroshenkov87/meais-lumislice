use crate::Result;
use serde_json::Value;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SuitePaths {
    home: PathBuf,
    models: PathBuf,
}

impl SuitePaths {
    pub fn discover() -> Result<Self> {
        let home = discover_home()?;
        let models = models_dir(&home);
        Ok(Self { home, models })
    }

    pub fn from_home(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        let models = models_dir(&home);
        Self { home, models }
    }

    pub fn with_models(home: impl Into<PathBuf>, models: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            models: models.into(),
        }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }
    pub fn models_dir(&self) -> &Path {
        &self.models
    }
    pub fn state_dir(&self) -> PathBuf {
        self.home.join("state")
    }
    pub fn shared_dir(&self) -> PathBuf {
        self.home.join("shared")
    }
    pub fn shared_manifest(&self) -> PathBuf {
        self.shared_dir().join("manifest.json")
    }
    pub fn queue_file(&self) -> PathBuf {
        self.state_dir().join("mdl-queue.json")
    }
    pub fn status_file(&self) -> PathBuf {
        self.state_dir().join("mdl-status.json")
    }
    pub fn worker_lock(&self) -> PathBuf {
        self.state_dir().join("mdl-worker.lock")
    }
    pub fn queue_lock(&self) -> PathBuf {
        self.state_dir().join("mdl-queue.lock")
    }
    pub fn descriptor_cache_dir(&self) -> PathBuf {
        self.state_dir().join("mdl-descriptors")
    }
}

pub fn discover_home() -> Result<PathBuf> {
    if let Some(path) = env::var_os("MEAIS_HOME").filter(|v| !v.is_empty()) {
        let text = path.to_string_lossy();
        if !text.trim().is_empty() {
            return Ok(PathBuf::from(path));
        }
    }
    let destination = final_home();
    Ok(destination)
}

pub fn final_home() -> PathBuf {
    data_base().join(if cfg!(windows) {
        "MEAIS Suite"
    } else {
        "meais-suite"
    })
}

fn data_base() -> PathBuf {
    if cfg!(windows) {
        return env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join("AppData").join("Local"));
    }
    if let Some(path) = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return path;
    }
    home_dir().join(".local").join("share")
}

fn home_dir() -> PathBuf {
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn models_dir(home: &Path) -> PathBuf {
    if let Some(path) = env::var_os("MEAIS_MODELS_DIR").and_then(absolute_override) {
        return path;
    }
    let state = home.join("state");
    if let Ok(bytes) = fs::read(state.join("suite.json")) {
        if let Ok(document) = serde_json::from_slice::<Value>(&bytes) {
            if let Some(path) = document
                .get("models_dir")
                .and_then(Value::as_str)
                .and_then(|s| absolute_override(s.into()))
            {
                return path;
            }
        }
    }
    if let Ok(text) = fs::read_to_string(state.join("models_dir.txt")) {
        if let Some(line) = text.lines().find(|line| !line.trim().is_empty()) {
            if let Some(path) = absolute_override(line.into()) {
                return path;
            }
        }
    }
    home.join("models")
}

fn absolute_override(value: std::ffi::OsString) -> Option<PathBuf> {
    let text = value.to_string_lossy();
    let trimmed = text.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let expanded = if trimmed == "~" {
        home_dir()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home_dir().join(rest)
    } else {
        PathBuf::from(trimmed)
    };
    expanded.is_absolute().then_some(expanded)
}
