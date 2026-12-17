use lumislice_gen::{inspect_artifact, verify_done, ArtifactLimits, Sidecar, SidecarConfig};
use lumislice_gen_protocol::{
    ArtifactKind, CapabilitiesRequest, DoneEvent, ErrorCode, Event, Input, MockScenario, Models,
    Operation, Output, Params, Request, RunRequest, MAX_LINE_BYTES, PROTOCOL_VERSION,
};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::time::Instant;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "lumislice-gen-process-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_png(path: &Path) {
    let file = File::create(path).unwrap();
    let mut encoder = png::Encoder::new(file, 1, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[255, 255, 255, 255]).unwrap();
}

fn run_request(directory: &Path, job_id: &str, op: Operation) -> RunRequest {
    let input = directory.join("source.png");
    if !input.exists() {
        write_png(&input);
    }
    let birefnet = directory.join("birefnet.safetensors");
    let triposg = directory.join("triposg.gguf");
    if !birefnet.exists() {
        fs::write(&birefnet, b"mock model").unwrap();
    }
    if !triposg.exists() {
        fs::write(&triposg, b"mock model").unwrap();
    }
    RunRequest {
        protocol: PROTOCOL_VERSION,
        job_id: job_id.into(),
        op,
        input: Input {
            image: input.to_string_lossy().into_owned(),
        },
        models: Models {
            birefnet: (op == Operation::Segment).then(|| birefnet.to_string_lossy().into_owned()),
            triposg: (op == Operation::Reconstruct).then(|| triposg.to_string_lossy().into_owned()),
        },
        params: Params {
            mock_delay_ms: Some(0),
            ..Params::default()
        },
        output: match op {
            Operation::Segment => Output {
                image: Some(
                    directory
                        .join("matte.png.partial")
                        .to_string_lossy()
                        .into_owned(),
                ),
                mesh: None,
            },
            Operation::Reconstruct => Output {
                image: None,
                mesh: Some(
                    directory
                        .join("mesh.stl.partial")
                        .to_string_lossy()
                        .into_owned(),
                ),
            },
        },
    }
}

fn config(program: PathBuf) -> SidecarConfig {
    SidecarConfig::explicit(program)
        .heartbeat(Duration::from_secs(4))
        .cancel_grace(Duration::from_secs(2))
}

fn spawn_mock() -> Sidecar {
    let mut sidecar =
        Sidecar::spawn(config(PathBuf::from(env!("CARGO_BIN_EXE_lumislice-gen")))).unwrap();
    assert!(matches!(sidecar.next_event().unwrap(), Event::Ready(_)));
    sidecar
}

fn fixture_config(mode: &str) -> SidecarConfig {
    let directory = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned();
    let mut search_directories = vec![directory.clone()];
    if directory.file_name().is_some_and(|name| name == "out") {
        let package_build_dir = directory.parent().and_then(Path::parent).unwrap();
        search_directories.extend(
            fs::read_dir(package_build_dir)
                .unwrap()
                .filter_map(Result::ok)
                .map(|entry| entry.path().join("out"))
                .filter(|path| path.is_dir()),
        );
    }
    let mut candidates: Vec<_> = search_directories
        .into_iter()
        .flat_map(|directory| fs::read_dir(directory).unwrap())
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("fixture_sidecar-")
                && match entry.path().extension() {
                    None => true,
                    Some(extension) => cfg!(windows) && extension == "exe",
                }
        })
        .map(|entry| entry.path())
        .collect();
    candidates.sort_by_key(|path| {
        fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .unwrap_or(UNIX_EPOCH)
    });
    let program = candidates.pop().expect("fixture_sidecar test executable");
    let mut config = config(program);
    config.args = vec![mode.into()];
    config
}

fn spawn_fixture(mode: &str) -> Sidecar {
    let mut sidecar = Sidecar::spawn(fixture_config(mode)).unwrap();
    assert!(matches!(sidecar.next_event().unwrap(), Event::Ready(_)));
    sidecar
}

#[test]
fn capabilities_reconstruct_and_artifact_verification() {
    let directory = TempDir::new();
    let mut sidecar = spawn_mock();
    sidecar
        .send(&Request::Capabilities(CapabilitiesRequest {
            protocol: PROTOCOL_VERSION,
        }))
        .unwrap();
    let Event::Capabilities(capabilities) = sidecar.next_event().unwrap() else {
        panic!("expected capabilities")
    };
    assert_eq!(capabilities.backend, "mock");
    assert_eq!(capabilities.operations, Operation::ALL);

    let run = run_request(directory.path(), "local-42", Operation::Reconstruct);
    sidecar.send(&Request::Run(run.clone())).unwrap();
    let mut stages = Vec::new();
    let mut warnings = 0;
    let done = loop {
        match sidecar.next_event().unwrap() {
            Event::Progress(progress) => stages.push(progress.stage),
            Event::Warning(warning) => {
                assert_eq!(warning.code, "mesh_simplified");
                warnings += 1;
            }
            Event::Done(done) => break done,
            event => panic!("unexpected event: {event:?}"),
        }
    };
    assert_eq!(stages, ["decode", "reconstruct", "export"]);
    assert_eq!(warnings, 1);
    verify_done(&run, &done, ArtifactLimits::default()).unwrap();
    let artifact = &done.artifacts[0];
    assert_eq!(artifact.kind, ArtifactKind::Stl);
    assert_eq!(artifact.bytes, 684);
    assert!(!Path::new(run.output_partial()).exists());
    let mesh = stl_io::read_stl(&mut BufReader::new(File::open(&artifact.path).unwrap())).unwrap();
    assert_eq!(mesh.faces.len(), 12);
    assert_eq!(sidecar.wait().unwrap().code(), Some(0));

    let mut bad_hash: DoneEvent = done.clone();
    bad_hash.artifacts[0].sha256 = "0".repeat(64);
    assert_eq!(
        verify_done(&run, &bad_hash, ArtifactLimits::default())
            .unwrap_err()
            .code,
        ErrorCode::ArtifactInvalid
    );
    let mut bad_path = done;
    bad_path.artifacts[0].path = directory
        .path()
        .join("unexpected.stl")
        .to_string_lossy()
        .into_owned();
    assert!(verify_done(&run, &bad_path, ArtifactLimits::default()).is_err());
}

#[test]
fn segment_publishes_decodable_png() {
    let directory = TempDir::new();
    let run = run_request(directory.path(), "segment-1", Operation::Segment);
    let mut sidecar = spawn_mock();
    sidecar.send(&Request::Run(run.clone())).unwrap();
    let done = loop {
        if let Event::Done(done) = sidecar.next_event().unwrap() {
            break done;
        }
    };
    let artifact = &done.artifacts[0];
    assert_eq!(artifact.kind, ArtifactKind::Png);
    inspect_artifact(
        Path::new(&artifact.path),
        ArtifactKind::Png,
        ArtifactLimits::default(),
    )
    .unwrap();
    assert_eq!(sidecar.wait().unwrap().code(), Some(0));
}

#[test]
fn structured_mock_errors_have_stable_codes_and_exit_two() {
    let scenarios = [
        (MockScenario::ModelMissing, ErrorCode::ModelMissing),
        (MockScenario::InvalidImage, ErrorCode::InvalidImage),
        (
            MockScenario::BackendUnavailable,
            ErrorCode::BackendUnavailable,
        ),
        (MockScenario::OutOfMemory, ErrorCode::OutOfMemory),
        (MockScenario::InferenceFailed, ErrorCode::InferenceFailed),
        (MockScenario::ArtifactInvalid, ErrorCode::ArtifactInvalid),
    ];
    for (index, (scenario, expected)) in scenarios.into_iter().enumerate() {
        let directory = TempDir::new();
        let mut run = run_request(
            directory.path(),
            &format!("error-{index}"),
            Operation::Reconstruct,
        );
        run.params.mock_scenario = scenario;
        let mut sidecar = spawn_mock();
        sidecar.send(&Request::Run(run.clone())).unwrap();
        let terminal = loop {
            let event = sidecar.next_event().unwrap();
            if event.is_terminal() {
                break event;
            }
        };
        let Event::Error(error) = terminal else {
            panic!("expected error for {expected:?}")
        };
        assert_eq!(error.code, expected);
        assert_eq!(sidecar.wait().unwrap().code(), Some(2));
        assert!(!Path::new(run.output_partial()).exists());
        assert!(!Path::new(&run.output_final().unwrap()).exists());
    }
}

#[test]
fn missing_model_and_corrupt_image_are_detected() {
    let directory = TempDir::new();
    let mut missing = run_request(directory.path(), "missing", Operation::Reconstruct);
    missing.models.triposg = Some(
        directory
            .path()
            .join("absent.gguf")
            .to_string_lossy()
            .into_owned(),
    );
    let mut sidecar = spawn_mock();
    sidecar.send(&Request::Run(missing)).unwrap();
    let terminal = loop {
        let event = sidecar.next_event().unwrap();
        if event.is_terminal() {
            break event;
        }
    };
    assert!(matches!(terminal, Event::Error(ref error) if error.code == ErrorCode::ModelMissing));
    assert_eq!(sidecar.wait().unwrap().code(), Some(2));

    let corrupt = run_request(directory.path(), "corrupt", Operation::Reconstruct);
    fs::write(&corrupt.input.image, b"not png").unwrap();
    let mut sidecar = spawn_mock();
    sidecar.send(&Request::Run(corrupt)).unwrap();
    let terminal = loop {
        let event = sidecar.next_event().unwrap();
        if event.is_terminal() {
            break event;
        }
    };
    assert!(matches!(terminal, Event::Error(ref error) if error.code == ErrorCode::InvalidImage));
    assert_eq!(sidecar.wait().unwrap().code(), Some(2));
}

#[test]
fn cancellation_and_done_race_are_deterministic() {
    let directory = TempDir::new();
    let mut run = run_request(directory.path(), "cancel-me", Operation::Reconstruct);
    run.params.mock_delay_ms = Some(500);
    let mut sidecar = spawn_mock();
    sidecar.send(&Request::Run(run.clone())).unwrap();
    assert!(matches!(sidecar.next_event().unwrap(), Event::Progress(_)));
    sidecar
        .send(&Request::Cancel(lumislice_gen_protocol::CancelRequest {
            protocol: PROTOCOL_VERSION,
            job_id: "stale-cancel".into(),
        }))
        .unwrap();
    let terminal = sidecar.cancel_and_wait("cancel-me").unwrap();
    assert!(matches!(terminal, Event::Error(ref error) if error.code == ErrorCode::Cancelled));
    assert!(!Path::new(run.output_partial()).exists());

    let mut completed = run_request(directory.path(), "done-race", Operation::Reconstruct);
    completed.params.mock_delay_ms = Some(0);
    let mut sidecar = spawn_mock();
    sidecar.send(&Request::Run(completed)).unwrap();
    loop {
        if sidecar.next_event().unwrap().is_terminal() {
            break;
        }
    }
    assert!(matches!(
        sidecar.cancel_and_wait("done-race").unwrap(),
        Event::Done(_)
    ));
    assert_eq!(sidecar.wait().unwrap().code(), Some(0));
}

#[test]
fn unresponsive_cancellation_kills_after_grace() {
    let directory = TempDir::new();
    let run = run_request(directory.path(), "ignore-cancel", Operation::Reconstruct);
    let mut config = fixture_config("ignore-cancel");
    config.cancel_grace = Duration::from_millis(50);
    let mut sidecar = Sidecar::spawn(config).unwrap();
    assert!(matches!(sidecar.next_event().unwrap(), Event::Ready(_)));
    sidecar.send(&Request::Run(run)).unwrap();
    let error = sidecar.cancel_and_wait("ignore-cancel").unwrap_err();
    assert_eq!(error.code, ErrorCode::Cancelled);
}

#[test]
fn simulated_crash_and_fixture_eof_map_to_sidecar_crashed() {
    let directory = TempDir::new();
    let mut run = run_request(directory.path(), "crash", Operation::Reconstruct);
    run.params.mock_scenario = MockScenario::Crash;
    let mut sidecar = spawn_mock();
    sidecar.send(&Request::Run(run)).unwrap();
    assert!(matches!(sidecar.next_event().unwrap(), Event::Progress(_)));
    assert_eq!(
        sidecar.next_event().unwrap_err().code,
        ErrorCode::SidecarCrashed
    );

    let directory = TempDir::new();
    let run = run_request(directory.path(), "eof", Operation::Reconstruct);
    let mut sidecar = spawn_fixture("eof");
    sidecar.send(&Request::Run(run)).unwrap();
    assert_eq!(
        sidecar.next_event().unwrap_err().code,
        ErrorCode::SidecarCrashed
    );
}

#[test]
fn fragmented_events_and_stale_ids_are_handled() {
    let directory = TempDir::new();
    let run = run_request(directory.path(), "fragmented", Operation::Reconstruct);
    let mut sidecar = spawn_fixture("fragmented");
    sidecar.send(&Request::Run(run)).unwrap();
    assert!(matches!(sidecar.next_event().unwrap(), Event::Error(_)));
    assert_eq!(sidecar.wait().unwrap().code(), Some(2));

    let run = run_request(directory.path(), "current", Operation::Reconstruct);
    let mut sidecar = spawn_fixture("stale");
    sidecar.send(&Request::Run(run)).unwrap();
    let Event::Progress(progress) = sidecar.next_event().unwrap() else {
        panic!("expected current progress")
    };
    assert_eq!(progress.job_id, "current");
    assert_eq!(progress.seq, 1);
    assert!(matches!(sidecar.next_event().unwrap(), Event::Error(_)));
    assert_eq!(sidecar.wait().unwrap().code(), Some(2));
}

#[test]
fn malformed_oversized_and_duplicate_events_are_rejected() {
    for mode in ["malformed-event", "oversized-event"] {
        let directory = TempDir::new();
        let run = run_request(directory.path(), "bad-output", Operation::Reconstruct);
        let mut sidecar = spawn_fixture(mode);
        sidecar.send(&Request::Run(run)).unwrap();
        assert_eq!(
            sidecar.next_event().unwrap_err().code,
            ErrorCode::SidecarCrashed,
            "{mode}"
        );
    }

    let directory = TempDir::new();
    let run = run_request(directory.path(), "duplicate", Operation::Reconstruct);
    let mut sidecar = spawn_fixture("duplicate");
    sidecar.send(&Request::Run(run)).unwrap();
    assert!(matches!(sidecar.next_event().unwrap(), Event::Error(_)));
    assert_eq!(sidecar.wait().unwrap_err().code, ErrorCode::InvalidRequest);
}

#[test]
fn malformed_and_oversized_requests_exit_four() {
    for payload in [b"{not-json}\n".to_vec(), {
        let mut payload = vec![b'x'; MAX_LINE_BYTES + 1];
        payload.push(b'\n');
        payload
    }] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_lumislice-gen"))
            .arg("--stdio")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        assert!(line.contains("\"type\":\"ready\""));
        line.clear();
        child.stdin.take().unwrap().write_all(&payload).unwrap();
        stdout.read_line(&mut line).unwrap();
        assert!(line.contains("\"type\":\"error\""));
        assert!(line.contains("\"code\":\"invalid_request\""));
        assert_eq!(child.wait().unwrap().code(), Some(4));
    }
}

#[test]
fn cli_usage_exit_codes() {
    let status = Command::new(env!("CARGO_BIN_EXE_lumislice-gen"))
        .arg("--help")
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(0));
    let status = Command::new(env!("CARGO_BIN_EXE_lumislice-gen"))
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(4));
}

#[cfg(unix)]
#[test]
fn drop_kills_sidecar_process_group_and_grandchildren() {
    let sidecar = spawn_fixture("orphan");
    let parent = sidecar.id();
    let deadline = Instant::now() + Duration::from_secs(2);
    let grandchild = loop {
        let stderr = sidecar.stderr();
        if let Some(line) = stderr.lines().find(|line| line.starts_with("grandchild=")) {
            break line["grandchild=".len()..].parse::<u32>().unwrap();
        }
        assert!(
            Instant::now() < deadline,
            "grandchild was not started: {stderr}"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    drop(sidecar);

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let parent_alive = unsafe { libc::kill(parent as i32, 0) } == 0;
        let grandchild_alive = unsafe { libc::kill(grandchild as i32, 0) } == 0;
        if !parent_alive && !grandchild_alive {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "orphans survived: {parent}, {grandchild}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
