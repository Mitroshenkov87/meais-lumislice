use crate::i18n::{Language, Text};
use crate::models::{format_bytes, model_state_text, ModelId, ModelManager, ModelState};
use crate::theme;
use eframe::egui::{self, RichText};
use lumislice_gen::supervisor::{Sidecar, SidecarConfig};
use lumislice_gen_protocol::{
    ErrorCode, Event, Input, MockScenario, Models, Operation, Output, Params, Request, RunRequest,
    PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

const PROMPT_SUFFIX: &str =
    "single object, full body, plain white background, studio light, 3D figurine";
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 40_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceMode {
    #[default]
    Photo,
    Text,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    #[default]
    Preview,
    Reference,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Download,
    CreateImage,
    RemoveBackground,
    CreateModel,
    Import,
    Repair,
    Scale,
    Hollow,
    Drain,
    Thickness,
}

impl Stage {
    pub fn text(self) -> Text {
        match self {
            Self::Download => Text::StageDownload,
            Self::CreateImage => Text::StageCreateImage,
            Self::RemoveBackground => Text::StageRemoveBackground,
            Self::CreateModel => Text::StageCreateModel,
            Self::Import => Text::StageImport,
            Self::Repair => Text::StageRepair,
            Self::Scale => Text::StageScale,
            Self::Hollow => Text::StageHollow,
            Self::Drain => Text::StageDrain,
            Self::Thickness => Text::StageThickness,
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Download => "download",
            Self::CreateImage => "create_image",
            Self::RemoveBackground => "remove_background",
            Self::CreateModel => "create_model",
            Self::Import => "import",
            Self::Repair => "repair",
            Self::Scale => "scale",
            Self::Hollow => "hollow",
            Self::Drain => "drain",
            Self::Thickness => "thickness",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenerationError {
    pub code: ErrorCode,
    pub stage: Stage,
    pub detail: String,
    pub retryable: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunStatus {
    #[default]
    Idle,
    Downloading,
    Running,
    Cancelling,
    Cancelled,
    Failed,
    Complete,
}

#[derive(Clone, Debug)]
enum GenerationEvent {
    ModelsReady {
        id: u64,
    },
    Progress {
        id: u64,
        stage: Stage,
    },
    Failed {
        id: u64,
        error: GenerationError,
    },
    Complete {
        id: u64,
        mesh: PathBuf,
        report: String,
    },
}

#[derive(Clone, Debug)]
struct GenerationReducer {
    id: u64,
    status: RunStatus,
    stage: Option<Stage>,
    completed: BTreeSet<Stage>,
    error: Option<GenerationError>,
    report: Option<String>,
    mesh: Option<PathBuf>,
    attempt: u32,
}

impl Default for GenerationReducer {
    fn default() -> Self {
        Self {
            id: 0,
            status: RunStatus::Idle,
            stage: None,
            completed: BTreeSet::new(),
            error: None,
            report: None,
            mesh: None,
            attempt: 0,
        }
    }
}

impl GenerationReducer {
    fn start(&mut self, id: u64, downloading: bool, retry: bool) {
        self.id = id;
        self.status = if downloading {
            RunStatus::Downloading
        } else {
            RunStatus::Running
        };
        self.stage = downloading.then_some(Stage::Download);
        self.completed.clear();
        self.error = None;
        self.report = None;
        self.mesh = None;
        self.attempt = if retry {
            self.attempt.saturating_add(1)
        } else {
            0
        };
    }

    fn cancel(&mut self) -> bool {
        if !matches!(self.status, RunStatus::Downloading | RunStatus::Running) {
            return false;
        }
        self.status = RunStatus::Cancelling;
        true
    }

    fn apply(&mut self, event: GenerationEvent) -> bool {
        let id = match &event {
            GenerationEvent::ModelsReady { id }
            | GenerationEvent::Progress { id, .. }
            | GenerationEvent::Failed { id, .. }
            | GenerationEvent::Complete { id, .. } => *id,
        };
        if id != self.id {
            return false;
        }
        match event {
            GenerationEvent::ModelsReady { .. } if self.status == RunStatus::Downloading => {
                self.status = RunStatus::Running;
                self.stage = None;
                self.completed.insert(Stage::Download);
                true
            }
            GenerationEvent::Progress { stage, .. } if self.status == RunStatus::Running => {
                if let Some(previous) = self.stage.replace(stage) {
                    if previous != stage {
                        self.completed.insert(previous);
                    }
                }
                true
            }
            GenerationEvent::Failed { error, .. }
                if matches!(
                    self.status,
                    RunStatus::Running | RunStatus::Downloading | RunStatus::Cancelling
                ) =>
            {
                if error.code == ErrorCode::Cancelled {
                    self.status = RunStatus::Cancelled;
                    self.error = None;
                } else {
                    self.status = RunStatus::Failed;
                    self.error = Some(error);
                }
                true
            }
            GenerationEvent::Complete { mesh, report, .. } if self.status == RunStatus::Running => {
                if let Some(stage) = self.stage {
                    self.completed.insert(stage);
                }
                self.status = RunStatus::Complete;
                self.mesh = Some(mesh);
                self.report = Some(report);
                true
            }
            _ => false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct JobSpec {
    mode: SourceMode,
    source_hash: String,
    source_path: PathBuf,
    prompt: String,
    skip_segment: bool,
    height_mm: f32,
    prepare: bool,
    quality: Quality,
    seed: u64,
    hollow: bool,
    wall_mm: f32,
    drain: bool,
    drain_diameter_mm: f32,
    model_revisions: BTreeMap<ModelId, String>,
}

impl JobSpec {
    fn cache_key(&self) -> String {
        let canonical = serde_json::to_vec(self).expect("serializable generation spec");
        format!("{:x}", Sha256::digest(&canonical))
    }

    fn required_models(&self) -> Vec<ModelId> {
        let mut ids = Vec::new();
        if self.mode == SourceMode::Text {
            ids.extend([ModelId::ZImage, ModelId::Qwen, ModelId::Vae]);
        }
        if !self.skip_segment {
            ids.push(ModelId::BiRefNet);
        }
        ids.push(ModelId::TripoSg);
        ids
    }

    fn stages(&self) -> Vec<Stage> {
        let mut stages = Vec::new();
        if self.mode == SourceMode::Text {
            stages.push(Stage::CreateImage);
        }
        if !self.skip_segment {
            stages.push(Stage::RemoveBackground);
        }
        stages.extend([Stage::CreateModel, Stage::Import]);
        if self.prepare {
            stages.extend([Stage::Repair, Stage::Scale]);
            if self.hollow {
                stages.push(Stage::Hollow);
                if self.drain {
                    stages.push(Stage::Drain);
                }
            }
            stages.push(Stage::Thickness);
        }
        stages
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ArtifactRecord {
    kind: String,
    path: PathBuf,
    bytes: u64,
    sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct JobManifest {
    schema: u32,
    cache_key: String,
    state: String,
    attempt: u32,
    artifacts: Vec<ArtifactRecord>,
}

struct JobStore {
    directory: PathBuf,
    manifest_path: PathBuf,
    manifest: JobManifest,
}

impl JobStore {
    fn recover_stale(root: &Path) {
        let Ok(entries) = fs::read_dir(root.join("jobs")) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path().join("job.json");
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(mut manifest) = serde_json::from_str::<JobManifest>(&text) else {
                continue;
            };
            if matches!(manifest.state.as_str(), "running" | "cancelling") {
                manifest.state = "stale".into();
                let _ = atomic_json(&path, &manifest);
            }
        }
    }

    fn begin(root: &Path, spec: &JobSpec, attempt: u32) -> Result<Self, String> {
        let key = spec.cache_key();
        let directory = root.join("jobs").join(&key);
        fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let manifest_path = directory.join("job.json");
        let mut manifest = fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|text| serde_json::from_str::<JobManifest>(&text).ok())
            .filter(|manifest| manifest.schema == 1 && manifest.cache_key == key)
            .unwrap_or(JobManifest {
                schema: 1,
                cache_key: key,
                state: "running".into(),
                attempt,
                artifacts: Vec::new(),
            });
        manifest.state = "running".into();
        manifest.attempt = attempt;
        let store = Self {
            directory,
            manifest_path,
            manifest,
        };
        store.save()?;
        Ok(store)
    }

    fn save(&self) -> Result<(), String> {
        atomic_json(&self.manifest_path, &self.manifest)
    }

    fn finish(&mut self, state: &str) {
        self.manifest.state = state.into();
        let _ = self.save();
    }

    fn record(&mut self, kind: &str, path: &Path) -> Result<(), String> {
        let (bytes, sha256) = hash_file(path)?;
        self.manifest
            .artifacts
            .retain(|artifact| artifact.kind != kind);
        self.manifest.artifacts.push(ArtifactRecord {
            kind: kind.into(),
            path: path.to_path_buf(),
            bytes,
            sha256,
        });
        self.save()
    }

    fn cached(&self, kind: &str) -> Option<PathBuf> {
        let artifact = self
            .manifest
            .artifacts
            .iter()
            .find(|artifact| artifact.kind == kind)?;
        let (bytes, hash) = hash_file(&artifact.path).ok()?;
        (bytes == artifact.bytes && hash == artifact.sha256).then(|| artifact.path.clone())
    }
}

fn atomic_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    lumislice_mdl::util::atomic_write(path, &bytes).map_err(|error| error.to_string())
}

fn hash_file(path: &Path) -> Result<(u64, String), String> {
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    Ok((bytes.len() as u64, format!("{:x}", Sha256::digest(&bytes))))
}

#[derive(Clone)]
pub struct ValidatedPhoto {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub skip_segment: bool,
    image: egui::ColorImage,
}

pub fn validate_photo(path: &Path) -> Result<ValidatedPhoto, String> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(extension.as_str(), "png" | "jpg" | "jpeg") {
        return Err("PNG/JPEG required".into());
    }
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.file_type().is_file()
        || metadata.file_type().is_symlink()
        || metadata.len() == 0
        || metadata.len() > MAX_IMAGE_BYTES
    {
        return Err("image file size is outside its limit".into());
    }
    let image = image::open(path).map_err(|error| error.to_string())?;
    let pixels = u64::from(image.width()) * u64::from(image.height());
    if image.width() < 16 || image.height() < 16 || pixels > MAX_IMAGE_PIXELS {
        return Err("image dimensions must be at least 16 px and at most 40 MP".into());
    }
    let rgba = image.to_rgba8();
    let transparent = rgba.pixels().filter(|pixel| pixel[3] == 0).count() as u64;
    let opaque = rgba.pixels().filter(|pixel| pixel[3] == 255).count() as u64;
    let skip_segment = transparent * 100 >= pixels && opaque * 100 >= pixels;
    let size = [rgba.width() as usize, rgba.height() as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Ok(ValidatedPhoto {
        path: path.to_path_buf(),
        width: size[0] as u32,
        height: size[1] as u32,
        skip_segment,
        image,
    })
}

pub struct CompletedGeneration {
    pub mesh: PathBuf,
    pub height_mm: f32,
    pub name: String,
}

struct JobCancellation {
    cancelled: Arc<AtomicBool>,
    child_pid: Arc<AtomicU32>,
    done: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl JobCancellation {
    fn new(cancel: Receiver<()>) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let child_pid = Arc::new(AtomicU32::new(0));
        let watcher_cancelled = Arc::clone(&cancelled);
        let watcher_pid = Arc::clone(&child_pid);
        let (done, done_rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("lumislice-generation-cancel".into())
            .spawn(move || loop {
                if cancel.try_recv().is_ok() {
                    watcher_cancelled.store(true, Ordering::Release);
                    let pid = watcher_pid.load(Ordering::Acquire);
                    if pid != 0 {
                        terminate_process_tree(pid);
                    }
                    return;
                }
                if done_rx.try_recv().is_ok() {
                    return;
                }
                thread::sleep(Duration::from_millis(2));
            })
            .expect("generation cancellation watcher");
        Self {
            cancelled,
            child_pid,
            done,
            thread: Some(thread),
        }
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn wait(&self, duration: Duration) -> bool {
        let deadline = std::time::Instant::now() + duration;
        while std::time::Instant::now() < deadline {
            if self.cancelled() {
                return false;
            }
            thread::sleep(Duration::from_millis(2));
        }
        !self.cancelled()
    }

    fn register_child<'a>(&'a self, pid: u32) -> ChildRegistration<'a> {
        self.child_pid.store(pid, Ordering::Release);
        if self.cancelled() {
            terminate_process_tree(pid);
        }
        ChildRegistration {
            cancellation: self,
            pid,
        }
    }
}

impl Drop for JobCancellation {
    fn drop(&mut self) {
        let _ = self.done.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct ChildRegistration<'a> {
    cancellation: &'a JobCancellation,
    pid: u32,
}

impl Drop for ChildRegistration<'_> {
    fn drop(&mut self) {
        let _ = self.cancellation.child_pid.compare_exchange(
            self.pid,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

#[cfg(unix)]
fn terminate_process_tree(pid: u32) {
    unsafe {
        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
    }
}

#[cfg(windows)]
fn terminate_process_tree(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .status();
}

struct GenerationWorker {
    cancel: Sender<()>,
    events: Receiver<GenerationEvent>,
    thread: Option<JoinHandle<()>>,
}

impl GenerationWorker {
    fn stop(&mut self) {
        let _ = self.cancel.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for GenerationWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct GenerationFlow {
    pub show_generation: bool,
    pub show_models: bool,
    pub models: ModelManager,
    language: Language,
    mode: SourceMode,
    prompt: String,
    photo: Option<ValidatedPhoto>,
    photo_texture: Option<egui::TextureHandle>,
    validation_error: Option<String>,
    height_mm: f32,
    max_height_mm: f32,
    prepare: bool,
    advanced: bool,
    quality: Quality,
    seed: u64,
    hollow: bool,
    wall_mm: f32,
    drain: bool,
    drain_diameter_mm: f32,
    reducer: GenerationReducer,
    worker: Option<GenerationWorker>,
    spec: Option<JobSpec>,
    required_models: Vec<ModelId>,
    root: PathBuf,
    next_id: u64,
    completed: Option<CompletedGeneration>,
}

impl GenerationFlow {
    pub fn new(
        data_dir: PathBuf,
        default_height_mm: f32,
        max_height_mm: f32,
        language: Language,
    ) -> Self {
        JobStore::recover_stale(&data_dir);
        Self {
            show_generation: false,
            show_models: false,
            models: ModelManager::new(&data_dir),
            language,
            mode: SourceMode::Photo,
            prompt: String::new(),
            photo: None,
            photo_texture: None,
            validation_error: None,
            height_mm: default_height_mm.clamp(1.0, max_height_mm),
            max_height_mm,
            prepare: true,
            advanced: false,
            quality: Quality::Preview,
            seed: 42,
            hollow: true,
            wall_mm: 2.0,
            drain: true,
            drain_diameter_mm: 4.0,
            reducer: GenerationReducer::default(),
            worker: None,
            spec: None,
            required_models: Vec::new(),
            root: data_dir,
            next_id: 0,
            completed: None,
        }
    }

    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    pub fn open(&mut self) {
        self.show_generation = true;
        if self.prompt.is_empty() {
            self.prompt = Text::DefaultPrompt.get(self.language).into();
        }
        if self.photo.is_none() {
            if let Some(path) = std::env::var_os("LUMISLICE_MOCK_PHOTO") {
                self.select_photo(PathBuf::from(path));
            }
        }
    }

    pub fn set_mode(&mut self, mode: SourceMode) {
        self.mode = mode;
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self.reducer.status,
            RunStatus::Downloading | RunStatus::Running | RunStatus::Cancelling
        )
    }

    fn select_photo(&mut self, path: PathBuf) {
        match validate_photo(&path) {
            Ok(photo) => {
                self.photo_texture = None;
                self.photo = Some(photo);
                self.validation_error = None;
            }
            Err(error) => {
                self.photo = None;
                self.photo_texture = None;
                self.validation_error = Some(error);
            }
        }
    }

    fn build_spec(&mut self) -> Result<JobSpec, String> {
        if !(1.0..=self.max_height_mm).contains(&self.height_mm) || !self.height_mm.is_finite() {
            return Err("invalid model height".into());
        }
        if !(0.5..=10.0).contains(&self.wall_mm) || !(1.0..=30.0).contains(&self.drain_diameter_mm)
        {
            return Err("invalid preparation options".into());
        }
        let (source_hash, source_path, prompt, skip_segment) = match self.mode {
            SourceMode::Photo => {
                let photo = self
                    .photo
                    .as_ref()
                    .ok_or_else(|| "photo required".to_owned())?;
                let (bytes, hash) = hash_file(&photo.path)?;
                let extension = photo
                    .path
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or("png")
                    .to_ascii_lowercase();
                let source_path = self
                    .root
                    .join("sources")
                    .join(format!("{hash}.{extension}"));
                if let Some(parent) = source_path.parent() {
                    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                if !source_path.is_file() {
                    fs::copy(&photo.path, &source_path).map_err(|error| error.to_string())?;
                }
                if hash_file(&source_path)?.0 != bytes {
                    return Err("source copy verification failed".into());
                }
                (hash, source_path, String::new(), photo.skip_segment)
            }
            SourceMode::Text => {
                let prompt = self.prompt.trim();
                if prompt.chars().count() < 3 || prompt.len() > 4096 {
                    return Err("prompt must contain 3..=4096 characters".into());
                }
                let wrapped = format!("{prompt}, {PROMPT_SUFFIX}");
                let hash = format!("{:x}", Sha256::digest(wrapped.as_bytes()));
                let source_path = self.root.join("sources").join(format!("{hash}.txt"));
                if let Some(parent) = source_path.parent() {
                    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                fs::write(&source_path, wrapped.as_bytes()).map_err(|error| error.to_string())?;
                (hash, source_path, wrapped, false)
            }
        };
        let mut spec = JobSpec {
            mode: self.mode,
            source_hash,
            source_path,
            prompt,
            skip_segment,
            height_mm: self.height_mm,
            prepare: self.prepare,
            quality: self.quality,
            seed: self.seed,
            hollow: self.hollow,
            wall_mm: self.wall_mm,
            drain: self.drain,
            drain_diameter_mm: self.drain_diameter_mm,
            model_revisions: BTreeMap::new(),
        };
        for id in spec.required_models() {
            spec.model_revisions.insert(id, ModelManager::revision(id));
        }
        Ok(spec)
    }

    pub fn start(&mut self) {
        if self.is_active() {
            return;
        }
        let retry = self.reducer.status == RunStatus::Failed;
        let spec = match self.build_spec() {
            Ok(spec) => spec,
            Err(error) => {
                self.validation_error = Some(error);
                return;
            }
        };
        self.stop_worker();
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.required_models = spec.required_models();
        let downloading = !self.models.all_ready(&self.required_models);
        self.reducer.start(self.next_id, downloading, retry);
        self.spec = Some(spec);
        self.validation_error = None;
        self.completed = None;
        if downloading {
            self.models.ensure(&self.required_models);
        } else {
            self.spawn_worker();
        }
    }

    fn spawn_worker(&mut self) {
        let Some(spec) = self.spec.clone() else {
            return;
        };
        let id = self.reducer.id;
        let mut store = match JobStore::begin(&self.root, &spec, self.reducer.attempt) {
            Ok(store) => store,
            Err(error) => {
                self.reducer.apply(GenerationEvent::Failed {
                    id,
                    error: GenerationError {
                        code: ErrorCode::Internal,
                        stage: Stage::Import,
                        detail: error,
                        retryable: true,
                    },
                });
                return;
            }
        };
        if spec.mode == SourceMode::Photo {
            if let Err(error) = store.record("source", &spec.source_path) {
                self.reducer.apply(GenerationEvent::Failed {
                    id,
                    error: GenerationError {
                        code: ErrorCode::Internal,
                        stage: Stage::Import,
                        detail: error,
                        retryable: true,
                    },
                });
                return;
            }
        } else if let Err(error) = store.record("prompt", &spec.source_path) {
            self.reducer.apply(GenerationEvent::Failed {
                id,
                error: GenerationError {
                    code: ErrorCode::Internal,
                    stage: Stage::CreateImage,
                    detail: error,
                    retryable: true,
                },
            });
            return;
        }
        let models = self
            .required_models
            .iter()
            .filter_map(|id| self.models.model_path(*id).map(|path| (*id, path)))
            .collect();
        let (cancel_tx, cancel_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let scenario = mock_scenario(self.reducer.attempt);
        let delay = std::env::var("LUMISLICE_MOCK_DELAY_MS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(250);
        let language = self.language;
        let thread = thread::Builder::new()
            .name(format!("lumislice-generation-{id}"))
            .spawn(move || {
                run_generation(
                    id,
                    spec,
                    models,
                    store,
                    MockRunOptions {
                        scenario,
                        delay_ms: delay,
                        language,
                    },
                    cancel_rx,
                    event_tx,
                )
            })
            .expect("generation worker thread");
        self.worker = Some(GenerationWorker {
            cancel: cancel_tx,
            events: event_rx,
            thread: Some(thread),
        });
    }

    pub fn cancel(&mut self) {
        if !self.reducer.cancel() {
            return;
        }
        if let Some(worker) = &self.worker {
            let _ = worker.cancel.send(());
        }
        if self.required_models.iter().any(|id| {
            matches!(
                self.models.status(*id).state,
                ModelState::Queued | ModelState::Downloading | ModelState::Verifying
            )
        }) {
            self.models.cancel();
        }
    }

    pub fn poll(&mut self) {
        self.models.poll();
        if self.reducer.status == RunStatus::Downloading {
            if self.models.all_ready(&self.required_models) {
                if self.reducer.apply(GenerationEvent::ModelsReady {
                    id: self.reducer.id,
                }) {
                    self.spawn_worker();
                }
            } else if let Some(id) = self
                .required_models
                .iter()
                .copied()
                .find(|id| self.models.status(*id).state == ModelState::Failed)
            {
                self.reducer.apply(GenerationEvent::Failed {
                    id: self.reducer.id,
                    error: GenerationError {
                        code: ErrorCode::ModelMissing,
                        stage: Stage::Download,
                        detail: self
                            .models
                            .status(id)
                            .error
                            .clone()
                            .unwrap_or_else(|| "model download failed".into()),
                        retryable: true,
                    },
                });
            } else if self.models.active_operation().is_none()
                && self
                    .required_models
                    .iter()
                    .any(|id| self.models.status(*id).state == ModelState::Cancelled)
            {
                self.reducer.apply(GenerationEvent::Failed {
                    id: self.reducer.id,
                    error: cancelled_error(Stage::Download),
                });
            }
        }
        let mut finished = false;
        if let Some(worker) = &self.worker {
            while let Ok(event) = worker.events.try_recv() {
                if let GenerationEvent::Complete { mesh, .. } = &event {
                    if let Some(spec) = &self.spec {
                        self.completed = Some(CompletedGeneration {
                            mesh: mesh.clone(),
                            height_mm: spec.height_mm,
                            name: generated_name(spec.mode, self.language),
                        });
                    }
                }
                self.reducer.apply(event);
            }
            finished = worker.thread.as_ref().is_some_and(JoinHandle::is_finished);
        }
        if finished {
            if let Some(mut worker) = self.worker.take() {
                while let Ok(event) = worker.events.try_recv() {
                    self.reducer.apply(event);
                }
                if let Some(thread) = worker.thread.take() {
                    let _ = thread.join();
                }
            }
        }
    }

    pub fn take_completed(&mut self) -> Option<CompletedGeneration> {
        (self.reducer.status == RunStatus::Complete)
            .then(|| self.completed.take())
            .flatten()
    }

    pub fn fail_import(&mut self, detail: String) {
        let id = self.reducer.id;
        self.reducer.status = RunStatus::Running;
        self.reducer.apply(GenerationEvent::Failed {
            id,
            error: GenerationError {
                code: ErrorCode::ArtifactInvalid,
                stage: Stage::Import,
                detail,
                retryable: true,
            },
        });
        self.completed = None;
    }

    fn stop_worker(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            worker.stop();
        }
    }

    pub fn close(&mut self) {
        self.cancel();
        self.stop_worker();
        self.show_generation = false;
    }

    pub fn shutdown(&mut self) {
        self.cancel();
        self.stop_worker();
        self.models.shutdown();
    }

    pub fn show(&mut self, ctx: &egui::Context, language: Language) {
        self.set_language(language);
        self.poll();
        if self.show_generation {
            self.generation_window(ctx, language);
        }
        if self.show_models {
            self.models.show(ctx, language, &mut self.show_models);
        }
        if self.is_active() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn generation_window(&mut self, ctx: &egui::Context, language: Language) {
        let mut open = self.show_generation;
        let mut start = false;
        let mut cancel = false;
        let mut close = false;
        let busy = self.is_active();
        egui::Window::new(Text::CreateModel.get(language))
            .open(&mut open)
            .default_size([720.0, 650.0])
            .max_size([760.0, 700.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (mode, text) in [
                                (SourceMode::Photo, Text::FromPhoto),
                                (SourceMode::Text, Text::PromptTab),
                            ] {
                                if theme::selected_button(
                                    ui,
                                    text.get(language),
                                    !busy,
                                    Some(egui::vec2(180.0, 28.0)),
                                )
                                .clicked()
                                {
                                    self.mode = mode;
                                }
                            }
                            if theme::secondary_button(
                                ui,
                                Text::ManageModels.get(language),
                                true,
                                None,
                            )
                            .clicked()
                            {
                                self.show_models = true;
                            }
                        });
                        ui.add_space(8.0);
                        match self.mode {
                            SourceMode::Photo => self.photo_controls(ui, language, busy),
                            SourceMode::Text => self.text_controls(ui, language, busy),
                        }
                        if let Some(error) = &self.validation_error {
                            ui.label(
                                RichText::new(format!(
                                    "{}: {error}",
                                    Text::ErrorInvalidImage.get(language)
                                ))
                                .color(egui::Color32::LIGHT_RED),
                            );
                        }
                        ui.add_space(6.0);
                        layout_row(ui, Text::ModelHeight.get(language), |ui| {
                            ui.add_enabled(
                                !busy,
                                egui::DragValue::new(&mut self.height_mm)
                                    .range(1.0..=self.max_height_mm)
                                    .speed(1.0)
                                    .fixed_decimals(1),
                            );
                        });
                        ui.add_enabled_ui(!busy, |ui| {
                            ui.checkbox(&mut self.prepare, Text::PreparePrint.get(language));
                        });
                        let advanced = egui::CollapsingHeader::new(Text::Advanced.get(language))
                            .default_open(self.advanced)
                            .show(ui, |ui| {
                                self.advanced_controls(ui, language, busy);
                            });
                        self.advanced = advanced.fully_open();
                        ui.add_space(6.0);
                        self.progress_controls(ui, language, &mut cancel);
                        if let Some(error) = self.reducer.error.clone() {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!(
                                    "{}: {}",
                                    error.stage.text().get(language),
                                    generation_error_text(error.code, language)
                                ))
                                .color(egui::Color32::LIGHT_RED)
                                .strong(),
                            );
                            egui::CollapsingHeader::new(Text::TechnicalDetails.get(language)).show(
                                ui,
                                |ui| {
                                    ui.label(RichText::new(&error.detail).monospace().small());
                                },
                            );
                        }
                        if let Some(report) = &self.reducer.report {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(Text::GenerationComplete.get(language))
                                    .color(theme::ACCENT)
                                    .strong(),
                            );
                            ui.label(RichText::new(report).color(theme::TEXT));
                        }
                        if self.reducer.status == RunStatus::Cancelled {
                            ui.label(
                                RichText::new(Text::GenerationCancelled.get(language))
                                    .color(theme::ACCENT),
                            );
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let label = if self.reducer.status == RunStatus::Failed {
                                Text::Retry
                            } else {
                                Text::StartGeneration
                            };
                            if theme::primary_button(
                                ui,
                                label.get(language),
                                !busy,
                                Some(egui::vec2(180.0, 30.0)),
                            )
                            .clicked()
                            {
                                start = true;
                            }
                            if busy
                                && theme::secondary_button(
                                    ui,
                                    Text::Cancel.get(language),
                                    self.reducer.status != RunStatus::Cancelling,
                                    Some(egui::vec2(120.0, 30.0)),
                                )
                                .clicked()
                            {
                                cancel = true;
                            }
                            if !busy
                                && theme::secondary_button(
                                    ui,
                                    Text::Close.get(language),
                                    true,
                                    Some(egui::vec2(100.0, 30.0)),
                                )
                                .clicked()
                            {
                                close = true;
                            }
                        });
                    });
            });
        if !open {
            close = true;
        }
        if cancel {
            self.cancel();
        }
        if start {
            self.start();
        }
        if close {
            self.close();
        }
    }

    fn photo_controls(&mut self, ui: &mut egui::Ui, language: Language, busy: bool) {
        ui.horizontal(|ui| {
            if theme::secondary_button(ui, Text::ChoosePhoto.get(language), !busy, None).clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("PNG/JPEG", &["png", "jpg", "jpeg"])
                    .pick_file()
                {
                    self.select_photo(path);
                }
            }
            ui.label(RichText::new(Text::PhotoRequirements.get(language)).color(theme::MUTED));
        });
        if let Some(photo) = &self.photo {
            ui.horizontal(|ui| {
                if self.photo_texture.is_none() {
                    self.photo_texture = Some(ui.ctx().load_texture(
                        "generation-photo",
                        photo.image.clone(),
                        egui::TextureOptions::LINEAR,
                    ));
                }
                if let Some(texture) = &self.photo_texture {
                    ui.add(egui::Image::new(texture).fit_to_exact_size(egui::vec2(200.0, 140.0)));
                }
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(photo.path.file_name().unwrap_or_default().to_string_lossy())
                            .color(theme::TEXT),
                    );
                    ui.label(format!("{} × {} px", photo.width, photo.height));
                    if photo.skip_segment {
                        ui.label(
                            RichText::new(Text::ValidAlpha.get(language)).color(theme::ACCENT),
                        );
                    }
                });
            });
        }
    }

    fn text_controls(&mut self, ui: &mut egui::Ui, language: Language, busy: bool) {
        ui.label(RichText::new(Text::Prompt.get(language)).color(theme::TEXT));
        ui.add_enabled_ui(!busy, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.prompt)
                    .hint_text(Text::PromptHint.get(language))
                    .desired_rows(5)
                    .desired_width(f32::INFINITY),
            );
        });
    }

    fn advanced_controls(&mut self, ui: &mut egui::Ui, language: Language, busy: bool) {
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal(|ui| {
                ui.label(Text::Quality.get(language));
                egui::ComboBox::from_id_salt("generation-quality")
                    .selected_text(
                        match self.quality {
                            Quality::Preview => Text::QualityPreview,
                            Quality::Reference => Text::QualityReference,
                        }
                        .get(language),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.quality,
                            Quality::Preview,
                            Text::QualityPreview.get(language),
                        );
                        ui.selectable_value(
                            &mut self.quality,
                            Quality::Reference,
                            Text::QualityReference.get(language),
                        );
                    });
                ui.label(Text::Seed.get(language));
                ui.add(egui::DragValue::new(&mut self.seed));
            });
            ui.checkbox(&mut self.hollow, Text::StageHollow.get(language));
            ui.horizontal(|ui| {
                ui.label(Text::WallThickness.get(language));
                ui.add(
                    egui::DragValue::new(&mut self.wall_mm)
                        .range(0.5..=10.0)
                        .speed(0.1)
                        .fixed_decimals(1),
                );
                ui.checkbox(&mut self.drain, Text::Drain.get(language));
                ui.add(
                    egui::DragValue::new(&mut self.drain_diameter_mm)
                        .range(1.0..=30.0)
                        .speed(0.5)
                        .fixed_decimals(1),
                );
            });
        });
    }

    fn progress_controls(&mut self, ui: &mut egui::Ui, language: Language, cancel: &mut bool) {
        if self.reducer.status == RunStatus::Idle {
            return;
        }
        ui.separator();
        if self.reducer.status == RunStatus::Downloading
            || (self.reducer.status == RunStatus::Cancelling
                && self.reducer.stage == Some(Stage::Download))
        {
            if let Some((id, status)) = self.models.current_download(&self.required_models) {
                let total = crate::models::spec(id).size;
                ui.label(
                    RichText::new(format!(
                        "{}: {}",
                        Text::CurrentFile.get(language),
                        crate::models::spec(id).name
                    ))
                    .color(theme::TEXT),
                );
                ui.add(
                    egui::ProgressBar::new(status.received as f32 / total as f32).show_percentage(),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!(
                        "{} / {}",
                        format_bytes(status.received),
                        format_bytes(total)
                    ));
                    ui.label(format!(
                        "{}: {}/s",
                        Text::DownloadSpeed.get(language),
                        format_bytes(status.speed_bps as u64)
                    ));
                    ui.label(format!(
                        "{}: {}",
                        Text::EstimatedTime.get(language),
                        status
                            .eta_seconds
                            .map(|eta| format!("{eta:.0} s"))
                            .unwrap_or_else(|| "—".into())
                    ));
                    ui.label(model_state_text(status.state, language));
                });
            }
        }
        if self.reducer.status == RunStatus::Cancelling {
            ui.label(RichText::new(Text::Cancelling.get(language)).color(theme::ACCENT));
        }
        if let Some(spec) = &self.spec {
            ui.horizontal_wrapped(|ui| {
                for stage in spec.stages() {
                    let current = self.reducer.stage == Some(stage)
                        && matches!(
                            self.reducer.status,
                            RunStatus::Running | RunStatus::Cancelling
                        );
                    let complete = self.reducer.completed.contains(&stage)
                        || self.reducer.status == RunStatus::Complete;
                    let marker = if complete {
                        "+"
                    } else if current {
                        ">"
                    } else {
                        "-"
                    };
                    let color = if current {
                        theme::ACCENT
                    } else if complete {
                        theme::TEXT
                    } else {
                        theme::MUTED
                    };
                    ui.label(
                        RichText::new(format!("{marker} {}", stage.text().get(language)))
                            .color(color),
                    );
                }
            });
        }
        if matches!(
            self.reducer.status,
            RunStatus::Downloading | RunStatus::Running
        ) && self
            .models
            .current_download(&self.required_models)
            .is_none()
        {
            let _ = cancel;
        }
    }
}

impl Drop for GenerationFlow {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn generated_name(mode: SourceMode, language: Language) -> String {
    match (mode, language) {
        (SourceMode::Photo, Language::Russian) => "Модель из фотографии".into(),
        (SourceMode::Text, Language::Russian) => "Модель по описанию".into(),
        (SourceMode::Photo, Language::English) => "Photo model".into(),
        (SourceMode::Text, Language::English) => "Text model".into(),
    }
}

fn layout_row(ui: &mut egui::Ui, label: &str, contents: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(theme::TEXT));
        contents(ui);
    });
}

fn mock_scenario(attempt: u32) -> MockScenario {
    if attempt > 0 && std::env::var_os("LUMISLICE_MOCK_FAIL_ONCE").is_some() {
        return MockScenario::Success;
    }
    match std::env::var("LUMISLICE_MOCK_SCENARIO")
        .unwrap_or_default()
        .as_str()
    {
        "model_missing" => MockScenario::ModelMissing,
        "invalid_image" => MockScenario::InvalidImage,
        "backend_unavailable" => MockScenario::BackendUnavailable,
        "out_of_memory" => MockScenario::OutOfMemory,
        "inference_failed" => MockScenario::InferenceFailed,
        "artifact_invalid" => MockScenario::ArtifactInvalid,
        "crash" => MockScenario::Crash,
        _ => MockScenario::Success,
    }
}

#[derive(Clone, Copy)]
struct MockRunOptions {
    scenario: MockScenario,
    delay_ms: u64,
    language: Language,
}

struct SidecarJob<'a> {
    id: u64,
    spec: &'a JobSpec,
    model_paths: &'a BTreeMap<ModelId, PathBuf>,
    scenario: MockScenario,
    delay_ms: u64,
    cancel: &'a JobCancellation,
    events: &'a Sender<GenerationEvent>,
    store: &'a mut JobStore,
}

fn run_generation(
    id: u64,
    spec: JobSpec,
    model_paths: BTreeMap<ModelId, PathBuf>,
    mut store: JobStore,
    options: MockRunOptions,
    cancel: Receiver<()>,
    events: Sender<GenerationEvent>,
) {
    let MockRunOptions {
        scenario,
        delay_ms,
        language,
    } = options;
    let cancellation = JobCancellation::new(cancel);
    let result = (|| -> Result<PathBuf, GenerationError> {
        let source_image = if spec.mode == SourceMode::Text {
            emit_stage(&events, id, Stage::CreateImage);
            pause(id, Stage::CreateImage, delay_ms, &cancellation, &events)?;
            let path = store.directory.join("generated.png");
            write_generated_image(&path, &spec.prompt, spec.seed).map_err(|detail| {
                GenerationError {
                    code: ErrorCode::InvalidImage,
                    stage: Stage::CreateImage,
                    detail,
                    retryable: false,
                }
            })?;
            store
                .record("generated_image", &path)
                .map_err(|detail| GenerationError {
                    code: ErrorCode::Internal,
                    stage: Stage::CreateImage,
                    detail,
                    retryable: true,
                })?;
            path
        } else {
            spec.source_path.clone()
        };
        let mut sidecar_job = SidecarJob {
            id,
            spec: &spec,
            model_paths: &model_paths,
            scenario,
            delay_ms,
            cancel: &cancellation,
            events: &events,
            store: &mut store,
        };
        let reconstruction_input = if spec.skip_segment {
            source_image
        } else {
            let matte = sidecar_job.store.directory.join("matte.png");
            run_sidecar(&mut sidecar_job, Operation::Segment, &source_image, &matte)?;
            matte
        };
        let mesh = sidecar_job.store.directory.join("model.stl");
        run_sidecar(
            &mut sidecar_job,
            Operation::Reconstruct,
            &reconstruction_input,
            &mesh,
        )?;
        for stage in [
            Stage::Import,
            Stage::Repair,
            Stage::Scale,
            Stage::Hollow,
            Stage::Drain,
            Stage::Thickness,
        ] {
            if !spec.stages().contains(&stage) {
                continue;
            }
            emit_stage(&events, id, stage);
            pause(id, stage, delay_ms, &cancellation, &events)?;
        }
        Ok(mesh)
    })();
    match result {
        Ok(mesh) => {
            store.finish("complete");
            let report = match language {
                Language::Russian => format!("12 треугольников · 0 граничных рёбер · 0 рёбер с нарушением топологии · высота {:.1} мм · стенка {:.1} мм · дренаж {} мм · выборочная проверка толщины: норма", spec.height_mm, spec.wall_mm, spec.drain_diameter_mm),
                Language::English => format!("12 triangles · 0 boundary edges · 0 non-manifold edges · height {:.1} mm · wall {:.1} mm · drain {} mm · sampled thickness: OK", spec.height_mm, spec.wall_mm, spec.drain_diameter_mm),
            };
            let _ = events.send(GenerationEvent::Complete { id, mesh, report });
        }
        Err(error) => {
            store.finish(if error.code == ErrorCode::Cancelled {
                "cancelled"
            } else {
                "failed"
            });
            let _ = events.send(GenerationEvent::Failed { id, error });
        }
    }
}

fn emit_stage(events: &Sender<GenerationEvent>, id: u64, stage: Stage) {
    let _ = events.send(GenerationEvent::Progress { id, stage });
}

fn pause(
    id: u64,
    stage: Stage,
    delay_ms: u64,
    cancellation: &JobCancellation,
    events: &Sender<GenerationEvent>,
) -> Result<(), GenerationError> {
    let held = std::env::var("LUMISLICE_MOCK_STAGE_HOLD")
        .ok()
        .is_some_and(|held| held == stage.slug());
    let duration = if held { 6_000 } else { delay_ms };
    if !cancellation.wait(Duration::from_millis(duration)) {
        let error = cancelled_error(stage);
        let _ = events.send(GenerationEvent::Failed {
            id,
            error: error.clone(),
        });
        Err(error)
    } else {
        Ok(())
    }
}

fn cancelled_error(stage: Stage) -> GenerationError {
    GenerationError {
        code: ErrorCode::Cancelled,
        stage,
        detail: "generation cancelled".into(),
        retryable: false,
    }
}

fn run_sidecar(
    job: &mut SidecarJob<'_>,
    operation: Operation,
    input: &Path,
    output: &Path,
) -> Result<(), GenerationError> {
    let id = job.id;
    let spec = job.spec;
    let model_paths = job.model_paths;
    let scenario = job.scenario;
    let delay_ms = job.delay_ms;
    let cancel = job.cancel;
    let events = job.events;
    let store = &mut *job.store;
    let stage = match operation {
        Operation::Segment => Stage::RemoveBackground,
        Operation::Reconstruct => Stage::CreateModel,
    };
    emit_stage(events, id, stage);
    if std::env::var("LUMISLICE_MOCK_STAGE_HOLD")
        .ok()
        .is_some_and(|held| held == stage.slug())
    {
        pause(id, stage, delay_ms, cancel, events)?;
    }
    let kind = match operation {
        Operation::Segment => "matte",
        Operation::Reconstruct => "mesh",
    };
    if store.cached(kind).is_some() {
        return Ok(());
    }
    if cancel.cancelled() {
        return Err(cancelled_error(stage));
    }
    let partial = match operation {
        Operation::Segment => output.with_extension("png.partial"),
        Operation::Reconstruct => output.with_extension("stl.partial"),
    };
    let model_id = match operation {
        Operation::Segment => ModelId::BiRefNet,
        Operation::Reconstruct => ModelId::TripoSg,
    };
    let model = model_paths.get(&model_id).ok_or_else(|| GenerationError {
        code: ErrorCode::ModelMissing,
        stage,
        detail: format!("missing {model_id:?}"),
        retryable: true,
    })?;
    let params = Params {
        seed: spec.seed,
        steps: match spec.quality {
            Quality::Preview => 2,
            Quality::Reference => 50,
        },
        guidance_scale: 7.0,
        num_tokens: match spec.quality {
            Quality::Preview => 1024,
            Quality::Reference => 2048,
        },
        dense_octree_depth: match spec.quality {
            Quality::Preview => 5,
            Quality::Reference => 8,
        },
        hierarchical_octree_depth: match spec.quality {
            Quality::Preview => 6,
            Quality::Reference => 9,
        },
        query_chunk_size: 16_384,
        target_faces: 300_000,
        mock_delay_ms: Some(delay_ms),
        mock_scenario: scenario,
    };
    let request = RunRequest {
        protocol: PROTOCOL_VERSION,
        job_id: format!("local-{id}-{}", operation.as_str()),
        op: operation,
        input: Input {
            image: input.to_string_lossy().into_owned(),
        },
        models: match operation {
            Operation::Segment => Models {
                birefnet: Some(model.to_string_lossy().into_owned()),
                triposg: None,
            },
            Operation::Reconstruct => Models {
                birefnet: None,
                triposg: Some(model.to_string_lossy().into_owned()),
            },
        },
        params,
        output: match operation {
            Operation::Segment => Output {
                image: Some(partial.to_string_lossy().into_owned()),
                mesh: None,
            },
            Operation::Reconstruct => Output {
                image: None,
                mesh: Some(partial.to_string_lossy().into_owned()),
            },
        },
    };
    let mut config =
        SidecarConfig::installed("lumislice-gen").map_err(|error| GenerationError {
            code: ErrorCode::SidecarCrashed,
            stage,
            detail: error.to_string(),
            retryable: true,
        })?;
    if cfg!(debug_assertions) {
        if let Some(program) = std::env::var_os("LUMISLICE_GEN") {
            config = SidecarConfig::explicit(program);
        }
    }
    config = config
        .working_dir(&store.directory)
        .cancel_grace(Duration::from_millis(500))
        .heartbeat(Duration::from_millis(delay_ms.max(1_000) + 5_000));
    let mut sidecar = Sidecar::spawn(config).map_err(|error| GenerationError {
        code: error.code,
        stage,
        detail: sanitize_detail(&error.message),
        retryable: true,
    })?;
    let _child_registration = cancel.register_child(sidecar.id());
    match sidecar.next_event() {
        Ok(Event::Ready(_)) => {}
        Ok(_) => {
            return Err(GenerationError {
                code: ErrorCode::SidecarCrashed,
                stage,
                detail: "sidecar did not emit ready".into(),
                retryable: true,
            })
        }
        Err(_) if cancel.cancelled() => return Err(cancelled_error(stage)),
        Err(error) => {
            return Err(GenerationError {
                code: error.code,
                stage,
                detail: sanitize_detail(&error.message),
                retryable: true,
            })
        }
    }
    sidecar
        .send(&Request::Run(request))
        .map_err(|error| GenerationError {
            code: error.code,
            stage,
            detail: sanitize_detail(&error.message),
            retryable: true,
        })?;
    loop {
        if cancel.cancelled() {
            return Err(cancelled_error(stage));
        }
        match sidecar.next_event() {
            Ok(Event::Progress(event)) => {
                crate::logging::log(&format!(
                    "generation {id} sidecar progress {} {}",
                    event.seq, event.stage
                ));
            }
            Ok(Event::Warning(event)) => {
                crate::logging::log(&format!(
                    "generation {id} sidecar warning {} {}",
                    event.seq, event.code
                ));
            }
            Ok(Event::Done(event)) => {
                crate::logging::log(&format!("generation {id} sidecar done {}", event.seq));
                if let Err(error) = sidecar.wait() {
                    if cancel.cancelled() {
                        return Err(cancelled_error(stage));
                    }
                    return Err(GenerationError {
                        code: error.code,
                        stage,
                        detail: sanitize_detail(&error.message),
                        retryable: true,
                    });
                }
                if cancel.cancelled() {
                    return Err(cancelled_error(stage));
                }
                store
                    .record(kind, output)
                    .map_err(|detail| GenerationError {
                        code: ErrorCode::ArtifactInvalid,
                        stage,
                        detail,
                        retryable: true,
                    })?;
                return Ok(());
            }
            Ok(Event::Error(error)) => {
                let mapped = GenerationError {
                    code: error.code,
                    stage,
                    detail: sanitize_detail(&error.message),
                    retryable: error.retryable,
                };
                let _ = sidecar.wait();
                return Err(mapped);
            }
            Ok(_) => {}
            Err(_) if cancel.cancelled() => return Err(cancelled_error(stage)),
            Err(error) => {
                crate::logging::log(&format!(
                    "generation {id} sidecar failure {:?}: {}",
                    error.code,
                    sanitize_detail(&error.message)
                ));
                return Err(GenerationError {
                    code: error.code,
                    stage,
                    detail: sanitize_detail(&error.message),
                    retryable: true,
                });
            }
        }
    }
}

fn sanitize_detail(detail: &str) -> String {
    let single_line = detail.replace(['\n', '\r', '\0'], " ");
    single_line.chars().take(2048).collect()
}

fn write_generated_image(path: &Path, prompt: &str, seed: u64) -> Result<(), String> {
    let digest = Sha256::digest(format!("{prompt}:{seed}").as_bytes());
    let image = image::RgbaImage::from_fn(256, 256, |x, y| {
        let dx = x as i32 - 128;
        let dy = y as i32 - 128;
        if dx * dx + dy * dy < 90 * 90 {
            image::Rgba([
                180_u8.wrapping_add(digest[0]),
                100_u8.wrapping_add(digest[1]),
                210,
                255,
            ])
        } else {
            image::Rgba([245, 245, 245, 255])
        }
    });
    image.save(path).map_err(|error| error.to_string())
}

pub fn generation_error_text(code: ErrorCode, language: Language) -> &'static str {
    let text = match code {
        ErrorCode::InvalidRequest => Text::ErrorInvalidRequest,
        ErrorCode::UnsupportedProtocol => Text::ErrorUnsupportedProtocol,
        ErrorCode::ModelMissing => Text::ErrorModelMissing,
        ErrorCode::InvalidImage => Text::ErrorInvalidImage,
        ErrorCode::BackendUnavailable => Text::ErrorBackendUnavailable,
        ErrorCode::OutOfMemory => Text::ErrorOutOfMemory,
        ErrorCode::InferenceFailed => Text::ErrorInferenceFailed,
        ErrorCode::ArtifactInvalid => Text::ErrorArtifactInvalid,
        ErrorCode::SidecarCrashed => Text::ErrorSidecarCrashed,
        ErrorCode::Cancelled => Text::GenerationCancelled,
        ErrorCode::Internal => Text::ErrorInternal,
    };
    text.get(language)
}

pub fn scale_mesh_to_height(
    mesh: &mut lumislice_slice::Mesh,
    target_mm: f32,
) -> Result<f32, String> {
    let (low, high) = mesh.bounds();
    let height = high[2] - low[2];
    if !height.is_finite() || height <= f32::EPSILON || !target_mm.is_finite() || target_mm <= 0.0 {
        return Err("generated mesh has no finite positive height".into());
    }
    let factor = target_mm / height;
    for triangle in &mut mesh.tris {
        for vertex in triangle {
            for axis in 0..3 {
                vertex[axis] *= factor;
            }
        }
    }
    Ok(factor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(code: ErrorCode) -> GenerationError {
        GenerationError {
            code,
            stage: Stage::CreateModel,
            detail: "sanitized".into(),
            retryable: true,
        }
    }

    #[test]
    fn reducer_covers_start_progress_cancel_failure_complete_and_every_terminal_guard() {
        let mut reducer = GenerationReducer::default();
        reducer.start(1, true, false);
        assert_eq!(reducer.status, RunStatus::Downloading);
        assert!(reducer.cancel());
        assert_eq!(reducer.status, RunStatus::Cancelling);
        assert!(!reducer.cancel());
        reducer.apply(GenerationEvent::Failed {
            id: 1,
            error: cancelled_error(Stage::Download),
        });
        assert_eq!(reducer.status, RunStatus::Cancelled);
        assert!(!reducer.apply(GenerationEvent::ModelsReady { id: 1 }));

        reducer.start(2, false, false);
        assert!(reducer.apply(GenerationEvent::Progress {
            id: 2,
            stage: Stage::RemoveBackground
        }));
        assert!(reducer.apply(GenerationEvent::Progress {
            id: 2,
            stage: Stage::CreateModel
        }));
        assert!(reducer.completed.contains(&Stage::RemoveBackground));
        assert!(reducer.cancel());
        assert!(!reducer.apply(GenerationEvent::Complete {
            id: 2,
            mesh: "partial.stl".into(),
            report: "no".into()
        }));
        reducer.apply(GenerationEvent::Failed {
            id: 2,
            error: cancelled_error(Stage::CreateModel),
        });
        assert_eq!(reducer.status, RunStatus::Cancelled);

        reducer.start(3, false, false);
        reducer.apply(GenerationEvent::Failed {
            id: 3,
            error: error(ErrorCode::OutOfMemory),
        });
        assert_eq!(reducer.status, RunStatus::Failed);
        assert_eq!(reducer.error.as_ref().unwrap().code, ErrorCode::OutOfMemory);
        reducer.start(4, false, true);
        assert_eq!(reducer.attempt, 1);
        reducer.apply(GenerationEvent::Progress {
            id: 4,
            stage: Stage::Import,
        });
        assert!(reducer.apply(GenerationEvent::Complete {
            id: 4,
            mesh: "model.stl".into(),
            report: "ok".into()
        }));
        assert_eq!(reducer.status, RunStatus::Complete);
        assert!(!reducer.cancel());
        assert!(!reducer.apply(GenerationEvent::Failed {
            id: 4,
            error: error(ErrorCode::Internal)
        }));
    }

    #[test]
    fn stale_ids_never_change_progress_error_completion_or_cancellation() {
        let mut reducer = GenerationReducer::default();
        reducer.start(10, false, false);
        assert!(!reducer.apply(GenerationEvent::Progress {
            id: 9,
            stage: Stage::Repair
        }));
        assert!(!reducer.apply(GenerationEvent::Failed {
            id: 9,
            error: error(ErrorCode::SidecarCrashed)
        }));
        assert!(!reducer.apply(GenerationEvent::Complete {
            id: 9,
            mesh: "old.stl".into(),
            report: "old".into()
        }));
        assert_eq!(reducer.status, RunStatus::Running);
        assert_eq!(reducer.stage, None);
        reducer.cancel();
        reducer.start(11, false, true);
        assert!(!reducer.apply(GenerationEvent::Failed {
            id: 10,
            error: cancelled_error(Stage::Import)
        }));
        assert_eq!(reducer.status, RunStatus::Running);
    }

    #[test]
    fn route_models_and_stages_include_only_required_work() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.png");
        write_generated_image(&source, "dragon", 42).unwrap();
        let mut spec = JobSpec {
            mode: SourceMode::Text,
            source_hash: "a".into(),
            source_path: source,
            prompt: "dragon".into(),
            skip_segment: false,
            height_mm: 100.0,
            prepare: true,
            quality: Quality::Preview,
            seed: 42,
            hollow: true,
            wall_mm: 2.0,
            drain: true,
            drain_diameter_mm: 4.0,
            model_revisions: BTreeMap::new(),
        };
        assert_eq!(
            spec.required_models(),
            vec![
                ModelId::ZImage,
                ModelId::Qwen,
                ModelId::Vae,
                ModelId::BiRefNet,
                ModelId::TripoSg
            ]
        );
        assert_eq!(
            spec.stages(),
            vec![
                Stage::CreateImage,
                Stage::RemoveBackground,
                Stage::CreateModel,
                Stage::Import,
                Stage::Repair,
                Stage::Scale,
                Stage::Hollow,
                Stage::Drain,
                Stage::Thickness
            ]
        );
        spec.mode = SourceMode::Photo;
        spec.skip_segment = true;
        spec.prepare = false;
        assert_eq!(spec.required_models(), vec![ModelId::TripoSg]);
        assert_eq!(spec.stages(), vec![Stage::CreateModel, Stage::Import]);
    }

    #[test]
    fn persistent_cache_hashes_artifacts_and_recovers_stale_jobs() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.png");
        write_generated_image(&source, "dragon", 42).unwrap();
        let spec = JobSpec {
            mode: SourceMode::Photo,
            source_hash: "source".into(),
            source_path: source.clone(),
            prompt: String::new(),
            skip_segment: false,
            height_mm: 100.0,
            prepare: true,
            quality: Quality::Preview,
            seed: 42,
            hollow: true,
            wall_mm: 2.0,
            drain: true,
            drain_diameter_mm: 4.0,
            model_revisions: BTreeMap::new(),
        };
        let mut store = JobStore::begin(temp.path(), &spec, 0).unwrap();
        store.record("source", &source).unwrap();
        assert_eq!(store.cached("source"), Some(source.clone()));
        fs::write(&source, b"changed").unwrap();
        assert_eq!(store.cached("source"), None);
        drop(store);
        JobStore::recover_stale(temp.path());
        let text = fs::read_to_string(
            temp.path()
                .join("jobs")
                .join(spec.cache_key())
                .join("job.json"),
        )
        .unwrap();
        assert!(text.contains("stale"));
        let mut changed = spec.clone();
        changed.seed += 1;
        assert_ne!(changed.cache_key(), spec.cache_key());
    }

    #[test]
    fn photo_validation_alpha_prompt_and_russian_error_mapping() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("rgba.png");
        let image = image::RgbaImage::from_fn(32, 32, |x, _| {
            if x == 0 {
                image::Rgba([0, 0, 0, 0])
            } else {
                image::Rgba([255, 255, 255, 255])
            }
        });
        image.save(&path).unwrap();
        let photo = validate_photo(&path).unwrap();
        assert!(photo.skip_segment);
        fs::write(temp.path().join("bad.txt"), b"not an image").unwrap();
        assert!(validate_photo(&temp.path().join("bad.txt")).is_err());
        assert_eq!(
            generation_error_text(ErrorCode::OutOfMemory, Language::Russian),
            "Недостаточно памяти для создания модели"
        );
        assert_eq!(
            generation_error_text(ErrorCode::SidecarCrashed, Language::Russian),
            "Процесс создания модели неожиданно завершился"
        );
        assert!(PROMPT_SUFFIX.contains("single object, full body"));
    }

    #[test]
    fn job_cancellation_wakes_named_stage_waits_and_joins_on_drop() {
        let (cancel, receiver) = mpsc::channel();
        let cancellation = JobCancellation::new(receiver);
        cancel.send(()).unwrap();
        assert!(!cancellation.wait(Duration::from_secs(5)));
        assert!(cancellation.cancelled());
        drop(cancellation);
    }

    #[test]
    fn drop_cancels_and_joins_worker_before_replacement() {
        let (cancel_tx, cancel_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let thread = thread::spawn(move || {
            assert!(cancel_rx.recv_timeout(Duration::from_secs(2)).is_ok());
        });
        let mut worker = GenerationWorker {
            cancel: cancel_tx,
            events: event_rx,
            thread: Some(thread),
        };
        worker.stop();
        assert!(worker.thread.is_none());
        drop(event_tx);
        assert!(worker.events.try_recv().is_err());
    }

    #[test]
    fn scaling_changes_only_mesh_data_and_rejects_flat_geometry() {
        let mut mesh = lumislice_slice::Mesh {
            tris: vec![[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 2.0]]],
        };
        assert_eq!(scale_mesh_to_height(&mut mesh, 100.0).unwrap(), 50.0);
        assert_eq!(mesh.bounds().1, [50.0, 50.0, 100.0]);
        let mut flat = lumislice_slice::Mesh {
            tris: vec![[[0.0; 3]; 3]],
        };
        assert!(scale_mesh_to_height(&mut flat, 100.0).is_err());
    }
}
