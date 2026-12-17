use image::{DynamicImage, Rgba, RgbaImage};
use lumislice_gen::{verify_done, ArtifactLimits};
use lumislice_gen_protocol::{
    decode_event, encode_line, ArtifactKind, CancelRequest, CapabilitiesRequest, ErrorCode, Event,
    Input, JobEventReducer, MockScenario, Models, Operation, Output, Params, Request, RunRequest,
    PROTOCOL_VERSION,
};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "lumislice-protocol-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Sidecar {
    child: Child,
    stdin: Option<ChildStdin>,
    output: BufReader<std::process::ChildStdout>,
}

impl Sidecar {
    fn start() -> (Self, String) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_lumislice-gen"))
            .arg("--stdio")
            .env_remove("HF_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut sidecar = Self {
            child,
            stdin: Some(stdin),
            output,
        };
        let backend = match sidecar.event() {
            Event::Ready(ready) => ready.backend,
            event => panic!("expected ready, got {event:?}"),
        };
        (sidecar, backend)
    }

    fn send(&mut self, request: &Request) {
        self.stdin
            .as_mut()
            .unwrap()
            .write_all(encode_line(request).unwrap().as_bytes())
            .unwrap();
        self.stdin.as_mut().unwrap().flush().unwrap();
    }

    fn send_bytes(&mut self, bytes: &[u8]) {
        self.stdin.as_mut().unwrap().write_all(bytes).unwrap();
        self.stdin.as_mut().unwrap().flush().unwrap();
    }

    fn event(&mut self) -> Event {
        let mut line = String::new();
        let bytes = self.output.read_line(&mut line).unwrap();
        assert!(bytes > 0, "sidecar closed stdout before an event");
        decode_event(line.trim_end().as_bytes()).unwrap()
    }

    fn finish(mut self) -> std::process::ExitStatus {
        self.stdin.take();
        self.child.wait().unwrap()
    }
}

fn write_source(path: &Path, valid_alpha: bool) {
    let image = RgbaImage::from_fn(10, 10, |x, _| {
        let alpha = if valid_alpha {
            if x == 0 {
                0
            } else {
                255
            }
        } else {
            255
        };
        Rgba([20, 40, 60, alpha])
    });
    DynamicImage::ImageRgba8(image).save(path).unwrap();
}

fn segment_request(directory: &TempDir, model: &Path, valid_alpha: bool) -> RunRequest {
    let source = directory.join("source.png");
    write_source(&source, valid_alpha);
    RunRequest {
        protocol: PROTOCOL_VERSION,
        job_id: "job-segment".into(),
        op: Operation::Segment,
        input: Input {
            image: source.to_string_lossy().into_owned(),
        },
        models: Models {
            birefnet: Some(model.to_string_lossy().into_owned()),
            triposg: None,
        },
        params: Params {
            mock_delay_ms: Some(0),
            mock_scenario: MockScenario::Success,
            ..Params::default()
        },
        output: Output {
            image: Some(
                directory
                    .join("matte.png.partial")
                    .to_string_lossy()
                    .into_owned(),
            ),
            mesh: None,
        },
    }
}

fn collect_job_events(sidecar: &mut Sidecar, job_id: &str) -> (Vec<Event>, Event) {
    let mut reducer = JobEventReducer::new(job_id);
    let mut events = Vec::new();
    loop {
        let event = sidecar.event();
        if event.job_id() == Some(job_id) {
            reducer.accept(&event).unwrap();
            if let Event::Progress(progress) = &event {
                assert_eq!(progress.completed, None);
                assert_eq!(progress.total, None);
                assert_eq!(progress.unit, None);
            }
            let terminal = event.is_terminal();
            events.push(event.clone());
            if terminal {
                return (events, event);
            }
        }
    }
}

#[test]
fn capabilities_and_segment_success_share_the_protocol_contract() {
    let directory = TempDir::new();
    let model = directory.join("empty.weights");
    fs::write(&model, b"fixture").unwrap();
    let (mut sidecar, backend) = Sidecar::start();
    sidecar.send(&Request::Capabilities(CapabilitiesRequest {
        protocol: PROTOCOL_VERSION,
    }));
    match sidecar.event() {
        Event::Capabilities(capabilities) => {
            assert_eq!(capabilities.backend, backend);
            assert!(!capabilities.device.is_empty());
            assert!(capabilities.features.iter().any(|feature| {
                feature
                    == if cfg!(feature = "lux3d") {
                        "lux3d"
                    } else {
                        "mock"
                    }
            }));
        }
        event => panic!("expected capabilities, got {event:?}"),
    }

    let request = segment_request(&directory, &model, true);
    sidecar.send(&Request::Run(request.clone()));
    let (_, terminal) = collect_job_events(&mut sidecar, &request.job_id);
    let Event::Done(done) = terminal else {
        panic!("expected done, got {terminal:?}");
    };
    assert_eq!(done.artifacts[0].kind, ArtifactKind::Png);
    verify_done(&request, &done, ArtifactLimits::default()).unwrap();
    assert!(!Path::new(request.output_partial()).exists());
    assert!(sidecar.finish().success());
}

#[test]
fn missing_weights_are_structured_and_indeterminate() {
    let directory = TempDir::new();
    let model = directory.join("missing.weights");
    let request = segment_request(&directory, &model, false);
    let (mut sidecar, _) = Sidecar::start();
    sidecar.send(&Request::Run(request.clone()));
    let (_, terminal) = collect_job_events(&mut sidecar, &request.job_id);
    let Event::Error(error) = terminal else {
        panic!("expected error, got {terminal:?}");
    };
    assert_eq!(error.code, ErrorCode::ModelMissing);
    assert_eq!(error.stage, "load_model");
    assert!(!error.retryable);
    assert!(!Path::new(request.output_partial()).exists());
    assert_eq!(sidecar.finish().code(), Some(2));
}

#[test]
fn cancellation_uses_the_same_terminal_contract() {
    let directory = TempDir::new();
    let model = directory.join("missing.weights");
    let request = segment_request(&directory, &model, false);
    let (mut sidecar, _) = Sidecar::start();
    sidecar.send(&Request::Run(request.clone()));
    sidecar.send(&Request::Cancel(CancelRequest {
        protocol: PROTOCOL_VERSION,
        job_id: request.job_id.clone(),
    }));
    let (_, terminal) = collect_job_events(&mut sidecar, &request.job_id);
    let Event::Error(error) = terminal else {
        panic!("expected cancelled, got {terminal:?}");
    };
    // The run may fail on the missing model before the cancel request is read;
    // both outcomes must use the same non-retryable terminal contract.
    let expected_exit = match error.code {
        ErrorCode::Cancelled => 3,
        ErrorCode::ModelMissing => 2,
        other => panic!("expected cancelled or model-missing, got {other:?}"),
    };
    assert!(!error.retryable);
    assert_eq!(sidecar.finish().code(), Some(expected_exit));
}

#[test]
fn malformed_input_is_a_protocol_failure() {
    let (mut sidecar, _) = Sidecar::start();
    sidecar.send_bytes(b"{not-json}\n");
    match sidecar.event() {
        Event::Error(error) => {
            assert_eq!(error.code, ErrorCode::InvalidRequest);
            assert_eq!(error.stage, "protocol");
        }
        event => panic!("expected protocol error, got {event:?}"),
    }
    assert_eq!(sidecar.finish().code(), Some(4));
}

#[cfg(feature = "lux3d")]
#[test]
fn corrupt_raw_birefnet_weights_are_a_load_error() {
    let directory = TempDir::new();
    let model = directory.join("corrupt.safetensors");
    fs::write(&model, b"not safetensors").unwrap();
    let request = segment_request(&directory, &model, false);
    let (mut sidecar, _) = Sidecar::start();
    sidecar.send(&Request::Run(request.clone()));
    let (_, terminal) = collect_job_events(&mut sidecar, &request.job_id);
    let Event::Error(error) = terminal else {
        panic!("expected error, got {terminal:?}");
    };
    assert_eq!(error.code, ErrorCode::InferenceFailed);
    assert_eq!(error.stage, "load_model");
    assert!(error.message.contains("corrupt or incompatible"));
    assert_eq!(sidecar.finish().code(), Some(2));
}

#[cfg(feature = "lux3d")]
#[test]
fn corrupt_triposg_gguf_is_a_load_error() {
    let directory = TempDir::new();
    let source = directory.join("source.png");
    write_source(&source, true);
    let model = directory.join("corrupt.gguf");
    fs::write(&model, b"not gguf").unwrap();
    let request = RunRequest {
        protocol: PROTOCOL_VERSION,
        job_id: "job-reconstruct".into(),
        op: Operation::Reconstruct,
        input: Input {
            image: source.to_string_lossy().into_owned(),
        },
        models: Models {
            birefnet: None,
            triposg: Some(model.to_string_lossy().into_owned()),
        },
        params: Params::default(),
        output: Output {
            image: None,
            mesh: Some(
                directory
                    .join("mesh.stl.partial")
                    .to_string_lossy()
                    .into_owned(),
            ),
        },
    };
    let (mut sidecar, _) = Sidecar::start();
    sidecar.send(&Request::Run(request.clone()));
    let (_, terminal) = collect_job_events(&mut sidecar, &request.job_id);
    let Event::Error(error) = terminal else {
        panic!("expected error, got {terminal:?}");
    };
    assert_eq!(error.code, ErrorCode::InferenceFailed);
    assert_eq!(error.stage, "load_model");
    assert!(error.message.contains("corrupt or incompatible"));
    assert_eq!(sidecar.finish().code(), Some(2));
}
