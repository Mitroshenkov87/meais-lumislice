use lumislice_control::{
    gui_tool_specs, tool_specs, ControlError, ControlResult, GuiSession, HeadlessSession, ToolSpec,
    STATE_URI,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

const MAX_REQUEST_BYTES: usize = 1024 * 1024;

enum Backend {
    Headless(Box<HeadlessSession>),
    Gui(GuiSession),
}

impl Backend {
    fn execute(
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

    fn tools(&self) -> Vec<ToolSpec> {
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

    fn events(&mut self, after: u64) -> Result<Vec<Value>, String> {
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

    fn cancel_operation(&mut self, operation_id: &str) {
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

    fn cancel_all(&mut self) {
        match self {
            Self::Headless(session) => session.cancel_all(),
            Self::Gui(session) => session.cancel_all(),
        }
    }

    fn resolve_confirmation(
        &mut self,
        confirmation_id: &str,
        approved: bool,
    ) -> Result<Value, ControlError> {
        match self {
            Self::Headless(session) => session.resolve_confirmation(confirmation_id, approved),
            Self::Gui(_) => Err(ControlError::new(
                0,
                "unsupported",
                "GUI confirmations are mediated by the application",
            )),
        }
    }
}

pub fn run(arguments: &[String]) -> Result<(), String> {
    let mut backend = "headless";
    let mut project = None;
    let mut endpoint = None;
    let mut read_only = false;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--backend" => {
                index += 1;
                backend = arguments.get(index).ok_or("--backend requires a value")?;
            }
            "--project" => {
                index += 1;
                project = Some(PathBuf::from(
                    arguments.get(index).ok_or("--project requires a path")?,
                ));
            }
            "--endpoint" => {
                index += 1;
                endpoint = Some(PathBuf::from(
                    arguments.get(index).ok_or("--endpoint requires a path")?,
                ));
            }
            "--read-only" => read_only = true,
            option => return Err(format!("Unknown mcp option: {option}")),
        }
        index += 1;
    }
    if backend == "gui" && project.is_some() {
        return Err("--project is only valid with --backend headless".into());
    }
    let mut session = match backend {
        "headless" => Backend::Headless(Box::new(match project {
            Some(path) => HeadlessSession::open_project(&path)?,
            None => HeadlessSession::new()?,
        })),
        "gui" => {
            let endpoint = endpoint.unwrap_or_else(lumislice_control::default_gui_endpoint);
            Backend::Gui(GuiSession::connect(&endpoint, read_only)?)
        }
        _ => return Err("--backend must be headless or gui".into()),
    };
    let (input_sender, input_receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("lumislice-mcp-stdin".into())
        .spawn(move || {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                if input_sender.send(line).is_err() {
                    return;
                }
            }
        })
        .map_err(|error| error.to_string())?;
    let mut stdout = std::io::stdout().lock();
    let mut request_operations = HashMap::<String, String>::new();
    let mut event_sequence = 0;
    let mut request_window = Instant::now();
    let mut request_count = 0_u32;
    loop {
        for event in session.events(event_sequence)? {
            event_sequence = event["sequence"].as_u64().unwrap_or(event_sequence);
            if event["kind"] == "progress" {
                write_message(
                    &mut stdout,
                    &json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/progress",
                        "params": {
                            "progressToken": event["operation_id"],
                            "progress": event["completed"].as_u64().unwrap_or(0),
                            "total": event["total"],
                            "message": event["command"],
                        }
                    }),
                )?;
            } else {
                write_message(
                    &mut stdout,
                    &json!({
                        "jsonrpc": "2.0",
                        "method": "lumislice/event",
                        "params": event,
                    }),
                )?;
            }
        }
        match input_receiver.recv_timeout(Duration::from_millis(10)) {
            Ok(Ok(line)) => {
                if line.trim().is_empty() {
                    continue;
                }
                if line.len() > MAX_REQUEST_BYTES {
                    write_message(
                        &mut stdout,
                        &rpc_error(Value::Null, -32600, "Request exceeds the 1 MiB limit"),
                    )?;
                    continue;
                }
                let request: Value = match serde_json::from_str(&line) {
                    Ok(request) => request,
                    Err(error) => {
                        write_message(
                            &mut stdout,
                            &rpc_error(Value::Null, -32700, &format!("Invalid JSON: {error}")),
                        )?;
                        continue;
                    }
                };
                if request_window.elapsed() >= Duration::from_secs(1) {
                    request_window = Instant::now();
                    request_count = 0;
                }
                if request_count >= 120 {
                    write_message(
                        &mut stdout,
                        &rpc_error(
                            request.get("id").cloned().unwrap_or(Value::Null),
                            -32000,
                            "Request rate limit exceeded",
                        ),
                    )?;
                    continue;
                }
                request_count += 1;
                if let Some(response) =
                    handle_request(&mut session, &request, &mut request_operations)?
                {
                    write_message(&mut stdout, &response)?;
                }
            }
            Ok(Err(error)) => {
                session.cancel_all();
                return Err(error.to_string());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                session.cancel_all();
                return Ok(());
            }
        }
    }
}

fn handle_request(
    session: &mut Backend,
    request: &Value,
    request_operations: &mut HashMap<String, String>,
) -> Result<Option<Value>, String> {
    let id = request.get("id").cloned();
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    let response = match method {
        "notifications/initialized" => None,
        "notifications/cancelled" => {
            if let Some(request_id) = params.get("requestId").map(request_key) {
                if let Some(operation_id) = request_operations.get(&request_id) {
                    session.cancel_operation(operation_id);
                }
            }
            None
        }
        "initialize" => Some(rpc_result(
            id.clone().unwrap_or(Value::Null),
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {"listChanged": false}, "resources": {"subscribe": false, "listChanged": false}},
                "serverInfo": {"name": "MEAIS Lumislice", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Stateful Lumislice control. Read session.capabilities before calling tools. Long operations return operation_id; use operation.wait or notifications/cancelled."
            }),
        )),
        "ping" => Some(rpc_result(id.clone().unwrap_or(Value::Null), json!({}))),
        "lumislice/confirm" => {
            let response_id = id.clone().unwrap_or(Value::Null);
            let confirmation_id = params
                .get("confirmation_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let approved = params
                .get("approved")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match session.resolve_confirmation(confirmation_id, approved) {
                Ok(result) => Some(rpc_result(response_id, result)),
                Err(error) => Some(rpc_result(
                    response_id,
                    json!({"content": [{"type": "text", "text": error.message}], "structuredContent": error, "isError": true}),
                )),
            }
        }
        "tools/list" => Some(rpc_result(
            id.clone().unwrap_or(Value::Null),
            json!({"tools": session.tools(), "nextCursor": Value::Null}),
        )),
        "tools/call" => {
            let response_id = id.clone().unwrap_or(Value::Null);
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if !session.tools().iter().any(|tool| tool.name == name) {
                Some(rpc_error(response_id, -32602, "Unknown tool"))
            } else {
                let mut arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let expected_revision = arguments
                    .as_object_mut()
                    .and_then(|object| object.remove("expected_revision"))
                    .and_then(|value| value.as_u64());
                let request_id = id
                    .as_ref()
                    .map(request_key)
                    .unwrap_or_else(|| "notification".into());
                match session.execute(name, arguments, expected_revision, request_id.clone()) {
                    Ok(result) => {
                        if let Some(operation_id) = &result.operation_id {
                            request_operations.insert(request_id, operation_id.clone());
                        }
                        let text =
                            serde_json::to_string(&result).map_err(|error| error.to_string())?;
                        let content = if result.result["mime_type"] == "image/png" {
                            json!([{"type": "image", "data": result.result["base64"], "mimeType": "image/png"}])
                        } else {
                            json!([{"type": "text", "text": text}])
                        };
                        Some(rpc_result(
                            response_id,
                            json!({"content": content, "structuredContent": result, "isError": false}),
                        ))
                    }
                    Err(error) => {
                        let text =
                            serde_json::to_string(&error).map_err(|error| error.to_string())?;
                        Some(rpc_result(
                            response_id,
                            json!({"content": [{"type": "text", "text": text}], "structuredContent": error, "isError": true}),
                        ))
                    }
                }
            }
        }
        "resources/read" => {
            let response_id = id.clone().unwrap_or(Value::Null);
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
            if uri != STATE_URI {
                Some(rpc_error(response_id, -32602, "Unknown resource URI"))
            } else {
                let request_id = format!("resource-{}", request_key(&response_id));
                match session.execute("project.get_state", json!({}), None, request_id) {
                    Ok(result) => Some(rpc_result(
                        response_id,
                        json!({"contents": [{"uri": STATE_URI, "mimeType": "application/json", "text": result.result.to_string()}]}),
                    )),
                    Err(error) => Some(rpc_error(response_id, -32603, &error.message)),
                }
            }
        }
        _ => {
            if id.is_some() {
                Some(rpc_error(
                    id.clone().unwrap_or(Value::Null),
                    -32601,
                    "Method not found",
                ))
            } else {
                None
            }
        }
    };
    Ok(response)
}

fn request_key(id: &Value) -> String {
    match id {
        Value::String(value) => value.clone(),
        _ => id.to_string(),
    }
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn write_message(output: &mut impl Write, message: &Value) -> Result<(), String> {
    serde_json::to_writer(&mut *output, message).map_err(|error| error.to_string())?;
    output.write_all(b"\n").map_err(|error| error.to_string())?;
    output.flush().map_err(|error| error.to_string())
}
