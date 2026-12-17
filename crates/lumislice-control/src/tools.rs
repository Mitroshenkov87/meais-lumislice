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
        overwrite_path_properties(),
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
        "project.close",
        "Close project",
        "Close the project, with explicit approval to discard dirty state.",
        json!({"discard": boolean(), "confirmation_token": string()}),
        vec![],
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
        json!({"model_id": integer(), "objective": {"type": "string", "enum": ["balanced", "support_area", "minimum_height", "minimum_cross_section", "protected_face", "weighted", "support_aware"]}, "protected_face_normal": vector3(), "support_weight": number(), "height_weight": number(), "section_weight": number()}),
        vec!["model_id"],
        false,
        true,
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
        true,
    );
    add(
        "model.export_batch",
        "Export prepared meshes separately",
        "Export every visible prepared model to its own STL, OBJ or 3MF file.",
        json!({"output_dir": string(), "format": {"type": "string", "enum": ["stl", "obj", "3mf"]}, "collision_policy": {"type": "string", "enum": ["error", "overwrite", "rename"]}, "overwrite": boolean(), "model_ids": model_ids()}),
        vec!["output_dir", "format"],
        false,
        false,
    );
    add(
        "model.array",
        "Array copy",
        "Copy selected or specified models in an X/Y grid, including supports.",
        json!({"model_ids": model_ids(), "count_x": integer(), "count_y": integer(), "gap_x_mm": number(), "gap_y_mm": number()}),
        vec!["count_x", "count_y"],
        false,
        false,
    );
    add(
        "scene.align",
        "Align models",
        "Align selected or specified models to their collective bounds.",
        json!({"model_ids": model_ids(), "alignment": {"type": "string", "enum": ["left", "right", "front", "back", "center", "bottom"]}}),
        vec!["alignment"],
        false,
        false,
    );
    add(
        "scene.distribute",
        "Distribute models",
        "Equalize gaps between selected or specified models on X or Y.",
        json!({"model_ids": model_ids(), "axis": {"type": "string", "enum": ["x", "y"]}}),
        vec!["axis"],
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
        "scene.pack_3d",
        "Pack scene in 3D",
        "Nest in 2D first, then add stacked floors with plate-anchored spacer supports.",
        json!({"spacing_mm": number(), "rotation_step_degrees": integer(), "floor_gap_mm": number(), "spacer_diameter_mm": number(), "max_floors": integer()}),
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
        "mesh.cut",
        "Cut models by a plane",
        "Preview or apply a multi-model plane cut, keep both halves, and add pins, dowels or plugs.",
        json!({"model_ids": model_ids(), "plane_point": vector3(), "plane_normal": vector3(), "keep_both": boolean(), "preview": boolean(), "connector_kind": {"type": "string", "enum": ["pin", "dowel", "plug"]}, "connector_count": integer(), "connector_diameter_mm": number(), "connector_depth_mm": number(), "connector_tolerance_mm": number()}),
        vec!["plane_point", "plane_normal"],
        false,
        false,
    );
    add(
        "mesh.analyze",
        "Analyze mesh",
        "Analyze topology, bounds and mesh validity.",
        model_properties(),
        vec!["model_id"],
        true,
        false,
    );
    add(
        "mesh.add_image_label",
        "Add image label",
        "Emboss or engrave a thresholded PNG/SVG image on an axis-aligned model face.",
        json!({"model_id": integer(), "path": string(), "width_mm": number(), "height_mm": number(), "depth_mm": number(), "mode": {"type": "string", "enum": ["emboss", "engrave"]}, "face": {"type": "string", "enum": ["top", "bottom", "front", "back", "left", "right"]}, "offset_mm": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}, "rotation_deg": number(), "threshold": integer(), "invert": boolean()}),
        vec!["model_id", "path"],
        false,
        false,
    );
    add(
        "mesh.outer_wrap",
        "Outer-wrap mesh",
        "Build a watertight voxel outer shell around a broken mesh.",
        json!({"model_id": integer(), "resolution": integer()}),
        vec!["model_id"],
        false,
        true,
    );
    add(
        "mesh.repair",
        "Repair mesh",
        "Repair topology on a supervised worker.",
        json!({"model_id": integer(), "weld_tolerance_mm": number(), "min_component_triangles": integer()}),
        vec!["model_id"],
        false,
        true,
    );
    add(
        "mesh.prepare",
        "Prepare mesh",
        "Repair, orient, scale and optionally hollow a model.",
        json!({"model_id": integer(), "target_height_mm": number(), "auto_orient": boolean(), "hollow": boolean(), "wall_thickness_mm": number(), "drain_diameter_mm": number()}),
        vec!["model_id", "target_height_mm"],
        false,
        true,
    );
    add(
        "mesh.thickness",
        "Check wall thickness",
        "Sample wall thickness on a supervised worker.",
        json!({"model_id": integer(), "minimum_thickness_mm": number(), "sample_spacing_mm": number(), "max_samples": integer(), "self_epsilon_mm": number()}),
        vec!["model_id"],
        true,
        true,
    );
    add(
        "mesh.hollow",
        "Hollow mesh",
        "Hollow with optional infill and automatic drains.",
        json!({"model_id": integer(), "wall_thickness_mm": number(), "infill_density_percent": number(), "infill_pattern": {"type": "string", "enum": ["three_axis", "bcc", "fcc"]}, "infill_cell_size_mm": number(), "drain": boolean(), "drain_diameter_mm": number()}),
        vec!["model_id", "wall_thickness_mm"],
        false,
        true,
    );
    add(
        "mesh.auto_drain",
        "Add automatic drains",
        "Drain enclosed cavities at their lowest points.",
        json!({"model_id": integer(), "drain_diameter_mm": number()}),
        vec!["model_id"],
        false,
        true,
    );
    add(
        "mesh.add_drain",
        "Add directed drain",
        "Subtract an arbitrary directed cylindrical drain.",
        json!({"model_id": integer(), "center_mm": vector3(), "direction_xyz": vector3(), "diameter_mm": number(), "length_mm": number()}),
        vec![
            "model_id",
            "center_mm",
            "direction_xyz",
            "diameter_mm",
            "length_mm",
        ],
        false,
        true,
    );
    add(
        "mesh.list_recipe_drains",
        "List recipe drains",
        "List editable directed drains and their zero-based recipe indices.",
        model_properties(),
        vec!["model_id"],
        true,
        false,
    );
    add(
        "mesh.add_recipe_drain",
        "Add recipe drain",
        "Add a directed drain and reevaluate the non-destructive hollowing recipe.",
        json!({"model_id": integer(), "center_mm": vector3(), "direction_xyz": vector3(), "diameter_mm": number(), "length_mm": number()}),
        vec![
            "model_id",
            "center_mm",
            "direction_xyz",
            "diameter_mm",
            "length_mm",
        ],
        false,
        false,
    );
    add(
        "mesh.update_recipe_drain",
        "Update recipe drain",
        "Replace one directed drain and reevaluate the non-destructive hollowing recipe.",
        json!({"model_id": integer(), "drain_index": integer(), "center_mm": vector3(), "direction_xyz": vector3(), "diameter_mm": number(), "length_mm": number()}),
        vec![
            "model_id",
            "drain_index",
            "center_mm",
            "direction_xyz",
            "diameter_mm",
            "length_mm",
        ],
        false,
        false,
    );
    add(
        "mesh.delete_recipe_drain",
        "Delete recipe drain",
        "Delete one directed drain and reevaluate the non-destructive hollowing recipe.",
        json!({"model_id": integer(), "drain_index": integer()}),
        vec!["model_id", "drain_index"],
        false,
        false,
    );
    add(
        "mesh.clear_analysis",
        "Clear mesh analysis",
        "Clear cached analysis for a model.",
        model_properties(),
        vec!["model_id"],
        false,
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
        "printer.import_from_file",
        "Import printer",
        "Import a machine profile from a supported sliced file.",
        path_properties(),
        vec!["path"],
        false,
        false,
    );
    add(
        "printer.save_custom",
        "Save custom printer",
        "Validate and persist a custom printer profile.",
        json!({"profile": {"type": "object"}, "overwrite": boolean(), "store_path": string()}),
        vec!["profile"],
        false,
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
        "resin.save_custom",
        "Save custom resin",
        "Validate and persist a complete custom resin profile.",
        json!({"profile": {"type": "object"}, "overwrite": boolean(), "store_path": string()}),
        vec!["profile"],
        false,
        false,
    );
    add(
        "resin.delete_custom",
        "Delete custom resin",
        "Delete a custom resin after explicit confirmation.",
        json!({"resin_id": string(), "confirm": boolean(), "store_path": string(), "confirmation_token": string()}),
        vec!["resin_id"],
        false,
        false,
    );
    add(
        "printer.discover",
        "Discover printers",
        "Discover declared local-network printer interfaces.",
        json!({"address": string(), "port": integer(), "timeout_ms": integer()}),
        vec!["address", "port"],
        true,
        false,
    );
    add(
        "printer.network_status",
        "Printer network status",
        "Read status from a declared HTTP JSON v1 printer.",
        json!({"printer_id": string(), "name": string(), "address": string(), "port": integer()}),
        vec!["printer_id", "name", "address", "port"],
        true,
        false,
    );
    add(
        "printer.send",
        "Upload job to printer",
        "Upload only the confirmed hash-matched bytes to a declared printer.",
        json!({"printer_id": string(), "name": string(), "address": string(), "port": integer(), "path": string(), "expected_sha256": string(), "confirmation_token": string()}),
        vec![
            "printer_id",
            "name",
            "address",
            "port",
            "path",
            "expected_sha256",
        ],
        false,
        false,
    );
    add(
        "supports.get_settings",
        "Get support settings",
        "Read the complete support generation profile.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "supports.set_settings",
        "Set support settings",
        "Replace and validate the complete support generation profile.",
        json!({"settings": {"type": "object"}}),
        vec!["settings"],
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
        "supports.list_regions",
        "List support regions",
        "List enforcer/blocker region IDs, presets, profiles and painted triangles.",
        model_properties(),
        vec!["model_id"],
        true,
        false,
    );
    add(
        "supports.paint_region",
        "Paint support region",
        "Add or erase triangle IDs on an enforcer/blocker region as one undoable edit.",
        json!({"model_id": integer(), "region": {"type": "object"}, "triangles": {"type": "array", "items": integer()}, "erase": boolean()}),
        vec!["model_id", "region", "triangles"],
        false,
        false,
    );
    add(
        "supports.update_region",
        "Update support region",
        "Rename a region or replace its kind, named preset and complete profile.",
        json!({"model_id": integer(), "region": {"type": "object"}}),
        vec!["model_id", "region"],
        false,
        false,
    );
    add(
        "supports.delete_region",
        "Delete support region",
        "Delete one painted support region by stable ID.",
        json!({"model_id": integer(), "region_id": integer()}),
        vec!["model_id", "region_id"],
        false,
        false,
    );
    add(
        "job.slice",
        "Slice project",
        "Slice the active model or all models with current settings.",
        json!({"scope": json!({"type": "string", "enum": ["active", "all"]}), "slicer": json!({"type": "string", "enum": ["auto", "cpu", "gpu"]})}),
        vec![],
        false,
        true,
    );
    add(
        "job.inspect_file",
        "Inspect sliced file",
        "Open a supported sliced file as the current job.",
        path_properties(),
        vec!["path"],
        false,
        false,
    );
    add(
        "calibration.generate",
        "Generate exposure calibration",
        "Slice and write exposure tests on a supervised worker.",
        json!({"output_dir": string(), "config": {"type": "object"}, "overwrite": boolean()}),
        vec!["output_dir", "config"],
        false,
        true,
    );
    add(
        "layer.list",
        "List layers",
        "List layer numbers, Z values, dimensions and coverage.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "layer.get",
        "Get layer",
        "Read layer metadata and optionally decoded grayscale pixels.",
        json!({"layer": integer(), "include_pixels": boolean()}),
        vec!["layer"],
        true,
        false,
    );
    add(
        "layer.render",
        "Render layer",
        "Return decoded row-major grayscale pixels and metadata.",
        json!({"layer": integer()}),
        vec!["layer"],
        true,
        false,
    );
    add(
        "layer.get_params",
        "Get layer parameters",
        "Read exposure and motion parameters for one layer.",
        json!({"layer": integer()}),
        vec!["layer"],
        true,
        false,
    );
    add(
        "layer.set_params",
        "Set layer parameters",
        "Set per-layer exposure and light PWM.",
        json!({"layer": integer(), "exposure_s": number(), "light_pwm": integer(), "expected_job_revision": integer()}),
        vec!["layer"],
        false,
        false,
    );
    add(
        "layer.analyze",
        "Analyze layers",
        "Detect islands, resin traps, empty layers and build-area edges.",
        json!({"minimum_area_px": integer(), "maximum_issues": integer()}),
        vec![],
        true,
        false,
    );
    add(
        "layer.list_issues",
        "List layer issues",
        "Read the latest layer issue report.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "layer.edit",
        "Edit layer pixels",
        "Apply an additive, subtractive or replacement polyline stroke.",
        json!({"from_layer": integer(), "to_layer": integer(), "operation": {"type": "string", "enum": ["add", "subtract", "replace"]}, "gray": integer(), "radius_px": integer(), "points_xy_px": {"type": "array", "items": {"type": "array", "items": integer(), "minItems": 2, "maxItems": 2}}, "expected_job_revision": integer()}),
        vec![
            "from_layer",
            "to_layer",
            "operation",
            "radius_px",
            "points_xy_px",
        ],
        false,
        false,
    );
    add(
        "layer.import_png",
        "Import layer PNGs",
        "Replace an inclusive layer range with resolution-matched grayscale PNGs.",
        json!({"from_layer": integer(), "to_layer": integer(), "paths": {"type": "array", "items": string()}, "expected_job_revision": integer()}),
        vec!["from_layer", "to_layer", "paths"],
        false,
        false,
    );
    add(
        "layer.export_png",
        "Export layer PNGs",
        "Atomically write an inclusive layer range as grayscale PNGs.",
        json!({"from_layer": integer(), "to_layer": integer(), "folder": string(), "overwrite": boolean(), "expected_job_revision": integer()}),
        vec!["from_layer", "to_layer", "folder"],
        false,
        false,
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
    add(
        "generation.from_photo",
        "Generate model from photo",
        "Run the installed reconstruction sidecar and validate its STL artifact.",
        json!({"path": string(), "model_path": string(), "backend": {"type": "string", "enum": ["configured", "mock"]}, "seed": integer(), "mock_delay_ms": integer(), "mock_scenario": string(), "prepare": {"type": "object"}}),
        vec!["path", "model_path"],
        false,
        true,
    );
    add(
        "generation.from_text",
        "Generate model from text",
        "Report availability of the configured text-to-model pipeline.",
        json!({"prompt": string(), "seed": integer(), "backend": string(), "prepare": {"type": "object"}}),
        vec!["prompt"],
        false,
        true,
    );
    add(
        "generation.status",
        "Generation status",
        "Read progress and terminal state for a generation operation.",
        json!({"operation_id": string()}),
        vec!["operation_id"],
        true,
        false,
    );
    add(
        "generation.cancel",
        "Cancel generation",
        "Cancel the generation sidecar process tree.",
        json!({"operation_id": string()}),
        vec!["operation_id"],
        false,
        false,
    );
    add(
        "generation.retry",
        "Retry generation",
        "Retry a previous generation request with a new operation ID.",
        json!({"operation_id": string()}),
        vec!["operation_id"],
        false,
        true,
    );
    add(
        "generation.list_models",
        "List generation models",
        "List signed catalog revisions, model files, hashes and installation state.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "generation.download_model",
        "Download generation model",
        "Install a hash-verified catalog model after explicit confirmation.",
        json!({"model_id": string(), "confirmation_token": string()}),
        vec!["model_id"],
        false,
        true,
    );
    add(
        "generation.insert_artifact",
        "Insert generation artifact",
        "Import a validated generated artifact as one undoable scene model.",
        json!({"path": string(), "auto_orient": boolean(), "lay_flat": boolean()}),
        vec!["path"],
        false,
        false,
    );
    add(
        "gui.get_state",
        "Get GUI state",
        "Read the running GUI workspace, scene, job and camera.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "gui.screenshot",
        "Capture GUI screenshot",
        "Capture only the running Lumislice application window.",
        json!({}),
        vec![],
        true,
        false,
    );
    add(
        "gui.set_tab",
        "Set GUI workspace",
        "Select Prepare, Preview or Print.",
        json!({"tab": {"type": "string", "enum": ["prepare", "preview", "print"]}}),
        vec!["tab"],
        false,
        false,
    );
    add(
        "gui.set_view",
        "Set GUI view",
        "Select model or layer view.",
        json!({"view": {"type": "string", "enum": ["model", "layers", "prepare", "preview"]}}),
        vec!["view"],
        false,
        false,
    );
    add(
        "gui.set_camera",
        "Set GUI camera",
        "Set orbit yaw, pitch, zoom and pan.",
        json!({"yaw": number(), "pitch": number(), "zoom": number(), "pan_mm": vector3()}),
        vec![],
        false,
        false,
    );
    add(
        "gui.set_section",
        "Set section inspection",
        "Move, flip or disable the viewport clipping plane without changing geometry.",
        json!({"enabled": boolean(), "axis": {"type": "string", "enum": ["x", "y", "z"]}, "position_mm": number(), "flipped": boolean(), "capped": boolean()}),
        vec!["enabled"],
        false,
        false,
    );
    add(
        "gui.focus_model",
        "Focus model",
        "Select and center a model in the GUI viewport.",
        model_properties(),
        vec!["model_id"],
        false,
        false,
    );
    add(
        "gui.focus_layer",
        "Focus layer",
        "Show a layer in the GUI Preview workspace.",
        json!({"layer": integer()}),
        vec!["layer"],
        false,
        false,
    );
    add(
        "gui.show_notification",
        "Show GUI notification",
        "Show agent activity in the GUI status bar.",
        json!({"message": string()}),
        vec!["message"],
        false,
        false,
    );
    tools
}

pub fn gui_tool_specs() -> Vec<ToolSpec> {
    tool_specs()
        .into_iter()
        .filter(|tool| {
            matches!(
                tool.name,
                "session.info"
                    | "session.capabilities"
                    | "project.get_state"
                    | "project.undo"
                    | "project.redo"
                    | "events.read"
                    | "operation.status"
                    | "operation.wait"
                    | "operation.cancel"
                    | "model.list"
                    | "model.select"
                    | "model.delete"
                    | "model.transform"
                    | "model.mirror"
                    | "model.rotate_90"
                    | "model.lay_on_plate"
                    | "model.auto_orient"
                    | "model.fit_to_plate"
                    | "scene.arrange"
                    | "scene.pack_3d"
                    | "mesh.add_image_label"
                    | "scene.bounds"
                    | "supports.auto"
                    | "supports.list"
                    | "supports.delete"
                    | "supports.clear"
                    | "job.slice"
                    | "job.get_state"
                    | "job.estimate"
                    | "gui.get_state"
                    | "gui.screenshot"
                    | "gui.set_tab"
                    | "gui.set_view"
                    | "gui.set_camera"
                    | "gui.set_section"
                    | "gui.focus_model"
                    | "gui.focus_layer"
                    | "gui.show_notification"
            )
        })
        .collect()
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
    if properties.get("overwrite").is_some() {
        properties["confirmation_token"] = string();
    }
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
fn model_ids() -> Value {
    json!({"type": "array", "items": integer(), "minItems": 1, "uniqueItems": true})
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
