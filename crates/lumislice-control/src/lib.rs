mod backend;
mod ipc;
mod models;
mod operations;
mod session;
mod tools;

pub use backend::ControlBackend;
pub use ipc::{
    default_gui_endpoint, read_frame, write_frame, GuiSession, IpcClientHello, IpcResponse,
    IpcServerHello, IPC_PROTOCOL_VERSION, MAX_IPC_REQUEST_BYTES, MAX_IPC_RESPONSE_BYTES,
};
pub use operations::{ControlEvent, OperationSnapshot, OperationStatus};
pub use session::HeadlessSession;
pub use tools::{cli_operation_names, gui_tool_specs, tool_specs, ToolSpec};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL_VERSION: u32 = 1;
pub const STATE_URI: &str = "lumislice://session/state";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommandEnvelope {
    pub protocol_version: u32,
    pub command: String,
    pub arguments: Value,
    #[serde(default)]
    pub expected_revision: Option<u64>,
    pub request_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ControlResult {
    pub ok: bool,
    pub revision: u64,
    pub operation_id: Option<String>,
    pub result: Value,
    pub state_uri: String,
}

impl ControlResult {
    fn new(revision: u64, result: Value) -> Self {
        Self {
            ok: true,
            revision,
            operation_id: None,
            result,
            state_uri: STATE_URI.into(),
        }
    }

    pub(crate) fn operation(revision: u64, operation_id: String, result: Value) -> Self {
        Self {
            ok: true,
            revision,
            operation_id: Some(operation_id),
            result,
            state_uri: STATE_URI.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ControlError {
    pub code: String,
    pub message: String,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl ControlError {
    pub fn new(revision: u64, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            revision,
            details: None,
        }
    }

    pub(crate) fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
}

pub(crate) fn success(revision: u64, result: Value) -> ControlResult {
    ControlResult::new(revision, result)
}

pub(crate) fn revision_conflict(revision: u64) -> ControlError {
    ControlError::new(
        revision,
        "revision_conflict",
        "The session has changed since the supplied revision",
    )
    .with_details(serde_json::json!({
        "current_revision": revision,
        "state_uri": STATE_URI,
    }))
}
