use crate::{Error, Result};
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
    migrate_home(&destination, &legacy_suite_home(), &legacy_home())?;
    Ok(destination)
}

pub fn final_home() -> PathBuf {
    data_base().join(if cfg!(windows) {
        "MEAIS Suite"
    } else {
        "meais-suite"
    })
}

// Migration: previous shared data folder name, looked up only to move its contents.
fn legacy_suite_home() -> PathBuf {
    data_base().join(if cfg!(windows) {
        "VOXPrint AI Suite"
    } else {
        "voxprint-ai-suite"
    })
}

// Migration: older shared data folder name, looked up only to move its contents.
pub fn legacy_home() -> PathBuf {
    data_base().join(if cfg!(windows) {
        "Voxprint"
    } else {
        "voxprint"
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

fn migrate_home(destination: &Path, suite_source: &Path, legacy_source: &Path) -> Result<()> {
    if fs::symlink_metadata(destination).is_ok() {
        return Ok(());
    }
    let source = if suite_source.is_dir() {
        suite_source
    } else {
        legacy_source
    };
    migrate_legacy_home(source, destination)
}

fn migrate_legacy_home(source: &Path, destination: &Path) -> Result<()> {
    if source == destination
        || !source.is_dir()
        || source
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Ok(());
    }
    if fs::symlink_metadata(destination).is_ok() {
        return Ok(());
    }
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
    match fs::rename(source, destination) {
        Ok(()) => crate::util::sync_directory(parent),
        Err(error)
            if error.raw_os_error() == Some(18)
                || error.kind() == std::io::ErrorKind::CrossesDevices =>
        {
            copy_home_and_retire(source, destination)
        }
        Err(error) => Err(Error::io(destination, error)),
    }
}

fn copy_home_and_retire(source: &Path, destination: &Path) -> Result<()> {
    let staging = destination.with_file_name(format!(
        ".{}.migrating",
        destination
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    ));
    if fs::symlink_metadata(&staging).is_ok() {
        return Err(Error::io(
            &staging,
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "home migration staging path exists",
            ),
        ));
    }
    copy_tree(source, &staging)?;
    let marker = serde_json::json!({"schema": 1, "from": source, "to": destination});
    crate::util::atomic_json(&staging.join(".meais-home-migration.json"), &marker)?;
    fs::rename(&staging, destination).map_err(|e| Error::io(destination, e))?;
    let retired = source.with_file_name(format!(
        "{}.migrated-{}",
        source.file_name().unwrap_or_default().to_string_lossy(),
        crate::util::unix_timestamp() / 86_400
    ));
    fs::rename(source, retired).map_err(|e| Error::io(source, e))?;
    Ok(())
}

fn copy_tree(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir(destination).map_err(|e| Error::io(destination, e))?;
    for entry in fs::read_dir(source).map_err(|e| Error::io(source, e))? {
        let entry = entry.map_err(|e| Error::io(source, e))?;
        let target = destination.join(entry.file_name());
        let kind = entry.file_type().map_err(|e| Error::io(entry.path(), e))?;
        if kind.is_symlink() {
            let link = fs::read_link(entry.path()).map_err(|e| Error::io(entry.path(), e))?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(link, &target).map_err(|e| Error::io(&target, e))?;
            #[cfg(windows)]
            return Err(Error::io(
                &target,
                std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "cannot migrate a symbolic link safely",
                ),
            ));
        } else if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target).map_err(|e| Error::io(&target, e))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn migration_dirs() -> (TempDir, PathBuf, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let destination = temp.path().join("new-home");
        let suite_source = temp.path().join("previous-suite");
        let legacy_source = temp.path().join("older-home");
        (temp, destination, suite_source, legacy_source)
    }

    fn write_sentinel(home: &Path, contents: &str) {
        fs::create_dir_all(home).unwrap();
        fs::write(home.join("sentinel"), contents).unwrap();
    }

    #[test]
    fn previous_suite_dir_is_migrated_to_new_home() {
        let (_temp, destination, suite_source, legacy_source) = migration_dirs();
        write_sentinel(&suite_source, "previous suite");
        write_sentinel(&legacy_source, "older home");

        migrate_home(&destination, &suite_source, &legacy_source).unwrap();

        assert_eq!(
            fs::read_to_string(destination.join("sentinel")).unwrap(),
            "previous suite"
        );
        assert!(!suite_source.exists());
        assert_eq!(
            fs::read_to_string(legacy_source.join("sentinel")).unwrap(),
            "older home"
        );
    }

    #[test]
    fn older_home_is_migrated_when_previous_suite_is_absent() {
        let (_temp, destination, suite_source, legacy_source) = migration_dirs();
        write_sentinel(&legacy_source, "older home");

        migrate_home(&destination, &suite_source, &legacy_source).unwrap();

        assert_eq!(
            fs::read_to_string(destination.join("sentinel")).unwrap(),
            "older home"
        );
        assert!(!legacy_source.exists());
    }

    #[test]
    fn existing_new_home_and_legacy_dirs_are_untouched() {
        let (_temp, destination, suite_source, legacy_source) = migration_dirs();
        write_sentinel(&destination, "current home");
        write_sentinel(&suite_source, "previous suite");
        write_sentinel(&legacy_source, "older home");

        migrate_home(&destination, &suite_source, &legacy_source).unwrap();

        assert_eq!(
            fs::read_to_string(destination.join("sentinel")).unwrap(),
            "current home"
        );
        assert_eq!(
            fs::read_to_string(suite_source.join("sentinel")).unwrap(),
            "previous suite"
        );
        assert_eq!(
            fs::read_to_string(legacy_source.join("sentinel")).unwrap(),
            "older home"
        );
    }
}
