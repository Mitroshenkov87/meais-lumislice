use lumislice_control::{cli_operation_names, tool_specs, HeadlessSession};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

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
        return Err("Usage: lumislice control <operation> [JSON arguments] [--project path] [--wait-ms n] [--approve]".into());
    };
    if !cli_operation_names().contains(&operation.as_str()) {
        return Err(format!("Unknown control operation: {operation}"));
    }
    let mut project = None;
    let mut wait_ms = 60_000;
    let mut approve = false;
    let mut json_argument = None;
    let mut index = 1;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--project" => {
                index += 1;
                project = Some(PathBuf::from(
                    arguments.get(index).ok_or("--project requires a path")?,
                ));
            }
            "--wait-ms" => {
                index += 1;
                wait_ms = arguments
                    .get(index)
                    .ok_or("--wait-ms requires milliseconds")?
                    .parse::<u64>()
                    .map_err(|_| "--wait-ms requires an integer".to_owned())?;
            }
            "--approve" => approve = true,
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
    let mut session = match project {
        Some(path) => HeadlessSession::open_project(&path)?,
        None => HeadlessSession::new()?,
    };
    let expected_revision = arguments
        .as_object_mut()
        .and_then(|object| object.remove("expected_revision"))
        .and_then(|value| value.as_u64());
    let mut result = match session.execute(
        operation,
        arguments.clone(),
        expected_revision,
        "cli-control".into(),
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
                .execute(
                    operation,
                    arguments,
                    expected_revision,
                    "cli-control".into(),
                )
                .map_err(|error| format!("{}: {}", error.code, error.message))?
        }
        Err(error) => return Err(format!("{}: {}", error.code, error.message)),
    };
    if let Some(operation_id) = result.operation_id.take() {
        result = session
            .wait_operation(&operation_id, Duration::from_millis(wait_ms))
            .map_err(|error| format!("{}: {}", error.code, error.message))?;
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&result).map_err(|error| error.to_string())?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_mcp_tool_has_a_cli_operation_and_legacy_commands_are_mapped() {
        let mcp: Vec<_> = tool_specs().into_iter().map(|tool| tool.name).collect();
        let cli = cli_operation_names();
        assert_eq!(mcp, cli);
        let unique: HashSet<_> = cli.iter().collect();
        assert_eq!(unique.len(), cli.len());
        for (command, operations) in LEGACY_CLI_PARITY {
            assert!(!command.is_empty());
            assert!(operations.iter().all(|operation| cli.contains(operation)));
        }
    }
}
