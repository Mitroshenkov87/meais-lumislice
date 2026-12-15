use crate::paths::SuitePaths;
use crate::store::{BlobStatus, LinkMode, Store, StoreFile};
use crate::util::{
    atomic_json, iso_timestamp, normalized_sha256, read_json, valid_app_id, valid_id, FileLock,
};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub const EXIT_READY: i32 = 0;
pub const EXIT_USAGE: i32 = 1;
pub const EXIT_FAILED: i32 = 2;
pub const EXIT_CANCELLED: i32 = 3;
static JOB_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QueueState {
    #[default]
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl QueueState {
    pub fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueJob {
    pub id: String,
    pub app: String,
    pub models: Option<Vec<String>>,
    #[serde(default)]
    pub manifests: Vec<String>,
    pub state: QueueState,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub enqueued_at: String,
    #[serde(default)]
    pub unavailable: Vec<UnavailableModel>,
    #[serde(default)]
    pub include_groups: Vec<String>,
    #[serde(default)]
    pub all_tiers: bool,
}

impl QueueJob {
    pub fn new(
        app: impl Into<String>,
        models: Option<Vec<String>>,
        manifests: Vec<PathBuf>,
    ) -> Result<Self> {
        let app = app.into();
        if !valid_app_id(&app) {
            return Err(Error::Manifest(format!("invalid app id {app}")));
        }
        if let Some(models) = &models {
            if models.iter().any(|id| !valid_id(id)) {
                return Err(Error::Manifest("invalid requested model id".into()));
            }
        }
        Ok(Self {
            id: format!(
                "job-{:x}{:08x}",
                crate::util::unix_timestamp(),
                JOB_COUNTER.fetch_add(1, Ordering::Relaxed)
            ),
            app,
            models,
            manifests: manifests
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            state: QueueState::Queued,
            error: String::new(),
            enqueued_at: iso_timestamp(),
            unavailable: vec![],
            include_groups: vec![],
            all_tiers: false,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnavailableModel {
    pub id: String,
    pub display_name: String,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueDocument {
    schema: u8,
    jobs: Vec<QueueJob>,
}

#[derive(Clone, Debug)]
pub struct QueueStore {
    path: PathBuf,
    lock: PathBuf,
}

impl QueueStore {
    pub fn new(paths: &SuitePaths) -> Self {
        Self {
            path: paths.queue_file(),
            lock: paths.queue_lock(),
        }
    }
    pub fn at(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let lock = path.with_file_name("mdl-queue.lock");
        Self { path, lock }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<Vec<QueueJob>> {
        if !self.path.is_file() {
            return Ok(vec![]);
        }
        let document: QueueDocument = read_json(&self.path)?;
        if document.schema != 1 {
            return Err(Error::Manifest("mdl-queue.json schema must be 1".into()));
        }
        Ok(document.jobs)
    }

    pub fn update<T>(&self, operation: impl FnOnce(&mut Vec<QueueJob>) -> Result<T>) -> Result<T> {
        let _lock = FileLock::acquire(&self.lock, Duration::from_secs(30))?;
        let mut jobs = self.load()?;
        let result = operation(&mut jobs)?;
        atomic_json(&self.path, &QueueDocument { schema: 1, jobs })?;
        Ok(result)
    }

    pub fn enqueue(&self, job: QueueJob) -> Result<String> {
        let id = job.id.clone();
        self.update(|jobs| {
            jobs.push(job);
            Ok(())
        })?;
        Ok(id)
    }

    pub fn set_states(&self, ids: &[String], state: QueueState, error: &str) -> Result<()> {
        self.update(|jobs| {
            for job in jobs
                .iter_mut()
                .filter(|job| ids.contains(&job.id) && (job.state.active() || job.state == state))
            {
                job.state = state;
                if !error.is_empty() {
                    job.error = error.into();
                }
            }
            Ok(())
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JobState {
    #[default]
    Idle,
    Planned,
    Downloading,
    Ready,
    Failed,
    Cancelled,
    DryRun,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StatusStep {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub speed_bps: f64,
    #[serde(default)]
    pub eta_s: Option<f64>,
    #[serde(default = "pending")]
    pub state: String,
    #[serde(default)]
    pub received: u64,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub apps: Vec<String>,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

fn pending() -> String {
    "pending".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    #[serde(default)]
    pub state: JobState,
    #[serde(default)]
    pub tier: String,
    #[serde(default)]
    pub bytes_total: u64,
    #[serde(default)]
    pub bytes_done: u64,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub steps: Vec<StatusStep>,
    #[serde(default)]
    pub jobs: Vec<QueueJob>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            state: JobState::Idle,
            tier: String::new(),
            bytes_total: 0,
            bytes_done: 0,
            error: String::new(),
            updated_at: String::new(),
            steps: vec![],
            jobs: vec![],
            extra: BTreeMap::new(),
        }
    }
}

impl Status {
    pub fn ready(&self) -> bool {
        self.state == JobState::Ready
    }
    pub fn recompute(&mut self) {
        self.bytes_total = self.steps.iter().map(|step| step.size).sum();
        self.bytes_done = self
            .steps
            .iter()
            .map(|step| step.received.min(step.size))
            .sum();
    }
    pub fn compact_json(&self) -> Result<String> {
        serde_json::to_string(&serde_json::json!({
            "type": "progress",
            "state": self.state,
            "ready": self.ready(),
            "bytes_total": self.bytes_total,
            "bytes_done": self.bytes_done,
            "error": self.error,
        }))
        .map_err(|e| Error::Manifest(e.to_string()))
    }
}

#[derive(Serialize)]
struct StatusDocument<'a> {
    schema: u8,
    tool: &'static str,
    ready: bool,
    #[serde(flatten)]
    status: &'a Status,
}

#[derive(Clone, Debug)]
pub struct StatusStore {
    path: PathBuf,
}

impl StatusStore {
    pub fn new(paths: &SuitePaths) -> Self {
        Self {
            path: paths.status_file(),
        }
    }
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
    pub fn load(&self) -> Result<Status> {
        if !self.path.is_file() {
            return Ok(Status::default());
        }
        let mut value: Value = read_json(&self.path)?;
        if value.get("schema").and_then(Value::as_u64) != Some(1) {
            return Err(Error::Manifest("mdl-status.json schema must be 1".into()));
        }
        if let Some(object) = value.as_object_mut() {
            object.remove("schema");
            object.remove("tool");
            object.remove("ready");
        }
        let mut status: Status =
            serde_json::from_value(value).map_err(|e| Error::json(&self.path, e))?;
        status.recompute();
        Ok(status)
    }
    pub fn save(&self, status: &Status) -> Result<()> {
        let mut status = status.clone();
        status.recompute();
        if status.updated_at.is_empty() {
            status.updated_at = iso_timestamp();
        }
        atomic_json(
            &self.path,
            &StatusDocument {
                schema: 1,
                tool: "VOXPrint MDL",
                ready: status.ready(),
                status: &status,
            },
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SharedComponent {
    pub kind: String,
    pub version: String,
    pub path: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub installed_at: String,
    #[serde(default, alias = "holders")]
    pub refs: Vec<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SharedManifestDocument {
    #[serde(default)]
    pub components: BTreeMap<String, SharedComponent>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Serialize)]
struct SharedDocumentRef<'a> {
    schema: u8,
    #[serde(flatten)]
    document: &'a SharedManifestDocument,
}

#[derive(Clone, Debug)]
pub struct SharedManifest {
    path: PathBuf,
    models_root: PathBuf,
    suite_home: PathBuf,
}

impl SharedManifest {
    pub fn new(paths: &SuitePaths) -> Self {
        Self {
            path: paths.shared_manifest(),
            models_root: paths.models_dir().into(),
            suite_home: paths.home().into(),
        }
    }
    pub fn at(
        path: impl Into<PathBuf>,
        models_root: impl Into<PathBuf>,
        suite_home: impl Into<PathBuf>,
    ) -> Self {
        Self {
            path: path.into(),
            models_root: models_root.into(),
            suite_home: suite_home.into(),
        }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn lock_path(&self) -> PathBuf {
        self.path.with_file_name("manifest.lock")
    }

    pub fn load(&self) -> Result<SharedManifestDocument> {
        if !self.path.is_file() {
            return Ok(SharedManifestDocument::default());
        }
        let mut value: Value = read_json(&self.path)?;
        if value.get("schema").and_then(Value::as_u64) != Some(1) {
            return Err(Error::Manifest("shared manifest schema must be 1".into()));
        }
        if let Some(object) = value.as_object_mut() {
            object.remove("schema");
        }
        serde_json::from_value(value).map_err(|e| Error::json(&self.path, e))
    }

    pub fn update<T>(
        &self,
        operation: impl FnOnce(&mut SharedManifestDocument) -> Result<T>,
    ) -> Result<T> {
        let _lock = FileLock::acquire(&self.lock_path(), Duration::from_secs(30))?;
        let mut document = self.load()?;
        let result = operation(&mut document)?;
        atomic_json(
            &self.path,
            &SharedDocumentRef {
                schema: 1,
                document: &document,
            },
        )?;
        Ok(result)
    }

    pub fn add_model_ref(
        &self,
        file: &StoreFile,
        app: &str,
        version: &str,
    ) -> Result<SharedComponent> {
        if !valid_app_id(app) {
            return Err(Error::Manifest(format!("invalid app id {app}")));
        }
        let component_id = file.component_id();
        let digest = normalized_sha256(&file.sha256)?;
        let path = self.models_root.join("blobs").join(&digest);
        self.check_component_path(&path)?;
        let path_text = path.to_string_lossy().into_owned();
        self.update(|document| {
            self.check_overlap(document, &component_id, &path)?;
            let component = document
                .components
                .entry(component_id.clone())
                .or_insert_with(|| SharedComponent {
                    kind: "model".into(),
                    version: version.into(),
                    path: path_text.clone(),
                    sha256: digest.clone(),
                    installed_at: iso_timestamp(),
                    refs: vec![],
                    extra: BTreeMap::new(),
                });
            if (component.version != version || component.sha256 != digest)
                && component.refs.iter().any(|reference| reference != app)
            {
                return Err(Error::ManifestConflict(format!(
                    "component {component_id} is referenced by another application"
                )));
            }
            component.kind = "model".into();
            component.version = version.into();
            component.path = path_text.clone();
            component.sha256 = digest.clone();
            if component.installed_at.is_empty() {
                component.installed_at = iso_timestamp();
            }
            if !component.refs.contains(&app.into()) {
                component.refs.push(app.into());
            }
            Ok(component.clone())
        })
    }

    pub fn remove_ref(&self, component_id: &str, app: &str) -> Result<bool> {
        self.update(|document| {
            let Some(component) = document.components.get_mut(component_id) else {
                return Ok(false);
            };
            let old = component.refs.len();
            component.refs.retain(|reference| reference != app);
            if old == component.refs.len() {
                return Ok(false);
            }
            if component.refs.is_empty() {
                document.components.remove(component_id);
                return Ok(true);
            }
            Ok(false)
        })
    }

    fn check_component_path(&self, path: &Path) -> Result<()> {
        if path == self.suite_home
            || path == self.models_root
            || self.suite_home.starts_with(path)
            || self.models_root.starts_with(path)
        {
            return Err(Error::Manifest(format!(
                "component path {} contains the suite home or models root",
                path.display()
            )));
        }
        if !path.starts_with(&self.models_root) {
            return Err(Error::Manifest(format!(
                "model component {} is outside the models root",
                path.display()
            )));
        }
        Ok(())
    }

    fn check_overlap(
        &self,
        document: &SharedManifestDocument,
        id: &str,
        path: &Path,
    ) -> Result<()> {
        for (other_id, component) in &document.components {
            if other_id == id || component.path.is_empty() {
                continue;
            }
            let other = PathBuf::from(&component.path);
            if path == other || path.starts_with(&other) || other.starts_with(path) {
                return Err(Error::Manifest(format!(
                    "component path {} overlaps {other_id}",
                    path.display()
                )));
            }
        }
        Ok(())
    }
}

pub fn remember_verified_blob(
    store: &Store,
    manifest: &SharedManifest,
    file: &StoreFile,
    app: &str,
    version: &str,
) -> Result<BlobStatus> {
    let status = store.verify_or_reuse(file)?;
    if matches!(status, BlobStatus::Ready | BlobStatus::Verified) {
        manifest.add_model_ref(file, app, version)?;
    }
    Ok(status)
}

pub fn adopt_verified(
    store: &Store,
    manifest: &SharedManifest,
    file: &StoreFile,
    source: &Path,
    app: &str,
    version: &str,
) -> Result<LinkMode> {
    let mode = store.adopt(file, source)?;
    manifest.add_model_ref(file, app, version)?;
    Ok(mode)
}

pub fn worker_lock(paths: &SuitePaths) -> Result<FileLock> {
    FileLock::acquire(&paths.worker_lock(), Duration::ZERO)
}

pub fn validate_component_refs(document: &SharedManifestDocument) -> Result<()> {
    let mut ids = BTreeSet::new();
    for (id, component) in &document.components {
        if !valid_id(id)
            || !ids.insert(id)
            || !matches!(
                component.kind.as_str(),
                "model" | "runtime" | "wheels" | "tool"
            )
        {
            return Err(Error::Manifest(format!("invalid shared component {id}")));
        }
    }
    Ok(())
}
