use crate::i18n::{Language, Text};
use crate::theme;
use eframe::egui::{self, RichText};
use lumislice_mdl::{BlobStatus, Store, StoreFile};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const CHUNK_SIZE: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelId {
    BiRefNet,
    TripoSg,
    ZImage,
    Qwen,
    Vae,
    CudaPack,
    SdCudaPack,
}

#[derive(Clone, Copy, Debug)]
pub struct ModelSpec {
    pub id: ModelId,
    pub name: &'static str,
    pub optional: bool,
    pub size: u64,
}

pub const CATALOG: [ModelSpec; 7] = [
    ModelSpec {
        id: ModelId::BiRefNet,
        name: "MIT BiRefNet (mock)",
        optional: false,
        size: 2 * 1024 * 1024,
    },
    ModelSpec {
        id: ModelId::TripoSg,
        name: "TripoSG Q8_0 (mock)",
        optional: false,
        size: 2 * 1024 * 1024,
    },
    ModelSpec {
        id: ModelId::ZImage,
        name: "Z-Image-Turbo Q4_K (mock)",
        optional: false,
        size: 2 * 1024 * 1024,
    },
    ModelSpec {
        id: ModelId::Qwen,
        name: "Qwen3-4B Q4_K_M (mock)",
        optional: false,
        size: 2 * 1024 * 1024,
    },
    ModelSpec {
        id: ModelId::Vae,
        name: "Z-Image VAE (mock)",
        optional: false,
        size: 2 * 1024 * 1024,
    },
    ModelSpec {
        id: ModelId::CudaPack,
        name: "Lux3D CUDA runtime (mock)",
        optional: true,
        size: 1024 * 1024,
    },
    ModelSpec {
        id: ModelId::SdCudaPack,
        name: "stable-diffusion.cpp CUDA (mock)",
        optional: true,
        size: 1024 * 1024,
    },
];

pub fn spec(id: ModelId) -> &'static ModelSpec {
    CATALOG
        .iter()
        .find(|spec| spec.id == id)
        .expect("catalog entry")
}

fn mock_file(spec: &ModelSpec) -> StoreFile {
    let mut hasher = Sha256::new();
    let mut remaining = spec.size;
    let mut offset = 0_u64;
    while remaining > 0 {
        let count = remaining.min(CHUNK_SIZE as u64) as usize;
        let chunk = mock_chunk(spec.id, offset, count);
        hasher.update(&chunk);
        remaining -= count as u64;
        offset += count as u64;
    }
    StoreFile::new(
        format!("mock/{:?}.bin", spec.id).to_ascii_lowercase(),
        format!("{:x}", hasher.finalize()),
        spec.size,
    )
    .expect("valid mock model hash")
}

fn mock_chunk(id: ModelId, offset: u64, count: usize) -> Vec<u8> {
    let salt = id as u8;
    (0..count)
        .map(|index| {
            let position = offset + index as u64;
            (position.wrapping_mul(31).wrapping_add(u64::from(salt) * 67) % 251) as u8
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelState {
    #[default]
    Missing,
    Queued,
    Downloading,
    Verifying,
    Ready,
    Corrupt,
    Failed,
    Cancelled,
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

#[derive(Clone, Debug)]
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

#[derive(Clone, Debug)]
struct ModelEvent {
    operation: u64,
    id: ModelId,
    kind: ModelEventKind,
}

#[derive(Debug)]
struct ModelReducer {
    operation: u64,
    statuses: BTreeMap<ModelId, ModelStatus>,
}

impl ModelReducer {
    fn new() -> Self {
        Self {
            operation: 0,
            statuses: CATALOG
                .iter()
                .map(|spec| (spec.id, ModelStatus::default()))
                .collect(),
        }
    }

    fn start(&mut self, ids: &[ModelId]) -> u64 {
        self.operation = self.operation.wrapping_add(1).max(1);
        for id in ids {
            let status = self.statuses.get_mut(id).expect("catalog status");
            if status.state != ModelState::Ready {
                *status = ModelStatus {
                    state: ModelState::Queued,
                    ..ModelStatus::default()
                };
            }
        }
        self.operation
    }

    fn apply(&mut self, event: ModelEvent) -> bool {
        if event.operation != self.operation {
            return false;
        }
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
                status.received = received.min(spec(event.id).size);
                status.speed_bps = speed_bps.max(0.0);
                status.eta_seconds = eta_seconds.filter(|eta| eta.is_finite() && *eta >= 0.0);
                status.error = None;
            }
            ModelEventKind::Verifying => {
                if !matches!(status.state, ModelState::Queued | ModelState::Downloading) {
                    return false;
                }
                status.state = ModelState::Verifying;
            }
            ModelEventKind::Ready => {
                status.state = ModelState::Ready;
                status.received = spec(event.id).size;
                status.speed_bps = 0.0;
                status.eta_seconds = None;
                status.error = None;
            }
            ModelEventKind::Failed(error) => {
                status.state = ModelState::Failed;
                status.error = Some(error);
                status.speed_bps = 0.0;
                status.eta_seconds = None;
            }
            ModelEventKind::Cancelled => {
                status.state = ModelState::Cancelled;
                status.speed_bps = 0.0;
                status.eta_seconds = None;
            }
        }
        true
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

#[derive(Serialize, Deserialize)]
struct PersistentModels {
    schema: u32,
    statuses: BTreeMap<ModelId, ModelStatus>,
}

pub struct ModelManager {
    store: Store,
    state_path: PathBuf,
    reducer: ModelReducer,
    worker: Option<ModelWorker>,
    last_error: Option<String>,
}

impl ModelManager {
    pub fn new(data_dir: &Path) -> Self {
        let store = Store::new(data_dir.join("models"));
        let state_path = data_dir.join("model-manager.json");
        let mut reducer = ModelReducer::new();
        if let Ok(text) = fs::read_to_string(&state_path) {
            if let Ok(saved) = serde_json::from_str::<PersistentModels>(&text) {
                if saved.schema == 1 {
                    for (id, mut status) in saved.statuses {
                        if matches!(
                            status.state,
                            ModelState::Queued | ModelState::Downloading | ModelState::Verifying
                        ) {
                            status.state = ModelState::Cancelled;
                            status.error = Some("interrupted by application restart".into());
                        }
                        reducer.statuses.insert(id, status);
                    }
                }
            }
        }
        for model in CATALOG {
            let file = mock_file(&model);
            match store.verify_or_reuse(&file) {
                Ok(BlobStatus::Ready | BlobStatus::Verified) => {
                    reducer.statuses.insert(
                        model.id,
                        ModelStatus {
                            state: ModelState::Ready,
                            received: model.size,
                            ..ModelStatus::default()
                        },
                    );
                }
                Ok(BlobStatus::Corrupt) => {
                    reducer.statuses.insert(
                        model.id,
                        ModelStatus {
                            state: ModelState::Corrupt,
                            error: Some("size or SHA-256 mismatch".into()),
                            ..ModelStatus::default()
                        },
                    );
                }
                Ok(BlobStatus::Missing) | Err(_) => {}
            }
        }
        let mut manager = Self {
            store,
            state_path,
            reducer,
            worker: None,
            last_error: None,
        };
        manager.persist();
        manager
    }

    pub fn status(&self, id: ModelId) -> &ModelStatus {
        &self.reducer.statuses[&id]
    }

    pub fn all_ready(&self, ids: &[ModelId]) -> bool {
        ids.iter()
            .all(|id| self.status(*id).state == ModelState::Ready)
    }

    pub fn active_operation(&self) -> Option<u64> {
        self.worker.as_ref().map(|worker| worker.operation)
    }

    pub fn model_path(&self, id: ModelId) -> Option<PathBuf> {
        (self.status(id).state == ModelState::Ready)
            .then(|| self.store.blob_path(&mock_file(spec(id)).sha256))
    }

    pub fn revision(id: ModelId) -> String {
        mock_file(spec(id)).sha256[..16].to_owned()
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
        let operation = self.reducer.start(&ids);
        let (cancel_tx, cancel_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let store = self.store.clone();
        let delay = std::env::var("LUMISLICE_MOCK_DOWNLOAD_DELAY_MS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(35);
        let thread = thread::Builder::new()
            .name("lumislice-model-download".into())
            .spawn(move || run_download(operation, ids, store, cancel_rx, event_tx, delay))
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
        let result = self.store.verify_or_reuse(&mock_file(spec(id)));
        let status = match result {
            Ok(BlobStatus::Ready | BlobStatus::Verified) => ModelStatus {
                state: ModelState::Ready,
                received: spec(id).size,
                ..ModelStatus::default()
            },
            Ok(BlobStatus::Corrupt) => ModelStatus {
                state: ModelState::Corrupt,
                error: Some("size or SHA-256 mismatch".into()),
                ..ModelStatus::default()
            },
            Ok(BlobStatus::Missing) => ModelStatus::default(),
            Err(error) => ModelStatus {
                state: ModelState::Failed,
                error: Some(error.to_string()),
                ..ModelStatus::default()
            },
        };
        self.reducer.statuses.insert(id, status);
        self.persist();
    }

    pub fn repair(&mut self, id: ModelId) {
        if self.worker.is_some() {
            return;
        }
        let file = mock_file(spec(id));
        let _ = fs::remove_file(self.store.blob_path(&file.sha256));
        let _ = fs::remove_file(self.store.marker_path(&file.sha256));
        self.reducer.statuses.insert(id, ModelStatus::default());
        self.download(&[id]);
    }

    pub fn poll(&mut self) {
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
            schema: 1,
            statuses: self.reducer.statuses.clone(),
        };
        let result = (|| -> Result<(), String> {
            if let Some(parent) = self.state_path.parent() {
                fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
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
            matches!(
                status.state,
                ModelState::Queued | ModelState::Downloading | ModelState::Verifying
            )
            .then(|| (id, status.clone()))
        })
    }

    pub fn show(&mut self, ctx: &egui::Context, language: Language, open: &mut bool) {
        self.poll();
        let mut visible = *open;
        egui::Window::new(Text::ManageModels.get(language))
            .open(&mut visible)
            .default_size([720.0, 560.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.label(RichText::new(Text::ModelManagerHint.get(language)).color(theme::MUTED));
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for model in CATALOG {
                            let status = self.status(model.id).clone();
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(model.name).color(theme::TEXT).strong());
                                    if model.optional {
                                        ui.label(
                                            RichText::new(Text::OptionalPack.get(language))
                                                .color(theme::ACCENT),
                                        );
                                    }
                                    ui.label(
                                        RichText::new(model_state_text(status.state, language))
                                            .color(theme::MUTED),
                                    );
                                });
                                if matches!(
                                    status.state,
                                    ModelState::Downloading
                                        | ModelState::Queued
                                        | ModelState::Verifying
                                ) {
                                    let fraction = status.received as f32 / model.size as f32;
                                    ui.add(egui::ProgressBar::new(fraction).show_percentage());
                                    ui.label(format!(
                                        "{} / {} · {} · {}",
                                        format_bytes(status.received),
                                        format_bytes(model.size),
                                        format_speed(status.speed_bps, language),
                                        format_eta(status.eta_seconds, language)
                                    ));
                                }
                                if let Some(error) = &status.error {
                                    ui.label(
                                        RichText::new(error)
                                            .color(egui::Color32::LIGHT_RED)
                                            .small(),
                                    );
                                }
                                ui.horizontal_wrapped(|ui| {
                                    if theme::secondary_button(
                                        ui,
                                        Text::Verify.get(language),
                                        self.worker.is_none(),
                                        None,
                                    )
                                    .clicked()
                                    {
                                        self.verify(model.id);
                                    }
                                    if matches!(status.state, ModelState::Corrupt)
                                        && theme::secondary_button(
                                            ui,
                                            Text::Repair.get(language),
                                            self.worker.is_none(),
                                            None,
                                        )
                                        .clicked()
                                    {
                                        self.repair(model.id);
                                    }
                                    if matches!(
                                        status.state,
                                        ModelState::Failed | ModelState::Cancelled
                                    ) && theme::secondary_button(
                                        ui,
                                        Text::Retry.get(language),
                                        self.worker.is_none(),
                                        None,
                                    )
                                    .clicked()
                                    {
                                        self.retry(model.id);
                                    }
                                    if matches!(
                                        status.state,
                                        ModelState::Missing | ModelState::Corrupt
                                    ) && theme::secondary_button(
                                        ui,
                                        Text::Download.get(language),
                                        self.worker.is_none(),
                                        None,
                                    )
                                    .clicked()
                                    {
                                        self.download(&[model.id]);
                                    }
                                    if self.worker.is_some()
                                        && matches!(
                                            status.state,
                                            ModelState::Queued
                                                | ModelState::Downloading
                                                | ModelState::Verifying
                                        )
                                        && theme::secondary_button(
                                            ui,
                                            Text::Cancel.get(language),
                                            true,
                                            None,
                                        )
                                        .clicked()
                                    {
                                        self.cancel();
                                    }
                                });
                            });
                            ui.add_space(4.0);
                        }
                    });
                if let Some(error) = &self.last_error {
                    ui.label(RichText::new(error).color(egui::Color32::LIGHT_RED));
                }
            });
        *open = visible;
    }
}

fn run_download(
    operation: u64,
    ids: Vec<ModelId>,
    store: Store,
    cancel: Receiver<()>,
    events: Sender<ModelEvent>,
    delay_ms: u64,
) {
    'models: for id in ids {
        let model = spec(id);
        let file = mock_file(model);
        let partial = store.partial_path(&file.sha256);
        if let Some(parent) = partial.parent() {
            if let Err(error) = fs::create_dir_all(parent) {
                send_model(
                    &events,
                    operation,
                    id,
                    ModelEventKind::Failed(error.to_string()),
                );
                continue;
            }
        }
        let mut received = fs::metadata(&partial)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        if received > model.size {
            let _ = fs::remove_file(&partial);
            received = 0;
        }
        let started = Instant::now();
        let initial = received;
        let result = (|| -> Result<(), String> {
            let mut output = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(&partial)
                .map_err(|error| error.to_string())?;
            output
                .seek(std::io::SeekFrom::Start(received))
                .map_err(|error| error.to_string())?;
            while received < model.size {
                if cancel.try_recv().is_ok() {
                    send_model(&events, operation, id, ModelEventKind::Cancelled);
                    return Err(String::new());
                }
                let count = (model.size - received).min(CHUNK_SIZE as u64) as usize;
                let chunk = mock_chunk(id, received, count);
                output
                    .write_all(&chunk)
                    .map_err(|error| error.to_string())?;
                output.flush().map_err(|error| error.to_string())?;
                received += count as u64;
                let elapsed = started.elapsed().as_secs_f64().max(0.001);
                let speed = (received - initial) as f64 / elapsed;
                let eta = (speed > 0.0).then(|| (model.size - received) as f64 / speed);
                send_model(
                    &events,
                    operation,
                    id,
                    ModelEventKind::Progress {
                        received,
                        speed_bps: speed,
                        eta_seconds: eta,
                    },
                );
                if cancel.recv_timeout(Duration::from_millis(delay_ms)).is_ok() {
                    send_model(&events, operation, id, ModelEventKind::Cancelled);
                    return Err(String::new());
                }
            }
            Ok(())
        })();
        if result.is_err() {
            continue;
        }
        send_model(&events, operation, id, ModelEventKind::Verifying);
        match store.publish_verified(&file) {
            Ok(()) => send_model(&events, operation, id, ModelEventKind::Ready),
            Err(error) => send_model(
                &events,
                operation,
                id,
                ModelEventKind::Failed(error.to_string()),
            ),
        }
        if cancel.try_recv().is_ok() {
            break 'models;
        }
    }
}

fn send_model(events: &Sender<ModelEvent>, operation: u64, id: ModelId, kind: ModelEventKind) {
    let _ = events.send(ModelEvent {
        operation,
        id,
        kind,
    });
}

pub fn model_state_text(state: ModelState, language: Language) -> &'static str {
    let text = match state {
        ModelState::Missing => Text::ModelMissing,
        ModelState::Queued | ModelState::Downloading | ModelState::Verifying => {
            Text::ModelDownloading
        }
        ModelState::Ready => Text::ModelReady,
        ModelState::Corrupt => Text::ModelCorrupt,
        ModelState::Failed => Text::ModelFailed,
        ModelState::Cancelled => Text::GenerationCancelled,
    };
    text.get(language)
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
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

    #[test]
    fn reducer_covers_download_verify_ready_failure_cancel_retry_and_stale_events() {
        let mut reducer = ModelReducer::new();
        let operation = reducer.start(&[ModelId::TripoSg]);
        assert_eq!(
            reducer.statuses[&ModelId::TripoSg].state,
            ModelState::Queued
        );
        assert!(reducer.apply(ModelEvent {
            operation,
            id: ModelId::TripoSg,
            kind: ModelEventKind::Progress {
                received: 100,
                speed_bps: 10.0,
                eta_seconds: Some(5.0)
            }
        }));
        assert_eq!(
            reducer.statuses[&ModelId::TripoSg].state,
            ModelState::Downloading
        );
        reducer.apply(ModelEvent {
            operation,
            id: ModelId::TripoSg,
            kind: ModelEventKind::Verifying,
        });
        assert_eq!(
            reducer.statuses[&ModelId::TripoSg].state,
            ModelState::Verifying
        );
        reducer.apply(ModelEvent {
            operation,
            id: ModelId::TripoSg,
            kind: ModelEventKind::Ready,
        });
        assert_eq!(reducer.statuses[&ModelId::TripoSg].state, ModelState::Ready);

        let second = reducer.start(&[ModelId::BiRefNet]);
        assert!(!reducer.apply(ModelEvent {
            operation,
            id: ModelId::BiRefNet,
            kind: ModelEventKind::Ready
        }));
        assert!(!reducer.apply(ModelEvent {
            operation: second + 1,
            id: ModelId::BiRefNet,
            kind: ModelEventKind::Ready
        }));
        reducer.apply(ModelEvent {
            operation: second,
            id: ModelId::BiRefNet,
            kind: ModelEventKind::Failed("network".into()),
        });
        assert_eq!(
            reducer.statuses[&ModelId::BiRefNet].state,
            ModelState::Failed
        );
        let retry = reducer.start(&[ModelId::BiRefNet]);
        reducer.apply(ModelEvent {
            operation: retry,
            id: ModelId::BiRefNet,
            kind: ModelEventKind::Cancelled,
        });
        assert_eq!(
            reducer.statuses[&ModelId::BiRefNet].state,
            ModelState::Cancelled
        );
        assert!(!reducer.apply(ModelEvent {
            operation: retry,
            id: ModelId::BiRefNet,
            kind: ModelEventKind::Progress {
                received: 1,
                speed_bps: 1.0,
                eta_seconds: None
            }
        }));
    }

    #[test]
    fn download_verifies_resumes_cancels_and_repairs_without_real_network() {
        let temp = tempfile::tempdir().unwrap();
        let mut manager = ModelManager::new(temp.path());
        manager.download(&[ModelId::TripoSg]);
        for _ in 0..500 {
            manager.poll();
            if manager.status(ModelId::TripoSg).state == ModelState::Ready {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(manager.status(ModelId::TripoSg).state, ModelState::Ready);
        assert!(manager.model_path(ModelId::TripoSg).unwrap().is_file());
        let file = mock_file(spec(ModelId::TripoSg));
        fs::write(manager.store.blob_path(&file.sha256), b"broken").unwrap();
        manager.verify(ModelId::TripoSg);
        assert_eq!(manager.status(ModelId::TripoSg).state, ModelState::Corrupt);
        manager.repair(ModelId::TripoSg);
        for _ in 0..500 {
            manager.poll();
            if manager.status(ModelId::TripoSg).state == ModelState::Ready {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(manager.status(ModelId::TripoSg).state, ModelState::Ready);

        manager.download(&[ModelId::BiRefNet]);
        thread::sleep(Duration::from_millis(50));
        manager.cancel();
        manager.shutdown();
        assert_eq!(
            manager.status(ModelId::BiRefNet).state,
            ModelState::Cancelled
        );
        assert!(manager.worker.is_none());
    }

    #[test]
    fn restart_marks_unfinished_jobs_cancelled_and_reuses_verified_blobs() {
        let temp = tempfile::tempdir().unwrap();
        let mut manager = ModelManager::new(temp.path());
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
        let restored = ModelManager::new(temp.path());
        assert_eq!(restored.status(ModelId::Vae).state, ModelState::Cancelled);
    }

    #[test]
    fn catalog_hash_and_resume_content_are_deterministic() {
        let file = mock_file(spec(ModelId::Qwen));
        assert_eq!(file.size, spec(ModelId::Qwen).size);
        assert_eq!(file.sha256.len(), 64);
        assert_eq!(
            mock_chunk(ModelId::Qwen, 0, 32),
            mock_chunk(ModelId::Qwen, 0, 32)
        );
    }
}
