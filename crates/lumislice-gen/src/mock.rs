use crate::artifact::{publish_artifact, ArtifactLimits};
use crate::stdio::{
    spawn_request_reader, wait_delay, Control, Emitter, Incoming, EXIT_CANCELLED,
    EXIT_OPERATION_FAILURE, EXIT_PROTOCOL_FAILURE, EXIT_SUCCESS,
};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use lumislice_gen_protocol::{
    Artifact, ArtifactKind, DoneEvent, ErrorCode, Event, MockScenario, Operation, ProtocolError,
    RunRequest, WarningEvent, PROTOCOL_VERSION,
};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::Receiver;
use std::time::Duration;

const BACKEND: &str = "mock";
const DEVICE: &str = "deterministic-cpu";

fn features() -> Vec<String> {
    vec!["mock".to_owned()]
}

pub fn run_stdio() -> i32 {
    let Some(receiver) = spawn_request_reader() else {
        return EXIT_OPERATION_FAILURE;
    };
    let mut emitter = Emitter::new();
    if emitter.ready(BACKEND).is_err() {
        return EXIT_OPERATION_FAILURE;
    }

    loop {
        match receiver.recv() {
            Ok(Incoming::Request(lumislice_gen_protocol::Request::Capabilities(_))) => {
                if emitter.capabilities(BACKEND, DEVICE, features()).is_err() {
                    return EXIT_OPERATION_FAILURE;
                }
            }
            Ok(Incoming::Request(lumislice_gen_protocol::Request::Run(run))) => {
                return execute(run, &receiver, &mut emitter);
            }
            Ok(Incoming::Request(lumislice_gen_protocol::Request::Cancel(_))) => {}
            Ok(Incoming::Invalid(error)) => {
                let _ = emitter.protocol_error(&error);
                return EXIT_PROTOCOL_FAILURE;
            }
            Ok(Incoming::Eof) | Err(_) => return EXIT_SUCCESS,
        }
    }
}

fn execute(run: RunRequest, receiver: &Receiver<Incoming>, emitter: &mut Emitter) -> i32 {
    let job_id = run.job_id.clone();
    let mut seq = 1_u64;
    let delay = Duration::from_millis(run.params.mock_delay_ms.unwrap_or(25));
    let operation_stage = run.op.as_str();
    let stages = ["decode", operation_stage, "export"];

    for (index, stage) in stages.iter().enumerate() {
        if emitter.progress(&job_id, seq, stage).is_err() {
            return EXIT_OPERATION_FAILURE;
        }
        seq += 1;
        match wait_delay(
            receiver,
            emitter,
            &job_id,
            BACKEND,
            DEVICE,
            &features(),
            delay,
        ) {
            Control::Continue => {}
            Control::Cancelled => {
                let _ = emitter.error(
                    &job_id,
                    seq,
                    ErrorCode::Cancelled,
                    stage,
                    false,
                    "generation cancelled",
                );
                return EXIT_CANCELLED;
            }
            Control::Protocol(error) => {
                let _ = emitter.error(&job_id, seq, error.code, "protocol", false, &error.message);
                return EXIT_PROTOCOL_FAILURE;
            }
            Control::Io => return EXIT_OPERATION_FAILURE,
        }

        if index == 0 {
            if run.params.mock_scenario == MockScenario::Crash {
                std::process::exit(17);
            }
            if let Some((code, stage, retryable, message)) = scenario_failure(&run) {
                let _ = emitter.error(&job_id, seq, code, stage, retryable, message);
                return if code == ErrorCode::Cancelled {
                    EXIT_CANCELLED
                } else {
                    EXIT_OPERATION_FAILURE
                };
            }
            if let Err(error) = validate_input(&run) {
                let _ = emitter.error(&job_id, seq, error.code, "decode", false, &error.message);
                return EXIT_OPERATION_FAILURE;
            }
        }
        if index == 1 {
            if let Err(error) = validate_model(&run) {
                let _ = emitter.error(
                    &job_id,
                    seq,
                    error.code,
                    "load_model",
                    false,
                    &error.message,
                );
                return EXIT_OPERATION_FAILURE;
            }
            if run.op == Operation::Reconstruct {
                seq = emit_warning(emitter, &job_id, seq);
            }
        }
    }

    let kind = match run.op {
        Operation::Segment => ArtifactKind::Png,
        Operation::Reconstruct => ArtifactKind::Stl,
    };
    let artifact = if run.params.mock_scenario == MockScenario::ArtifactInvalid {
        publish_artifact(
            run.output_partial(),
            kind,
            ArtifactLimits::default(),
            |file| {
                file.write_all(b"invalid mock artifact")
                    .map_err(|error| error.to_string())
            },
        )
    } else {
        publish_artifact(
            run.output_partial(),
            kind,
            ArtifactLimits::default(),
            |file| match run.op {
                Operation::Segment => write_png(file),
                Operation::Reconstruct => write_stl(file),
            },
        )
    };
    match artifact {
        Ok(artifact) => {
            let done = Event::Done(DoneEvent {
                protocol: PROTOCOL_VERSION,
                job_id,
                seq,
                artifacts: vec![artifact],
            });
            match emitter.emit(&done) {
                Ok(()) => EXIT_SUCCESS,
                Err(_) => EXIT_OPERATION_FAILURE,
            }
        }
        Err(error) => {
            let _ = emitter.error(&job_id, seq, error.code, "export", false, &error.message);
            EXIT_OPERATION_FAILURE
        }
    }
}

fn scenario_failure(run: &RunRequest) -> Option<(ErrorCode, &'static str, bool, &'static str)> {
    let scenario = match run.params.mock_scenario {
        MockScenario::ModelMissing => (
            ErrorCode::ModelMissing,
            "load_model",
            false,
            "mock model file is missing",
        ),
        MockScenario::InvalidImage => (
            ErrorCode::InvalidImage,
            "decode",
            false,
            "mock input image is invalid",
        ),
        MockScenario::BackendUnavailable => (
            ErrorCode::BackendUnavailable,
            "initialize",
            true,
            "mock backend is unavailable",
        ),
        MockScenario::OutOfMemory => (
            ErrorCode::OutOfMemory,
            run.op.as_str(),
            true,
            "mock inference exhausted memory",
        ),
        MockScenario::InferenceFailed => (
            ErrorCode::InferenceFailed,
            run.op.as_str(),
            true,
            "mock inference failed",
        ),
        MockScenario::Success | MockScenario::ArtifactInvalid | MockScenario::Crash => return None,
    };
    Some(scenario)
}

fn validate_input(run: &RunRequest) -> Result<(), ProtocolError> {
    require_regular_file(
        Path::new(&run.input.image),
        ErrorCode::InvalidImage,
        "input image",
    )?;
    let reader = image::ImageReader::open(&run.input.image)
        .map_err(|error| invalid_image(format!("cannot open input image: {error}")))?
        .with_guessed_format()
        .map_err(|error| invalid_image(format!("cannot detect input image: {error}")))?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|error| invalid_image(format!("cannot read input dimensions: {error}")))?;
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| invalid_image("input dimensions overflow"))?;
    if width == 0 || height == 0 || pixels > ArtifactLimits::default().max_decoded_pixels {
        return Err(invalid_image(
            "input dimensions exceed the configured limit",
        ));
    }
    image::open(&run.input.image)
        .map_err(|error| invalid_image(format!("cannot decode input image: {error}")))?;
    Ok(())
}

fn invalid_image(message: impl Into<String>) -> ProtocolError {
    ProtocolError::new(ErrorCode::InvalidImage, message)
}

fn validate_model(run: &RunRequest) -> Result<(), ProtocolError> {
    let path = match run.op {
        Operation::Segment => run.models.birefnet.as_deref().unwrap_or(""),
        Operation::Reconstruct => run.models.triposg.as_deref().unwrap_or(""),
    };
    require_regular_file(Path::new(path), ErrorCode::ModelMissing, "model")
}

fn require_regular_file(path: &Path, code: ErrorCode, label: &str) -> Result<(), ProtocolError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() && !metadata.file_type().is_symlink() => {
            Ok(())
        }
        _ => Err(ProtocolError::new(
            code,
            format!("{label} is missing or is not a regular non-symlink file"),
        )),
    }
}

fn emit_warning(emitter: &mut Emitter, job_id: &str, seq: u64) -> u64 {
    let event = Event::Warning(WarningEvent {
        protocol: PROTOCOL_VERSION,
        job_id: job_id.to_owned(),
        seq,
        code: "mesh_simplified".into(),
        message: Some("mock mesh uses a deterministic low-poly fixture".into()),
    });
    if emitter.emit(&event).is_ok() {
        seq + 1
    } else {
        seq
    }
}

fn write_png(file: &mut fs::File) -> Result<(), String> {
    let image = RgbaImage::from_fn(2, 2, |x, y| {
        if (x + y) % 2 == 0 {
            Rgba([255, 255, 255, 255])
        } else {
            Rgba([0, 0, 0, 0])
        }
    });
    DynamicImage::ImageRgba8(image)
        .write_to(file, ImageFormat::Png)
        .map_err(|error| error.to_string())
}

fn write_stl(file: &mut fs::File) -> Result<(), String> {
    const VERTICES: [[f32; 3]; 8] = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        [0.0, 1.0, 1.0],
    ];
    const TRIANGLES: [[usize; 3]; 12] = [
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [1, 2, 6],
        [1, 6, 5],
        [2, 3, 7],
        [2, 7, 6],
        [3, 0, 4],
        [3, 4, 7],
    ];
    file.write_all(b"Lumislice deterministic mock STL".as_slice())
        .and_then(|()| file.write_all(&[0_u8; 48]))
        .and_then(|()| file.write_all(&(TRIANGLES.len() as u32).to_le_bytes()))
        .map_err(|error| error.to_string())?;
    for indices in TRIANGLES {
        let vertices = indices.map(|index| VERTICES[index]);
        let normal = normal(vertices);
        for value in normal.into_iter().chain(vertices.into_iter().flatten()) {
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
    [cross[0] / length, cross[1] / length, cross[2] / length]
}

#[allow(dead_code)]
fn _artifact_is_used(_: Artifact) {}
