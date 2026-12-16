use crate::store::{link_or_copy_regular, LinkMode, Store, StoreFile};
use crate::util::{
    atomic_write, safe_relative_path, sha256_bytes, temporary_path, valid_app_id, valid_id,
};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const VIEW_MARKER: &str = ".meais-view.json";
/// Read-compat: marker name written by earlier versions.
pub const OLD_VIEW_MARKER: &str = ".voxprint-view.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewMarker {
    pub schema: u8,
    pub key: String,
    pub files: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub modes: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewStatus {
    Ok,
    Absent,
    Stub,
    MissingBlobs,
}

pub fn file_set_digest(files: &BTreeMap<String, String>) -> String {
    let listing = files
        .iter()
        .map(|(path, digest)| format!("{path}\t{}", digest.to_ascii_lowercase()))
        .collect::<Vec<_>>()
        .join("\n");
    sha256_bytes(listing.as_bytes())[..12].into()
}

pub fn view_directory(
    root: &Path,
    app: &str,
    model_id: &str,
    files: &BTreeMap<String, String>,
) -> Result<PathBuf> {
    if !valid_app_id(app) || !valid_id(model_id) {
        return Err(Error::UnsafePath(format!("{app}/{model_id}")));
    }
    Ok(root
        .join("views")
        .join(app)
        .join(format!("{model_id}-{}", file_set_digest(files))))
}

pub struct ViewBuilder<'a> {
    store: &'a Store,
    app: &'a str,
}

impl<'a> ViewBuilder<'a> {
    pub fn new(store: &'a Store, app: &'a str) -> Self {
        Self { store, app }
    }

    pub fn directory(
        &self,
        model_id: &str,
        files: &BTreeMap<String, StoreFile>,
    ) -> Result<PathBuf> {
        view_directory(self.store.root(), self.app, model_id, &digest_map(files))
    }

    pub fn inspect(
        &self,
        model_id: &str,
        files: &BTreeMap<String, StoreFile>,
    ) -> Result<ViewStatus> {
        let folder = self.directory(model_id, files)?;
        for file in files.values() {
            if !self.store.blob_ready(file) {
                return Ok(if fs::symlink_metadata(&folder).is_ok() {
                    ViewStatus::Stub
                } else {
                    ViewStatus::MissingBlobs
                });
            }
        }
        let metadata = match fs::symlink_metadata(&folder) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ViewStatus::Absent),
            Err(e) => return Err(Error::io(&folder, e)),
        };
        if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
            return Ok(ViewStatus::Stub);
        }
        Ok(if self.valid_view(&folder, model_id, files)? {
            ViewStatus::Ok
        } else {
            ViewStatus::Stub
        })
    }

    pub fn materialize(
        &self,
        model_id: &str,
        files: &BTreeMap<String, StoreFile>,
    ) -> Result<PathBuf> {
        if files.is_empty() {
            return Err(Error::Manifest(
                "a model view needs at least one file".into(),
            ));
        }
        let folder = self.directory(model_id, files)?;
        if self.inspect(model_id, files)? == ViewStatus::Ok {
            return Ok(folder);
        }
        for file in files.values() {
            if !self.store.blob_ready(file) {
                return Err(Error::Download(format!(
                    "cannot build {model_id}: blob {} is missing or unverified",
                    file.sha256
                )));
            }
        }
        let base = folder.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(base).map_err(|e| Error::io(base, e))?;
        if fs::symlink_metadata(base)
            .map_err(|e| Error::io(base, e))?
            .file_type()
            .is_symlink()
        {
            return Err(Error::io(
                base,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "view parent must not be a symlink",
                ),
            ));
        }
        let staging = temporary_path(&folder, &format!("staging-{}", std::process::id()));
        remove_staging(&staging)?;
        fs::create_dir(&staging).map_err(|e| Error::io(&staging, e))?;
        let result = (|| {
            let mut modes = BTreeMap::new();
            for (name, file) in files {
                let relative = safe_relative_path(name)?;
                let destination = staging.join(relative);
                let mode = link_or_copy_regular(
                    &self.store.blob_path(&file.sha256),
                    &destination,
                    ".linking",
                )?;
                if mode != LinkMode::Hardlink {
                    modes.insert(
                        name.clone(),
                        match mode {
                            LinkMode::Copy => "copy",
                            LinkMode::Reused => "reused",
                            LinkMode::Hardlink => "hardlink",
                        }
                        .into(),
                    );
                }
            }
            let marker = ViewMarker {
                schema: 1,
                key: model_id.into(),
                files: digest_map(files),
                modes,
            };
            let mut bytes = serde_json::to_vec_pretty(&marker)
                .map_err(|e| Error::json(staging.join(VIEW_MARKER), e))?;
            bytes.push(b'\n');
            atomic_write(&staging.join(VIEW_MARKER), &bytes)?;
            replace_view_directory(&staging, &folder, base)?;
            Ok(folder.clone())
        })();
        if result.is_err() {
            let _ = remove_staging(&staging);
        }
        result
    }

    pub fn repair(
        &self,
        model_id: &str,
        files: &BTreeMap<String, StoreFile>,
    ) -> Result<(ViewStatus, Option<PathBuf>)> {
        match self.inspect(model_id, files)? {
            ViewStatus::Ok => Ok((ViewStatus::Ok, Some(self.directory(model_id, files)?))),
            ViewStatus::Absent | ViewStatus::Stub => self
                .materialize(model_id, files)
                .map(|path| (ViewStatus::Ok, Some(path))),
            ViewStatus::MissingBlobs => {
                let folder = self.directory(model_id, files)?;
                remove_existing_view(&folder)?;
                Ok((ViewStatus::MissingBlobs, None))
            }
        }
    }

    fn valid_view(
        &self,
        folder: &Path,
        model_id: &str,
        files: &BTreeMap<String, StoreFile>,
    ) -> Result<bool> {
        let marker = match crate::util::read_json::<ViewMarker>(&folder.join(VIEW_MARKER)) {
            Ok(marker) => marker,
            // Read-compat: fall back to the marker name written by earlier versions.
            Err(_) => match crate::util::read_json::<ViewMarker>(&folder.join(OLD_VIEW_MARKER)) {
                Ok(marker) => marker,
                Err(_) => return Ok(false),
            },
        };
        if marker.schema != 1 || marker.key != model_id || marker.files != digest_map(files) {
            return Ok(false);
        }
        for (name, file) in files {
            let entry = folder.join(safe_relative_path(name)?);
            let metadata = match fs::symlink_metadata(&entry) {
                Ok(metadata) => metadata,
                Err(_) => return Ok(false),
            };
            if metadata.file_type().is_symlink()
                || !metadata.file_type().is_file()
                || metadata.len() != file.size
            {
                return Ok(false);
            }
            let blob = self.store.blob_path(&file.sha256);
            let mode = marker.modes.get(name).map(String::as_str);
            if !same_file(&entry, &blob) && mode != Some("copy") && mode != Some("reused") {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn digest_map(files: &BTreeMap<String, StoreFile>) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(name, file)| (name.clone(), file.sha256.to_ascii_lowercase()))
        .collect()
}

fn replace_view_directory(staging: &Path, folder: &Path, base: &Path) -> Result<()> {
    remove_existing_view(folder)?;
    fs::rename(staging, folder).map_err(|e| Error::io(folder, e))?;
    crate::util::sync_directory(base)
}

fn remove_existing_view(folder: &Path) -> Result<()> {
    let metadata = match fs::symlink_metadata(folder) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Error::io(folder, e)),
    };
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(Error::io(
            folder,
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "refusing to replace a symlinked or non-directory view",
            ),
        ));
    }
    fs::remove_dir_all(folder).map_err(|e| Error::io(folder, e))
}

fn remove_staging(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(Error::io(
            path,
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "staging path is a symlink",
            ),
        )),
        Ok(metadata) if metadata.file_type().is_dir() => {
            fs::remove_dir_all(path).map_err(|e| Error::io(path, e))
        }
        Ok(_) => fs::remove_file(path).map_err(|e| Error::io(path, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(path, e)),
    }
}

#[cfg(unix)]
fn same_file(left: &Path, right: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(left), fs::metadata(right)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(windows)]
fn same_file(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}
