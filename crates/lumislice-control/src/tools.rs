use serde::Serialize;
use serde_json::{json, Value};

#[derive(Clone, Debug, Serialize)]
pub struct ToolSpec {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
    #[serde(rename = "outputSchema")]
    pub output_schema: Value,
    pub annotations: Value,
}

pub fn tool_specs() -> Vec<ToolSpec> {
    let mut tools = Vec::new();
    let mut add = |name, title, description, properties, required, read_only, long_running| {
        tools.push(spec(
            name,
            title,
            description,
            properties,
            required,
            read_only,
            long_running,
        ));
    };
    add(
        "session.info",
        "Session info",
        "Read backend, revision, project and dirty state.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "session.capabilities",
        "Session capabilities",
        "List enabled and explicitly unavailable capabilities.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "operation.status",
        "Operation status",
        "Read supervised worker state and progress.",
        json!({"operation_id": string()}),
        vec!["operation_id"],
        true,
        false,
    );
    add(
        "operation.wait",
        "Wait for operation",
        "Wait for a supervised worker to finish.",
        json!({"operation_id": string(), "timeout_ms": integer()}),
        vec!["operation_id"],
        true,
        false,
    );
    add(
        "operation.cancel",
        "Cancel operation",
        "Cancel a worker and discard its uncommitted result.",
        json!({"operation_id": string()}),
        vec!["operation_id"],
        false,
        false,
    );
    add(
        "events.read",
        "Read events",
        "Read ordered operation events after a sequence number.",
        json!({"after_sequence": integer(), "limit": integer()}),
        vec![],
        true,
        false,
    );
    add(
        "audit.read",
        "Read audit log",
        "Read the bounded, redacted control audit log.",
        json!({"after_sequence": integer(), "limit": integer()}),
        vec![],
        true,
        false,
    );
    add(
        "project.new",
        "New project",
        "Replace the session with an empty in-memory project.",
        json!({}),
        vec![],
        false,
        false,
    );
    add(
        "project.open",
        "Open project",
        "Open a versioned .lmsproj archive.",
        path_properties(),
        vec!["path"],
        false,
        false,
    );
    add(
        "project.save",
        "Save project",
        "Atomically save the current project path.",
        json!({}),
        vec![],
        false,
        false,
    );
    add(
        "project.save_as",
        "Save project as",
        "Atomically save to a new project path.",
        overwrite_path_properties(),
        vec!["path"],
        false,
        false,
    );
    add(
        "project.get_state",
        "Project state",
        "Read scene, selection, settings and job state.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "project.undo",
        "Undo",
        "Undo one scene edit.",
        json!({}),
        vec![],
        false,
        false,
    );
    add(
        "project.redo",
        "Redo",
        "Redo one scene edit.",
        json!({}),
        vec![],
        false,
        false,
    );
    add(
        "model.import",
        "Import model",
        "Import STL, OBJ, 3MF or GLB into the scene.",
        json!({"path": string(), "auto_orient": boolean(), "lay_flat": boolean()}),
        vec!["path"],
        false,
        false,
    );
    add(
        "model.list",
        "List models",
        "List stable model IDs, names, transforms and bounds.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "model.select",
        "Select model",
        "Select one model by stable numeric ID.",
        model_properties(),
        vec!["model_id"],
        false,
        false,
    );
    add(
        "model.duplicate",
        "Duplicate model",
        "Duplicate the selected or specified model.",
        model_properties(),
        vec!["model_id"],
        false,
        false,
    );
    add(
        "model.delete",
        "Delete model",
        "Delete the selected or specified model.",
        model_properties(),
        vec!["model_id"],
        false,
        false,
    );
    add(
        "model.transform",
        "Transform model",
        "Set any subset of absolute position, rotation and scale.",
        json!({"model_id": integer(), "position_mm": vector3(), "rotation_deg": vector3(), "scale_percent_xyz": vector3()}),
        vec!["model_id"],
        false,
        false,
    );
    add(
        "model.mirror",
        "Mirror model",
        "Mirror a model on X, Y or Z.",
        axis_properties(),
        vec!["model_id", "axis"],
        false,
        false,
    );
    add(
        "model.rotate_90",
        "Rotate 90 degrees",
        "Rotate a model by 90 degrees around an axis.",
        axis_properties(),
        vec!["model_id", "axis"],
        false,
        false,
    );
    add(
        "model.lay_on_plate",
        "Lay on plate",
        "Drop the model's lowest point to Z zero.",
        model_properties(),
        vec!["model_id"],
        false,
        false,
    );
    add(
        "model.auto_orient",
        "Auto-orient model",
        "Orient with the selected objective and plate constraints.",
        json!({"model_id": integer(), "objective": string()}),
        vec!["model_id"],
        false,
        false,
    );
    add(
        "model.fit_to_plate",
        "Fit to plate",
        "Uniformly scale, center and drop a model.",
        model_properties(),
        vec!["model_id"],
        false,
        false,
    );
    add(
        "model.export",
        "Export prepared mesh",
        "Export one prepared model as STL, OBJ or 3MF.",
        overwrite_path_properties_with_model(),
        vec!["model_id", "path"],
        false,
        false,
    );
    add(
        "scene.arrange",
        "Arrange scene",
        "Pack model/support hulls with rotation and spacing.",
        json!({"spacing_mm": number(), "rotation_step_degrees": integer()}),
        vec![],
        false,
        false,
    );
    add(
        "scene.bounds",
        "Scene bounds",
        "Read world bounds and out-of-plate model IDs.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "settings.get",
        "Get print settings",
        "Read the complete validated print settings snapshot.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "settings.update",
        "Update print settings",
        "Replace and validate the complete print settings snapshot.",
        json!({"settings": json!({"type": "object"})}),
        vec!["settings"],
        false,
        false,
    );
    add(
        "settings.reset",
        "Reset print settings",
        "Reset settings from the selected printer and resin.",
        json!({}),
        vec![],
        false,
        false,
    );
    add(
        "printer.list",
        "List printers",
        "List built-in printer profiles, optionally filtered by vendor.",
        json!({"vendor": string()}),
        vec![],
        true,
        false,
    );
    add(
        "printer.get",
        "Get selected printer",
        "Read the selected printer profile and declared formats.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "printer.select",
        "Select printer",
        "Select a built-in printer by ID.",
        json!({"printer_id": string()}),
        vec!["printer_id"],
        false,
        false,
    );
    add(
        "resin.list",
        "List resins",
        "List built-in resin IDs compatible with the selected printer.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "resin.select",
        "Select resin",
        "Select a built-in resin by ID.",
        json!({"resin_id": string()}),
        vec!["resin_id"],
        false,
        false,
    );
    add(
        "supports.auto",
        "Generate supports",
        "Regenerate automatic contacts while preserving manual supports.",
        json!({"model_id": integer(), "level": json!({"type": "string", "enum": ["light", "medium", "heavy"]}), "structure": string(), "crosslinks": boolean(), "spacing_mm": number()}),
        vec!["model_id", "level"],
        false,
        true,
    );
    add(
        "supports.list",
        "List supports",
        "List support IDs, positions, origins and overrides.",
        model_properties(),
        vec!["model_id"],
        true,
        false,
    );
    add(
        "supports.add",
        "Add support",
        "Add a manual support at a world-space position.",
        support_position_properties(),
        vec!["model_id", "position_mm"],
        false,
        false,
    );
    add(
        "supports.move",
        "Move support",
        "Move a manual support to a world-space position.",
        json!({"model_id": integer(), "support_id": integer(), "position_mm": vector3()}),
        vec!["model_id", "support_id", "position_mm"],
        false,
        false,
    );
    add(
        "supports.delete",
        "Delete support",
        "Delete one support by stable ID.",
        json!({"model_id": integer(), "support_id": integer()}),
        vec!["model_id", "support_id"],
        false,
        false,
    );
    add(
        "supports.clear",
        "Clear supports",
        "Remove all supports from one model.",
        model_properties(),
        vec!["model_id"],
        false,
        false,
    );
    add(
        "job.slice",
        "Slice project",
        "Slice the active model or all models with current settings.",
        json!({"scope": json!({"type": "string", "enum": ["active", "all"]})}),
        vec![],
        false,
        true,
    );
    add(
        "job.get_state",
        "Get job state",
        "Read current job format, layers, Z range and estimate.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "job.estimate",
        "Estimate job",
        "Read time, resin, weight and cost estimates for the current job.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "job.export",
        "Export sliced job",
        "Atomically export the current job in a declared native format.",
        json!({"path": string(), "format": string(), "overwrite": boolean(), "expected_job_revision": integer()}),
        vec!["path"],
        false,
        true,
    );
    tools
}

fn spec(
    name: &'static str,
    title: &'static str,
    description: &'static str,
    mut properties: Value,
    required: Vec<&'static str>,
    read_only: bool,
    long_running: bool,
) -> ToolSpec {
    properties["expected_revision"] = json!({"type": "integer", "minimum": 0});
    if long_running {
        properties["timeout_ms"] = json!({"type": "integer", "minimum": 1, "maximum": 3600000});
    }
    ToolSpec {
        name,
        title,
        description,
        input_schema: json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "additionalProperties": false,
            "properties": properties,
            "required": required,
        }),
        output_schema: json!({
            "type": "object",
            "required": ["ok", "revision", "result", "state_uri"],
            "properties": {
                "ok": {"const": true},
                "revision": {"type": "integer", "minimum": 0},
                "operation_id": {"type": ["string", "null"]},
                "result": {"type": "object"},
                "state_uri": {"type": "string"}
            }
        }),
        annotations: json!({
            "readOnlyHint": read_only,
            "destructiveHint": !read_only,
            "longRunningHint": long_running,
        }),
    }
}

fn string() -> Value {
    json!({"type": "string", "minLength": 1})
}
fn integer() -> Value {
    json!({"type": "integer", "minimum": 0})
}
fn number() -> Value {
    json!({"type": "number"})
}
fn boolean() -> Value {
    json!({"type": "boolean"})
}
fn vector3() -> Value {
    json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3})
}
fn path_properties() -> Value {
    json!({"path": string()})
}
fn model_properties() -> Value {
    json!({"model_id": integer()})
}
fn axis_properties() -> Value {
    json!({"model_id": integer(), "axis": {"type": "string", "enum": ["x", "y", "z"]}})
}
fn overwrite_path_properties() -> Value {
    json!({"path": string(), "overwrite": boolean()})
}
fn overwrite_path_properties_with_model() -> Value {
    json!({"model_id": integer(), "path": string(), "overwrite": boolean()})
}
fn support_position_properties() -> Value {
    json!({"model_id": integer(), "position_mm": vector3(), "level": string()})
}

pub fn cli_operation_names() -> Vec<&'static str> {
    tool_specs().into_iter().map(|tool| tool.name).collect()
}
