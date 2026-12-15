use crate::util::{
    atomic_json, atomic_write, normalized_sha256, replace_file, sha256_file, sync_directory,
    temporary_path,
};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StoreFile {
    pub path: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub revision: String,
}

impl StoreFile {
    pub fn new(path: impl Into<String>, sha256: impl Into<String>, size: u64) -> Result<Self> {
        Ok(Self {
            path: path.into(),
            sha256: normalized_sha256(&sha256.into())?,
            size,
            repo: String::new(),
            revision: String::new(),
        })
    }

    pub fn component_id(&self) -> String {
        format!("model-{}", &self.sha256[..12])
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlobStatus {
    Ready,
    Verified,
    Missing,
    Corrupt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkMode {
    Reused,
    Hardlink,
    Copy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResolveState {
    Store,
    Adopted,
    Found,
    Missing,
}

#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn blobs_dir(&self) -> PathBuf {
        self.root.join("blobs")
    }
    pub fn blob_path(&self, sha256: &str) -> PathBuf {
        self.blobs_dir().join(sha256.to_ascii_lowercase())
    }
    pub fn marker_path(&self, sha256: &str) -> PathBuf {
        self.blob_path(&format!("{sha256}.verified"))
    }
    pub fn partial_path(&self, sha256: &str) -> PathBuf {
        self.blob_path(&format!("{sha256}.partial"))
    }

    pub fn check_plan(files: &[StoreFile]) -> Result<()> {
        let mut sizes = BTreeMap::<&str, u64>::new();
        for file in files {
            let digest = normalized_sha256(&file.sha256)?;
            if let Some(existing) = sizes.insert(&file.sha256, file.size) {
                if existing != file.size {
                    return Err(Error::ConflictingSize {
                        sha256: digest,
                        existing,
                        requested: file.size,
                    });
                }
            }
        }
        Ok(())
    }

    pub fn blob_ready(&self, file: &StoreFile) -> bool {
        self.regular_with_size(&self.blob_path(&file.sha256), file.size)
            && fs::read_to_string(self.marker_path(&file.sha256))
                .is_ok_and(|marker| marker.trim() == file.sha256)
    }

    pub fn verify_or_reuse(&self, file: &StoreFile) -> Result<BlobStatus> {
        let blob = self.blob_path(&file.sha256);
        if !self.regular_with_size(&blob, file.size) {
            return if fs::symlink_metadata(&blob).is_ok() {
                Ok(BlobStatus::Corrupt)
            } else {
                Ok(BlobStatus::Missing)
            };
        }
        if self.blob_ready(file) {
            return Ok(BlobStatus::Ready);
        }
        let actual = sha256_file(&blob)?;
        if actual != file.sha256 {
            return Ok(BlobStatus::Corrupt);
        }
        self.mark_verified(&file.sha256)?;
        Ok(BlobStatus::Verified)
    }

    pub fn mark_verified(&self, sha256: &str) -> Result<()> {
        let digest = normalized_sha256(sha256)?;
        atomic_write(&self.marker_path(&digest), format!("{digest}\n").as_bytes())
    }

    pub fn publish_verified(&self, file: &StoreFile) -> Result<()> {
        let partial = self.partial_path(&file.sha256);
        verify_file(&partial, file, false)?;
        let blob = self.blob_path(&file.sha256);
        let parent = blob.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        replace_file(&partial, &blob)?;
        sync_directory(parent)?;
        self.mark_verified(&file.sha256)
    }

    pub fn adopt(&self, file: &StoreFile, source: &Path) -> Result<LinkMode> {
        verify_file(source, file, false)?;
        let blob = self.blob_path(&file.sha256);
        let mode = link_or_copy_regular(source, &blob, ".adopting")?;
        self.mark_verified(&file.sha256)?;
        self.record_ref(file)?;
        Ok(mode)
    }

    pub fn resolve(
        &self,
        file: &StoreFile,
        extra_roots: &[PathBuf],
        adopt: bool,
    ) -> Result<(ResolveState, Option<PathBuf>)> {
        match self.verify_or_reuse(file)? {
            BlobStatus::Ready | BlobStatus::Verified => {
                return Ok((ResolveState::Store, Some(self.blob_path(&file.sha256))))
            }
            BlobStatus::Missing | BlobStatus::Corrupt => {}
        }
        if let Some(source) = self.find_copy(file, extra_roots)? {
            if adopt {
                self.adopt(file, &source)?;
                return Ok((ResolveState::Adopted, Some(self.blob_path(&file.sha256))));
            }
            return Ok((ResolveState::Found, Some(source)));
        }
        Ok((ResolveState::Missing, None))
    }

    pub fn find_copy(&self, file: &StoreFile, extra_roots: &[PathBuf]) -> Result<Option<PathBuf>> {
        let mut candidates = Vec::new();
        for root in extra_roots {
            walk_regular_files(root, &mut candidates)?;
        }
        for root in self.copy_roots()? {
            walk_regular_files(&root, &mut candidates)?;
        }
        candidates.sort();
        candidates.dedup();
        let parts: Vec<&str> = file.path.split('/').collect();
        let basename = parts.last().copied().unwrap_or_default();
        candidates.sort_by_key(|path| {
            let path_parts: Vec<String> = path
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let suffix = path_parts.len() >= parts.len()
                && path_parts[path_parts.len() - parts.len()..]
                    .iter()
                    .map(String::as_str)
                    .eq(parts.iter().copied());
            if suffix {
                0
            } else if path.file_name().is_some_and(|name| name == basename) {
                1
            } else {
                2
            }
        });
        for source in candidates {
            if source.starts_with(self.blobs_dir()) || !self.regular_with_size(&source, file.size) {
                continue;
            }
            if sha256_file(&source)? == file.sha256 {
                return Ok(Some(source));
            }
        }
        Ok(None)
    }

    fn copy_roots(&self) -> Result<Vec<PathBuf>> {
        let reserved: BTreeSet<&str> = ["blobs", "views", "refs", ".staging"].into();
        let mut roots = Vec::new();
        if let Ok(entries) = fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with('.')
                    && !reserved.contains(name.as_str())
                    && entry
                        .file_type()
                        .is_ok_and(|t| t.is_dir() && !t.is_symlink())
                {
                    roots.push(entry.path());
                }
            }
        }
        let views = self.root.join("views");
        if let Ok(entries) = fs::read_dir(views) {
            for entry in entries.flatten() {
                if entry
                    .file_type()
                    .is_ok_and(|t| t.is_dir() && !t.is_symlink())
                {
                    roots.push(entry.path());
                }
            }
        }
        roots.sort();
        Ok(roots)
    }

    fn regular_with_size(&self, path: &Path, size: u64) -> bool {
        fs::symlink_metadata(path).is_ok_and(|metadata| {
            metadata.file_type().is_file()
                && !metadata.file_type().is_symlink()
                && metadata.len() == size
        })
    }

    fn record_ref(&self, file: &StoreFile) -> Result<()> {
        if file.repo.is_empty() || file.revision.is_empty() {
            return Ok(());
        }
        let path = self.root.join("refs").join("index.json");
        let lock = crate::util::FileLock::acquire(
            &path.with_file_name("index.lock"),
            Duration::from_secs(30),
        )?;
        let mut document = if path.is_file() {
            crate::util::read_json::<Value>(&path)
                .unwrap_or_else(|_| serde_json::json!({"schema": 1, "refs": {}}))
        } else {
            serde_json::json!({"schema": 1, "refs": {}})
        };
        if !document.is_object() {
            document = serde_json::json!({"schema": 1, "refs": {}});
        }
        let refs = document
            .as_object_mut()
            .unwrap()
            .entry("refs")
            .or_insert_with(|| serde_json::json!({}));
        if !refs.is_object() {
            *refs = serde_json::json!({});
        }
        let key = format!("{}@{}", file.repo, file.revision);
        let entry = refs
            .as_object_mut()
            .unwrap()
            .entry(key)
            .or_insert_with(|| serde_json::json!({}));
        if !entry.is_object() {
            *entry = serde_json::json!({});
        }
        entry
            .as_object_mut()
            .unwrap()
            .insert(file.path.clone(), Value::String(file.sha256.clone()));
        atomic_json(&path, &document)?;
        drop(lock);
        Ok(())
    }
}

pub fn verify_file(path: &Path, file: &StoreFile, allow_symlink: bool) -> Result<()> {
    let metadata = fs::symlink_metadata(path).map_err(|e| Error::io(path, e))?;
    if !metadata.file_type().is_file() || (!allow_symlink && metadata.file_type().is_symlink()) {
        return Err(Error::io(
            path,
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "expected a regular non-symlink file",
            ),
        ));
    }
    if metadata.len() != file.size {
        return Err(Error::SizeMismatch {
            path: path.into(),
            expected: file.size,
            actual: metadata.len(),
        });
    }
    let actual = sha256_file(path)?;
    if actual != file.sha256 {
        return Err(Error::HashMismatch {
            path: path.into(),
            expected: file.sha256.clone(),
            actual,
        });
    }
    Ok(())
}

pub fn link_or_copy_regular(source: &Path, destination: &Path, suffix: &str) -> Result<LinkMode> {
    let source_meta = fs::symlink_metadata(source).map_err(|e| Error::io(source, e))?;
    if !source_meta.file_type().is_file() || source_meta.file_type().is_symlink() {
        return Err(Error::io(
            source,
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "source must be a regular non-symlink file",
            ),
        ));
    }
    if let Ok(destination_meta) = fs::symlink_metadata(destination) {
        if !destination_meta.file_type().is_symlink() && same_file(source, destination) {
            return Ok(LinkMode::Reused);
        }
    }
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
    let temporary = temporary_path(destination, suffix.trim_start_matches('.'));
    let result = (|| {
        let mode = match fs::hard_link(source, &temporary) {
            Ok(()) => LinkMode::Hardlink,
            Err(link_error) => {
                let mut input = fs::File::open(source).map_err(|e| Error::io(source, e))?;
                let mut output = OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&temporary)
                    .map_err(|e| Error::io(&temporary, e))?;
                if let Err(copy_error) = std::io::copy(&mut input, &mut output) {
                    if fs::symlink_metadata(destination).is_err() {
                        return Err(Error::io(destination, link_error));
                    }
                    return Err(Error::io(&temporary, copy_error));
                }
                output.flush().map_err(|e| Error::io(&temporary, e))?;
                LinkMode::Copy
            }
        };
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&temporary)
            .map_err(|e| Error::io(&temporary, e))?;
        file.sync_all().map_err(|e| Error::io(&temporary, e))?;
        drop(file);
        replace_file(&temporary, destination)?;
        sync_directory(parent)?;
        Ok(mode)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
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

fn walk_regular_files(root: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    let metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Error::io(root, e)),
    };
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    if metadata.file_type().is_file() {
        let name = root.to_string_lossy();
        if ![".partial", ".linking", ".adopting"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
        {
            found.push(root.into());
        }
        return Ok(());
    }
    if !metadata.file_type().is_dir() {
        return Ok(());
    }
    let mut entries = fs::read_dir(root)
        .map_err(|e| Error::io(root, e))?
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|e| Error::io(root, e))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        if name == "blobs"
            || name == ".git"
            || name == "__pycache__"
            || name.to_string_lossy().contains(".staging-")
        {
            continue;
        }
        walk_regular_files(&entry.path(), found)?;
    }
    Ok(())
}
