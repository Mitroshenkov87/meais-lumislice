use crate::i18n::{Language, Text};
use crate::theme;
use eframe::egui::{self, RichText};
use lumislice_mdl::download::{DownloadOptions, Downloader, HttpClient, UrlGuard};
use lumislice_mdl::state::{remember_verified_blob, SharedManifest};
use lumislice_mdl::view::{ViewBuilder, ViewStatus};
use lumislice_mdl::{
    bundled_manifest, AppManifest, BlobStatus, CatalogOrigin, CatalogStore, Error, Model,
    ModelFile, Result as MdlResult, SignedCatalog, Store, StoreFile, SuitePaths,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const DEFAULT_INDEX_URL: &str =
    "https://huggingface.co/datasets/Mitroshenkov87/voxprint-model-index/resolve/main/model-index.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelId {
    BiRefNet,
    TripoSg,
    ZImage,
    Qwen,
    Vae,
}

impl ModelId {
    fn catalog_id(self) -> &'static str {
        match self {
            Self::BiRefNet => "birefnet",
            Self::TripoSg => "triposg",
            Self::ZImage => "z-image-turbo",
            Self::Qwen => "qwen3-4b",
            Self::Vae => "z-image-vae",
        }
    }

    fn from_catalog_id(id: &str) -> Option<Self> {
        CATALOG
            .iter()
            .find(|spec| spec.id.catalog_id() == id)
            .map(|spec| spec.id)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ModelSpec {
    pub id: ModelId,
    pub name: &'static str,
    pub optional: bool,
}

pub const CATALOG: [ModelSpec; 5] = [
    ModelSpec {
        id: ModelId::BiRefNet,
        name: "BiRefNet",
        optional: false,
    },
    ModelSpec {
        id: ModelId::TripoSg,
        name: "TripoSG Q8_0",
        optional: false,
    },
    ModelSpec {
        id: ModelId::ZImage,
        name: "Z-Image-Turbo Q4_K",
        optional: true,
    },
    ModelSpec {
        id: ModelId::Qwen,
        name: "Qwen3-4B Q4_K_M",
        optional: true,
    },
    ModelSpec {
        id: ModelId::Vae,
        name: "Z-Image VAE",
        optional: true,
    },
];

pub fn spec(id: ModelId) -> &'static ModelSpec {
    CATALOG
        .iter()
        .find(|spec| spec.id == id)
        .expect("catalog entry")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelState {
    #[default]
    Missing,
    Queued,
    Downloading,
    Verifying,
    Cancelling,
    Ready,
    Corrupt,
    Failed,
    Cancelled,
}

impl ModelState {
    fn active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Downloading | Self::Verifying | Self::Cancelling
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelStatus {
    pub state: ModelState,
    pub received: u64,
    pub speed_bps: f64,
    pub eta_seconds: Option<f64>,
    pub error: Option<String>,
}

impl Default for ModelStatus {
    fn default() -> Self {
        Self {
            state: ModelState::Missing,
            received: 0,
            speed_bps: 0.0,
            eta_seconds: None,
            error: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CatalogState {
    #[default]
    Bundled,
    Local,
    Checking,
    UpToDate,
    Updated,
    Offline,
    Failed,
}

#[derive(Clone, Debug, Default)]
pub struct CatalogStatus {
    pub state: CatalogState,
    pub detail: Option<String>,
}

#[derive(Debug)]
enum ModelEventKind {
    Progress {
        received: u64,
        speed_bps: f64,
        eta_seconds: Option<f64>,
    },
    Verifying,
    Ready,
    Failed(String),
    Cancelled,
}

#[derive(Debug)]
struct ModelEvent {
    operation: u64,
    id: ModelId,
    kind: ModelEventKind,
}

#[derive(Debug)]
struct CatalogFailure {
    offline: bool,
    detail: String,
}

#[derive(Debug)]
struct CatalogEvent {
    operation: u64,
    result: Result<SignedCatalog, CatalogFailure>,
}

#[derive(Debug)]
struct ModelReducer {
    operation: u64,
    catalog_operation: u64,
    sizes: BTreeMap<ModelId, u64>,
    statuses: BTreeMap<ModelId, ModelStatus>,
    catalog: CatalogStatus,
}

impl ModelReducer {
    fn new(manifest: &AppManifest) -> Self {
        let sizes = CATALOG
            .iter()
            .map(|spec| {
                (
                    spec.id,
                    manifest_model(manifest, spec.id)
                        .map(|model| model.files.iter().map(|file| file.size).sum())
                        .unwrap_or(0),
                )
            })
            .collect();
        Self {
            operation: 0,
            catalog_operation: 0,
            sizes,
            statuses: CATALOG
                .iter()
                .map(|spec| (spec.id, ModelStatus::default()))
                .collect(),
            catalog: CatalogStatus::default(),
        }
    }

    fn start(&mut self, ids: &[ModelId]) -> u64 {
        self.operation = self.operation.wrapping_add(1).max(1);
        for id in ids {
            let status = self.statuses.get_mut(id).expect("catalog status");
            if status.state != ModelState::Ready {
                *status = ModelStatus {
                    state: ModelState::Queued,
                    received: 0,
                    ..ModelStatus::default()
                };
            }
        }
        self.operation
    }

    fn cancel(&mut self) {
        for status in self.statuses.values_mut() {
            if status.state.active() {
                status.state = ModelState::Cancelling;
                status.speed_bps = 0.0;
                status.eta_seconds = None;
            }
        }
    }

    fn apply(&mut self, event: ModelEvent) -> bool {
        if event.operation != self.operation {
            return false;
        }
        let size = self.sizes.get(&event.id).copied().unwrap_or(0);
        let status = self.statuses.get_mut(&event.id).expect("catalog status");
        match event.kind {
            ModelEventKind::Progress {
                received,
                speed_bps,
                eta_seconds,
            } => {
                if !matches!(status.state, ModelState::Queued | ModelState::Downloading) {
                    return false;
                }
                status.state = ModelState::Downloading;
                status.received = received.min(size);
                status.speed_bps = speed_bps.max(0.0);
                status.eta_seconds = eta_seconds.filter(|eta| eta.is_finite() && *eta >= 0.0);
                status.error = None;
            }
            ModelEventKind::Verifying => {
                if !matches!(status.state, ModelState::Queued | ModelState::Downloading) {
                    return false;
                }
                status.state = ModelState::Verifying;
                status.received = size;
                status.speed_bps = 0.0;
                status.eta_seconds = None;
            }
            ModelEventKind::Ready => {
                if matches!(status.state, ModelState::Cancelled | ModelState::Failed) {
                    return false;
                }
                status.state = ModelState::Ready;
                status.received = size;
                status.speed_bps = 0.0;
                status.eta_seconds = None;
                status.error = None;
            }
            ModelEventKind::Failed(error) => {
                if status.state == ModelState::Cancelled {
                    return false;
                }
                status.state = ModelState::Failed;
                status.error = Some(error);
                status.speed_bps = 0.0;
                status.eta_seconds = None;
            }
            ModelEventKind::Cancelled => {
                status.state = ModelState::Cancelled;
                status.speed_bps = 0.0;
                status.eta_seconds = None;
                status.error = Some("download cancelled; verified partial data was kept".into());
            }
        }
        true
    }

    fn start_catalog(&mut self) -> u64 {
        self.catalog_operation = self.catalog_operation.wrapping_add(1).max(1);
        self.catalog.state = CatalogState::Checking;
        self.catalog.detail = None;
        self.catalog_operation
    }

    fn apply_catalog(
        &mut self,
        event: CatalogEvent,
        current: &SignedCatalog,
    ) -> Option<SignedCatalog> {
        if event.operation != self.catalog_operation {
            return None;
        }
        match event.result {
            Ok(catalog) => {
                self.catalog.state = if catalog.same_revision(current) {
                    CatalogState::UpToDate
                } else {
                    CatalogState::Updated
                };
                self.catalog.detail = None;
                Some(catalog)
            }
            Err(failure) => {
                self.catalog.state = if failure.offline {
                    CatalogState::Offline
                } else {
                    CatalogState::Failed
                };
                self.catalog.detail = Some(failure.detail);
                None
            }
        }
    }
}

struct ModelWorker {
    operation: u64,
    cancel: Sender<()>,
    events: Receiver<ModelEvent>,
    thread: Option<JoinHandle<()>>,
}

impl ModelWorker {
    fn stop(&mut self) {
        let _ = self.cancel.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for ModelWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

struct CatalogWorker {
    operation: u64,
    events: Receiver<CatalogEvent>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Serialize, Deserialize)]
struct PersistentModels {
    schema: u32,
    statuses: BTreeMap<ModelId, ModelStatus>,
}

#[derive(Clone)]
struct PlanFile {
    file: StoreFile,
    urls: Vec<String>,
}

#[derive(Clone)]
struct InstallPlan {
    id: ModelId,
    version: String,
    files: Vec<PlanFile>,
}

pub struct ModelManager {
    manifest: AppManifest,
    store: Store,
    shared: SharedManifest,
    catalog_store: CatalogStore,
    catalog: SignedCatalog,
    downloader: Downloader,
    state_path: PathBuf,
    reducer: ModelReducer,
    worker: Option<ModelWorker>,
    catalog_worker: Option<CatalogWorker>,
    last_error: Option<String>,
}

impl ModelManager {
    pub fn new(data_dir: &Path) -> Self {
        let paths = SuitePaths::discover()
            .unwrap_or_else(|_| SuitePaths::with_models(data_dir, data_dir.join("models")));
        Self::with_paths(
            paths,
            bundled_manifest().expect("valid bundled MDL manifest"),
        )
    }

    fn with_paths(paths: SuitePaths, manifest: AppManifest) -> Self {
        Self::with_downloader(
            paths,
            manifest,
            Downloader::new(
                HttpClient::default(),
                UrlGuard::default(),
                DownloadOptions::default(),
            ),
        )
    }

    fn with_downloader(paths: SuitePaths, manifest: AppManifest, downloader: Downloader) -> Self {
        let store = Store::new(paths.models_dir());
        let shared = SharedManifest::new(&paths);
        let catalog_store = CatalogStore::at(paths.state_dir());
        let loaded = catalog_store.load().expect("valid bundled signed catalog");
        let catalog = loaded.catalog;
        let catalog_warning = loaded.warning;
        let state_path = paths.state_dir().join("model-manager.json");
        let mut reducer = ModelReducer::new(&manifest);
        reducer.catalog.state = match catalog.origin() {
            CatalogOrigin::Bundled => CatalogState::Bundled,
            _ => CatalogState::Local,
        };
        if let Some(warning) = catalog_warning {
            reducer.catalog.state = CatalogState::Failed;
            reducer.catalog.detail = Some(warning);
        }
        if let Ok(text) = fs::read_to_string(&state_path) {
            if let Ok(saved) = serde_json::from_str::<PersistentModels>(&text) {
                if saved.schema == 2 {
                    for (id, mut status) in saved.statuses {
                        if status.state.active() {
                            status.state = ModelState::Cancelled;
                            status.error = Some("interrupted by application restart".into());
                        }
                        reducer.statuses.insert(id, status);
                    }
                }
            }
        }
        let mut manager = Self {
            manifest,
            store,
            shared,
            catalog_store,
            catalog,
            downloader,
            state_path,
            reducer,
            worker: None,
            catalog_worker: None,
            last_error: None,
        };
        manager.reconcile();
        manager.persist();
        manager
    }

    fn reconcile(&mut self) {
        for entry in CATALOG {
            let status = self.inspect_installed(entry.id);
            let previous = &self.reducer.statuses[&entry.id];
            let preserve_error = status.state == ModelState::Missing
                && matches!(previous.state, ModelState::Failed | ModelState::Cancelled);
            if !preserve_error {
                self.reducer.statuses.insert(entry.id, status);
            }
        }
    }

    fn inspect_installed(&self, id: ModelId) -> ModelStatus {
        let Ok(plan) = self.plan(id) else {
            return ModelStatus {
                state: ModelState::Failed,
                error: Some("model is absent from the application manifest".into()),
                ..ModelStatus::default()
            };
        };
        let total = plan.files.iter().map(|file| file.file.size).sum();
        let mut missing = false;
        for file in &plan.files {
            match self.store.verify_or_reuse(&file.file) {
                Ok(BlobStatus::Ready | BlobStatus::Verified) => {}
                Ok(BlobStatus::Corrupt) => {
                    return ModelStatus {
                        state: ModelState::Corrupt,
                        error: Some("size or SHA-256 mismatch".into()),
                        ..ModelStatus::default()
                    };
                }
                Ok(BlobStatus::Missing) => missing = true,
                Err(error) => {
                    return ModelStatus {
                        state: ModelState::Failed,
                        error: Some(error.to_string()),
                        ..ModelStatus::default()
                    };
                }
            }
        }
        if missing {
            return ModelStatus::default();
        }
        let files = file_map(&plan);
        let views = ViewBuilder::new(&self.store, "lumislice");
        match views.repair(id.catalog_id(), &files) {
            Ok((ViewStatus::Ok, _)) => {
                for file in &plan.files {
                    if let Err(error) =
                        self.shared
                            .add_model_ref(&file.file, "lumislice", &plan.version)
                    {
                        return ModelStatus {
                            state: ModelState::Failed,
                            error: Some(error.to_string()),
                            ..ModelStatus::default()
                        };
                    }
                }
                ModelStatus {
                    state: ModelState::Ready,
                    received: total,
                    ..ModelStatus::default()
                }
            }
            Ok(_) => ModelStatus {
                state: ModelState::Corrupt,
                error: Some("installed model files are unavailable".into()),
                ..ModelStatus::default()
            },
            Err(error) => ModelStatus {
                state: ModelState::Corrupt,
                error: Some(error.to_string()),
                ..ModelStatus::default()
            },
        }
    }

    fn plan(&self, id: ModelId) -> MdlResult<InstallPlan> {
        let model = manifest_model(&self.manifest, id)
            .ok_or_else(|| Error::Manifest(format!("unknown model {}", id.catalog_id())))?;
        Ok(InstallPlan {
            id,
            version: model.version.clone(),
            files: model
                .files
                .iter()
                .map(|file| {
                    Ok(PlanFile {
                        file: store_file(file)?,
                        urls: file.urls()?,
                    })
                })
                .collect::<MdlResult<Vec<_>>>()?,
        })
    }

    pub fn status(&self, id: ModelId) -> &ModelStatus {
        &self.reducer.statuses[&id]
    }

    pub fn size(&self, id: ModelId) -> u64 {
        self.reducer.sizes.get(&id).copied().unwrap_or(0)
    }

    pub fn all_ready(&self, ids: &[ModelId]) -> bool {
        ids.iter()
            .all(|id| self.status(*id).state == ModelState::Ready)
    }

    pub fn active_operation(&self) -> Option<u64> {
        self.worker.as_ref().map(|worker| worker.operation)
    }

    pub fn model_path(&self, id: ModelId) -> Option<PathBuf> {
        if self.status(id).state != ModelState::Ready {
            return None;
        }
        let plan = self.plan(id).ok()?;
        let first = plan.files.first()?;
        let directory = ViewBuilder::new(&self.store, "lumislice")
            .directory(id.catalog_id(), &file_map(&plan))
            .ok()?;
        Some(directory.join(&first.file.path))
    }

    pub fn revision(id: ModelId) -> String {
        bundled_manifest()
            .ok()
            .and_then(|manifest| {
                manifest_model(&manifest, id).map(|model| model.version.chars().take(16).collect())
            })
            .unwrap_or_default()
    }

    pub fn ensure(&mut self, ids: &[ModelId]) {
        let missing: Vec<_> = ids
            .iter()
            .copied()
            .filter(|id| self.status(*id).state != ModelState::Ready)
            .collect();
        if !missing.is_empty() && self.worker.is_none() {
            self.download(&missing);
        }
    }

    pub fn download(&mut self, ids: &[ModelId]) {
        self.stop_worker();
        let ids: Vec<_> = ids
            .iter()
            .copied()
            .filter(|id| self.status(*id).state != ModelState::Ready)
            .collect();
        if ids.is_empty() {
            return;
        }
        let plans = match ids
            .iter()
            .map(|id| self.plan(*id))
            .collect::<MdlResult<Vec<_>>>()
        {
            Ok(plans) => plans,
            Err(error) => {
                self.last_error = Some(error.to_string());
                return;
            }
        };
        let operation = self.reducer.start(&ids);
        let (cancel_tx, cancel_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let store = self.store.clone();
        let shared = self.shared.clone();
        let downloader = self.downloader.clone();
        let thread = thread::Builder::new()
            .name("lumislice-model-download".into())
            .spawn(move || {
                run_download(
                    operation, plans, store, shared, downloader, cancel_rx, event_tx,
                )
            })
            .expect("model download thread");
        self.worker = Some(ModelWorker {
            operation,
            cancel: cancel_tx,
            events: event_rx,
            thread: Some(thread),
        });
        self.persist();
    }

    pub fn cancel(&mut self) {
        if let Some(worker) = &self.worker {
            let _ = worker.cancel.send(());
            self.reducer.cancel();
            self.persist();
        }
    }

    pub fn retry(&mut self, id: ModelId) {
        if matches!(
            self.status(id).state,
            ModelState::Failed | ModelState::Cancelled | ModelState::Corrupt | ModelState::Missing
        ) {
            self.download(&[id]);
        }
    }

    pub fn verify(&mut self, id: ModelId) {
        if self.worker.is_some() {
            return;
        }
        let status = self.inspect_installed(id);
        self.reducer.statuses.insert(id, status);
        self.persist();
    }

    pub fn repair(&mut self, id: ModelId) {
        if self.worker.is_some() {
            return;
        }
        if let Ok(plan) = self.plan(id) {
            for file in &plan.files {
                if matches!(
                    self.store.verify_or_reuse(&file.file),
                    Ok(BlobStatus::Corrupt)
                ) {
                    let _ = fs::remove_file(self.store.blob_path(&file.file.sha256));
                    let _ = fs::remove_file(self.store.marker_path(&file.file.sha256));
                }
            }
        }
        self.reducer.statuses.insert(id, ModelStatus::default());
        self.download(&[id]);
    }

    pub fn remove(&mut self, id: ModelId) {
        if self.worker.is_some() {
            return;
        }
        let result = (|| -> MdlResult<()> {
            let plan = self.plan(id)?;
            let directory = ViewBuilder::new(&self.store, "lumislice")
                .directory(id.catalog_id(), &file_map(&plan))?;
            remove_view(&directory)?;
            for file in &plan.files {
                let unreferenced = self
                    .shared
                    .remove_ref(&file.file.component_id(), "lumislice")?;
                if unreferenced {
                    remove_if_present(&self.store.blob_path(&file.file.sha256))?;
                    remove_if_present(&self.store.marker_path(&file.file.sha256))?;
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.reducer.statuses.insert(id, ModelStatus::default());
                self.last_error = None;
            }
            Err(error) => {
                self.reducer.statuses.insert(
                    id,
                    ModelStatus {
                        state: ModelState::Failed,
                        error: Some(error.to_string()),
                        ..ModelStatus::default()
                    },
                );
            }
        }
        self.persist();
    }

    pub fn check_updates(&mut self) {
        if self.catalog_worker.as_ref().is_some_and(|worker| {
            worker
                .thread
                .as_ref()
                .is_some_and(|thread| !thread.is_finished())
        }) {
            return;
        }
        self.poll_catalog();
        let operation = self.reducer.start_catalog();
        let (event_tx, event_rx) = mpsc::channel();
        let catalog_store = self.catalog_store.clone();
        let url =
            std::env::var("LUMISLICE_MDL_INDEX_URL").unwrap_or_else(|_| DEFAULT_INDEX_URL.into());
        let thread = thread::Builder::new()
            .name("lumislice-catalog-update".into())
            .spawn(move || {
                let client = HttpClient::default();
                let result = catalog_store
                    .refresh(&client, &UrlGuard::default(), &url)
                    .map_err(|error| CatalogFailure {
                        offline: matches!(error, Error::Download(_)),
                        detail: error.to_string(),
                    });
                let _ = event_tx.send(CatalogEvent { operation, result });
            })
            .expect("catalog update thread");
        self.catalog_worker = Some(CatalogWorker {
            operation,
            events: event_rx,
            thread: Some(thread),
        });
    }

    pub fn import_catalog(&mut self, path: &Path) {
        let signature = path.with_file_name(format!(
            "{}.sig",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
        match self.catalog_store.import(path, &signature) {
            Ok(catalog) => {
                self.reducer.catalog.state = if catalog.same_revision(&self.catalog) {
                    CatalogState::UpToDate
                } else {
                    CatalogState::Updated
                };
                self.reducer.catalog.detail = None;
                self.catalog = catalog;
            }
            Err(error) => {
                self.reducer.catalog.state = CatalogState::Failed;
                self.reducer.catalog.detail = Some(error.to_string());
            }
        }
    }

    pub fn poll(&mut self) {
        self.poll_models();
        self.poll_catalog();
    }

    fn poll_models(&mut self) {
        let mut finished = false;
        let mut changed = false;
        if let Some(worker) = &self.worker {
            while let Ok(event) = worker.events.try_recv() {
                changed |= self.reducer.apply(event);
            }
            finished = worker.thread.as_ref().is_some_and(JoinHandle::is_finished);
        }
        if finished {
            if let Some(mut worker) = self.worker.take() {
                while let Ok(event) = worker.events.try_recv() {
                    changed |= self.reducer.apply(event);
                }
                if let Some(thread) = worker.thread.take() {
                    let _ = thread.join();
                }
            }
        }
        if changed || finished {
            self.persist();
        }
    }

    fn poll_catalog(&mut self) {
        let mut finished = false;
        let mut event = None;
        if let Some(worker) = &self.catalog_worker {
            while let Ok(next) = worker.events.try_recv() {
                event = Some(next);
            }
            finished = worker.thread.as_ref().is_some_and(JoinHandle::is_finished);
        }
        if let Some(event) = event {
            if event.operation
                == self
                    .catalog_worker
                    .as_ref()
                    .map(|worker| worker.operation)
                    .unwrap_or(0)
            {
                if let Some(catalog) = self.reducer.apply_catalog(event, &self.catalog) {
                    self.catalog = catalog;
                }
            }
        }
        if finished {
            if let Some(mut worker) = self.catalog_worker.take() {
                if let Some(thread) = worker.thread.take() {
                    let _ = thread.join();
                }
            }
        }
    }

    fn stop_worker(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            worker.stop();
            while let Ok(event) = worker.events.try_recv() {
                self.reducer.apply(event);
            }
        }
    }

    pub fn shutdown(&mut self) {
        self.stop_worker();
        self.persist();
    }

    fn persist(&mut self) {
        let document = PersistentModels {
            schema: 2,
            statuses: self.reducer.statuses.clone(),
        };
        let result = (|| -> Result<(), String> {
            let bytes = serde_json::to_vec(&document).map_err(|error| error.to_string())?;
            lumislice_mdl::util::atomic_write(&self.state_path, &bytes)
                .map_err(|error| error.to_string())?;
            Ok(())
        })();
        self.last_error = result.err();
    }

    pub fn current_download(&self, ids: &[ModelId]) -> Option<(ModelId, ModelStatus)> {
        ids.iter().copied().find_map(|id| {
            let status = self.status(id);
            status.state.active().then(|| (id, status.clone()))
        })
    }

    pub fn show(&mut self, ctx: &egui::Context, language: Language, open: &mut bool) {
        self.poll();
        let mut visible = *open;
        egui::Window::new(Text::ManageModels.get(language))
            .open(&mut visible)
            .default_size([760.0, 640.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.label(RichText::new(Text::ModelManagerHint.get(language)).color(theme::MUTED));
                ui.add_space(6.0);
                self.catalog_controls(ui, language);
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for model in CATALOG {
                            self.model_card(ui, language, model);
                            ui.add_space(4.0);
                        }
                    });
                if let Some(error) = &self.last_error {
                    ui.label(RichText::new(error).color(egui::Color32::LIGHT_RED));
                }
            });
        if self.worker.is_some() || self.catalog_worker.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        *open = visible;
    }

    fn catalog_controls(&mut self, ui: &mut egui::Ui, language: Language) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(Text::ModelCatalog.get(language)).strong());
                ui.label(
                    RichText::new(catalog_state_text(self.reducer.catalog.state, language)).color(
                        if self.reducer.catalog.state == CatalogState::Failed {
                            egui::Color32::LIGHT_RED
                        } else {
                            theme::ACCENT
                        },
                    ),
                );
            });
            let index = self.catalog.index();
            ui.label(
                RichText::new(format!(
                    "{} · {} {}",
                    Text::SignedCatalogReady.get(language),
                    Text::CatalogRevision.get(language),
                    index
                        .serial
                        .map(|serial| serial.to_string())
                        .unwrap_or_else(|| index.sha256[..12].into())
                ))
                .color(theme::MUTED)
                .small(),
            );
            if let Some(detail) = &self.reducer.catalog.detail {
                ui.label(
                    RichText::new(detail)
                        .color(egui::Color32::LIGHT_RED)
                        .small(),
                );
            }
            ui.horizontal_wrapped(|ui| {
                let checking = self.reducer.catalog.state == CatalogState::Checking;
                if theme::secondary_button(
                    ui,
                    Text::CheckCatalogUpdates.get(language),
                    !checking,
                    None,
                )
                .clicked()
                {
                    self.check_updates();
                }
                if theme::secondary_button(
                    ui,
                    Text::OpenSignedCatalog.get(language),
                    !checking,
                    None,
                )
                .on_hover_text(Text::OpenSignedCatalogHint.get(language))
                .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("JSON", &["json"])
                        .pick_file()
                    {
                        self.import_catalog(&path);
                    }
                }
            });
        });
    }

    fn model_card(&mut self, ui: &mut egui::Ui, language: Language, model: ModelSpec) {
        let status = self.status(model.id).clone();
        let size = self.size(model.id);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(model.name).color(theme::TEXT).strong());
                if model.optional {
                    ui.label(RichText::new(Text::OptionalPack.get(language)).color(theme::ACCENT));
                }
                ui.label(
                    RichText::new(model_state_text(status.state, language)).color(theme::MUTED),
                );
            });
            if let Some(detail) = manifest_model(&self.manifest, model.id) {
                ui.label(RichText::new(model_purpose(detail, language)).color(theme::MUTED));
                ui.label(
                    RichText::new(format!(
                        "{} · {} {:.12}",
                        format_bytes(size),
                        Text::CatalogRevision.get(language),
                        detail.version
                    ))
                    .small()
                    .color(theme::MUTED),
                );
            }
            if status.state.active() {
                let fraction = if size == 0 {
                    0.0
                } else {
                    status.received as f32 / size as f32
                };
                ui.add(egui::ProgressBar::new(fraction).show_percentage());
                ui.label(format!(
                    "{} / {} · {} · {}",
                    format_bytes(status.received),
                    format_bytes(size),
                    format_speed(status.speed_bps, language),
                    format_eta(status.eta_seconds, language)
                ));
            }
            if let Some(error) = &status.error {
                ui.label(RichText::new(error).color(egui::Color32::LIGHT_RED).small());
            }
            ui.horizontal_wrapped(|ui| {
                let idle = self.worker.is_none();
                if theme::secondary_button(ui, Text::Verify.get(language), idle, None).clicked() {
                    self.verify(model.id);
                }
                if matches!(status.state, ModelState::Corrupt)
                    && theme::secondary_button(ui, Text::Repair.get(language), idle, None).clicked()
                {
                    self.repair(model.id);
                }
                if matches!(status.state, ModelState::Failed | ModelState::Cancelled)
                    && theme::secondary_button(ui, Text::Retry.get(language), idle, None).clicked()
                {
                    self.retry(model.id);
                }
                if status.state == ModelState::Missing
                    && theme::secondary_button(ui, Text::Install.get(language), idle, None)
                        .clicked()
                {
                    self.download(&[model.id]);
                }
                if !status.state.active()
                    && status.state != ModelState::Missing
                    && theme::secondary_button(ui, Text::RemoveDownload.get(language), idle, None)
                        .clicked()
                {
                    self.remove(model.id);
                }
                if status.state.active()
                    && theme::secondary_button(
                        ui,
                        Text::Cancel.get(language),
                        status.state != ModelState::Cancelling,
                        None,
                    )
                    .clicked()
                {
                    self.cancel();
                }
            });
        });
    }
}

fn manifest_model(manifest: &AppManifest, id: ModelId) -> Option<&Model> {
    manifest
        .models
        .iter()
        .find(|model| model.id == id.catalog_id() && model.available())
}

fn store_file(file: &ModelFile) -> MdlResult<StoreFile> {
    StoreFile::new(&file.path, &file.sha256, file.size)
}

fn file_map(plan: &InstallPlan) -> BTreeMap<String, StoreFile> {
    plan.files
        .iter()
        .map(|file| (file.file.path.clone(), file.file.clone()))
        .collect()
}

fn run_download(
    operation: u64,
    plans: Vec<InstallPlan>,
    store: Store,
    shared: SharedManifest,
    downloader: Downloader,
    cancel: Receiver<()>,
    events: Sender<ModelEvent>,
) {
    for (plan_index, plan) in plans.iter().enumerate() {
        let total: u64 = plan.files.iter().map(|file| file.file.size).sum();
        let mut completed = 0_u64;
        let started = Instant::now();
        let initial_partial: u64 = plan
            .files
            .iter()
            .map(|file| {
                fs::metadata(store.partial_path(&file.file.sha256))
                    .map(|metadata| metadata.len().min(file.file.size))
                    .unwrap_or(0)
            })
            .sum();
        let mut failed = false;
        for file in &plan.files {
            if cancel.try_recv().is_ok() {
                cancel_remaining(&events, operation, &plans, plan_index);
                return;
            }
            let base = completed;
            let result =
                downloader.download_with_progress(&store, &file.file, &file.urls, |progress| {
                    if cancel.try_recv().is_ok() {
                        return Err(Error::Cancelled);
                    }
                    let received = base.saturating_add(progress.received).min(total);
                    let elapsed = started.elapsed().as_secs_f64().max(0.001);
                    let speed = received.saturating_sub(initial_partial) as f64 / elapsed;
                    let eta = (speed > 0.0).then(|| total.saturating_sub(received) as f64 / speed);
                    send_model(
                        &events,
                        operation,
                        plan.id,
                        ModelEventKind::Progress {
                            received,
                            speed_bps: speed,
                            eta_seconds: eta,
                        },
                    );
                    Ok(())
                });
            match result {
                Ok(_) => completed = completed.saturating_add(file.file.size),
                Err(Error::Cancelled) => {
                    cancel_remaining(&events, operation, &plans, plan_index);
                    return;
                }
                Err(error) => {
                    send_model(
                        &events,
                        operation,
                        plan.id,
                        ModelEventKind::Failed(error.to_string()),
                    );
                    failed = true;
                    break;
                }
            }
        }
        if failed {
            continue;
        }
        send_model(&events, operation, plan.id, ModelEventKind::Verifying);
        let result = (|| -> MdlResult<()> {
            for file in &plan.files {
                remember_verified_blob(&store, &shared, &file.file, "lumislice", &plan.version)?;
            }
            ViewBuilder::new(&store, "lumislice")
                .materialize(plan.id.catalog_id(), &file_map(plan))?;
            Ok(())
        })();
        match result {
            Ok(()) => send_model(&events, operation, plan.id, ModelEventKind::Ready),
            Err(Error::Cancelled) => {
                cancel_remaining(&events, operation, &plans, plan_index);
                return;
            }
            Err(error) => send_model(
                &events,
                operation,
                plan.id,
                ModelEventKind::Failed(error.to_string()),
            ),
        }
    }
}

fn cancel_remaining(
    events: &Sender<ModelEvent>,
    operation: u64,
    plans: &[InstallPlan],
    current: usize,
) {
    for plan in &plans[current..] {
        send_model(events, operation, plan.id, ModelEventKind::Cancelled);
    }
}

fn send_model(events: &Sender<ModelEvent>, operation: u64, id: ModelId, kind: ModelEventKind) {
    let _ = events.send(ModelEvent {
        operation,
        id,
        kind,
    });
}

fn remove_if_present(path: &Path) -> MdlResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(gui_io(path, error)),
    }
}

fn remove_view(path: &Path) -> MdlResult<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => Err(gui_io(
            path,
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "installed model view must be a regular directory",
            ),
        )),
        Ok(_) => fs::remove_dir_all(path).map_err(|error| gui_io(path, error)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(gui_io(path, error)),
    }
}

fn gui_io(path: &Path, error: std::io::Error) -> Error {
    Error::Download(format!("I/O at {}: {error}", path.display()))
}

pub fn catalog_state_text(state: CatalogState, language: Language) -> &'static str {
    match state {
        CatalogState::Bundled => Text::BundledCatalog,
        CatalogState::Local => Text::LocalCatalog,
        CatalogState::Checking => Text::CheckingCatalog,
        CatalogState::UpToDate => Text::CatalogUpToDate,
        CatalogState::Updated => Text::CatalogUpdated,
        CatalogState::Offline => Text::CatalogOffline,
        CatalogState::Failed => Text::CatalogFailed,
    }
    .get(language)
}

pub fn model_state_text(state: ModelState, language: Language) -> &'static str {
    let text = match state {
        ModelState::Missing => Text::ModelMissing,
        ModelState::Queued | ModelState::Downloading | ModelState::Verifying => {
            Text::ModelDownloading
        }
        ModelState::Cancelling => Text::Cancelling,
        ModelState::Ready => Text::ModelReady,
        ModelState::Corrupt => Text::ModelCorrupt,
        ModelState::Failed => Text::ModelFailed,
        ModelState::Cancelled => Text::GenerationCancelled,
    };
    text.get(language)
}

fn model_purpose(model: &Model, language: Language) -> String {
    if language == Language::English {
        return model.purpose.clone();
    }
    match ModelId::from_catalog_id(&model.id) {
        Some(ModelId::BiRefNet) => "Удаление фона на изображении".into(),
        Some(ModelId::TripoSg) => "Создание 3D-модели по изображению".into(),
        Some(ModelId::ZImage) => "Создание изображения по описанию".into(),
        Some(ModelId::Qwen) => "Текстовый кодировщик Z-Image".into(),
        Some(ModelId::Vae) => "Декодер изображений Z-Image".into(),
        None => model.purpose.clone(),
    }
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn format_speed(speed: f64, language: Language) -> String {
    format!(
        "{}: {}/s",
        Text::DownloadSpeed.get(language),
        format_bytes(speed.max(0.0) as u64)
    )
}

fn format_eta(eta: Option<f64>, language: Language) -> String {
    let value = eta
        .map(|eta| format!("{:.0} s", eta.max(0.0)))
        .unwrap_or_else(|| "—".into());
    format!("{}: {value}", Text::EstimatedTime.get(language))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_mdl::util::sha256_bytes;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    #[test]
    fn reducer_covers_async_progress_verification_cancel_retry_and_stale_events() {
        let manifest = bundled_manifest().unwrap();
        let mut reducer = ModelReducer::new(&manifest);
        let operation = reducer.start(&[ModelId::TripoSg, ModelId::BiRefNet]);
        assert!(reducer.apply(ModelEvent {
            operation,
            id: ModelId::TripoSg,
            kind: ModelEventKind::Progress {
                received: 100,
                speed_bps: 10.0,
                eta_seconds: Some(5.0),
            },
        }));
        assert!(reducer.apply(ModelEvent {
            operation,
            id: ModelId::TripoSg,
            kind: ModelEventKind::Verifying,
        }));
        assert!(reducer.apply(ModelEvent {
            operation,
            id: ModelId::TripoSg,
            kind: ModelEventKind::Ready,
        }));
        assert_eq!(reducer.statuses[&ModelId::TripoSg].state, ModelState::Ready);

        reducer.cancel();
        assert!(reducer.apply(ModelEvent {
            operation,
            id: ModelId::BiRefNet,
            kind: ModelEventKind::Cancelled,
        }));
        assert!(!reducer.apply(ModelEvent {
            operation,
            id: ModelId::BiRefNet,
            kind: ModelEventKind::Ready,
        }));
        assert!(!reducer.apply(ModelEvent {
            operation: operation + 1,
            id: ModelId::BiRefNet,
            kind: ModelEventKind::Failed("stale".into()),
        }));

        let retry = reducer.start(&[ModelId::BiRefNet]);
        assert!(reducer.apply(ModelEvent {
            operation: retry,
            id: ModelId::BiRefNet,
            kind: ModelEventKind::Failed("network".into()),
        }));
        assert_eq!(
            reducer.statuses[&ModelId::BiRefNet].state,
            ModelState::Failed
        );

        let completing = reducer.start(&[ModelId::Vae]);
        reducer.cancel();
        assert!(reducer.apply(ModelEvent {
            operation: completing,
            id: ModelId::Vae,
            kind: ModelEventKind::Ready,
        }));
        assert_eq!(reducer.statuses[&ModelId::Vae].state, ModelState::Ready);
    }

    #[test]
    fn catalog_reducer_distinguishes_offline_signature_failure_and_current_revision() {
        let temp = tempfile::tempdir().unwrap();
        let current = CatalogStore::at(temp.path()).load().unwrap().catalog;
        let manifest = bundled_manifest().unwrap();
        let mut reducer = ModelReducer::new(&manifest);

        let operation = reducer.start_catalog();
        assert!(reducer
            .apply_catalog(
                CatalogEvent {
                    operation,
                    result: Err(CatalogFailure {
                        offline: true,
                        detail: "network unavailable".into(),
                    }),
                },
                &current,
            )
            .is_none());
        assert_eq!(reducer.catalog.state, CatalogState::Offline);

        let operation = reducer.start_catalog();
        reducer.apply_catalog(
            CatalogEvent {
                operation,
                result: Err(CatalogFailure {
                    offline: false,
                    detail: "invalid signed index".into(),
                }),
            },
            &current,
        );
        assert_eq!(reducer.catalog.state, CatalogState::Failed);

        let operation = reducer.start_catalog();
        assert!(reducer
            .apply_catalog(
                CatalogEvent {
                    operation,
                    result: Ok(current.clone()),
                },
                &current,
            )
            .is_some());
        assert_eq!(reducer.catalog.state, CatalogState::UpToDate);
        assert!(reducer
            .apply_catalog(
                CatalogEvent {
                    operation: operation + 1,
                    result: Err(CatalogFailure {
                        offline: true,
                        detail: "stale".into(),
                    }),
                },
                &current,
            )
            .is_none());
    }

    #[test]
    fn restart_marks_an_unfinished_download_cancelled_without_touching_partial_data() {
        let temp = tempfile::tempdir().unwrap();
        let manifest = test_manifest(
            ModelId::Vae,
            "https://huggingface.co/org/model/resolve/revision/weights.bin",
            b"partial-restart-model",
        );
        let mut manager = test_manager(temp.path(), manifest.clone());
        let file = manager.plan(ModelId::Vae).unwrap().files[0].file.clone();
        fs::create_dir_all(manager.store.blobs_dir()).unwrap();
        fs::write(manager.store.partial_path(&file.sha256), b"abc").unwrap();
        manager.reducer.statuses.insert(
            ModelId::Vae,
            ModelStatus {
                state: ModelState::Downloading,
                received: 12,
                ..ModelStatus::default()
            },
        );
        manager.persist();
        drop(manager);

        let restored = test_manager(temp.path(), manifest);
        assert_eq!(restored.status(ModelId::Vae).state, ModelState::Cancelled);
        assert_eq!(restored.status(ModelId::Vae).received, 12);
        assert!(restored
            .status(ModelId::Vae)
            .error
            .as_deref()
            .unwrap()
            .contains("restart"));
        assert_eq!(
            fs::read(restored.store.partial_path(&file.sha256)).unwrap(),
            b"abc"
        );
    }

    #[test]
    fn download_rejects_hash_mismatch_then_retries_installs_repairs_and_removes() {
        let temp = tempfile::tempdir().unwrap();
        let payload = b"verified-gui-model-payload";
        let wrong = b"corrupted-gui-model-data!!";
        assert_eq!(payload.len(), wrong.len());
        let wrong = wrong.to_vec();
        let server = Server::start(1, move |_| Response::new(200, &wrong));
        let manifest = test_manifest(ModelId::BiRefNet, &server.url("/model"), payload);
        let mut manager = test_manager(temp.path(), manifest);
        manager.download(&[ModelId::BiRefNet]);
        wait_for(&mut manager, |manager| {
            manager.status(ModelId::BiRefNet).state == ModelState::Failed
        });
        let status = manager.status(ModelId::BiRefNet);
        assert!(status.error.as_deref().unwrap().contains("hash mismatch"));
        let file = manager.plan(ModelId::BiRefNet).unwrap().files[0]
            .file
            .clone();
        assert!(!manager.store.blob_path(&file.sha256).exists());
        assert!(!manager.store.partial_path(&file.sha256).exists());
        drop(server);

        let good = payload.to_vec();
        let server = Server::start(2, move |_| Response::new(200, &good));
        manager.manifest.models[0].files[0].mirrors[0].url = Some(server.url("/model"));
        manager.retry(ModelId::BiRefNet);
        wait_for(&mut manager, |manager| {
            manager.status(ModelId::BiRefNet).state == ModelState::Ready
        });
        assert_eq!(
            fs::read(manager.model_path(ModelId::BiRefNet).unwrap()).unwrap(),
            payload
        );
        assert!(manager.store.blob_ready(&file));

        fs::write(manager.store.blob_path(&file.sha256), b"bad").unwrap();
        manager.verify(ModelId::BiRefNet);
        assert_eq!(manager.status(ModelId::BiRefNet).state, ModelState::Corrupt);
        manager.repair(ModelId::BiRefNet);
        wait_for(&mut manager, |manager| {
            manager.status(ModelId::BiRefNet).state == ModelState::Ready
        });
        assert_eq!(
            fs::read(manager.model_path(ModelId::BiRefNet).unwrap()).unwrap(),
            payload
        );

        manager.remove(ModelId::BiRefNet);
        assert_eq!(manager.status(ModelId::BiRefNet).state, ModelState::Missing);
        assert!(!manager.store.blob_path(&file.sha256).exists());
    }

    #[test]
    fn cancellation_restart_resumes_partial_and_reuses_verified_content() {
        let temp = tempfile::tempdir().unwrap();
        let payload: Vec<u8> = (0..4 * 1024 * 1024)
            .map(|index| (index % 251) as u8)
            .collect();
        let body = Arc::new(payload.clone());
        let server = Server::start(2, move |request| {
            let start = request
                .headers
                .get("range")
                .and_then(|range| range.strip_prefix("bytes="))
                .and_then(|range| range.strip_suffix('-'))
                .and_then(|start| start.parse::<usize>().ok())
                .unwrap_or(0);
            let status = if start == 0 { 200 } else { 206 };
            Response::new(status, &body[start..])
                .header(
                    "Content-Range",
                    &format!("bytes {}-{}/{}", start, body.len() - 1, body.len()),
                )
                .delay(if start == 0 {
                    Some(Duration::from_millis(2))
                } else {
                    None
                })
        });
        let manifest = test_manifest(ModelId::TripoSg, &server.url("/model"), &payload);
        let mut manager = test_manager(temp.path(), manifest.clone());
        manager.download(&[ModelId::TripoSg]);
        wait_for(&mut manager, |manager| {
            let status = manager.status(ModelId::TripoSg);
            status.state == ModelState::Downloading && status.received > 0
        });
        manager.cancel();
        manager.shutdown();
        assert_eq!(
            manager.status(ModelId::TripoSg).state,
            ModelState::Cancelled
        );
        let file = manager.plan(ModelId::TripoSg).unwrap().files[0]
            .file
            .clone();
        let partial = fs::metadata(manager.store.partial_path(&file.sha256))
            .unwrap()
            .len();
        assert!(partial > 0 && partial < payload.len() as u64);
        drop(manager);

        let mut restored = test_manager(temp.path(), manifest);
        assert_eq!(
            restored.status(ModelId::TripoSg).state,
            ModelState::Cancelled
        );
        restored.retry(ModelId::TripoSg);
        wait_for(&mut restored, |manager| {
            manager.status(ModelId::TripoSg).state == ModelState::Ready
        });
        assert_eq!(
            fs::read(restored.model_path(ModelId::TripoSg).unwrap()).unwrap(),
            payload
        );
        assert_eq!(
            server.requests().lock().unwrap()[1].headers["range"],
            format!("bytes={partial}-")
        );

        restored
            .shared
            .add_model_ref(&file, "another-app", &restored.manifest.models[0].version)
            .unwrap();
        restored.remove(ModelId::TripoSg);
        assert!(restored.store.blob_path(&file.sha256).is_file());
        restored.download(&[ModelId::TripoSg]);
        wait_for(&mut restored, |manager| {
            manager.status(ModelId::TripoSg).state == ModelState::Ready
        });
        assert_eq!(server.requests().lock().unwrap().len(), 2);
    }

    fn test_manifest(id: ModelId, url: &str, payload: &[u8]) -> AppManifest {
        let raw = serde_json::to_vec(&json!({
            "schema": 1,
            "app": "lumislice",
            "models": [{
                "id": id.catalog_id(),
                "version": "0123456789abcdef0123456789abcdef01234567",
                "vram_tier": "any",
                "label": spec(id).name,
                "purpose": "test model",
                "files": [{
                    "path": "weights.bin",
                    "size": payload.len(),
                    "sha256": sha256_bytes(payload),
                    "mirrors": [{"source": "url", "url": url}]
                }]
            }]
        }))
        .unwrap();
        AppManifest::from_slice(&raw, &BTreeMap::new()).unwrap()
    }

    fn test_manager(root: &Path, manifest: AppManifest) -> ModelManager {
        let paths = SuitePaths::with_models(root.join("home"), root.join("models"));
        ModelManager::with_downloader(
            paths,
            manifest,
            Downloader::new(
                HttpClient::new(Duration::from_secs(5)),
                UrlGuard::loopback(),
                DownloadOptions {
                    retries_per_mirror: 1,
                    segment_threshold: u64::MAX,
                    chunk_size: 16 * 1024,
                    ..DownloadOptions::default()
                },
            ),
        )
    }

    fn wait_for(manager: &mut ModelManager, mut done: impl FnMut(&ModelManager) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            manager.poll();
            if done(manager) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for model worker");
    }

    #[derive(Clone, Debug)]
    struct Request {
        headers: BTreeMap<String, String>,
    }

    struct Response {
        status: u16,
        body: Vec<u8>,
        headers: Vec<(String, String)>,
        delay: Option<Duration>,
    }

    impl Response {
        fn new(status: u16, body: &[u8]) -> Self {
            Self {
                status,
                body: body.into(),
                headers: vec![],
                delay: None,
            }
        }

        fn header(mut self, name: &str, value: &str) -> Self {
            self.headers.push((name.into(), value.into()));
            self
        }

        fn delay(mut self, delay: Option<Duration>) -> Self {
            self.delay = delay;
            self
        }
    }

    struct Server {
        root: String,
        requests: Arc<std::sync::Mutex<Vec<Request>>>,
        thread: Option<JoinHandle<()>>,
    }

    impl Server {
        fn start(
            count: usize,
            handler: impl Fn(&Request) -> Response + Send + Sync + 'static,
        ) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let address = listener.local_addr().unwrap();
            let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
            let captured = Arc::clone(&requests);
            let handler = Arc::new(handler);
            let thread = thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(15);
                for _ in 0..count {
                    let (mut stream, _) = loop {
                        match listener.accept() {
                            Ok(connection) => break connection,
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                                assert!(Instant::now() < deadline, "server accept timed out");
                                thread::sleep(Duration::from_millis(2));
                            }
                            Err(error) => panic!("server accept failed: {error}"),
                        }
                    };
                    let mut bytes = Vec::new();
                    let mut buffer = [0_u8; 4096];
                    while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                        let read = stream.read(&mut buffer).unwrap();
                        if read == 0 {
                            break;
                        }
                        bytes.extend_from_slice(&buffer[..read]);
                    }
                    let text = String::from_utf8_lossy(&bytes);
                    let headers = text
                        .split("\r\n")
                        .filter_map(|line| line.split_once(':'))
                        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().into()))
                        .collect();
                    let request = Request { headers };
                    captured.lock().unwrap().push(request.clone());
                    let response = handler(&request);
                    let reason = if response.status == 206 {
                        "Partial Content"
                    } else {
                        "OK"
                    };
                    let mut head = format!(
                        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                        response.status,
                        reason,
                        response.body.len()
                    );
                    for (name, value) in response.headers {
                        head.push_str(&format!("{name}: {value}\r\n"));
                    }
                    head.push_str("\r\n");
                    if stream.write_all(head.as_bytes()).is_err() {
                        continue;
                    }
                    let chunk_size = if response.delay.is_some() {
                        16 * 1024
                    } else {
                        response.body.len().max(1)
                    };
                    for chunk in response.body.chunks(chunk_size) {
                        if stream.write_all(chunk).is_err() || stream.flush().is_err() {
                            break;
                        }
                        if let Some(delay) = response.delay {
                            thread::sleep(delay);
                        }
                    }
                }
            });
            Self {
                root: format!("http://{address}"),
                requests,
                thread: Some(thread),
            }
        }

        fn url(&self, path: &str) -> String {
            format!("{}{path}", self.root)
        }

        fn requests(&self) -> &Arc<std::sync::Mutex<Vec<Request>>> {
            &self.requests
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            if let Some(thread) = self.thread.take() {
                thread.join().unwrap();
            }
        }
    }
}
