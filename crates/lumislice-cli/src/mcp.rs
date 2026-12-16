use lumislice_control::{tool_specs, HeadlessSession, STATE_URI};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;

const MAX_REQUEST_BYTES: usize = 1024 * 1024;

pub fn run(arguments: &[String]) -> Result<(), String> {
    let mut backend = "headless";
    let mut project = None;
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
            option => return Err(format!("Unknown mcp option: {option}")),
        }
        index += 1;
    }
    if backend != "headless" {
        return Err("Only --backend headless is implemented; GUI IPC is unavailable".into());
    }
    let mut session = match project {
        Some(path) => HeadlessSession::open_project(&path)?,
        None => HeadlessSession::new()?,
    };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|error| error.to_string())?;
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
        let id = request.get("id").cloned();
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        let response = match method {
            "notifications/initialized" | "notifications/cancelled" => None,
            "initialize" => Some(rpc_result(
                id.clone().unwrap_or(Value::Null),
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {"tools": {"listChanged": false}, "resources": {"subscribe": false, "listChanged": false}},
                    "serverInfo": {"name": "MEAIS Lumislice", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": "Stateful headless Lumislice control. Read session.capabilities before calling tools."
                }),
            )),
            "ping" => Some(rpc_result(id.clone().unwrap_or(Value::Null), json!({}))),
            "tools/list" => Some(rpc_result(
                id.clone().unwrap_or(Value::Null),
                json!({"tools": tool_specs(), "nextCursor": Value::Null}),
            )),
            "tools/call" => {
                let response_id = id.clone().unwrap_or(Value::Null);
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                if !tool_specs().iter().any(|tool| tool.name == name) {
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
                    match session.execute(name, arguments, expected_revision, request_id) {
                        Ok(result) => {
                            let text = serde_json::to_string(&result)
                                .map_err(|error| error.to_string())?;
                            Some(rpc_result(
                                response_id,
                                json!({"content": [{"type": "text", "text": text}], "structuredContent": result, "isError": false}),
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
        if let Some(response) = response {
            write_message(&mut stdout, &response)?;
        }
    }
    Ok(())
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
