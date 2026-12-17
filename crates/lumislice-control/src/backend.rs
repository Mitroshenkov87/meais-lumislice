use crate::{
    gui_tool_specs, tool_specs, ControlError, ControlResult, GuiSession, HeadlessSession, ToolSpec,
};
use serde_json::{json, Value};
use std::time::Duration;

pub enum ControlBackend {
    Headless(Box<HeadlessSession>),
    Gui(GuiSession),
}

impl ControlBackend {
    pub fn execute(
        &mut self,
        command: &str,
        arguments: Value,
        expected_revision: Option<u64>,
        request_id: String,
    ) -> Result<ControlResult, ControlError> {
        match self {
            Self::Headless(session) => {
                session.execute(command, arguments, expected_revision, request_id)
            }
            Self::Gui(session) => {
                session.execute(command, arguments, expected_revision, request_id)
            }
        }
    }

    pub fn tools(&self) -> Vec<ToolSpec> {
        match self {
            Self::Headless(_) => tool_specs()
                .into_iter()
                .filter(|tool| !tool.name.starts_with("gui."))
                .collect(),
            Self::Gui(session) if session.read_only() => gui_tool_specs()
                .into_iter()
                .filter(|tool| tool.annotations["readOnlyHint"] == true)
                .collect(),
            Self::Gui(_) => gui_tool_specs(),
        }
    }

    pub fn wait_operation(
        &mut self,
        operation_id: &str,
        timeout: Duration,
    ) -> Result<ControlResult, ControlError> {
        match self {
            Self::Headless(session) => session.wait_operation(operation_id, timeout),
            Self::Gui(session) => session.execute(
                "operation.wait",
                json!({"operation_id": operation_id, "timeout_ms": timeout.as_millis() as u64}),
                None,
                format!("wait-{operation_id}"),
            ),
        }
    }

    pub fn events(&mut self, after: u64) -> Result<Vec<Value>, String> {
        match self {
            Self::Headless(session) => {
                session.poll_operations();
                let (events, _, _) = session.events(after, 256);
                Ok(events.into_iter().map(|event| json!(event)).collect())
            }
            Self::Gui(session) => {
                let result = session
                    .execute(
                        "events.read",
                        json!({"after_sequence": after, "limit": 256}),
                        None,
                        format!("events-{after}"),
                    )
                    .map_err(|error| error.message)?;
                Ok(result.result["events"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default())
            }
        }
    }

    pub fn cancel_operation(&mut self, operation_id: &str) {
        match self {
            Self::Headless(session) => {
                let _ = session.cancel_operation(operation_id);
            }
            Self::Gui(session) => {
                let _ = session.execute(
                    "operation.cancel",
                    json!({"operation_id": operation_id}),
                    None,
                    format!("cancel-{operation_id}"),
                );
            }
        }
    }

    pub fn cancel_all(&mut self) {
        match self {
            Self::Headless(session) => session.cancel_all(),
            Self::Gui(session) => session.cancel_all(),
        }
    }

    pub fn resolve_confirmation(
        &mut self,
        confirmation_id: &str,
        approved: bool,
    ) -> Result<Value, ControlError> {
        match self {
            Self::Headless(session) => session.resolve_confirmation(confirmation_id, approved),
            Self::Gui(session) => session
                .execute(
                    "confirmation.resolve",
                    json!({"confirmation_id": confirmation_id, "approved": approved}),
                    None,
                    format!("confirm-{confirmation_id}"),
                )
                .map(|result| result.result),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_discovery_matches_shared_registry_except_live_gui_tools() {
        let backend = ControlBackend::Headless(Box::new(HeadlessSession::new().unwrap()));
        let actual = backend.tools();
        let expected: Vec<_> = tool_specs()
            .into_iter()
            .filter(|tool| !tool.name.starts_with("gui."))
            .collect();
        assert_eq!(
            serde_json::to_value(actual).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
    }
}
