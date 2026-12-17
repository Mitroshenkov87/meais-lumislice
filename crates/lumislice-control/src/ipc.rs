use crate::{CommandEnvelope, ControlError, ControlResult, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const IPC_PROTOCOL_VERSION: u32 = 1;
pub const MAX_IPC_REQUEST_BYTES: usize = 1024 * 1024;
pub const MAX_IPC_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IpcClientHello {
    pub protocol_version: u32,
    pub read_only: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IpcServerHello {
    pub protocol_version: u32,
    pub session_id: String,
    pub read_only: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct IpcResponse {
    pub result: Option<ControlResult>,
    pub error: Option<ControlError>,
}

impl IpcResponse {
    pub fn from_result(result: Result<ControlResult, ControlError>) -> Self {
        match result {
            Ok(result) => Self {
                result: Some(result),
                error: None,
            },
            Err(error) => Self {
                result: None,
                error: Some(error),
            },
        }
    }
}

#[cfg(windows)]
pub fn default_gui_endpoint() -> PathBuf {
    PathBuf::from(r"\\.\pipe\lumislice-agent")
}

#[cfg(not(windows))]
pub fn default_gui_endpoint() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("lumislice")
        .join("agent.sock")
}

pub fn write_frame(stream: &mut impl Write, value: &Value) -> Result<(), String> {
    serde_json::to_writer(&mut *stream, value).map_err(|error| error.to_string())?;
    stream.write_all(b"\n").map_err(|error| error.to_string())?;
    stream.flush().map_err(|error| error.to_string())
}

pub fn read_frame(reader: &mut impl BufRead, maximum: usize) -> Result<Option<Value>, String> {
    let mut line = String::new();
    let bytes = reader
        .read_line(&mut line)
        .map_err(|error| error.to_string())?;
    if bytes == 0 {
        return Ok(None);
    }
    if line.len() > maximum {
        return Err(format!("IPC frame exceeds {maximum} bytes"));
    }
    let value =
        serde_json::from_str(&line).map_err(|error| format!("Invalid IPC JSON: {error}"))?;
    Ok(Some(value))
}

#[cfg(any(unix, windows))]
pub struct GuiSession {
    #[cfg(unix)]
    stream: std::os::unix::net::UnixStream,
    #[cfg(windows)]
    stream: std::fs::File,
    session_id: String,
    read_only: bool,
    revision: u64,
    next_request: u64,
    active_operations: std::collections::HashSet<String>,
}

#[cfg(any(unix, windows))]
impl GuiSession {
    #[cfg(unix)]
    pub fn connect(endpoint: &Path, read_only: bool) -> Result<Self, String> {
        use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
        let metadata = std::fs::symlink_metadata(endpoint)
            .map_err(|error| format!("Cannot inspect GUI endpoint: {error}"))?;
        if !metadata.file_type().is_socket() || metadata.uid() != unsafe { libc::geteuid() } {
            return Err("GUI endpoint must be a same-user Unix socket".into());
        }
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err("GUI endpoint permissions must be 0600".into());
        }
        let mut stream = std::os::unix::net::UnixStream::connect(endpoint)
            .map_err(|error| format!("Cannot connect to GUI: {error}"))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .map_err(|error| error.to_string())?;
        stream
            .set_write_timeout(Some(Duration::from_secs(30)))
            .map_err(|error| error.to_string())?;
        write_frame(
            &mut stream,
            &json!(IpcClientHello {
                protocol_version: IPC_PROTOCOL_VERSION,
                read_only
            }),
        )?;
        let mut reader = BufReader::new(stream.try_clone().map_err(|error| error.to_string())?);
        let hello = read_frame(&mut reader, MAX_IPC_RESPONSE_BYTES)?
            .ok_or("GUI closed during handshake")?;
        let hello: IpcServerHello = serde_json::from_value(hello)
            .map_err(|error| format!("Invalid GUI handshake: {error}"))?;
        if hello.protocol_version != IPC_PROTOCOL_VERSION {
            return Err("GUI IPC protocol version mismatch".into());
        }
        Ok(Self {
            stream,
            session_id: hello.session_id,
            read_only: read_only || hello.read_only,
            revision: 0,
            next_request: 1,
            active_operations: std::collections::HashSet::new(),
        })
    }

    #[cfg(windows)]
    pub fn connect(endpoint: &Path, read_only: bool) -> Result<Self, String> {
        if !endpoint
            .to_str()
            .is_some_and(|path| path.starts_with(r"\\.\pipe\"))
        {
            return Err(r"Windows GUI endpoint must be a \\.\pipe\ named pipe".into());
        }
        let mut stream = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(endpoint)
            .map_err(|error| format!("Cannot connect to GUI named pipe: {error}"))?;
        write_frame(
            &mut stream,
            &json!(IpcClientHello {
                protocol_version: IPC_PROTOCOL_VERSION,
                read_only
            }),
        )?;
        let mut reader = BufReader::new(stream.try_clone().map_err(|error| error.to_string())?);
        let hello = read_frame(&mut reader, MAX_IPC_RESPONSE_BYTES)?
            .ok_or("GUI closed during handshake")?;
        let hello: IpcServerHello = serde_json::from_value(hello)
            .map_err(|error| format!("Invalid GUI handshake: {error}"))?;
        if hello.protocol_version != IPC_PROTOCOL_VERSION {
            return Err("GUI IPC protocol version mismatch".into());
        }
        Ok(Self {
            stream,
            session_id: hello.session_id,
            read_only: read_only || hello.read_only,
            revision: 0,
            next_request: 1,
            active_operations: std::collections::HashSet::new(),
        })
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn read_only(&self) -> bool {
        self.read_only
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn execute(
        &mut self,
        command: &str,
        arguments: Value,
        expected_revision: Option<u64>,
        request_id: String,
    ) -> Result<ControlResult, ControlError> {
        if command == "operation.wait" {
            return self.wait(arguments, request_id);
        }
        self.exchange(command, arguments, expected_revision, request_id)
    }

    pub fn cancel_all(&mut self) {
        let operations: Vec<String> = self.active_operations.iter().cloned().collect();
        for (index, operation_id) in operations.into_iter().enumerate() {
            let _ = self.exchange(
                "operation.cancel",
                json!({"operation_id": operation_id}),
                None,
                format!("disconnect-cancel-{index}"),
            );
        }
    }

    fn wait(
        &mut self,
        arguments: Value,
        request_id: String,
    ) -> Result<ControlResult, ControlError> {
        let operation_id = arguments
            .get("operation_id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ControlError::new(
                    self.revision,
                    "invalid_arguments",
                    "operation_id is required",
                )
            })?
            .to_owned();
        let timeout_ms = arguments
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(60_000);
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms.min(3_600_000));
        loop {
            let status = self.exchange(
                "operation.status",
                json!({"operation_id": operation_id}),
                None,
                format!("{request_id}-status-{}", self.next_request),
            )?;
            let operation = &status.result["operation"];
            let state = operation["status"].as_str().unwrap_or("failed");
            if state != "running" {
                self.active_operations.remove(&operation_id);
                if state == "succeeded" {
                    return serde_json::from_value(operation["result"].clone()).map_err(|error| {
                        ControlError::new(self.revision, "invalid_response", error.to_string())
                    });
                }
                let error: ControlError = serde_json::from_value(operation["error"].clone())
                    .map_err(|error| {
                        ControlError::new(self.revision, "invalid_response", error.to_string())
                    })?;
                return Err(error);
            }
            if std::time::Instant::now() >= deadline {
                return Err(ControlError::new(
                    self.revision,
                    "wait_timeout",
                    "The GUI operation is still running",
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn exchange(
        &mut self,
        command: &str,
        arguments: Value,
        expected_revision: Option<u64>,
        request_id: String,
    ) -> Result<ControlResult, ControlError> {
        let envelope = CommandEnvelope {
            protocol_version: PROTOCOL_VERSION,
            command: command.into(),
            arguments,
            expected_revision,
            request_id: format!("{}:{request_id}:{}", self.session_id, self.next_request),
        };
        self.next_request = self.next_request.saturating_add(1);
        write_frame(&mut self.stream, &json!(envelope))
            .map_err(|error| ControlError::new(self.revision, "gui_disconnected", error))?;
        let mut reader = BufReader::new(&self.stream);
        let response = read_frame(&mut reader, MAX_IPC_RESPONSE_BYTES)
            .map_err(|error| ControlError::new(self.revision, "gui_disconnected", error))?
            .ok_or_else(|| {
                ControlError::new(
                    self.revision,
                    "gui_disconnected",
                    "GUI closed the connection",
                )
            })?;
        let response: IpcResponse = serde_json::from_value(response).map_err(|error| {
            ControlError::new(self.revision, "invalid_response", error.to_string())
        })?;
        match (response.result, response.error) {
            (Some(result), None) => {
                self.revision = self.revision.max(result.revision);
                if let Some(operation_id) = &result.operation_id {
                    self.active_operations.insert(operation_id.clone());
                }
                Ok(result)
            }
            (None, Some(error)) => Err(error),
            _ => Err(ControlError::new(
                self.revision,
                "invalid_response",
                "GUI response must contain exactly one result or error",
            )),
        }
    }
}

#[cfg(not(any(unix, windows)))]
pub struct GuiSession;

#[cfg(not(any(unix, windows)))]
impl GuiSession {
    pub fn connect(_endpoint: &Path, _read_only: bool) -> Result<Self, String> {
        Err("GUI agent IPC currently requires a Unix domain socket".into())
    }

    pub fn execute(
        &mut self,
        _command: &str,
        _arguments: Value,
        _expected_revision: Option<u64>,
        _request_id: String,
    ) -> Result<ControlResult, ControlError> {
        Err(ControlError::new(
            0,
            "unsupported",
            "GUI agent IPC currently requires a Unix domain socket",
        ))
    }

    pub fn cancel_all(&mut self) {}

    pub fn read_only(&self) -> bool {
        true
    }
}
