#![cfg(unix)]

use lumislice_gen::artifact::{publish_artifact, ArtifactLimits};
use lumislice_gen::sd::{SdCli, SdError, SdModels, SdRequest};
use lumislice_gen::supervisor::{SidecarConfig, SupervisorError};
use lumislice_gen::text_pipeline::{
    run_text_pipeline, NativePrep, NativePrepRequest, PipelineStage, ProcessStageRunner,
    StageRunner, TextJob, TextRevisions,
};
use lumislice_gen_protocol::{
    Artifact, ArtifactKind, ErrorCode, Params, ProtocolError, RunRequest,
};
use serde_json::json;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct TracingRunner {
    inner: ProcessStageRunner,
    trace: Vec<(&'static str, PipelineStage)>,
}

impl TracingRunner {
    fn boundary(&mut self, event: &'static str, stage: PipelineStage) {
        self.trace.push((event, stage));
    }
}

impl StageRunner for TracingRunner {
    fn text_to_image(
        &mut self,
        request: &SdRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, SdError> {
        self.boundary("start", PipelineStage::Sd);
        let result = self.inner.text_to_image(request, cancel);
        self.boundary("exit", PipelineStage::Sd);
        result
    }

    fn segment(
        &mut self,
        request: &RunRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, SupervisorError> {
        self.boundary("start", PipelineStage::Segment);
        let result = self.inner.segment(request, cancel);
        self.boundary("exit", PipelineStage::Segment);
        result
    }

    fn reconstruct(
        &mut self,
        request: &RunRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, SupervisorError> {
        self.boundary("start", PipelineStage::Reconstruct);
        let result = self.inner.reconstruct(request, cancel);
        self.boundary("exit", PipelineStage::Reconstruct);
        result
    }
}

struct CopyNative;

impl NativePrep for CopyNative {
    fn prepare(
        &mut self,
        request: &NativePrepRequest,
        cancel: &AtomicBool,
    ) -> Result<Artifact, ProtocolError> {
        if cancel.load(Ordering::Acquire) {
            return Err(ProtocolError::new(ErrorCode::Cancelled, "cancelled"));
        }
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

fn fixture() -> (PathBuf, TextJob, SdCli, SidecarConfig) {
    let directory = std::env::temp_dir().join(format!(
        "lumislice-process-flow-{}-{}",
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
        fs::write(&path, b"mock verified model").unwrap();
        models.push(path);
    }
    image::RgbaImage::from_pixel(1024, 1024, image::Rgba([255, 255, 255, 255]))
        .save(directory.join("valid.png"))
        .unwrap();
    let script = directory.join("mock-sd.sh");
    fs::write(
        &script,
        r#"#!/bin/sh
set -eu
out=
while [ "$#" -gt 0 ]; do
  if [ "$1" = -o ]; then out=$2; shift 2; else shift; fi
done
cp valid.png "$out"
"#,
    )
    .unwrap();
    let mut permissions = fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o700);
    fs::set_permissions(&script, permissions).unwrap();
    let sd = SdCli::explicit(script).working_dir(&directory);
    let sidecar = SidecarConfig::explicit(env!("CARGO_BIN_EXE_lumislice-gen"))
        .working_dir(&directory)
        .heartbeat(Duration::from_secs(2))
        .cancel_grace(Duration::from_millis(100));
    let job = TextJob {
        job_id: "process-m5".into(),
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
        reconstruct: Params {
            mock_delay_ms: Some(2),
            ..Params::default()
        },
        native_options: json!({"height_mm": 100}),
    };
    (directory, job, sd, sidecar)
}

#[test]
fn real_mock_processes_exit_between_every_stage() {
    let (directory, job, sd, sidecar) = fixture();
    let mut runner = TracingRunner {
        inner: ProcessStageRunner::new(sd, sidecar),
        trace: Vec::new(),
    };
    let output =
        run_text_pipeline(&job, &mut runner, &mut CopyNative, &AtomicBool::new(false)).unwrap();
    assert_eq!(
        runner.trace,
        [
            ("start", PipelineStage::Sd),
            ("exit", PipelineStage::Sd),
            ("start", PipelineStage::Segment),
            ("exit", PipelineStage::Segment),
            ("start", PipelineStage::Reconstruct),
            ("exit", PipelineStage::Reconstruct),
        ]
    );
    assert!(Path::new(&output.source_image.path).is_file());
    assert!(Path::new(&output.matte_image.path).is_file());
    assert!(Path::new(&output.reconstructed_mesh.path).is_file());
    assert!(Path::new(&output.prepared_mesh.path).is_file());
    fs::remove_dir_all(directory).unwrap();
}
