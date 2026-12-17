use lumislice_control::{
    cli_operation_names, tool_specs, ControlBackend, GuiSession, HeadlessSession,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static REQUEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn control_request_id() -> String {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = REQUEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("cli-control-{}-{unique}-{sequence}", std::process::id())
}

#[cfg(test)]
pub const LEGACY_CLI_PARITY: &[(&str, &[&str])] = &[
    (
        "slice",
        &[
            "model.import",
            "settings.update",
            "supports.auto",
            "mesh.hollow",
            "job.slice",
            "job.export",
        ],
    ),
    ("--list-printers", &["printer.list"]),
    ("mcp", &["session.capabilities"]),
    ("control", &["session.info"]),
];

pub fn run(arguments: &[String]) -> Result<(), String> {
    let Some(operation) = arguments.first() else {
        return Err("Usage: lumislice control <operation> [JSON arguments] [--backend headless|gui] [--project path] [--endpoint path] [--read-only] [--wait-ms n] [--approve] [--json]".into());
    };
    if !cli_operation_names().contains(&operation.as_str()) {
        return Err(format!("Unknown control operation: {operation}"));
    }
    let mut backend = "headless";
    let mut project = None;
    let mut endpoint = None;
    let mut read_only = false;
    let mut wait_ms = 60_000;
    let mut approve = false;
    let mut compact_json = false;
    let mut json_argument = None;
    let mut index = 1;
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
            "--wait-ms" => {
                index += 1;
                wait_ms = arguments
                    .get(index)
                    .ok_or("--wait-ms requires milliseconds")?
                    .parse::<u64>()
                    .map_err(|_| "--wait-ms requires an integer".to_owned())?;
            }
            "--approve" => approve = true,
            "--json" => compact_json = true,
            option if option.starts_with("--") => {
                return Err(format!("Unknown control option: {option}"));
            }
            value => {
                if json_argument.replace(value).is_some() {
                    return Err("Control accepts exactly one JSON argument object".into());
                }
            }
        }
        index += 1;
    }
    let mut arguments = match json_argument {
        Some(value) => serde_json::from_str::<Value>(value)
            .map_err(|error| format!("Invalid control JSON arguments: {error}"))?,
        None => json!({}),
    };
    if !arguments.is_object() {
        return Err("Control arguments must be a JSON object".into());
    }
    if backend == "gui" && project.is_some() {
        return Err("--project is only valid with --backend headless".into());
    }
    if backend == "headless" && endpoint.is_some() {
        return Err("--endpoint is only valid with --backend gui".into());
    }
    let mut session = match backend {
        "headless" => ControlBackend::Headless(Box::new(match project {
            Some(path) => HeadlessSession::open_project(&path)?,
            None => HeadlessSession::new()?,
        })),
        "gui" => {
            let endpoint = endpoint.unwrap_or_else(lumislice_control::default_gui_endpoint);
            ControlBackend::Gui(GuiSession::connect(&endpoint, read_only)?)
        }
        _ => return Err("--backend must be headless or gui".into()),
    };
    if !session.tools().iter().any(|tool| tool.name == operation) {
        return Err(format!(
            "Control operation is unavailable on this backend: {operation}"
        ));
    }
    let expected_revision = arguments
        .as_object_mut()
        .and_then(|object| object.remove("expected_revision"))
        .and_then(|value| value.as_u64());
    let request_id = control_request_id();
    let mut result = match session.execute(
        operation,
        arguments.clone(),
        expected_revision,
        request_id.clone(),
    ) {
        Ok(result) => result,
        Err(error) if approve && error.code == "confirmation_required" => {
            let confirmation_id = error
                .details
                .as_ref()
                .and_then(|details| details.get("confirmation_id"))
                .and_then(Value::as_str)
                .ok_or("Confirmation challenge has no confirmation_id")?;
            let approval = session
                .resolve_confirmation(confirmation_id, true)
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
            let object = arguments.as_object_mut().unwrap();
            object.insert(
                "confirmation_token".into(),
                json!(approval["confirmation_token"]),
            );
            if tool_specs().iter().any(|tool| {
                tool.name == operation && tool.input_schema["properties"].get("overwrite").is_some()
            }) {
                object.insert("overwrite".into(), json!(true));
            }
            if operation == "project.close" {
                object.insert("discard".into(), json!(true));
            }
            if operation == "resin.delete_custom" {
                object.insert("confirm".into(), json!(true));
            }
            session
                .execute(operation, arguments, expected_revision, request_id)
                .map_err(|error| format!("{}: {}", error.code, error.message))?
        }
        Err(error) => return Err(format!("{}: {}", error.code, error.message)),
    };
    if let Some(operation_id) = result.operation_id.take() {
        result = session
            .wait_operation(&operation_id, Duration::from_millis(wait_ms))
            .map_err(|error| format!("{}: {}", error.code, error.message))?;
    }
    let output = if compact_json {
        serde_json::to_string(&result)
    } else {
        serde_json::to_string_pretty(&result)
    }
    .map_err(|error| error.to_string())?;
    println!("{output}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_mcp_tool_has_a_cli_operation_and_legacy_commands_are_mapped() {
        let mcp = tool_specs();
        let cli = cli_operation_names();
        let unique: HashSet<_> = cli.iter().collect();
        assert_eq!(unique.len(), cli.len());
        for tool in &mcp {
            assert!(
                cli.contains(&tool.name),
                "missing CLI mapping: {}",
                tool.name
            );
        }
        assert_eq!(mcp.len(), cli.len(), "unknown extra CLI mapping");
        for (command, operations) in LEGACY_CLI_PARITY {
            assert!(!command.is_empty());
            assert!(operations.iter().all(|operation| cli.contains(operation)));
        }
    }

    #[test]
    fn one_shot_control_request_ids_are_unique() {
        let first = control_request_id();
        let second = control_request_id();
        assert_ne!(first, second);
        assert!(first.starts_with(&format!("cli-control-{}-", std::process::id())));
    }

    #[test]
    fn attached_gui_discovery_covers_every_gui_tool_with_identical_schemas() {
        let registry = tool_specs();
        let attached = lumislice_control::gui_tool_specs();
        for registered in registry.iter().filter(|tool| tool.name.starts_with("gui.")) {
            let live = attached
                .iter()
                .find(|tool| tool.name == registered.name)
                .unwrap_or_else(|| panic!("missing attached GUI mapping: {}", registered.name));
            assert_eq!(
                serde_json::to_value(live).unwrap(),
                serde_json::to_value(registered).unwrap(),
                "GUI schema mismatch: {}",
                registered.name
            );
            assert!(cli_operation_names().contains(&registered.name));
        }
        assert_eq!(
            attached
                .iter()
                .filter(|tool| tool.name.starts_with("gui."))
                .count(),
            registry
                .iter()
                .filter(|tool| tool.name.starts_with("gui."))
                .count()
        );
    }
}
