use lumislice_gen::artifact::{publish_artifact, ArtifactLimits};
use lumislice_gen::text_pipeline::{
    NativePrep, NativePrepRequest, PipelineError, PipelineOutput, PipelineStage, StageEvent,
    TextJob,
};
use lumislice_gen_protocol::{Artifact, ArtifactKind, ErrorCode, ProtocolError};
use lumislice_mesh_ops::{drain_holes, from_manifold, hollow, to_manifold};
use lumislice_slice::Mesh;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

#[derive(Debug, Clone)]
pub enum TextGenerationStatus {
    Idle,
    Running { stage: PipelineStage },
    Cancelling { stage: PipelineStage },
    Succeeded(Box<PipelineOutput>),
    Cancelled,
    Failed(PipelineError),
}

enum TextFlowMessage {
    Stage(StageEvent),
    Succeeded(Box<PipelineOutput>),
    Failed(PipelineError),
}

pub struct TextGenerationController {
    status: TextGenerationStatus,
    cancel: Option<Arc<AtomicBool>>,
    receiver: Option<Receiver<TextFlowMessage>>,
    worker: Option<JoinHandle<()>>,
}

impl Default for TextGenerationController {
    fn default() -> Self {
        Self {
            status: TextGenerationStatus::Idle,
            cancel: None,
            receiver: None,
            worker: None,
        }
    }
}

impl TextGenerationController {
    pub fn status(&self) -> &TextGenerationStatus {
        &self.status
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self.status,
            TextGenerationStatus::Running { .. } | TextGenerationStatus::Cancelling { .. }
        )
    }

    pub fn start<F>(&mut self, job: TextJob, execute: F) -> Result<(), String>
    where
        F: FnOnce(
                TextJob,
                Arc<AtomicBool>,
                Sender<StageEvent>,
            ) -> Result<PipelineOutput, PipelineError>
            + Send
            + 'static,
    {
        if self.is_active() {
            return Err("a text generation job is already active".into());
        }
        self.join_worker();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (sender, receiver) = mpsc::channel();
        let (event_sender, event_receiver) = mpsc::channel();
        let stage_sender = sender.clone();
        let event_forwarder = thread::spawn(move || {
            while let Ok(event) = event_receiver.recv() {
                if stage_sender.send(TextFlowMessage::Stage(event)).is_err() {
                    return;
                }
            }
        });
        let worker = thread::Builder::new()
            .name("lumislice-text-flow".into())
            .spawn(move || {
                let result = execute(job, worker_cancel, event_sender);
                let _ = event_forwarder.join();
                match result {
                    Ok(output) => sender.send(TextFlowMessage::Succeeded(Box::new(output))),
                    Err(error) => sender.send(TextFlowMessage::Failed(error)),
                }
                .ok();
            })
            .map_err(|error| error.to_string())?;
        self.status = TextGenerationStatus::Running {
            stage: PipelineStage::Sd,
        };
        self.cancel = Some(cancel);
        self.receiver = Some(receiver);
        self.worker = Some(worker);
        Ok(())
    }

    pub fn cancel(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Release);
        }
        let stage = match &self.status {
            TextGenerationStatus::Running { stage } => Some(*stage),
            _ => None,
        };
        if let Some(stage) = stage {
            self.status = TextGenerationStatus::Cancelling { stage };
        }
    }

    pub fn poll(&mut self) {
        let terminal = loop {
            let message = match self.receiver.as_ref() {
                Some(receiver) => receiver.try_recv(),
                None => return,
            };
            match message {
                Ok(TextFlowMessage::Stage(event)) => {
                    if matches!(self.status, TextGenerationStatus::Running { .. }) {
                        self.status = TextGenerationStatus::Running { stage: event.stage };
                    }
                }
                Ok(TextFlowMessage::Succeeded(output)) => {
                    break Some(TextGenerationStatus::Succeeded(output));
                }
                Ok(TextFlowMessage::Failed(error)) if error.code == ErrorCode::Cancelled => {
                    break Some(TextGenerationStatus::Cancelled);
                }
                Ok(TextFlowMessage::Failed(error)) => {
                    break Some(TextGenerationStatus::Failed(error));
                }
                Err(TryRecvError::Empty) => break None,
                Err(TryRecvError::Disconnected) => {
                    break Some(TextGenerationStatus::Failed(PipelineError {
                        stage: PipelineStage::NativePrep,
                        code: ErrorCode::SidecarCrashed,
                        message: "text generation worker stopped without a result".into(),
                        diagnostics: String::new(),
                    }));
                }
            }
        };
        if let Some(status) = terminal {
            self.status = status;
            self.cancel = None;
            self.receiver = None;
            self.join_worker();
        }
    }

    fn join_worker(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for TextGenerationController {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Release);
        }
        self.join_worker();
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NativeMeshOptions {
    pub target_height_mm: f32,
    pub hollow: bool,
    pub drain: bool,
    pub wall_thickness_mm: f32,
    pub drain_diameter_mm: f32,
}

impl Default for NativeMeshOptions {
    fn default() -> Self {
        Self {
            target_height_mm: 100.0,
            hollow: false,
            drain: true,
            wall_thickness_mm: 2.0,
            drain_diameter_mm: 5.0,
        }
    }
}

pub struct MeshNativePrep;

impl NativePrep for MeshNativePrep {
    fn prepare(
        &mut self,
        request: &NativePrepRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, ProtocolError> {
        let options: NativeMeshOptions = serde_json::from_value(request.options.clone())
            .map_err(|error| ProtocolError::new(ErrorCode::InvalidRequest, error.to_string()))?;
        if !options.target_height_mm.is_finite()
            || options.target_height_mm <= 0.0
            || options.target_height_mm > 10_000.0
        {
            return Err(ProtocolError::new(
                ErrorCode::InvalidRequest,
                "target height must be finite and in 0..=10000 mm",
            ));
        }
        check_cancel(cancel)?;
        let file = File::open(&request.input_mesh)
            .map_err(|error| ProtocolError::new(ErrorCode::ArtifactInvalid, error.to_string()))?;
        let indexed = stl_io::read_stl(&mut BufReader::new(file))
            .map_err(|error| ProtocolError::new(ErrorCode::ArtifactInvalid, error.to_string()))?;
        let mut mesh = Mesh {
            tris: indexed
                .faces
                .iter()
                .map(|face| {
                    face.vertices.map(|index| {
                        let vertex = indexed.vertices[index];
                        [vertex[0], vertex[1], vertex[2]]
                    })
                })
                .collect(),
        };
        mesh = from_manifold(
            &to_manifold(&mesh).map_err(|error| {
                ProtocolError::new(ErrorCode::ArtifactInvalid, error.to_string())
            })?,
            "generated mesh validation",
        )
        .map_err(|error| ProtocolError::new(ErrorCode::ArtifactInvalid, error.to_string()))?;
        check_cancel(cancel)?;
        scale_to_height(&mut mesh, options.target_height_mm)?;
        if options.hollow {
            mesh = hollow(&mesh, options.wall_thickness_mm).map_err(|error| {
                ProtocolError::new(ErrorCode::InferenceFailed, error.to_string())
            })?;
            check_cancel(cancel)?;
            if options.drain {
                mesh = drain_holes(&mesh, options.drain_diameter_mm, &[]).map_err(|error| {
                    ProtocolError::new(ErrorCode::InferenceFailed, error.to_string())
                })?;
            }
        }
        check_cancel(cancel)?;
        publish_artifact(
            request.output_partial.to_str().ok_or_else(|| {
                ProtocolError::new(ErrorCode::InvalidRequest, "native output must be UTF-8")
            })?,
            ArtifactKind::Stl,
            ArtifactLimits::default(),
            |file| write_stl(file, &mesh),
        )
    }
}

fn scale_to_height(mesh: &mut Mesh, target_height_mm: f32) -> Result<(), ProtocolError> {
    let (lo, hi) = mesh.bounds();
    let height = hi[2] - lo[2];
    if !height.is_finite() || height <= 0.0 {
        return Err(ProtocolError::new(
            ErrorCode::ArtifactInvalid,
            "generated mesh has no positive Z height",
        ));
    }
    let scale = target_height_mm / height;
    for triangle in &mut mesh.tris {
        for vertex in triangle {
            for axis in 0..3 {
                vertex[axis] = (vertex[axis] - lo[axis]) * scale;
            }
        }
    }
    Ok(())
}

fn write_stl(file: &mut File, mesh: &Mesh) -> Result<(), String> {
    file.write_all(b"Lumislice generated native-prep STL")
        .and_then(|()| file.write_all(&[0_u8; 45]))
        .and_then(|()| file.write_all(&(mesh.tris.len() as u32).to_le_bytes()))
        .map_err(|error| error.to_string())?;
    for triangle in &mesh.tris {
        let normal = normal(*triangle);
        for value in normal.into_iter().chain(triangle.iter().flatten().copied()) {
            file.write_all(&value.to_le_bytes())
                .map_err(|error| error.to_string())?;
        }
        file.write_all(&0_u16.to_le_bytes())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn normal(vertices: [[f32; 3]; 3]) -> [f32; 3] {
    let a = [
        vertices[1][0] - vertices[0][0],
        vertices[1][1] - vertices[0][1],
        vertices[1][2] - vertices[0][2],
    ];
    let b = [
        vertices[2][0] - vertices[0][0],
        vertices[2][1] - vertices[0][1],
        vertices[2][2] - vertices[0][2],
    ];
    let cross = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let length = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    if length > 0.0 {
        [cross[0] / length, cross[1] / length, cross[2] / length]
    } else {
        [0.0; 3]
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), ProtocolError> {
    if cancel.load(Ordering::Acquire) {
        Err(ProtocolError::new(
            ErrorCode::Cancelled,
            "native preparation cancelled",
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumislice_gen::pins::SD_CPP_COMMIT;
    use lumislice_gen::sd::SdModels;
    use lumislice_gen::text_pipeline::{StageEventKind, TextRevisions};
    use lumislice_gen_protocol::{ArtifactKind, Params};
    use serde_json::json;
    use std::path::PathBuf;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn job() -> TextJob {
        TextJob {
            job_id: "gui-m5".into(),
            directory: std::env::temp_dir().join("lumislice-gui-m5-test"),
            prompt: "a small dragon".into(),
            seed: 42,
            sd_models: SdModels {
                diffusion_model: PathBuf::from("/tmp/z"),
                llm: PathBuf::from("/tmp/qwen"),
                vae: PathBuf::from("/tmp/vae"),
            },
            birefnet: PathBuf::from("/tmp/birefnet"),
            triposg: PathBuf::from("/tmp/triposg"),
            revisions: TextRevisions {
                sd_cpp: SD_CPP_COMMIT.into(),
                ..TextRevisions::default()
            },
            reconstruct: Params::default(),
            native_options: json!({"height_mm": 100}),
        }
    }

    fn output(job: &TextJob) -> PipelineOutput {
        let artifact = |name: &str, kind| Artifact {
            kind,
            path: job.directory.join(name).to_string_lossy().into_owned(),
            bytes: 1,
            sha256: "a".repeat(64),
        };
        PipelineOutput {
            source_image: artifact("source.png", ArtifactKind::Png),
            matte_image: artifact("matte.png", ArtifactKind::Png),
            reconstructed_mesh: artifact("model.stl", ArtifactKind::Stl),
            prepared_mesh: artifact("prepared.stl", ArtifactKind::Stl),
            identity_hash: "identity".into(),
            trace: Vec::new(),
        }
    }

    fn wait_for_terminal(controller: &mut TextGenerationController) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while controller.is_active() && Instant::now() < deadline {
            controller.poll();
            thread::sleep(Duration::from_millis(2));
        }
        controller.poll();
        assert!(!controller.is_active());
    }

    #[test]
    fn mock_flow_reports_every_stage_and_succeeds() {
        let mut controller = TextGenerationController::default();
        controller
            .start(job(), |job, _cancel, events| {
                for stage in [
                    PipelineStage::Sd,
                    PipelineStage::Segment,
                    PipelineStage::Reconstruct,
                    PipelineStage::NativePrep,
                ] {
                    for kind in [StageEventKind::Started, StageEventKind::ProcessExited] {
                        events.send(StageEvent { stage, kind }).unwrap();
                    }
                }
                Ok(output(&job))
            })
            .unwrap();
        wait_for_terminal(&mut controller);
        assert!(matches!(
            controller.status(),
            TextGenerationStatus::Succeeded(output) if output.prepared_mesh.path.ends_with("prepared.stl")
        ));
    }

    #[test]
    fn cancellation_and_failure_allow_retry() {
        let mut controller = TextGenerationController::default();
        controller
            .start(job(), |_job, cancel, _events| {
                while !cancel.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(PipelineError {
                    stage: PipelineStage::Segment,
                    code: ErrorCode::Cancelled,
                    message: "cancelled".into(),
                    diagnostics: String::new(),
                })
            })
            .unwrap();
        controller.cancel();
        wait_for_terminal(&mut controller);
        assert!(matches!(
            controller.status(),
            TextGenerationStatus::Cancelled
        ));

        controller
            .start(job(), |_job, _cancel, _events| {
                Err(PipelineError {
                    stage: PipelineStage::Sd,
                    code: ErrorCode::SidecarCrashed,
                    message: "mock crash".into(),
                    diagnostics: "bounded".into(),
                })
            })
            .unwrap();
        wait_for_terminal(&mut controller);
        assert!(matches!(
            controller.status(),
            TextGenerationStatus::Failed(error) if error.stage == PipelineStage::Sd
        ));

        controller
            .start(job(), |job, _cancel, _events| Ok(output(&job)))
            .unwrap();
        wait_for_terminal(&mut controller);
        assert!(matches!(
            controller.status(),
            TextGenerationStatus::Succeeded(_)
        ));
    }

    #[test]
    fn native_prep_publishes_a_valid_scaled_stl() {
        let directory = std::env::temp_dir().join(format!(
            "lumislice-native-m5-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let input = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/cube.stl")
            .canonicalize()
            .unwrap();
        let output = directory.join("prepared.stl");
        let request = NativePrepRequest {
            job_id: "native-m5".into(),
            input_mesh: input,
            output_partial: PathBuf::from(format!("{}.partial", output.display())),
            options: serde_json::to_value(NativeMeshOptions::default()).unwrap(),
        };
        let artifact = MeshNativePrep
            .prepare(&request, &AtomicBool::new(false))
            .unwrap();
        assert_eq!(PathBuf::from(artifact.path), output);
        let mesh = stl_io::read_stl(&mut BufReader::new(File::open(&output).unwrap())).unwrap();
        let min_z = mesh
            .vertices
            .iter()
            .map(|vertex| vertex[2])
            .fold(f32::INFINITY, f32::min);
        let max_z = mesh
            .vertices
            .iter()
            .map(|vertex| vertex[2])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!((max_z - min_z - 100.0).abs() < 0.001);
        assert!(!request.output_partial.exists());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
