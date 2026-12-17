//! Versioned JSON-lines contracts for Lumislice generation sidecars.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;
use thiserror::Error;

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
pub const MAX_JOB_ID_BYTES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Segment,
    Reconstruct,
}

impl Operation {
    pub const ALL: [Self; 2] = [Self::Segment, Self::Reconstruct];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Segment => "segment",
            Self::Reconstruct => "reconstruct",
        }
    }
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    UnsupportedProtocol,
    ModelMissing,
    InvalidImage,
    BackendUnavailable,
    OutOfMemory,
    InferenceFailed,
    ArtifactInvalid,
    SidecarCrashed,
    Cancelled,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{code:?}: {message}")]
pub struct ProtocolError {
    pub code: ErrorCode,
    pub message: String,
}

impl ProtocolError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidRequest, message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilitiesRequest {
    pub protocol: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunRequest {
    pub protocol: u32,
    pub job_id: String,
    pub op: Operation,
    pub input: Input,
    pub models: Models,
    pub params: Params,
    pub output: Output,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelRequest {
    pub protocol: u32,
    pub job_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Capabilities(CapabilitiesRequest),
    Run(RunRequest),
    Cancel(CancelRequest),
}

impl Request {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::Capabilities(request) => validate_protocol(request.protocol),
            Self::Run(request) => request.validate(),
            Self::Cancel(request) => {
                validate_protocol(request.protocol)?;
                validate_job_id(&request.job_id)
            }
        }
    }

    pub const fn protocol(&self) -> u32 {
        match self {
            Self::Capabilities(request) => request.protocol,
            Self::Run(request) => request.protocol,
            Self::Cancel(request) => request.protocol,
        }
    }
}

impl RunRequest {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_protocol(self.protocol)?;
        validate_job_id(&self.job_id)?;
        validate_absolute_path(&self.input.image, "input.image")?;
        self.params.validate()?;

        match self.op {
            Operation::Segment => {
                let model = required_model(&self.models.birefnet, "models.birefnet")?;
                validate_absolute_path(model, "models.birefnet")?;
                if self.models.triposg.is_some() {
                    return Err(ProtocolError::invalid(
                        "models.triposg is unexpected for segment",
                    ));
                }
                let output = self
                    .output
                    .image
                    .as_deref()
                    .ok_or_else(|| ProtocolError::invalid("output.image is required"))?;
                validate_partial_output(output, "png", "output.image")?;
                if self.output.mesh.is_some() {
                    return Err(ProtocolError::invalid(
                        "output.mesh is unexpected for segment",
                    ));
                }
            }
            Operation::Reconstruct => {
                let model = required_model(&self.models.triposg, "models.triposg")?;
                validate_absolute_path(model, "models.triposg")?;
                if self.models.birefnet.is_some() {
                    return Err(ProtocolError::invalid(
                        "models.birefnet is unexpected for reconstruct",
                    ));
                }
                let output = self
                    .output
                    .mesh
                    .as_deref()
                    .ok_or_else(|| ProtocolError::invalid("output.mesh is required"))?;
                validate_partial_output(output, "stl", "output.mesh")?;
                if self.output.image.is_some() {
                    return Err(ProtocolError::invalid(
                        "output.image is unexpected for reconstruct",
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn output_partial(&self) -> &str {
        match self.op {
            Operation::Segment => self.output.image.as_deref().unwrap_or(""),
            Operation::Reconstruct => self.output.mesh.as_deref().unwrap_or(""),
        }
    }

    pub fn output_final(&self) -> Result<String, ProtocolError> {
        final_path(self.output_partial())
    }
}

fn required_model<'a>(model: &'a Option<String>, name: &str) -> Result<&'a str, ProtocolError> {
    model
        .as_deref()
        .ok_or_else(|| ProtocolError::invalid(format!("{name} is required")))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub image: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Models {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub birefnet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triposg: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MockScenario {
    #[default]
    Success,
    ModelMissing,
    InvalidImage,
    BackendUnavailable,
    OutOfMemory,
    InferenceFailed,
    ArtifactInvalid,
    Crash,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Params {
    #[serde(default)]
    pub seed: u64,
    #[serde(default = "default_steps")]
    pub steps: u32,
    #[serde(default = "default_guidance")]
    pub guidance_scale: f64,
    #[serde(default = "default_tokens")]
    pub num_tokens: u32,
    #[serde(default = "default_dense_depth")]
    pub dense_octree_depth: u32,
    #[serde(default = "default_hierarchical_depth")]
    pub hierarchical_octree_depth: u32,
    #[serde(default = "default_query_chunk")]
    pub query_chunk_size: u32,
    #[serde(default = "default_target_faces")]
    pub target_faces: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mock_delay_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "MockScenario::is_success")]
    pub mock_scenario: MockScenario,
}

const fn default_steps() -> u32 {
    2
}
const fn default_guidance() -> f64 {
    7.0
}
const fn default_tokens() -> u32 {
    1024
}
const fn default_dense_depth() -> u32 {
    5
}
const fn default_hierarchical_depth() -> u32 {
    6
}
const fn default_query_chunk() -> u32 {
    16_384
}
const fn default_target_faces() -> u32 {
    300_000
}

impl Default for Params {
    fn default() -> Self {
        Self {
            seed: 0,
            steps: default_steps(),
            guidance_scale: default_guidance(),
            num_tokens: default_tokens(),
            dense_octree_depth: default_dense_depth(),
            hierarchical_octree_depth: default_hierarchical_depth(),
            query_chunk_size: default_query_chunk(),
            target_faces: default_target_faces(),
            mock_delay_ms: None,
            mock_scenario: MockScenario::Success,
        }
    }
}

impl MockScenario {
    const fn is_success(&self) -> bool {
        matches!(self, Self::Success)
    }
}

impl Params {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        bounded("params.steps", self.steps, 1, 1_000)?;
        if !self.guidance_scale.is_finite() || !(0.0..=100.0).contains(&self.guidance_scale) {
            return Err(ProtocolError::invalid(
                "params.guidance_scale must be finite and in 0..=100",
            ));
        }
        bounded("params.num_tokens", self.num_tokens, 1, 1_048_576)?;
        bounded("params.dense_octree_depth", self.dense_octree_depth, 1, 16)?;
        bounded(
            "params.hierarchical_octree_depth",
            self.hierarchical_octree_depth,
            1,
            16,
        )?;
        bounded(
            "params.query_chunk_size",
            self.query_chunk_size,
            1,
            1_048_576,
        )?;
        bounded("params.target_faces", self.target_faces, 1, 10_000_000)?;
        if let Some(delay) = self.mock_delay_ms {
            bounded("params.mock_delay_ms", delay, 0, 10_000)?;
        }
        Ok(())
    }
}

fn bounded<T>(name: &str, value: T, min: T, max: T) -> Result<(), ProtocolError>
where
    T: PartialOrd + fmt::Display,
{
    if value < min || value > max {
        Err(ProtocolError::invalid(format!(
            "{name} must be in {min}..={max}"
        )))
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadyEvent {
    pub protocol: u32,
    pub backend: String,
    pub operations: Vec<Operation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilitiesEvent {
    pub protocol: u32,
    pub backend: String,
    pub device: String,
    pub features: Vec<String>,
    pub operations: Vec<Operation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressEvent {
    pub protocol: u32,
    pub job_id: String,
    pub seq: u64,
    pub stage: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WarningEvent {
    pub protocol: u32,
    pub job_id: String,
    pub seq: u64,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Stl,
    Png,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub kind: ArtifactKind,
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoneEvent {
    pub protocol: u32,
    pub job_id: String,
    pub seq: u64,
    pub artifacts: Vec<Artifact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorEvent {
    pub protocol: u32,
    pub job_id: String,
    pub seq: u64,
    pub code: ErrorCode,
    pub stage: String,
    pub retryable: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Ready(ReadyEvent),
    Capabilities(CapabilitiesEvent),
    Progress(ProgressEvent),
    Warning(WarningEvent),
    Done(DoneEvent),
    Error(ErrorEvent),
}

impl Event {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::Ready(event) => {
                validate_protocol(event.protocol)?;
                validate_backend(&event.backend, &event.operations)
            }
            Self::Capabilities(event) => {
                validate_protocol(event.protocol)?;
                validate_backend(&event.backend, &event.operations)?;
                validate_short_text(&event.device, "device", 256)?;
                if event.features.len() > 64
                    || event
                        .features
                        .iter()
                        .any(|feature| validate_short_text(feature, "feature", 64).is_err())
                {
                    return Err(ProtocolError::invalid("invalid build features"));
                }
                Ok(())
            }
            Self::Progress(event) => {
                validate_protocol(event.protocol)?;
                validate_job_id(&event.job_id)?;
                validate_seq(event.seq)?;
                validate_short_text(&event.stage, "stage", 64)?;
                match (event.completed, event.total) {
                    (Some(completed), Some(total)) if total > 0 && completed <= total => {}
                    (None, None) => {}
                    _ => {
                        return Err(ProtocolError::invalid(
                            "progress requires completed <= total, or both absent",
                        ))
                    }
                }
                if let Some(unit) = &event.unit {
                    validate_short_text(unit, "unit", 32)?;
                }
                Ok(())
            }
            Self::Warning(event) => {
                validate_protocol(event.protocol)?;
                validate_job_id(&event.job_id)?;
                validate_seq(event.seq)?;
                validate_short_text(&event.code, "warning.code", 64)?;
                if let Some(message) = &event.message {
                    validate_bounded_text(message, "warning.message", 4096)?;
                }
                Ok(())
            }
            Self::Done(event) => {
                validate_protocol(event.protocol)?;
                validate_job_id(&event.job_id)?;
                validate_seq(event.seq)?;
                if event.artifacts.is_empty() || event.artifacts.len() > 4 {
                    return Err(ProtocolError::invalid(
                        "done requires between one and four artifacts",
                    ));
                }
                for artifact in &event.artifacts {
                    artifact.validate()?;
                }
                Ok(())
            }
            Self::Error(event) => {
                validate_protocol(event.protocol)?;
                validate_job_id(&event.job_id)?;
                validate_seq(event.seq)?;
                validate_short_text(&event.stage, "error.stage", 64)?;
                validate_bounded_text(&event.message, "error.message", 4096)
            }
        }
    }

    pub fn job_id(&self) -> Option<&str> {
        match self {
            Self::Ready(_) | Self::Capabilities(_) => None,
            Self::Progress(event) => Some(&event.job_id),
            Self::Warning(event) => Some(&event.job_id),
            Self::Done(event) => Some(&event.job_id),
            Self::Error(event) => Some(&event.job_id),
        }
    }

    pub fn seq(&self) -> Option<u64> {
        match self {
            Self::Ready(_) | Self::Capabilities(_) => None,
            Self::Progress(event) => Some(event.seq),
            Self::Warning(event) => Some(event.seq),
            Self::Done(event) => Some(event.seq),
            Self::Error(event) => Some(event.seq),
        }
    }

    pub const fn is_terminal(&self) -> bool {
        matches!(self, Self::Done(_) | Self::Error(_))
    }
}

impl Artifact {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_absolute_path(&self.path, "artifact.path")?;
        if self.path.ends_with(".partial") {
            return Err(ProtocolError::invalid("artifact.path must be final"));
        }
        let extension = match self.kind {
            ArtifactKind::Stl => "stl",
            ArtifactKind::Png => "png",
        };
        if !has_extension(&self.path, extension) {
            return Err(ProtocolError::invalid("artifact type/path mismatch"));
        }
        if self.bytes == 0 {
            return Err(ProtocolError::invalid("artifact.bytes must be positive"));
        }
        if self.sha256.len() != 64
            || !self
                .sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(ProtocolError::invalid(
                "artifact.sha256 must be 64 lowercase hex characters",
            ));
        }
        Ok(())
    }
}

fn validate_backend(backend: &str, operations: &[Operation]) -> Result<(), ProtocolError> {
    validate_short_text(backend, "backend", 64)?;
    if operations.is_empty() {
        return Err(ProtocolError::invalid("operations cannot be empty"));
    }
    for (index, operation) in operations.iter().enumerate() {
        if operations[..index].contains(operation) {
            return Err(ProtocolError::invalid("operations contain duplicates"));
        }
    }
    Ok(())
}

fn validate_protocol(protocol: u32) -> Result<(), ProtocolError> {
    if protocol == PROTOCOL_VERSION {
        Ok(())
    } else {
        Err(ProtocolError::new(
            ErrorCode::UnsupportedProtocol,
            format!("unsupported protocol version {protocol}"),
        ))
    }
}

fn validate_job_id(job_id: &str) -> Result<(), ProtocolError> {
    if job_id.is_empty()
        || job_id.len() > MAX_JOB_ID_BYTES
        || !job_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(ProtocolError::invalid(
            "job_id must be 1..=128 ASCII alphanumeric, '.', '_' or '-' bytes",
        ));
    }
    Ok(())
}

fn validate_seq(seq: u64) -> Result<(), ProtocolError> {
    if seq == 0 {
        Err(ProtocolError::invalid("seq must be positive"))
    } else {
        Ok(())
    }
}

fn validate_short_text(value: &str, name: &str, max: usize) -> Result<(), ProtocolError> {
    if value.is_empty() {
        Err(ProtocolError::invalid(format!("{name} cannot be empty")))
    } else {
        validate_bounded_text(value, name, max)
    }
}

fn validate_bounded_text(value: &str, name: &str, max: usize) -> Result<(), ProtocolError> {
    if value.len() > max || value.contains('\0') || value.contains('\n') || value.contains('\r') {
        Err(ProtocolError::invalid(format!(
            "{name} exceeds its limit or contains control characters"
        )))
    } else {
        Ok(())
    }
}

pub fn validate_absolute_path(path: &str, name: &str) -> Result<(), ProtocolError> {
    if path.is_empty()
        || path.len() > 32_768
        || path.contains('\0')
        || path.contains('\n')
        || path.contains('\r')
        || !(Path::new(path).is_absolute() || is_windows_absolute(path))
    {
        return Err(ProtocolError::invalid(format!(
            "{name} must be a nonempty absolute path"
        )));
    }
    if path
        .split(['/', '\\'])
        .any(|component| component == "." || component == "..")
    {
        return Err(ProtocolError::invalid(format!(
            "{name} contains traversal components"
        )));
    }
    Ok(())
}

fn is_windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\'))
        || path.starts_with("\\\\")
        || path.starts_with("//")
}

pub fn validate_partial_output(
    path: &str,
    extension: &str,
    name: &str,
) -> Result<(), ProtocolError> {
    validate_absolute_path(path, name)?;
    let suffix = format!(".{extension}.partial");
    if !path.ends_with(&suffix) {
        return Err(ProtocolError::invalid(format!(
            "{name} must end with {suffix}"
        )));
    }
    Ok(())
}

pub fn final_path(partial: &str) -> Result<String, ProtocolError> {
    partial
        .strip_suffix(".partial")
        .map(ToOwned::to_owned)
        .ok_or_else(|| ProtocolError::invalid("partial output must end with .partial"))
}

fn has_extension(path: &str, extension: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.eq_ignore_ascii_case(extension))
        .unwrap_or_else(|| {
            path.rsplit(['/', '\\'])
                .next()
                .and_then(|name| name.rsplit_once('.'))
                .map(|(_, value)| value.eq_ignore_ascii_case(extension))
                .unwrap_or(false)
        })
}

pub fn encode_line<T: Serialize>(value: &T) -> Result<String, ProtocolError> {
    let mut line = serde_json::to_string(value)
        .map_err(|error| ProtocolError::new(ErrorCode::Internal, error.to_string()))?;
    if line.len() > MAX_LINE_BYTES {
        return Err(ProtocolError::invalid("encoded line exceeds 1 MiB"));
    }
    line.push('\n');
    Ok(line)
}

pub fn decode_request(line: &[u8]) -> Result<Request, ProtocolError> {
    validate_line(line)?;
    let request: Request = serde_json::from_slice(line).map_err(decode_error)?;
    request.validate()?;
    Ok(request)
}

pub fn decode_event(line: &[u8]) -> Result<Event, ProtocolError> {
    validate_line(line)?;
    let event: Event = serde_json::from_slice(line).map_err(decode_error)?;
    event.validate()?;
    Ok(event)
}

fn validate_line(line: &[u8]) -> Result<(), ProtocolError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(ProtocolError::invalid("line exceeds 1 MiB"));
    }
    if line.is_empty() || line.contains(&b'\n') || line.contains(&b'\r') {
        return Err(ProtocolError::invalid(
            "line must contain exactly one JSON object without a newline",
        ));
    }
    if std::str::from_utf8(line).is_err() {
        return Err(ProtocolError::invalid("line is not valid UTF-8"));
    }
    Ok(())
}

fn decode_error(error: serde_json::Error) -> ProtocolError {
    ProtocolError::invalid(format!("invalid JSON request/event: {error}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventDisposition {
    Accepted,
    StaleJob,
}

#[derive(Debug, Clone)]
pub struct JobEventReducer {
    job_id: String,
    last_seq: u64,
    terminal_seen: bool,
}

impl JobEventReducer {
    pub fn new(job_id: impl Into<String>) -> Self {
        Self {
            job_id: job_id.into(),
            last_seq: 0,
            terminal_seen: false,
        }
    }

    pub fn accept(&mut self, event: &Event) -> Result<EventDisposition, ProtocolError> {
        event.validate()?;
        let Some(job_id) = event.job_id() else {
            return Ok(EventDisposition::Accepted);
        };
        if job_id != self.job_id {
            return Ok(EventDisposition::StaleJob);
        }
        if self.terminal_seen {
            return Err(ProtocolError::invalid(
                "event received after the terminal event",
            ));
        }
        let seq = event.seq().unwrap_or(0);
        if seq <= self.last_seq {
            return Err(ProtocolError::invalid(format!(
                "non-monotonic seq: expected greater than {}, got {seq}",
                self.last_seq
            )));
        }
        self.last_seq = seq;
        self.terminal_seen = event.is_terminal();
        Ok(EventDisposition::Accepted)
    }

    pub const fn terminal_seen(&self) -> bool {
        self.terminal_seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn absolute_path(path: impl AsRef<Path>) -> String {
        std::env::temp_dir()
            .join(path)
            .to_string_lossy()
            .into_owned()
    }

    fn run() -> RunRequest {
        RunRequest {
            protocol: 1,
            job_id: "local-42".into(),
            op: Operation::Reconstruct,
            input: Input {
                image: absolute_path("source.png"),
            },
            models: Models {
                triposg: Some(absolute_path("model.gguf")),
                ..Models::default()
            },
            params: Params::default(),
            output: Output {
                mesh: Some(absolute_path("model.stl.partial")),
                ..Output::default()
            },
        }
    }

    #[test]
    fn request_round_trip_and_operation_validation() {
        let encoded = encode_line(&Request::Run(run())).unwrap();
        assert_eq!(
            decode_request(encoded.trim_end().as_bytes()).unwrap(),
            Request::Run(run())
        );

        let mut segment = run();
        segment.op = Operation::Segment;
        segment.models = Models {
            birefnet: Some(absolute_path("birefnet.safetensors")),
            ..Models::default()
        };
        segment.output = Output {
            image: Some(absolute_path("matte.png.partial")),
            ..Output::default()
        };
        segment.validate().unwrap();
        segment.output.mesh = Some(absolute_path("unexpected.stl.partial"));
        assert_eq!(
            segment.validate().unwrap_err().code,
            ErrorCode::InvalidRequest
        );
    }

    #[test]
    fn rejects_unknown_fields_and_unsupported_versions() {
        let unknown = br#"{"protocol":1,"type":"cancel","job_id":"a","extra":true}"#;
        assert!(decode_request(unknown).is_err());
        let version = br#"{"protocol":2,"type":"cancel","job_id":"a"}"#;
        assert_eq!(
            decode_request(version).unwrap_err().code,
            ErrorCode::UnsupportedProtocol
        );
    }

    #[test]
    fn rejects_traversal_partial_artifacts_and_bad_hashes() {
        let mut request = run();
        request.input.image = absolute_path("../secret.png");
        assert!(request.validate().is_err());

        let artifact = Artifact {
            kind: ArtifactKind::Stl,
            path: absolute_path("model.stl.partial"),
            bytes: 1,
            sha256: "A".repeat(64),
        };
        assert!(artifact.validate().is_err());
    }

    #[test]
    fn rejects_non_finite_and_out_of_range_params() {
        let mut request = run();
        request.params.guidance_scale = f64::NAN;
        assert!(request.validate().is_err());
        request.params.guidance_scale = 7.0;
        request.params.steps = 0;
        assert!(request.validate().is_err());
    }

    #[test]
    fn line_limit_is_exact() {
        assert_eq!(
            decode_request(&vec![b' '; MAX_LINE_BYTES + 1])
                .unwrap_err()
                .code,
            ErrorCode::InvalidRequest
        );
        assert!(decode_event(b"{\"protocol\":1,\"type\":\"ready\",\"backend\":\"mock\",\"operations\":[\"segment\"]}\n").is_err());
    }

    fn progress(job_id: &str, seq: u64) -> Event {
        Event::Progress(ProgressEvent {
            protocol: 1,
            job_id: job_id.into(),
            seq,
            stage: "decode".into(),
            completed: None,
            total: None,
            unit: None,
        })
    }

    #[test]
    fn reducer_ignores_stale_ids_and_enforces_sequence_and_terminal() {
        let mut reducer = JobEventReducer::new("new");
        assert_eq!(
            reducer.accept(&progress("old", 1)).unwrap(),
            EventDisposition::StaleJob
        );
        reducer.accept(&progress("new", 2)).unwrap();
        assert!(reducer.accept(&progress("new", 1)).is_err());
        reducer.accept(&progress("new", 3)).unwrap();
        let done = Event::Done(DoneEvent {
            protocol: 1,
            job_id: "new".into(),
            seq: 5,
            artifacts: vec![Artifact {
                kind: ArtifactKind::Stl,
                path: absolute_path("model.stl"),
                bytes: 1,
                sha256: "a".repeat(64),
            }],
        });
        reducer.accept(&done).unwrap();
        assert!(reducer.accept(&progress("new", 3)).is_err());
    }
}
