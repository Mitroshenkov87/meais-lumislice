use crate::artifact::{atomic_replace, inspect_artifact, ArtifactLimits};
use crate::pins::{
    BIREFNET, LUX3D_COMMIT, QWEN3_4B_Q4_K_M, SD_CPP_COMMIT, TRIPOSG_Q8_0, Z_IMAGE_Q4_K, Z_IMAGE_VAE,
};
use crate::sd::{validate_cached_sd_png, SdCli, SdError, SdModels, SdRequest};
use crate::supervisor::{Sidecar, SidecarConfig, SupervisorError};
use lumislice_gen_protocol::{
    Artifact, ArtifactKind, DoneEvent, ErrorCode, ErrorEvent, Event, Input, Models, Operation,
    Output, Params, ProtocolError, Request, RunRequest, PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct TextJob {
    pub job_id: String,
    pub directory: PathBuf,
    pub prompt: String,
    pub seed: u64,
    pub sd_models: SdModels,
    pub birefnet: PathBuf,
    pub triposg: PathBuf,
    pub revisions: TextRevisions,
    pub reconstruct: Params,
    pub native_options: Value,
}

impl fmt::Debug for TextJob {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TextJob")
            .field("job_id", &self.job_id)
            .field("directory", &self.directory)
            .field("prompt", &"<redacted>")
            .field("seed", &self.seed)
            .field("revisions", &self.revisions)
            .field("reconstruct", &self.reconstruct)
            .field("native_options", &self.native_options)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextRevisions {
    pub sd_cpp: String,
    pub z_image: String,
    pub qwen: String,
    pub vae: String,
    pub lux3d: String,
    pub birefnet: String,
    pub triposg: String,
    pub native_prep: String,
}

impl Default for TextRevisions {
    fn default() -> Self {
        Self {
            sd_cpp: SD_CPP_COMMIT.into(),
            z_image: Z_IMAGE_Q4_K.sha256.into(),
            qwen: QWEN3_4B_Q4_K_M.sha256.into(),
            vae: Z_IMAGE_VAE.sha256.into(),
            lux3d: LUX3D_COMMIT.into(),
            birefnet: BIREFNET.sha256.into(),
            triposg: TRIPOSG_Q8_0.sha256.into(),
            native_prep: "m2-native-prep-v2".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineStage {
    Sd,
    Segment,
    Reconstruct,
    NativePrep,
}

impl PipelineStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sd => "sd",
            Self::Segment => "segment",
            Self::Reconstruct => "reconstruct",
            Self::NativePrep => "native_prep",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageEventKind {
    Started,
    ProcessExited,
    CacheHit,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageEvent {
    pub stage: PipelineStage,
    pub kind: StageEventKind,
}

#[derive(Debug, Clone)]
pub struct PipelineOutput {
    pub source_image: Artifact,
    pub matte_image: Artifact,
    pub reconstructed_mesh: Artifact,
    pub prepared_mesh: Artifact,
    pub identity_hash: String,
    pub trace: Vec<StageEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineError {
    pub stage: PipelineStage,
    pub code: ErrorCode,
    pub message: String,
    pub diagnostics: String,
}

impl PipelineError {
    fn new(stage: PipelineStage, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            stage,
            code,
            message: message.into(),
            diagnostics: String::new(),
        }
    }

    fn protocol(stage: PipelineStage, error: ProtocolError) -> Self {
        Self::new(stage, error.code, error.message)
    }

    fn sd(error: SdError) -> Self {
        Self {
            stage: PipelineStage::Sd,
            code: error.code,
            message: error.message,
            diagnostics: error.diagnostics,
        }
    }
}

impl fmt::Display for PipelineError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} {:?}: {}",
            self.stage.as_str(),
            self.code,
            self.message
        )
    }
}

impl std::error::Error for PipelineError {}

pub trait StageRunner {
    fn text_to_image(
        &mut self,
        request: &SdRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, SdError>;

    fn segment(
        &mut self,
        request: &RunRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, SupervisorError>;

    fn reconstruct(
        &mut self,
        request: &RunRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, SupervisorError>;
}

#[derive(Debug, Clone)]
pub struct NativePrepRequest {
    pub job_id: String,
    pub input_mesh: PathBuf,
    pub output_partial: PathBuf,
    pub options: Value,
}

pub trait NativePrep {
    fn prepare(
        &mut self,
        request: &NativePrepRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, ProtocolError>;
}

pub struct ProcessStageRunner {
    sd: SdCli,
    sidecar: SidecarConfig,
}

impl ProcessStageRunner {
    pub fn new(sd: SdCli, sidecar: SidecarConfig) -> Self {
        Self { sd, sidecar }
    }

    fn run_sidecar(
        &self,
        request: &RunRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, SupervisorError> {
        if cancel.load(Ordering::Acquire) {
            return Err(SupervisorError {
                code: ErrorCode::Cancelled,
                message: "generation cancelled before sidecar spawn".into(),
            });
        }
        request.validate()?;
        let working_dir = Path::new(&request.input.image)
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let mut sidecar = Sidecar::spawn(self.sidecar.clone().working_dir(working_dir))?;
        sidecar.send(&Request::Run(request.clone()))?;
        let mut last_activity = Instant::now();
        loop {
            if cancel.load(Ordering::Acquire) {
                return match sidecar.cancel_and_wait(&request.job_id) {
                    Ok(Event::Done(done)) => artifact_from_done(done),
                    Ok(_) => Err(SupervisorError {
                        code: ErrorCode::Cancelled,
                        message: "generation cancelled".into(),
                    }),
                    Err(mut error) => {
                        error.message = with_diagnostics(error.message, &sidecar.stderr());
                        Err(error)
                    }
                };
            }
            match sidecar.poll_event(Duration::from_millis(20)) {
                Ok(Some(Event::Done(done))) => {
                    sidecar.wait()?;
                    return artifact_from_done(done);
                }
                Ok(Some(Event::Error(error))) => {
                    sidecar.wait()?;
                    return Err(sidecar_event_error(error, &sidecar));
                }
                Ok(Some(_)) => last_activity = Instant::now(),
                Ok(None) => {
                    if last_activity.elapsed() > self.sidecar.heartbeat {
                        sidecar.kill();
                        return Err(SupervisorError {
                            code: ErrorCode::SidecarCrashed,
                            message: "sidecar heartbeat expired".into(),
                        });
                    }
                }
                Err(mut error) => {
                    error.message = with_diagnostics(error.message, &sidecar.stderr());
                    return Err(error);
                }
            }
        }
    }
}

impl StageRunner for ProcessStageRunner {
    fn text_to_image(
        &mut self,
        request: &SdRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, SdError> {
        self.sd.run(request, cancel)
    }

    fn segment(
        &mut self,
        request: &RunRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, SupervisorError> {
        self.run_sidecar(request, cancel)
    }

    fn reconstruct(
        &mut self,
        request: &RunRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, SupervisorError> {
        self.run_sidecar(request, cancel)
    }
}

fn artifact_from_done(done: DoneEvent) -> Result<Artifact, SupervisorError> {
    done.artifacts
        .into_iter()
        .next()
        .ok_or_else(|| SupervisorError {
            code: ErrorCode::ArtifactInvalid,
            message: "sidecar done event has no artifact".into(),
        })
}

fn sidecar_event_error(error: ErrorEvent, sidecar: &Sidecar) -> SupervisorError {
    SupervisorError {
        code: error.code,
        message: with_diagnostics(error.message, &sidecar.stderr()),
    }
}

fn with_diagnostics(message: String, stderr: &str) -> String {
    if stderr.trim().is_empty() {
        return message;
    }
    let bounded: String = stderr.chars().take(4096).collect();
    format!("{message}; diagnostics: {bounded}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedStage {
    key: String,
    artifact: Artifact,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ResumeFile {
    version: u32,
    identity: String,
    stages: BTreeMap<String, CachedStage>,
}

pub fn run_text_pipeline<R, N>(
    job: &TextJob,
    runner: &mut R,
    native: &mut N,
    cancel: &AtomicBool,
) -> Result<PipelineOutput, PipelineError>
where
    R: StageRunner,
    N: NativePrep,
{
    run_text_pipeline_with_observer(job, runner, native, cancel, &mut |_| {})
}

pub fn run_text_pipeline_with_observer<R, N>(
    job: &TextJob,
    runner: &mut R,
    native: &mut N,
    cancel: &AtomicBool,
    observer: &mut dyn FnMut(StageEvent),
) -> Result<PipelineOutput, PipelineError>
where
    R: StageRunner,
    N: NativePrep,
{
    prepare_job_directory(&job.directory).map_err(|error| {
        PipelineError::new(PipelineStage::Sd, ErrorCode::Internal, error.to_string())
    })?;
    let identity = identity_hash(job)?;
    let source = job.directory.join("source.png");
    let matte = job.directory.join("matte.png");
    let mesh = job.directory.join("model.stl");
    let prepared = job.directory.join("prepared.stl");
    let sd_request = SdRequest {
        models: job.sd_models.clone(),
        prompt: job.prompt.clone(),
        seed: job.seed,
        output: source.clone(),
    };
    sd_request.wrapped_prompt().map_err(PipelineError::sd)?;
    let segment_request = sidecar_request(job, Operation::Segment, &source, &matte)?;
    let reconstruct_request = sidecar_request(job, Operation::Reconstruct, &matte, &mesh)?;
    segment_request
        .validate()
        .map_err(|error| PipelineError::protocol(PipelineStage::Segment, error))?;
    reconstruct_request
        .validate()
        .map_err(|error| PipelineError::protocol(PipelineStage::Reconstruct, error))?;

    let resume_path = job.directory.join("resume.json");
    let mut resume = load_resume(&resume_path);
    if resume.version != 1 || resume.identity != identity {
        resume = ResumeFile {
            version: 1,
            identity: identity.clone(),
            stages: BTreeMap::new(),
        };
    }
    let mut trace = Vec::new();
    let mut emit = |event| {
        trace.push(event);
        observer(event);
    };
    check_cancel(cancel, PipelineStage::Sd)?;

    let source_artifact = run_cached_stage(
        &mut resume,
        &resume_path,
        PipelineStage::Sd,
        stage_key(&identity, PipelineStage::Sd, &[])?,
        &source,
        ArtifactKind::Png,
        &mut emit,
        || {
            runner
                .text_to_image(&sd_request, cancel)
                .map_err(PipelineError::sd)
        },
    )?;
    check_cancel(cancel, PipelineStage::Segment)?;
    let matte_artifact = run_cached_stage(
        &mut resume,
        &resume_path,
        PipelineStage::Segment,
        stage_key(
            &identity,
            PipelineStage::Segment,
            &[&source_artifact.sha256],
        )?,
        &matte,
        ArtifactKind::Png,
        &mut emit,
        || {
            runner
                .segment(&segment_request, cancel)
                .map_err(|error| supervisor_error(PipelineStage::Segment, error))
        },
    )?;
    check_cancel(cancel, PipelineStage::Reconstruct)?;
    let mesh_artifact = run_cached_stage(
        &mut resume,
        &resume_path,
        PipelineStage::Reconstruct,
        stage_key(
            &identity,
            PipelineStage::Reconstruct,
            &[&matte_artifact.sha256],
        )?,
        &mesh,
        ArtifactKind::Stl,
        &mut emit,
        || {
            runner
                .reconstruct(&reconstruct_request, cancel)
                .map_err(|error| supervisor_error(PipelineStage::Reconstruct, error))
        },
    )?;
    check_cancel(cancel, PipelineStage::NativePrep)?;
    let native_request = NativePrepRequest {
        job_id: job.job_id.clone(),
        input_mesh: mesh.clone(),
        output_partial: partial_path(&prepared),
        options: job.native_options.clone(),
    };
    let prepared_artifact = run_cached_stage(
        &mut resume,
        &resume_path,
        PipelineStage::NativePrep,
        stage_key(
            &identity,
            PipelineStage::NativePrep,
            &[&mesh_artifact.sha256],
        )?,
        &prepared,
        ArtifactKind::Stl,
        &mut emit,
        || {
            native
                .prepare(&native_request, cancel)
                .map_err(|error| PipelineError::protocol(PipelineStage::NativePrep, error))
        },
    )?;

    Ok(PipelineOutput {
        source_image: source_artifact,
        matte_image: matte_artifact,
        reconstructed_mesh: mesh_artifact,
        prepared_mesh: prepared_artifact,
        identity_hash: identity,
        trace,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_cached_stage<F>(
    resume: &mut ResumeFile,
    resume_path: &Path,
    stage: PipelineStage,
    key: String,
    final_path: &Path,
    kind: ArtifactKind,
    emit: &mut dyn FnMut(StageEvent),
    run: F,
) -> Result<Artifact, PipelineError>
where
    F: FnOnce() -> Result<Artifact, PipelineError>,
{
    if let Some(artifact) = cached_artifact(resume, stage, &key, final_path, kind) {
        emit(StageEvent {
            stage,
            kind: StageEventKind::CacheHit,
        });
        return Ok(artifact);
    }
    emit(StageEvent {
        stage,
        kind: StageEventKind::Started,
    });
    let result = run();
    emit(StageEvent {
        stage,
        kind: if stage == PipelineStage::NativePrep {
            StageEventKind::Finished
        } else {
            StageEventKind::ProcessExited
        },
    });
    let artifact = result?;
    if artifact.path != final_path.to_string_lossy() {
        return Err(PipelineError::new(
            stage,
            ErrorCode::ArtifactInvalid,
            "stage returned an unexpected artifact path",
        ));
    }
    resume.stages.insert(
        stage.as_str().into(),
        CachedStage {
            key,
            artifact: artifact.clone(),
        },
    );
    save_resume(resume_path, resume).map_err(|error| PipelineError::protocol(stage, error))?;
    Ok(artifact)
}

fn cached_artifact(
    resume: &ResumeFile,
    stage: PipelineStage,
    key: &str,
    final_path: &Path,
    kind: ArtifactKind,
) -> Option<Artifact> {
    let cached = resume.stages.get(stage.as_str())?;
    if cached.key != key || cached.artifact.path != final_path.to_string_lossy() {
        return None;
    }
    let actual = inspect_artifact(final_path, kind, ArtifactLimits::default()).ok()?;
    if actual.bytes != cached.artifact.bytes || actual.sha256 != cached.artifact.sha256 {
        return None;
    }
    if stage == PipelineStage::Sd {
        validate_cached_sd_png(final_path).ok()?;
    }
    Some(cached.artifact.clone())
}

fn identity_hash(job: &TextJob) -> Result<String, PipelineError> {
    let identity = json!({
        "version": 1,
        "prompt_sha256": sha256(job.prompt.trim().as_bytes()),
        "prompt_wrapper": crate::pins::PROMPT_PREFIX,
        "seed": job.seed,
        "revisions": job.revisions,
        "reconstruct": job.reconstruct,
        "native_options": job.native_options,
    });
    hash_json(&identity).map_err(|error| PipelineError::protocol(PipelineStage::Sd, error))
}

fn stage_key(
    identity: &str,
    stage: PipelineStage,
    inputs: &[&str],
) -> Result<String, PipelineError> {
    hash_json(&json!({
        "identity": identity,
        "stage": stage.as_str(),
        "inputs": inputs,
    }))
    .map_err(|error| PipelineError::protocol(stage, error))
}

fn hash_json(value: &Value) -> Result<String, ProtocolError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| ProtocolError::new(ErrorCode::Internal, error.to_string()))?;
    Ok(sha256(&bytes))
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sidecar_request(
    job: &TextJob,
    operation: Operation,
    input: &Path,
    output: &Path,
) -> Result<RunRequest, PipelineError> {
    let stage = match operation {
        Operation::Segment => PipelineStage::Segment,
        Operation::Reconstruct => PipelineStage::Reconstruct,
    };
    let input = path_string(input, stage)?;
    let output = path_string(&partial_path(output), stage)?;
    let models = match operation {
        Operation::Segment => Models {
            birefnet: Some(path_string(&job.birefnet, stage)?),
            triposg: None,
        },
        Operation::Reconstruct => Models {
            birefnet: None,
            triposg: Some(path_string(&job.triposg, stage)?),
        },
    };
    Ok(RunRequest {
        protocol: PROTOCOL_VERSION,
        job_id: job.job_id.clone(),
        op: operation,
        input: Input { image: input },
        models,
        params: job.reconstruct.clone(),
        output: match operation {
            Operation::Segment => Output {
                image: Some(output),
                mesh: None,
            },
            Operation::Reconstruct => Output {
                image: None,
                mesh: Some(output),
            },
        },
    })
}

fn path_string(path: &Path, stage: PipelineStage) -> Result<String, PipelineError> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        PipelineError::new(
            stage,
            ErrorCode::InvalidRequest,
            "generation paths must be valid UTF-8",
        )
    })
}

fn partial_path(final_path: &Path) -> PathBuf {
    let mut partial = final_path.as_os_str().to_owned();
    partial.push(".partial");
    PathBuf::from(partial)
}

fn prepare_job_directory(directory: &Path) -> io::Result<()> {
    if !directory.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "job directory must be absolute",
        ));
    }
    fs::create_dir_all(directory)?;
    let metadata = fs::symlink_metadata(directory)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "job directory must be a real directory",
        ));
    }
    Ok(())
}

fn load_resume(path: &Path) -> ResumeFile {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_resume(path: &Path, resume: &ResumeFile) -> Result<(), ProtocolError> {
    let partial = partial_path(path);
    let bytes = serde_json::to_vec(resume)
        .map_err(|error| ProtocolError::new(ErrorCode::Internal, error.to_string()))?;
    let result = (|| {
        let mut file = File::create(&partial)
            .map_err(|error| ProtocolError::new(ErrorCode::Internal, error.to_string()))?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| ProtocolError::new(ErrorCode::Internal, error.to_string()))?;
        drop(file);
        atomic_replace(&partial, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(partial);
    }
    result
}

fn check_cancel(cancel: &AtomicBool, stage: PipelineStage) -> Result<(), PipelineError> {
    if cancel.load(Ordering::Acquire) {
        Err(PipelineError::new(
            stage,
            ErrorCode::Cancelled,
            "generation cancelled between stages",
        ))
    } else {
        Ok(())
    }
}

fn supervisor_error(stage: PipelineStage, error: SupervisorError) -> PipelineError {
    PipelineError::new(stage, error.code, error.message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifact::publish_artifact;
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use std::io::Read;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct MockRunner {
        calls: Vec<PipelineStage>,
        cancel_after_segment: Option<std::sync::Arc<AtomicBool>>,
    }

    impl MockRunner {
        fn new() -> Self {
            Self {
                calls: Vec::new(),
                cancel_after_segment: None,
            }
        }
    }

    impl StageRunner for MockRunner {
        fn text_to_image(
            &mut self,
            request: &SdRequest,
            _cancel: &AtomicBool,
        ) -> Result<Artifact, SdError> {
            self.calls.push(PipelineStage::Sd);
            publish_artifact(
                partial_path(&request.output).to_str().unwrap(),
                ArtifactKind::Png,
                ArtifactLimits::default(),
                |file| {
                    DynamicImage::ImageRgba8(RgbaImage::from_pixel(
                        1024,
                        1024,
                        Rgba([255, 255, 255, 255]),
                    ))
                    .write_to(file, ImageFormat::Png)
                    .map_err(|error| error.to_string())
                },
            )
            .map_err(SdError::from)
        }

        fn segment(
            &mut self,
            request: &RunRequest,
            _cancel: &AtomicBool,
        ) -> Result<Artifact, SupervisorError> {
            self.calls.push(PipelineStage::Segment);
            let artifact = publish_artifact(
                request.output_partial(),
                ArtifactKind::Png,
                ArtifactLimits::default(),
                |file| {
                    DynamicImage::ImageRgba8(RgbaImage::from_fn(2, 2, |x, _| {
                        Rgba([255, 255, 255, if x == 0 { 0 } else { 255 }])
                    }))
                    .write_to(file, ImageFormat::Png)
                    .map_err(|error| error.to_string())
                },
            )
            .unwrap();
            if let Some(cancel) = &self.cancel_after_segment {
                cancel.store(true, Ordering::Release);
            }
            Ok(artifact)
        }

        fn reconstruct(
            &mut self,
            request: &RunRequest,
            _cancel: &AtomicBool,
        ) -> Result<Artifact, SupervisorError> {
            self.calls.push(PipelineStage::Reconstruct);
            Ok(write_stl(request.output_partial()))
        }
    }

    struct MockNative;

    impl NativePrep for MockNative {
        fn prepare(
            &mut self,
            request: &NativePrepRequest,
            _cancel: &AtomicBool,
        ) -> Result<Artifact, ProtocolError> {
            let input = request.input_mesh.clone();
            publish_artifact(
                request.output_partial.to_str().unwrap(),
                ArtifactKind::Stl,
                ArtifactLimits::default(),
                |file| {
                    let mut source = File::open(input).map_err(|error| error.to_string())?;
                    let mut bytes = Vec::new();
                    source
                        .read_to_end(&mut bytes)
                        .map_err(|error| error.to_string())?;
                    file.write_all(&bytes).map_err(|error| error.to_string())
                },
            )
        }
    }

    fn write_stl(partial: &str) -> Artifact {
        publish_artifact(
            partial,
            ArtifactKind::Stl,
            ArtifactLimits::default(),
            |file| {
                let mut mesh = vec![0_u8; 84 + 50];
                mesh[80..84].copy_from_slice(&1_u32.to_le_bytes());
                file.write_all(&mesh).map_err(|error| error.to_string())?;
                Ok(())
            },
        )
        .unwrap()
    }

    fn fixture() -> (PathBuf, TextJob) {
        let directory = std::env::temp_dir().join(format!(
            "lumislice-pipeline-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let mut models = Vec::new();
        for name in ["z", "qwen", "vae", "birefnet", "triposg"] {
            let path = directory.join(name);
            fs::write(&path, b"model").unwrap();
            models.push(path);
        }
        let job = TextJob {
            job_id: "local-m5".into(),
            directory: directory.clone(),
            prompt: "a small dragon".into(),
            seed: 42,
            sd_models: SdModels {
                diffusion_model: models[0].clone(),
                llm: models[1].clone(),
                vae: models[2].clone(),
            },
            birefnet: models[3].clone(),
            triposg: models[4].clone(),
            revisions: TextRevisions::default(),
            reconstruct: Params::default(),
            native_options: json!({"height_mm": 100}),
        };
        (directory, job)
    }

    #[test]
    fn stages_exit_sequentially_and_resume_without_processes() {
        let (directory, job) = fixture();
        let mut runner = MockRunner::new();
        let output =
            run_text_pipeline(&job, &mut runner, &mut MockNative, &AtomicBool::new(false)).unwrap();
        assert_eq!(
            runner.calls,
            [
                PipelineStage::Sd,
                PipelineStage::Segment,
                PipelineStage::Reconstruct
            ]
        );
        let expected = [
            (PipelineStage::Sd, StageEventKind::Started),
            (PipelineStage::Sd, StageEventKind::ProcessExited),
            (PipelineStage::Segment, StageEventKind::Started),
            (PipelineStage::Segment, StageEventKind::ProcessExited),
            (PipelineStage::Reconstruct, StageEventKind::Started),
            (PipelineStage::Reconstruct, StageEventKind::ProcessExited),
            (PipelineStage::NativePrep, StageEventKind::Started),
            (PipelineStage::NativePrep, StageEventKind::Finished),
        ];
        assert_eq!(
            output
                .trace
                .iter()
                .map(|event| (event.stage, event.kind))
                .collect::<Vec<_>>(),
            expected
        );
        for pair in output.trace.windows(2) {
            if pair[0].kind == StageEventKind::Started {
                assert!(matches!(
                    pair[1].kind,
                    StageEventKind::ProcessExited | StageEventKind::Finished
                ));
                assert_eq!(pair[0].stage, pair[1].stage);
            }
        }
        let resume = fs::read_to_string(directory.join("resume.json")).unwrap();
        assert!(!resume.contains("a small dragon"));
        assert!(resume.contains(&output.identity_hash));

        let mut resumed = MockRunner::new();
        let cached =
            run_text_pipeline(&job, &mut resumed, &mut MockNative, &AtomicBool::new(false))
                .unwrap();
        assert!(resumed.calls.is_empty());
        assert_eq!(cached.trace.len(), 4);
        assert!(cached
            .trace
            .iter()
            .all(|event| event.kind == StageEventKind::CacheHit));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn changed_revisions_and_options_invalidate_cache() {
        let (directory, mut job) = fixture();
        run_text_pipeline(
            &job,
            &mut MockRunner::new(),
            &mut MockNative,
            &AtomicBool::new(false),
        )
        .unwrap();
        job.revisions.z_image.push_str("-changed");
        job.native_options["height_mm"] = json!(120);
        let mut runner = MockRunner::new();
        run_text_pipeline(&job, &mut runner, &mut MockNative, &AtomicBool::new(false)).unwrap();
        assert_eq!(runner.calls.len(), 3);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn cancellation_between_stages_preserves_resumable_artifacts() {
        let (directory, job) = fixture();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let mut runner = MockRunner::new();
        runner.cancel_after_segment = Some(cancel.clone());
        let error = run_text_pipeline(&job, &mut runner, &mut MockNative, &cancel).unwrap_err();
        assert_eq!(error.code, ErrorCode::Cancelled);
        assert_eq!(error.stage, PipelineStage::Reconstruct);
        assert_eq!(runner.calls, [PipelineStage::Sd, PipelineStage::Segment]);
        assert!(directory.join("source.png").is_file());
        assert!(directory.join("matte.png").is_file());
        assert!(!directory.join("model.stl").exists());
        fs::remove_dir_all(directory).unwrap();
    }
}
