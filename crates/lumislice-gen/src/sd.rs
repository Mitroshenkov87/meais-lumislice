use crate::artifact::{atomic_replace, inspect_artifact, ArtifactLimits};
use crate::pins::PROMPT_PREFIX;
use crate::supervisor::ProcessCleanup;
use lumislice_gen_protocol::{Artifact, ArtifactKind, ErrorCode, ProtocolError};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const MAX_PROMPT_BYTES: usize = 16 * 1024;
const DEFAULT_LOG_LIMIT: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SdModels {
    pub diffusion_model: PathBuf,
    pub llm: PathBuf,
    pub vae: PathBuf,
}

#[derive(Clone)]
pub struct SdRequest {
    pub models: SdModels,
    pub prompt: String,
    pub seed: u64,
    pub output: PathBuf,
}

impl fmt::Debug for SdRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SdRequest")
            .field("models", &self.models)
            .field("prompt", &"<redacted>")
            .field("seed", &self.seed)
            .field("output", &self.output)
            .finish()
    }
}

impl SdRequest {
    pub fn wrapped_prompt(&self) -> Result<String, SdError> {
        let prompt = self.prompt.trim();
        if prompt.is_empty() || prompt.len() > MAX_PROMPT_BYTES || prompt.contains('\0') {
            return Err(SdError::new(
                ErrorCode::InvalidRequest,
                "prompt must contain 1..=16384 bytes and no NUL",
            ));
        }
        Ok(format!("{PROMPT_PREFIX}, {prompt}"))
    }

    fn partial_output(&self) -> Result<PathBuf, SdError> {
        if !self.output.is_absolute()
            || self.output.extension() != Some(OsStr::new("png"))
            || self.output.file_name().is_none()
        {
            return Err(SdError::new(
                ErrorCode::InvalidRequest,
                "sd output must be an absolute .png path",
            ));
        }
        let parent = self.output.parent().ok_or_else(|| {
            SdError::new(
                ErrorCode::InvalidRequest,
                "sd output has no parent directory",
            )
        })?;
        match fs::symlink_metadata(parent) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            _ => {
                return Err(SdError::new(
                    ErrorCode::InvalidRequest,
                    "sd output parent must be a real directory",
                ))
            }
        }
        let mut partial = self.output.as_os_str().to_owned();
        partial.push(".partial");
        Ok(PathBuf::from(partial))
    }

    fn staging_output(&self) -> Result<PathBuf, SdError> {
        let stem = self
            .output
            .file_stem()
            .ok_or_else(|| SdError::new(ErrorCode::InvalidRequest, "sd output has no file stem"))?;
        let mut staging = stem.to_os_string();
        staging.push(".partial.png");
        Ok(self.output.with_file_name(staging))
    }

    fn validate(&self) -> Result<PathBuf, SdError> {
        for path in [
            &self.models.diffusion_model,
            &self.models.llm,
            &self.models.vae,
        ] {
            validate_model(path)?;
        }
        self.wrapped_prompt()?;
        self.partial_output()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdError {
    pub code: ErrorCode,
    pub message: String,
    pub diagnostics: String,
}

impl SdError {
    fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            diagnostics: String::new(),
        }
    }

    fn with_diagnostics(mut self, diagnostics: String) -> Self {
        self.diagnostics = diagnostics;
        self
    }
}

impl fmt::Display for SdError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for SdError {}

impl From<ProtocolError> for SdError {
    fn from(error: ProtocolError) -> Self {
        Self::new(error.code, error.message)
    }
}

#[derive(Debug, Clone)]
pub struct SdCli {
    program: PathBuf,
    working_dir: PathBuf,
    log_limit: usize,
    poll_interval: Duration,
}

impl SdCli {
    pub fn installed() -> io::Result<Self> {
        let current = std::env::current_exe()?;
        let directory = current.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "current executable has no parent")
        })?;
        Ok(Self::new(
            directory.join(format!("sd-cli{}", std::env::consts::EXE_SUFFIX)),
        ))
    }

    #[cfg(any(test, debug_assertions))]
    pub fn explicit(program: impl Into<PathBuf>) -> Self {
        Self::new(program.into())
    }

    fn new(program: PathBuf) -> Self {
        Self {
            program,
            working_dir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            log_limit: DEFAULT_LOG_LIMIT,
            poll_interval: Duration::from_millis(10),
        }
    }

    pub fn working_dir(mut self, directory: impl Into<PathBuf>) -> Self {
        self.working_dir = directory.into();
        self
    }

    pub fn log_limit(mut self, limit: usize) -> Self {
        self.log_limit = limit;
        self
    }

    pub fn poll_interval(mut self, interval: Duration) -> Self {
        self.poll_interval = interval;
        self
    }

    pub fn arguments(request: &SdRequest) -> Result<Vec<OsString>, SdError> {
        request.validate()?;
        let staging = request.staging_output()?;
        let prompt = request.wrapped_prompt()?;
        Ok(vec![
            OsString::from("--diffusion-model"),
            request.models.diffusion_model.as_os_str().to_owned(),
            OsString::from("--vae"),
            request.models.vae.as_os_str().to_owned(),
            OsString::from("--llm"),
            request.models.llm.as_os_str().to_owned(),
            OsString::from("-p"),
            OsString::from(prompt),
            OsString::from("--cfg-scale"),
            OsString::from("1.0"),
            OsString::from("--steps"),
            OsString::from("8"),
            OsString::from("-W"),
            OsString::from("1024"),
            OsString::from("-H"),
            OsString::from("1024"),
            OsString::from("-s"),
            OsString::from(request.seed.to_string()),
            OsString::from("--offload-to-cpu"),
            OsString::from("-v"),
            OsString::from("-o"),
            staging.as_os_str().to_owned(),
        ])
    }

    pub fn run(&self, request: &SdRequest, cancel: &AtomicBool) -> Result<Artifact, SdError> {
        if self.log_limit > 1024 * 1024 || self.poll_interval.is_zero() {
            return Err(SdError::new(
                ErrorCode::InvalidRequest,
                "invalid sd log limit or polling interval",
            ));
        }
        if cancel.load(Ordering::Acquire) {
            return Err(SdError::new(
                ErrorCode::Cancelled,
                "text-to-image cancelled",
            ));
        }
        let args = Self::arguments(request)?;
        let partial = request.partial_output()?;
        let staging = request.staging_output()?;
        remove_stale_output(&partial)?;
        remove_stale_output(&staging)?;

        let mut command = Command::new(&self.program);
        command
            .args(&args)
            .current_dir(&self.working_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .env("HF_DATASETS_OFFLINE", "1")
            .env_remove("HF_TOKEN")
            .env_remove("HF_HUB_TOKEN")
            .env_remove("HUGGING_FACE_HUB_TOKEN")
            .env_remove("HUGGINGFACE_TOKEN");
        let cleanup = ProcessCleanup::configure(&mut command).map_err(|error| {
            SdError::new(
                ErrorCode::SidecarCrashed,
                format!("cannot configure sd process cleanup: {error}"),
            )
        })?;
        #[cfg(unix)]
        let mut cleanup = cleanup;
        let mut child = command.spawn().map_err(|error| {
            SdError::new(
                ErrorCode::SidecarCrashed,
                format!("cannot spawn sd-cli: {error}"),
            )
        })?;
        #[cfg(unix)]
        cleanup.set_pid(child.id());
        if let Err(error) = cleanup.attach(&child) {
            cleanup.kill();
            let _ = child.kill();
            let _ = child.wait();
            return Err(SdError::new(
                ErrorCode::SidecarCrashed,
                format!("cannot attach sd-cli to process cleanup: {error}"),
            ));
        }
        let mut process = SdProcess { child, cleanup };
        let stdout =
            process.child.stdout.take().ok_or_else(|| {
                SdError::new(ErrorCode::SidecarCrashed, "sd stdout was not piped")
            })?;
        let stderr =
            process.child.stderr.take().ok_or_else(|| {
                SdError::new(ErrorCode::SidecarCrashed, "sd stderr was not piped")
            })?;
        let stdout_log = BoundedLog::spawn(stdout, self.log_limit);
        let stderr_log = BoundedLog::spawn(stderr, self.log_limit);
        let status = loop {
            if cancel.load(Ordering::Acquire) {
                process.kill();
                break None;
            }
            match process.child.try_wait() {
                Ok(Some(status)) => {
                    process.cleanup.kill();
                    break Some(status);
                }
                Ok(None) => thread::sleep(self.poll_interval),
                Err(error) => {
                    process.kill();
                    let diagnostics = stderr_log.finish();
                    return Err(SdError::new(
                        ErrorCode::SidecarCrashed,
                        format!("cannot query sd-cli exit: {error}"),
                    )
                    .with_diagnostics(redact_diagnostics(diagnostics, request)));
                }
            }
        };
        let stdout_diagnostics = stdout_log.finish();
        let stderr_diagnostics = redact_diagnostics(stderr_log.finish(), request);
        let _ = stdout_diagnostics;
        let Some(status) = status else {
            let _ = fs::remove_file(&partial);
            let _ = fs::remove_file(&staging);
            return Err(
                SdError::new(ErrorCode::Cancelled, "text-to-image cancelled")
                    .with_diagnostics(stderr_diagnostics),
            );
        };
        if !status.success() {
            let _ = fs::remove_file(&partial);
            let _ = fs::remove_file(&staging);
            return Err(crash(status).with_diagnostics(stderr_diagnostics));
        }
        if let Err(error) = fs::rename(&staging, &partial) {
            let _ = fs::remove_file(&partial);
            let _ = fs::remove_file(&staging);
            return Err(SdError::new(
                ErrorCode::ArtifactInvalid,
                format!("sd-cli did not produce the expected PNG: {error}"),
            )
            .with_diagnostics(stderr_diagnostics));
        }
        match publish_png(&partial, &request.output) {
            Ok(artifact) => Ok(artifact),
            Err(error) => {
                let _ = fs::remove_file(&partial);
                Err(SdError::from(error).with_diagnostics(stderr_diagnostics))
            }
        }
    }
}

fn remove_stale_output(path: &Path) -> Result<(), SdError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() && !metadata.file_type().is_symlink() => {
            fs::remove_file(path).map_err(|error| {
                SdError::new(
                    ErrorCode::Internal,
                    format!("cannot remove stale sd output: {error}"),
                )
            })
        }
        Ok(_) => Err(SdError::new(
            ErrorCode::ArtifactInvalid,
            "sd partial output is not a regular non-symlink file",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(SdError::new(
            ErrorCode::Internal,
            format!("cannot inspect stale sd output: {error}"),
        )),
    }
}

fn validate_model(path: &Path) -> Result<(), SdError> {
    match fs::symlink_metadata(path) {
        Ok(metadata)
            if path.is_absolute()
                && metadata.file_type().is_file()
                && !metadata.file_type().is_symlink() =>
        {
            Ok(())
        }
        _ => Err(SdError::new(
            ErrorCode::ModelMissing,
            "sd model must be an absolute path to a regular non-symlink file",
        )),
    }
}

fn publish_png(partial: &Path, final_path: &Path) -> Result<Artifact, ProtocolError> {
    let mut artifact = inspect_artifact(partial, ArtifactKind::Png, ArtifactLimits::default())?;
    let image = image::ImageReader::open(partial)
        .and_then(|reader| reader.with_guessed_format())
        .map_err(|error| {
            ProtocolError::new(
                ErrorCode::ArtifactInvalid,
                format!("cannot read sd PNG: {error}"),
            )
        })?
        .decode()
        .map_err(|error| {
            ProtocolError::new(
                ErrorCode::ArtifactInvalid,
                format!("cannot decode sd PNG: {error}"),
            )
        })?;
    if image.width() != 1024 || image.height() != 1024 {
        return Err(ProtocolError::new(
            ErrorCode::ArtifactInvalid,
            "sd output must be exactly 1024x1024 pixels",
        ));
    }
    atomic_replace(partial, final_path)?;
    artifact.path = final_path.to_string_lossy().into_owned();
    Ok(artifact)
}

pub(crate) fn validate_cached_sd_png(path: &Path) -> Result<(), ProtocolError> {
    let image = image::ImageReader::open(path)
        .and_then(|reader| reader.with_guessed_format())
        .map_err(|error| {
            ProtocolError::new(
                ErrorCode::ArtifactInvalid,
                format!("cannot read cached sd PNG: {error}"),
            )
        })?
        .decode()
        .map_err(|error| {
            ProtocolError::new(
                ErrorCode::ArtifactInvalid,
                format!("cannot decode cached sd PNG: {error}"),
            )
        })?;
    if image.width() == 1024 && image.height() == 1024 {
        Ok(())
    } else {
        Err(ProtocolError::new(
            ErrorCode::ArtifactInvalid,
            "cached sd output has unexpected dimensions",
        ))
    }
}

fn crash(status: ExitStatus) -> SdError {
    SdError::new(
        ErrorCode::SidecarCrashed,
        format!("sd-cli exited before producing a valid result ({status})"),
    )
}

fn redact_diagnostics(mut diagnostics: String, request: &SdRequest) -> String {
    if let Ok(wrapped) = request.wrapped_prompt() {
        diagnostics = diagnostics.replace(&wrapped, "<prompt redacted>");
    }
    let prompt = request.prompt.trim();
    if !prompt.is_empty() {
        diagnostics = diagnostics.replace(prompt, "<prompt redacted>");
    }
    diagnostics
        .chars()
        .map(|character| {
            if character == '\n' || character == '\t' || !character.is_control() {
                character
            } else {
                ' '
            }
        })
        .collect()
}

struct SdProcess {
    child: Child,
    cleanup: ProcessCleanup,
}

impl SdProcess {
    fn kill(&mut self) {
        self.cleanup.kill();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for SdProcess {
    fn drop(&mut self) {
        match self.child.try_wait() {
            Ok(Some(_)) => {}
            _ => self.kill(),
        }
    }
}

#[derive(Debug, Default)]
struct LogBuffer {
    bytes: Vec<u8>,
    truncated: bool,
}

struct BoundedLog {
    buffer: Arc<Mutex<LogBuffer>>,
    reader: Option<thread::JoinHandle<()>>,
}

impl BoundedLog {
    fn spawn(reader: impl Read + Send + 'static, limit: usize) -> Self {
        let buffer = Arc::new(Mutex::new(LogBuffer::default()));
        let writer = Arc::clone(&buffer);
        let reader = thread::Builder::new()
            .name("lumislice-sd-log".into())
            .spawn(move || read_bounded(reader, writer, limit))
            .ok();
        Self { buffer, reader }
    }

    fn finish(mut self) -> String {
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        let buffer = self
            .buffer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut text = String::from_utf8_lossy(&buffer.bytes).into_owned();
        if buffer.truncated {
            text.push_str("\n[log truncated]");
        }
        text
    }
}

fn read_bounded(mut reader: impl Read, buffer: Arc<Mutex<LogBuffer>>, limit: usize) {
    let mut chunk = [0_u8; 8192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(count) => {
                let mut buffer = buffer
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let remaining = limit.saturating_sub(buffer.bytes.len());
                buffer
                    .bytes
                    .extend_from_slice(&chunk[..count.min(remaining)]);
                buffer.truncated |= count > remaining;
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Fixture {
        directory: PathBuf,
        request: SdRequest,
    }

    impl Fixture {
        fn new() -> Self {
            let directory = std::env::temp_dir().join(format!(
                "lumislice-sd-test-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&directory).unwrap();
            let mut models = Vec::new();
            for name in ["z.gguf", "qwen.gguf", "vae.safetensors"] {
                let path = directory.join(name);
                fs::write(&path, b"verified by MDL").unwrap();
                models.push(path);
            }
            let request = SdRequest {
                models: SdModels {
                    diffusion_model: models[0].clone(),
                    llm: models[1].clone(),
                    vae: models[2].clone(),
                },
                prompt: "a small dragon".into(),
                seed: 42,
                output: directory.join("source.png"),
            };
            Self { directory, request }
        }

        fn script(&self, body: &str) -> SdCli {
            let path = self.directory.join("mock-sd.sh");
            fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o700);
            fs::set_permissions(&path, permissions).unwrap();
            SdCli::explicit(path)
                .working_dir(&self.directory)
                .poll_interval(Duration::from_millis(2))
        }

        fn valid_png(&self) {
            RgbaImage::from_pixel(1024, 1024, Rgba([255, 255, 255, 255]))
                .save(self.directory.join("valid.png"))
                .unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    fn output_copy_body() -> String {
        r#"printf '%s\n' "$@" > argv.txt
printf 'offline=%s token=%s\n' "$HF_HUB_OFFLINE" "${HF_TOKEN-unset}" > environment.txt
out=
while [ "$#" -gt 0 ]; do
  if [ "$1" = -o ]; then out=$2; shift 2; else shift; fi
done
cp valid.png "$out""#
            .into()
    }

    #[test]
    fn exact_arguments_offline_environment_and_atomic_png() {
        let fixture = Fixture::new();
        fixture.valid_png();
        let cli = fixture.script(&output_copy_body());
        let artifact = cli.run(&fixture.request, &AtomicBool::new(false)).unwrap();
        let args: Vec<String> = fs::read_to_string(fixture.directory.join("argv.txt"))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        let expected = SdCli::arguments(&fixture.request)
            .unwrap()
            .into_iter()
            .map(|arg| arg.into_string().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(args, expected);
        assert_eq!(args[9], "1.0");
        assert_eq!(args[11], "8");
        assert_eq!(args[13..18], ["1024", "-H", "1024", "-s", "42"]);
        assert!(args.contains(&"--offload-to-cpu".into()));
        assert!(args.last().unwrap().ends_with("source.partial.png"));
        assert_eq!(args[7], format!("{PROMPT_PREFIX}, a small dragon"));
        assert!(
            fs::read_to_string(fixture.directory.join("environment.txt"))
                .unwrap()
                .contains("offline=1")
        );
        assert_eq!(Path::new(&artifact.path), fixture.request.output);
        assert!(!fixture.directory.join("source.png.partial").exists());
    }

    #[test]
    fn missing_output_is_an_artifact_error() {
        let fixture = Fixture::new();
        let cli = fixture.script("exit 0");
        let error = cli
            .run(&fixture.request, &AtomicBool::new(false))
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::ArtifactInvalid);
        assert!(!fixture.request.output.exists());
    }

    #[test]
    fn malformed_output_is_not_published() {
        let fixture = Fixture::new();
        let cli = fixture.script(
            r#"out=
while [ "$#" -gt 0 ]; do
  if [ "$1" = -o ]; then out=$2; shift 2; else shift; fi
done
printf 'not a png' > "$out""#,
        );
        let error = cli
            .run(&fixture.request, &AtomicBool::new(false))
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::ArtifactInvalid);
        assert!(!fixture.request.output.exists());
        assert!(!fixture.directory.join("source.png.partial").exists());
    }

    #[test]
    fn nonzero_exit_is_a_bounded_sanitized_crash() {
        let fixture = Fixture::new();
        let cli = fixture.script(
            "printf 'secret prompt: a small dragon\\n' >&2\nhead -c 131072 /dev/zero | tr '\\0' x >&2\nexit 17",
        )
        .log_limit(128);
        let error = cli
            .run(&fixture.request, &AtomicBool::new(false))
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::SidecarCrashed);
        assert!(error.message.contains("17"));
        assert!(error.diagnostics.len() < 256);
        assert!(!error.diagnostics.contains("a small dragon"));
        assert!(error.diagnostics.contains("[log truncated]"));
    }

    #[test]
    fn cancellation_kills_the_process_tree() {
        let fixture = Fixture::new();
        let cli = fixture.script("sleep 60 &\necho $! > child.pid\nwait");
        let cancel = Arc::new(AtomicBool::new(false));
        let trigger = Arc::clone(&cancel);
        let thread = thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            trigger.store(true, Ordering::Release);
        });
        let error = cli.run(&fixture.request, &cancel).unwrap_err();
        thread.join().unwrap();
        assert_eq!(error.code, ErrorCode::Cancelled);
        let pid = fs::read_to_string(fixture.directory.join("child.pid"))
            .unwrap()
            .trim()
            .parse::<i32>()
            .unwrap();
        for _ in 0..50 {
            if unsafe { libc::kill(pid, 0) } != 0 {
                return;
            }
            thread::sleep(Duration::from_millis(2));
        }
        panic!("mock sd child survived cancellation");
    }

    #[test]
    fn debug_output_and_errors_redact_prompt() {
        let fixture = Fixture::new();
        assert!(!format!("{:?}", fixture.request).contains("a small dragon"));
        let error =
            crash(std::process::Command::new("/bin/false").status().unwrap()).with_diagnostics(
                redact_diagnostics("a small dragon".into(), &fixture.request),
            );
        assert!(!error.to_string().contains("a small dragon"));
        assert!(!error.diagnostics.contains("a small dragon"));
    }
}
