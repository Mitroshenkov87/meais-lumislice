use super::*;
use base64::Engine;
use lumislice_control::{ControlError, ControlResult, IpcResponse, PROTOCOL_VERSION, STATE_URI};
use serde_json::{json, Value};

impl LumisliceApp {
    pub(super) fn poll_agent_ipc(&mut self, ctx: &egui::Context) {
        if self.agent_ipc.as_ref().is_some_and(|ipc| !ipc.is_active()) {
            let running: Vec<String> = self
                .agent_operations
                .iter()
                .filter(|(_, operation)| operation.status == "running")
                .map(|(id, _)| id.clone())
                .collect();
            for id in running {
                self.cancel_agent_operation(&id);
            }
        }
        loop {
            let Some(request) = self
                .agent_ipc
                .as_ref()
                .and_then(crate::agent_ipc::AgentIpc::try_recv)
            else {
                break;
            };
            self.status = self.t(Text::AgentActive).into();
            self.status_is_error = false;
            let read_only = request.read_only
                || self
                    .agent_ipc
                    .as_ref()
                    .is_some_and(crate::agent_ipc::AgentIpc::read_only);
            if !read_only && agent_confirmation_required(&request.envelope.command) {
                let summary = format!(
                    "{} · model_id={} · request_id={}",
                    request.envelope.command,
                    request
                        .envelope
                        .arguments
                        .get("model_id")
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                    request.envelope.request_id
                );
                self.pending_agent_confirmation =
                    Some(PendingAgentConfirmation { request, summary });
                continue;
            }
            if request.envelope.command == "gui.screenshot" {
                self.capture_agent_screenshot(ctx, request);
                continue;
            }
            let result = self.execute_agent(request.envelope, read_only, ctx);
            let _ = request.response.send(IpcResponse::from_result(result));
        }
    }

    fn execute_agent(
        &mut self,
        envelope: lumislice_control::CommandEnvelope,
        read_only: bool,
        ctx: &egui::Context,
    ) -> Result<ControlResult, ControlError> {
        if self.agent_ipc.as_ref().is_some_and(|ipc| !ipc.is_active()) {
            return Err(self.agent_error(
                "gui_disconnected",
                "Agent control was disconnected by the user",
            ));
        }
        if envelope.protocol_version != PROTOCOL_VERSION {
            return Err(self.agent_error("protocol_version", "Unsupported control protocol"));
        }
        let fingerprint = format!("{}:{}", envelope.command, envelope.arguments);
        if let Some((cached, result)) = self.agent_requests.get(&envelope.request_id) {
            if cached != &fingerprint {
                return Err(self.agent_error(
                    "idempotency_conflict",
                    "request_id was reused for another action",
                ));
            }
            return Ok(result.clone());
        }
        if read_only && !agent_read_only(&envelope.command) {
            return Err(self.agent_error("read_only", "This GUI connection is read-only"));
        }
        if let Some(tool) = lumislice_control::gui_tool_specs()
            .into_iter()
            .find(|tool| tool.name == envelope.command)
        {
            if let Some(arguments) = envelope.arguments.as_object() {
                if arguments.keys().any(|key| {
                    key != "expected_revision" && tool.input_schema["properties"].get(key).is_none()
                }) {
                    return Err(self.agent_error("invalid_arguments", "Unknown argument field"));
                }
            }
        }
        if envelope
            .expected_revision
            .is_some_and(|expected| expected != self.revision)
        {
            return Err(self.agent_error("revision_conflict", "The GUI revision changed"));
        }
        let result = self.dispatch_agent(&envelope.command, envelope.arguments, ctx);
        if let Ok(result) = &result {
            if self.agent_requests.len() >= 1024 {
                self.agent_requests.clear();
            }
            self.agent_requests
                .insert(envelope.request_id, (fingerprint, result.clone()));
        }
        result
    }

    fn dispatch_agent(
        &mut self,
        command: &str,
        arguments: Value,
        ctx: &egui::Context,
    ) -> Result<ControlResult, ControlError> {
        match command {
            "session.info" => Ok(agent_success(self.revision, self.agent_state())),
            "session.capabilities" => Ok(agent_success(
                self.revision,
                json!({
                    "backend": "gui",
                    "protocol_version": PROTOCOL_VERSION,
                    "session_id": self.agent_ipc.as_ref().map(|ipc| ipc.session_id()),
                    "read_only": self.agent_ipc.as_ref().is_some_and(|ipc| ipc.read_only()),
                    "operations": lumislice_control::gui_tool_specs().into_iter().map(|tool| tool.name).collect::<Vec<_>>(),
                    "enabled_formats": crate::output::declared_output_formats(&self.output_formats, self.printer()).into_iter().map(|choice| choice.suffix).collect::<Vec<_>>(),
                }),
            )),
            "project.get_state" | "gui.get_state" => {
                Ok(agent_success(self.revision, self.agent_state()))
            }
            "events.read" => {
                let after = arguments
                    .get("after_sequence")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let limit = arguments
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(256)
                    .clamp(1, 2048) as usize;
                let gap = self
                    .agent_events
                    .front()
                    .is_some_and(|event| event["sequence"].as_u64().unwrap_or(0) > after + 1);
                let events: Vec<_> = self
                    .agent_events
                    .iter()
                    .filter(|event| event["sequence"].as_u64().unwrap_or(0) > after)
                    .take(limit)
                    .cloned()
                    .collect();
                Ok(agent_success(
                    self.revision,
                    json!({"events": events, "gap": gap, "latest_sequence": self.agent_event_sequence, "state": gap.then(|| self.agent_state())}),
                ))
            }
            "operation.status" => {
                let id = required_string(&arguments, "operation_id")?;
                let operation = self.agent_operation(id)?;
                Ok(agent_success(
                    self.revision,
                    json!({"operation": operation}),
                ))
            }
            "operation.wait" => {
                let id = required_string(&arguments, "operation_id")?;
                let operation = self.agent_operation(id)?;
                if operation["status"] == "running" {
                    Err(self.agent_error("wait_timeout", "GUI operation is still running"))
                } else if operation["status"] == "succeeded" {
                    serde_json::from_value(operation["result"].clone())
                        .map_err(|error| self.agent_error("invalid_operation", error.to_string()))
                } else {
                    Err(
                        serde_json::from_value(operation["error"].clone()).unwrap_or_else(|_| {
                            self.agent_error("operation_failed", "GUI operation failed")
                        }),
                    )
                }
            }
            "operation.cancel" => {
                let id = required_string(&arguments, "operation_id")?.to_owned();
                self.cancel_agent_operation(&id);
                Ok(agent_success(
                    self.revision,
                    json!({"operation": self.agent_operation(&id)?}),
                ))
            }
            "project.undo" => {
                if !self.scene.can_undo() {
                    return Err(self.agent_error("nothing_to_undo", "Nothing to undo"));
                }
                self.undo();
                Ok(agent_success(self.revision, self.agent_state()))
            }
            "project.redo" => {
                if !self.scene.can_redo() {
                    return Err(self.agent_error("nothing_to_redo", "Nothing to redo"));
                }
                self.redo();
                Ok(agent_success(self.revision, self.agent_state()))
            }
            "model.list" => Ok(agent_success(
                self.revision,
                json!({"models": self.agent_models()}),
            )),
            "model.select" => {
                let id = required_u64(&arguments, "model_id")?;
                if !self.scene.select(id) {
                    return Err(self.agent_error("unknown_model", "Unknown model_id"));
                }
                self.revision = self.revision.wrapping_add(1);
                self.agent_event("selection_changed", None);
                Ok(agent_success(self.revision, json!({"model_id": id})))
            }
            "model.transform" => {
                let id = required_u64(&arguments, "model_id")?;
                let model = self
                    .scene
                    .model(id)
                    .ok_or_else(|| self.agent_error("unknown_model", "Unknown model_id"))?;
                let mut transform = model.transform;
                if let Some(value) = arguments.get("position_mm") {
                    transform.position = parse_vector(value)?;
                }
                if let Some(value) = arguments.get("rotation_deg") {
                    transform.rotation_deg = parse_vector(value)?;
                }
                if let Some(value) = arguments.get("scale_percent_xyz") {
                    let scale = parse_vector(value)?;
                    if scale.iter().any(|value| *value <= 0.0) {
                        return Err(self.agent_error("invalid_arguments", "Scale must be positive"));
                    }
                    transform.scale_percent = scale;
                }
                self.scene
                    .set_transform(id, transform)
                    .map_err(|error| self.agent_error("operation_failed", error))?;
                self.invalidate_job();
                self.agent_event("transform_changed", None);
                Ok(agent_success(self.revision, json!({"model_id": id})))
            }
            "model.mirror" | "model.rotate_90" => {
                let id = required_u64(&arguments, "model_id")?;
                let axis = match arguments.get("axis").and_then(Value::as_str) {
                    Some("x") => 0,
                    Some("y") => 1,
                    Some("z") => 2,
                    _ => {
                        return Err(self.agent_error("invalid_arguments", "axis must be x, y or z"))
                    }
                };
                if !self.scene.select(id) {
                    return Err(self.agent_error("unknown_model", "Unknown model_id"));
                }
                if command == "model.mirror" {
                    self.mirror_selected(axis);
                } else {
                    self.rotate_selected_90(axis);
                }
                Ok(agent_success(self.revision, json!({"model_id": id})))
            }
            "model.lay_on_plate" | "model.auto_orient" | "model.fit_to_plate" => {
                let id = required_u64(&arguments, "model_id")?;
                if !self.scene.select(id) {
                    return Err(self.agent_error("unknown_model", "Unknown model_id"));
                }
                if command == "model.auto_orient" {
                    let mut settings = self.orientation_settings;
                    if let Some(value) = arguments.get("objective") {
                        settings.objective =
                            serde_json::from_value(value.clone()).map_err(|error| {
                                self.agent_error("invalid_arguments", error.to_string())
                            })?;
                    }
                    if let Some(value) = arguments.get("protected_face_normal") {
                        settings.protected_face_normal = parse_vector(value)?;
                    }
                    if let Some(value) = optional_f32(&arguments, "support_weight")? {
                        settings.support_weight = value;
                    }
                    if let Some(value) = optional_f32(&arguments, "height_weight")? {
                        settings.height_weight = value;
                    }
                    if let Some(value) = optional_f32(&arguments, "section_weight")? {
                        settings.section_weight = value;
                    }
                    settings
                        .validate()
                        .map_err(|error| self.agent_error("invalid_arguments", error))?;
                    self.orientation_settings = settings;
                    return self.start_agent_orient(ctx, id);
                }
                match command {
                    "model.lay_on_plate" => self.drop_selected_on_plate(),
                    _ => self.fit_selected_to_plate(),
                }
                Ok(agent_success(self.revision, json!({"model_id": id})))
            }
            "mesh.add_image_label" => {
                let model_id = required_u64(&arguments, "model_id")?;
                let path = arguments
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| self.agent_error("invalid_arguments", "path is required"))?;
                let threshold = arguments
                    .get("threshold")
                    .map(|value| {
                        value
                            .as_u64()
                            .and_then(|value| u8::try_from(value).ok())
                            .ok_or_else(|| {
                                self.agent_error(
                                    "invalid_arguments",
                                    "threshold must be from 0 to 255",
                                )
                            })
                    })
                    .transpose()?
                    .unwrap_or(128);
                let image = crate::image_labels::ImageLabelOptions::from_path(
                    std::path::Path::new(path),
                    [
                        optional_f32(&arguments, "width_mm")?.unwrap_or(10.0),
                        optional_f32(&arguments, "height_mm")?.unwrap_or(10.0),
                    ],
                    threshold,
                    arguments
                        .get("invert")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                )
                .map_err(|error| self.agent_error("invalid_arguments", error))?;
                let mut options = crate::labels::LabelOptions {
                    text: String::new(),
                    depth_mm: optional_f32(&arguments, "depth_mm")?.unwrap_or(0.6),
                    offset_mm: arguments
                        .get("offset_mm")
                        .map(parse_vector2)
                        .transpose()?
                        .unwrap_or([0.0; 2]),
                    rotation_deg: optional_f32(&arguments, "rotation_deg")?.unwrap_or(0.0),
                    image: Some(image),
                    ..crate::labels::LabelOptions::default()
                };
                if let Some(value) = arguments.get("mode") {
                    options.mode = serde_json::from_value(value.clone()).map_err(|error| {
                        self.agent_error("invalid_arguments", error.to_string())
                    })?;
                }
                if let Some(value) = arguments.get("face") {
                    options.face = serde_json::from_value(value.clone()).map_err(|error| {
                        self.agent_error("invalid_arguments", error.to_string())
                    })?;
                }
                let label_id = self
                    .scene
                    .add_label(model_id, options)
                    .map_err(|error| self.agent_error("operation_failed", error))?;
                self.invalidate_job();
                self.agent_event("image_label_added", None);
                Ok(agent_success(
                    self.revision,
                    json!({"model_id": model_id, "label_id": label_id}),
                ))
            }
            "scene.arrange" => {
                let spacing = optional_f32(&arguments, "spacing_mm")?.unwrap_or(2.0);
                let rotation_step = arguments
                    .get("rotation_step_degrees")
                    .map(|value| {
                        value
                            .as_u64()
                            .and_then(|value| u32::try_from(value).ok())
                            .ok_or_else(|| {
                                self.agent_error(
                                    "invalid_arguments",
                                    "rotation_step_degrees must be a nonnegative integer",
                                )
                            })
                    })
                    .transpose()?
                    .unwrap_or(90);
                self.scene
                    .auto_arrange_with_options(
                        self.machine_profile().display_mm.into(),
                        crate::scene::ArrangeOptions {
                            spacing_mm: spacing,
                            rotation_step_degrees: rotation_step,
                        },
                    )
                    .map_err(|error| self.agent_error("operation_failed", error))?;
                self.invalidate_job();
                self.agent_event("scene_arranged", None);
                Ok(agent_success(self.revision, self.agent_bounds()))
            }
            "scene.pack_3d" => {
                let max_floors = arguments
                    .get("max_floors")
                    .map(|value| {
                        value
                            .as_u64()
                            .and_then(|value| u32::try_from(value).ok())
                            .ok_or_else(|| {
                                self.agent_error(
                                    "invalid_arguments",
                                    "max_floors must be a nonnegative integer",
                                )
                            })
                    })
                    .transpose()?
                    .unwrap_or(4);
                let rotation_step = arguments
                    .get("rotation_step_degrees")
                    .map(|value| {
                        value
                            .as_u64()
                            .and_then(|value| u32::try_from(value).ok())
                            .ok_or_else(|| {
                                self.agent_error(
                                    "invalid_arguments",
                                    "rotation_step_degrees must be a nonnegative integer",
                                )
                            })
                    })
                    .transpose()?
                    .unwrap_or(90);
                let report = self
                    .scene
                    .auto_pack_3d(
                        self.machine_profile().display_mm.into(),
                        self.machine_profile().build_height_mm,
                        crate::packing::StackOptions {
                            arrange: crate::scene::ArrangeOptions {
                                spacing_mm: optional_f32(&arguments, "spacing_mm")?.unwrap_or(2.0),
                                rotation_step_degrees: rotation_step,
                            },
                            floor_gap_mm: optional_f32(&arguments, "floor_gap_mm")?.unwrap_or(5.0),
                            spacer_diameter_mm: optional_f32(&arguments, "spacer_diameter_mm")?
                                .unwrap_or(3.0),
                            max_floors,
                        },
                    )
                    .map_err(|error| self.agent_error("operation_failed", error))?;
                self.invalidate_job();
                self.agent_event("scene_packed_3d", None);
                Ok(agent_success(
                    self.revision,
                    json!({"packing": report, "bounds": self.agent_bounds()}),
                ))
            }
            "scene.bounds" => Ok(agent_success(self.revision, self.agent_bounds())),
            "supports.auto" => {
                let model_id = required_u64(&arguments, "model_id")?;
                if self.scene.model(model_id).is_none() {
                    return Err(self.agent_error("unknown_model", "Unknown model_id"));
                }
                let level = required_string(&arguments, "level")?
                    .parse::<SupportLevel>()
                    .map_err(|error| self.agent_error("invalid_arguments", error.to_string()))?;
                let mut profile = self.scene.support_profile();
                if let Some(structure) = arguments.get("structure").and_then(Value::as_str) {
                    profile.structure = structure.parse::<SupportStructure>().map_err(|error| {
                        self.agent_error("invalid_arguments", error.to_string())
                    })?;
                }
                if let Some(crosslinks) = arguments.get("crosslinks") {
                    profile.crosslinks = crosslinks.as_bool().ok_or_else(|| {
                        self.agent_error("invalid_arguments", "crosslinks must be a boolean")
                    })?;
                }
                if let Some(spacing) = optional_f32(&arguments, "spacing_mm")? {
                    profile.xy_contact_spacing_mm = spacing;
                }
                profile
                    .validate()
                    .map_err(|error| self.agent_error("invalid_arguments", error.to_string()))?;
                self.start_agent_supports(ctx, model_id, level, profile)
            }
            "supports.list" => {
                let model_id = required_u64(&arguments, "model_id")?;
                let model = self
                    .scene
                    .model(model_id)
                    .ok_or_else(|| self.agent_error("unknown_model", "Unknown model_id"))?;
                let supports: Vec<_> = model
                    .supports
                    .iter()
                    .map(|support| {
                        json!({
                            "support_id": support.id,
                            "position_mm": support.position,
                            "level": format!("{:?}", support.level).to_lowercase(),
                            "origin": if support.origin == SupportOrigin::Manual { "manual" } else { "auto" },
                            "parameters": support.parameters,
                            "link_to": support.link_to,
                        })
                    })
                    .collect();
                Ok(agent_success(self.revision, json!({"supports": supports})))
            }
            "supports.delete" => {
                let model_id = required_u64(&arguments, "model_id")?;
                let support_id = required_u64(&arguments, "support_id")?;
                if !self.scene.remove_support(model_id, support_id) {
                    return Err(
                        self.agent_error("unknown_support", "Unknown model_id or support_id")
                    );
                }
                self.selected_support = None;
                self.invalidate_job();
                self.agent_event("supports_changed", None);
                Ok(agent_success(self.revision, json!({"deleted": support_id})))
            }
            "supports.clear" => {
                let model_id = required_u64(&arguments, "model_id")?;
                if !self.scene.clear_supports(model_id) {
                    return Err(self.agent_error("unknown_model", "Unknown model_id"));
                }
                self.selected_support = None;
                self.two_point_start = None;
                self.invalidate_job();
                self.agent_event("supports_changed", None);
                Ok(agent_success(
                    self.revision,
                    json!({"model_id": model_id, "support_count": 0}),
                ))
            }
            "job.slice" => {
                self.slice_scope = match arguments.get("scope").and_then(Value::as_str) {
                    None => SliceScope::All,
                    Some("all") => SliceScope::All,
                    Some("active") => SliceScope::Active,
                    _ => {
                        return Err(
                            self.agent_error("invalid_arguments", "scope must be active or all")
                        )
                    }
                };
                self.start_agent_slice(ctx)
            }
            "job.get_state" => Ok(agent_success(self.revision, self.agent_job_state())),
            "job.estimate" => {
                let estimate = self
                    .estimate
                    .or_else(|| self.job.as_deref().map(PrintEstimate::from_job))
                    .ok_or_else(|| self.agent_error("missing_job", "No sliced job is available"))?;
                Ok(agent_success(
                    self.revision,
                    json!({
                        "print_time_s": estimate.print_time_s,
                        "layer_count": estimate.layer_count,
                        "resin_volume_ml": estimate.resin_volume_ml,
                        "support_volume_ml": estimate.support_volume_ml,
                        "resin_weight_g": estimate.resin_weight_g,
                        "resin_cost": estimate.resin_cost,
                    }),
                ))
            }
            "gui.set_tab" | "gui.set_view" => {
                let value = arguments
                    .get("tab")
                    .or_else(|| arguments.get("view"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let tab = match value {
                    "prepare" | "model" => WorkspaceTab::Prepare,
                    "preview" | "layers" => WorkspaceTab::Preview,
                    "print" => WorkspaceTab::Print,
                    _ => {
                        return Err(self.agent_error(
                            "invalid_arguments",
                            "Expected prepare, preview or print",
                        ))
                    }
                };
                self.set_workspace_tab(tab);
                self.agent_event("view_changed", None);
                Ok(agent_success(self.revision, self.agent_state()))
            }
            "gui.set_camera" => {
                if let Some(value) = arguments.get("yaw").and_then(Value::as_f64) {
                    self.orbit.yaw = finite_f32(value)?;
                }
                if let Some(value) = arguments.get("pitch").and_then(Value::as_f64) {
                    self.orbit.pitch = finite_f32(value)?;
                }
                if let Some(value) = arguments.get("zoom").and_then(Value::as_f64) {
                    let zoom = finite_f32(value)?;
                    if zoom <= 0.0 {
                        return Err(self.agent_error("invalid_arguments", "zoom must be positive"));
                    }
                    self.orbit.zoom = zoom;
                }
                if let Some(value) = arguments.get("pan_mm") {
                    self.orbit.pan = parse_vector(value)?;
                }
                self.agent_event("view_changed", None);
                Ok(agent_success(self.revision, self.agent_state()))
            }
            "gui.set_section" => {
                let enabled = arguments
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| {
                        self.agent_error("invalid_arguments", "enabled must be a boolean")
                    })?;
                self.section.enabled = enabled;
                if let Some(value) = arguments.get("axis") {
                    self.section.axis = serde_json::from_value(value.clone()).map_err(|error| {
                        self.agent_error("invalid_arguments", error.to_string())
                    })?;
                }
                if let Some(value) = arguments.get("position_mm").and_then(Value::as_f64) {
                    self.section.position_mm = finite_f32(value)?;
                }
                if let Some(value) = arguments.get("flipped").and_then(Value::as_bool) {
                    self.section.flipped = value;
                }
                if let Some(value) = arguments.get("capped").and_then(Value::as_bool) {
                    self.section.capped = value;
                }
                if enabled {
                    self.view_mode.select(ViewMode::Model, false);
                }
                self.agent_event("view_changed", None);
                Ok(agent_success(
                    self.revision,
                    json!({"section": {"enabled": self.section.enabled, "axis": self.section.axis, "position_mm": self.section.position_mm, "flipped": self.section.flipped, "capped": self.section.capped}}),
                ))
            }
            "gui.focus_model" => {
                let id = required_u64(&arguments, "model_id")?;
                let model = self
                    .scene
                    .model(id)
                    .ok_or_else(|| self.agent_error("unknown_model", "Unknown model_id"))?;
                let (low, high) = model.world_bounds();
                self.orbit.pan = [
                    (low[0] + high[0]) * 0.5,
                    (low[1] + high[1]) * 0.5,
                    (low[2] + high[2]) * 0.5,
                ];
                self.scene.select(id);
                self.set_workspace_tab(WorkspaceTab::Prepare);
                self.agent_event("view_changed", None);
                Ok(agent_success(self.revision, self.agent_state()))
            }
            "gui.focus_layer" => {
                let layer = required_u64(&arguments, "layer")? as u32;
                let count = self.job.as_ref().map_or(0, |job| job.layers.len());
                if count == 0 {
                    return Err(self.agent_error("missing_job", "No sliced job is available"));
                }
                self.layer_selection.set_number(layer, count);
                self.set_workspace_tab(WorkspaceTab::Preview);
                self.agent_event("layer_changed", None);
                Ok(agent_success(self.revision, self.agent_state()))
            }
            "gui.show_notification" => {
                let message = required_string(&arguments, "message")?;
                if message.chars().count() > 1024 {
                    return Err(self.agent_error("invalid_arguments", "Notification is too long"));
                }
                self.status = message.into();
                self.status_is_error = false;
                Ok(agent_success(self.revision, json!({"shown": true})))
            }
            _ => Err(self.agent_error(
                "unknown_tool",
                format!("GUI command is not available: {command}"),
            )),
        }
    }

    pub(super) fn agent_control_windows(&mut self, ctx: &egui::Context) {
        if self.show_agent_settings {
            let enabled_label = self.t(Text::AgentEnabled);
            let read_only_label = self.t(Text::AgentReadOnly);
            let mut open = true;
            let mut apply = false;
            let mut disconnect = false;
            egui::Window::new(self.t(Text::AgentControl))
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .show(ctx, |ui| {
                    ui.set_min_width(480.0);
                    if ui
                        .checkbox(&mut self.agent_ipc_enabled, enabled_label)
                        .changed()
                    {
                        apply = true;
                    }
                    if ui
                        .checkbox(&mut self.agent_read_only, read_only_label)
                        .changed()
                    {
                        if let Some(ipc) = &self.agent_ipc {
                            ipc.set_read_only(self.agent_read_only);
                        }
                    }
                    ui.label(self.t(Text::AgentEndpoint));
                    ui.text_edit_singleline(&mut self.agent_endpoint_input);
                    if ui.button(self.t(Text::AgentApply)).clicked() {
                        apply = true;
                    }
                    ui.separator();
                    ui.label(RichText::new(self.t(Text::AgentSessions)).color(theme::TEXT));
                    let sessions = self
                        .agent_ipc
                        .as_ref()
                        .map(|ipc| {
                            ipc.sessions()
                                .into_iter()
                                .map(|session| {
                                    (session.session_id, session.endpoint, session.read_only)
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    if sessions.is_empty() {
                        ui.label(RichText::new(self.t(Text::AgentNoSessions)).color(theme::MUTED));
                    }
                    for (session_id, endpoint, read_only) in sessions {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(session_id);
                                ui.label(
                                    RichText::new(endpoint.display().to_string())
                                        .color(theme::MUTED)
                                        .small(),
                                );
                            });
                            ui.label(if read_only {
                                self.t(Text::AgentReadOnly)
                            } else {
                                self.t(Text::AgentActive)
                            });
                        });
                        if ui.button(self.t(Text::DisconnectAgent)).clicked() {
                            disconnect = true;
                        }
                    }
                });
            self.show_agent_settings = open;
            if disconnect {
                if let Some(ipc) = &self.agent_ipc {
                    ipc.disconnect();
                }
            }
            if apply {
                self.apply_agent_settings(ctx);
            }
        }
        self.agent_confirmation(ctx);
    }

    fn apply_agent_settings(&mut self, ctx: &egui::Context) {
        if !self.agent_ipc_enabled {
            if let Some(pending) = self.pending_agent_confirmation.take() {
                let error = Err(self.agent_error(
                    "confirmation_denied",
                    "Agent control was disabled before approval",
                ));
                let _ = pending
                    .request
                    .response
                    .send(IpcResponse::from_result(error));
            }
            self.agent_ipc = None;
            return;
        }
        let endpoint = (!self.agent_endpoint_input.trim().is_empty())
            .then(|| std::path::PathBuf::from(self.agent_endpoint_input.trim()));
        let requested_endpoint = endpoint
            .clone()
            .unwrap_or_else(lumislice_control::default_gui_endpoint);
        if self
            .agent_ipc
            .as_ref()
            .is_some_and(|ipc| ipc.endpoint() == requested_endpoint)
        {
            if let Some(ipc) = &self.agent_ipc {
                ipc.set_read_only(self.agent_read_only);
            }
            return;
        }
        match crate::agent_ipc::AgentIpc::spawn(endpoint, self.agent_read_only, ctx) {
            Ok(ipc) => {
                self.agent_endpoint_input = ipc.endpoint().display().to_string();
                self.agent_ipc = Some(ipc);
                self.agent_ipc_enabled = true;
                self.status_is_error = false;
            }
            Err(error) => {
                self.agent_ipc_enabled = self.agent_ipc.is_some();
                self.set_error(error);
            }
        }
    }

    fn agent_confirmation(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_agent_confirmation.as_ref() else {
            return;
        };
        let summary = pending.summary.clone();
        let mut decision = None;
        egui::Window::new(self.t(Text::AgentConfirmTitle))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(self.t(Text::AgentConfirmPrompt));
                ui.label(RichText::new(summary).color(theme::ACCENT));
                ui.horizontal(|ui| {
                    if ui.button(self.t(Text::AgentApprove)).clicked() {
                        decision = Some(true);
                    }
                    if ui.button(self.t(Text::AgentDeny)).clicked() {
                        decision = Some(false);
                    }
                });
            });
        let Some(approved) = decision else {
            return;
        };
        let pending = self.pending_agent_confirmation.take().unwrap();
        let result = if approved {
            let read_only = pending.request.read_only
                || self
                    .agent_ipc
                    .as_ref()
                    .is_some_and(crate::agent_ipc::AgentIpc::read_only);
            self.execute_agent(pending.request.envelope, read_only, ctx)
        } else {
            Err(self.agent_error("confirmation_denied", "The user denied the agent action"))
        };
        let _ = pending
            .request
            .response
            .send(IpcResponse::from_result(result));
    }

    fn start_agent_orient(
        &mut self,
        ctx: &egui::Context,
        model_id: ModelId,
    ) -> Result<ControlResult, ControlError> {
        if self.busy.is_some() {
            return Err(self.agent_error("busy", "Another GUI operation is running"));
        }
        let id = format!("gui-op-{}", self.agent_next_operation);
        self.agent_next_operation = self.agent_next_operation.saturating_add(1);
        self.agent_operations.insert(
            id.clone(),
            AgentOperation {
                command: "model.auto_orient".into(),
                status: "running".into(),
                completed: Some(0),
                total: None,
                result: None,
                error: None,
            },
        );
        self.agent_orient_operation = Some(id.clone());
        self.auto_orient_selected(ctx);
        self.agent_event("started", Some(&id));
        Ok(ControlResult {
            ok: true,
            revision: self.revision,
            operation_id: Some(id),
            result: json!({"status": "running", "model_id": model_id}),
            state_uri: STATE_URI.into(),
        })
    }

    pub(super) fn agent_orient_progress(&mut self, completed: usize, total: usize) {
        let Some(id) = self.agent_orient_operation.clone() else {
            return;
        };
        if let Some(operation) = self.agent_operations.get_mut(&id) {
            if operation.status == "running" {
                operation.completed = Some(completed as u64);
                operation.total = Some(total as u64);
                self.agent_event("progress", Some(&id));
            }
        }
    }

    pub(super) fn agent_orient_cancelled(&self) -> bool {
        self.agent_orient_operation.as_ref().is_some_and(|id| {
            self.agent_operations
                .get(id)
                .is_some_and(|operation| operation.status == "cancelled")
        })
    }

    pub(super) fn finish_agent_orient(
        &mut self,
        orientation: crate::orient::Orientation,
        model_id: ModelId,
    ) {
        let Some(id) = self.agent_orient_operation.take() else {
            return;
        };
        let estimate = orientation.support_estimate;
        if let Some(operation) = self.agent_operations.get_mut(&id) {
            if operation.status == "running" {
                operation.status = "succeeded".into();
                operation.result = Some(ControlResult {
                    ok: true,
                    revision: self.revision,
                    operation_id: Some(id.clone()),
                    result: json!({
                        "model_id": model_id,
                        "rotation_deg": orientation.rotation_deg,
                        "height_mm": orientation.height_mm,
                        "support_contacts": estimate.map(|estimate| estimate.contact_count),
                        "support_volume_mm3": estimate.map(|estimate| estimate.volume_mm3),
                        "visible_support_contacts": estimate.map(|estimate| estimate.visible_contact_count),
                        "protected_support_contacts": estimate.map(|estimate| estimate.protected_contact_count)
                    }),
                    state_uri: STATE_URI.into(),
                });
            }
        }
        self.agent_event("finished", Some(&id));
    }

    pub(super) fn fail_agent_orient(&mut self, message: &str) {
        let Some(id) = self.agent_orient_operation.take() else {
            return;
        };
        if let Some(operation) = self.agent_operations.get_mut(&id) {
            if operation.status == "running" {
                operation.status = "failed".into();
                operation.error = Some(ControlError::new(
                    self.revision,
                    "operation_failed",
                    message,
                ));
            }
        }
        self.agent_event("failed", Some(&id));
    }

    fn start_agent_supports(
        &mut self,
        ctx: &egui::Context,
        model_id: ModelId,
        level: SupportLevel,
        profile: SupportProfile,
    ) -> Result<ControlResult, ControlError> {
        if self.busy.is_some() {
            return Err(self.agent_error("busy", "Another GUI operation is running"));
        }
        let id = format!("gui-op-{}", self.agent_next_operation);
        self.agent_next_operation = self.agent_next_operation.saturating_add(1);
        self.agent_operations.insert(
            id.clone(),
            AgentOperation {
                command: "supports.auto".into(),
                status: "running".into(),
                completed: Some(0),
                total: None,
                result: None,
                error: None,
            },
        );
        self.agent_support_operation = Some(id.clone());
        self.agent_event("started", Some(&id));
        if !self.start_support_generation_for(model_id, level, profile, ctx) {
            self.agent_operations.remove(&id);
            self.agent_support_operation = None;
            return Err(self.agent_error("operation_failed", "Cannot start support generation"));
        }
        Ok(ControlResult {
            ok: true,
            revision: self.revision,
            operation_id: Some(id),
            result: json!({"status": "running", "model_id": model_id}),
            state_uri: STATE_URI.into(),
        })
    }

    pub(super) fn agent_support_cancelled(&self) -> bool {
        self.agent_support_operation.as_ref().is_some_and(|id| {
            self.agent_operations
                .get(id)
                .is_some_and(|operation| operation.status == "cancelled")
        })
    }

    pub(super) fn agent_support_progress(&mut self, completed: u32, total: u32) {
        let Some(id) = self.agent_support_operation.clone() else {
            return;
        };
        if let Some(operation) = self.agent_operations.get_mut(&id) {
            if operation.status == "running" {
                operation.completed = Some(u64::from(completed));
                operation.total = Some(u64::from(total));
                self.agent_event("progress", Some(&id));
            }
        }
    }

    pub(super) fn finish_agent_support(
        &mut self,
        model_id: ModelId,
        generated: usize,
        applied: bool,
    ) {
        let Some(id) = self.agent_support_operation.take() else {
            return;
        };
        if let Some(operation) = self.agent_operations.get_mut(&id) {
            if operation.status == "running" {
                operation.completed = Some(operation.total.unwrap_or(1));
                if applied {
                    operation.status = "succeeded".into();
                    operation.result = Some(ControlResult {
                        ok: true,
                        revision: self.revision,
                        operation_id: Some(id.clone()),
                        result: json!({
                            "model_id": model_id,
                            "automatic_contacts": generated,
                            "support_count": self.scene.model(model_id).map_or(0, |model| model.supports.len()),
                        }),
                        state_uri: STATE_URI.into(),
                    });
                } else {
                    operation.status = "revision_conflict".into();
                    operation.error = Some(ControlError::new(
                        self.revision,
                        "revision_conflict",
                        "The GUI changed while generating supports",
                    ));
                }
            }
        }
        self.agent_event("finished", Some(&id));
    }

    pub(super) fn fail_agent_support(&mut self, message: &str) {
        let Some(id) = self.agent_support_operation.take() else {
            return;
        };
        if let Some(operation) = self.agent_operations.get_mut(&id) {
            if operation.status == "running" {
                operation.status = "failed".into();
                operation.error = Some(ControlError::new(
                    self.revision,
                    "operation_failed",
                    message,
                ));
            }
        }
        self.agent_event("failed", Some(&id));
    }

    fn start_agent_slice(&mut self, ctx: &egui::Context) -> Result<ControlResult, ControlError> {
        if self.busy.is_some() {
            return Err(self.agent_error("busy", "Another GUI operation is running"));
        }
        let id = format!("gui-op-{}", self.agent_next_operation);
        self.agent_next_operation = self.agent_next_operation.saturating_add(1);
        self.agent_operations.insert(
            id.clone(),
            AgentOperation {
                command: "job.slice".into(),
                status: "running".into(),
                completed: Some(0),
                total: None,
                result: None,
                error: None,
            },
        );
        self.agent_slice_operation = Some(id.clone());
        self.agent_event("started", Some(&id));
        self.start_slicing(ctx);
        if self.busy != Some(Operation::Slice) {
            self.agent_operations.remove(&id);
            self.agent_slice_operation = None;
            return Err(self.agent_error("operation_failed", &self.status));
        }
        Ok(ControlResult {
            ok: true,
            revision: self.revision,
            operation_id: Some(id),
            result: json!({"status": "running"}),
            state_uri: STATE_URI.into(),
        })
    }

    pub(super) fn agent_slice_progress(&mut self, completed: u32, total: u32) {
        let Some(id) = self.agent_slice_operation.clone() else {
            return;
        };
        if let Some(operation) = self.agent_operations.get_mut(&id) {
            if operation.status == "running" {
                operation.completed = Some(u64::from(completed));
                operation.total = Some(u64::from(total));
                self.agent_event("progress", Some(&id));
            }
        }
    }

    pub(super) fn agent_slice_cancelled(&self) -> bool {
        self.agent_slice_operation.as_ref().is_some_and(|id| {
            self.agent_operations
                .get(id)
                .is_some_and(|operation| operation.status == "cancelled")
        })
    }

    pub(super) fn finish_agent_slice(&mut self, applied: bool) {
        let Some(id) = self.agent_slice_operation.take() else {
            return;
        };
        let revision = self.revision;
        let job_state = self.agent_job_state();
        if let Some(operation) = self.agent_operations.get_mut(&id) {
            if operation.status != "running" {
                return;
            }
            if applied {
                let result = ControlResult {
                    ok: true,
                    revision,
                    operation_id: Some(id.clone()),
                    result: job_state,
                    state_uri: STATE_URI.into(),
                };
                operation.status = "succeeded".into();
                operation.result = Some(result);
            } else {
                operation.status = "revision_conflict".into();
                operation.error = Some(ControlError::new(
                    revision,
                    "revision_conflict",
                    "The GUI changed while slicing",
                ));
            }
        }
        self.agent_event("finished", Some(&id));
    }

    pub(super) fn fail_agent_slice(&mut self, message: &str) {
        let Some(id) = self.agent_slice_operation.take() else {
            return;
        };
        if let Some(operation) = self.agent_operations.get_mut(&id) {
            if operation.status == "running" {
                operation.status = "failed".into();
                operation.error = Some(ControlError::new(
                    self.revision,
                    "operation_failed",
                    message,
                ));
            }
        }
        self.agent_event("failed", Some(&id));
    }

    fn cancel_agent_operation(&mut self, id: &str) {
        if let Some(operation) = self.agent_operations.get_mut(id) {
            if operation.status == "running" {
                operation.status = "cancelled".into();
                operation.error = Some(ControlError::new(
                    self.revision,
                    "operation_cancelled",
                    "Agent operation was cancelled",
                ));
                self.agent_event("cancelled", Some(id));
            }
        }
        if self.agent_support_operation.as_deref() == Some(id) {
            if let Some(cancel) = &self.support_cancel {
                cancel.store(true, Ordering::Relaxed);
            }
            self.support_cancel = None;
            self.agent_support_operation = None;
            self.support_generation_profile = None;
            self.support_generation_revision = None;
            self.worker_rx = None;
            self.busy = None;
            self.status = self.t(Text::Ready).into();
            self.status_is_error = false;
        }
    }

    fn agent_operation(&self, id: &str) -> Result<Value, ControlError> {
        let operation = self
            .agent_operations
            .get(id)
            .ok_or_else(|| self.agent_error("unknown_operation", "Unknown operation_id"))?;
        Ok(json!({
            "operation_id": id,
            "command": operation.command,
            "status": operation.status,
            "completed": operation.completed,
            "total": operation.total,
            "result": operation.result,
            "error": operation.error,
        }))
    }

    fn capture_agent_screenshot(
        &mut self,
        ctx: &egui::Context,
        request: crate::agent_ipc::AgentRequest,
    ) {
        let revision = self.revision;
        ctx.request_screenshot(move |image| {
            let result =
                encode_screenshot(&image, revision).map(|value| agent_success(revision, value));
            let _ = request.response.send(IpcResponse::from_result(result));
        });
    }

    fn agent_models(&self) -> Vec<Value> {
        self.scene.models().iter().map(|model| {
            let (low, high) = model.world_bounds();
            json!({"model_id": model.id, "name": model.name, "transform": {"position_mm": model.transform.position, "rotation_deg": model.transform.rotation_deg, "scale_percent_xyz": model.transform.scale_percent}, "bounds_mm": {"min": low, "max": high}, "supports": model.supports.len()})
        }).collect()
    }

    fn agent_bounds(&self) -> Value {
        let models: Vec<_> = self
            .scene
            .models()
            .iter()
            .map(|model| {
                let (low, high) = model.world_bounds();
                json!({"model_id": model.id, "min": low, "max": high})
            })
            .collect();
        json!({"models": models, "out_of_bounds": self.out_of_bounds})
    }

    fn agent_job_state(&self) -> Value {
        self.job.as_ref().map_or(json!({"present": false}), |job| {
            json!({
                "present": true,
                "job_id": "current",
                "job_revision": self.revision,
                "format_layers": job.layers.len(),
                "resolution": job.resolution,
                "first_z_mm": job.layers.first().map(|layer| layer.z_mm),
                "last_z_mm": job.layers.last().map(|layer| layer.z_mm),
            })
        })
    }

    fn agent_state(&self) -> Value {
        json!({
            "backend": "gui",
            "revision": self.revision,
            "project_path": self.project_path,
            "dirty": self.is_dirty(),
            "selected_model": self.scene.selected(),
            "models": self.agent_models(),
            "job": self.agent_job_state(),
            "printer_id": self.printer().id,
            "resin_id": self.selected_resin.map(|index| self.resins[index].id.clone()),
            "tab": match self.workspace_tab { WorkspaceTab::Prepare => "prepare", WorkspaceTab::Preview => "preview", WorkspaceTab::Print => "print" },
            "view": match self.view_mode { ViewMode::Model => "model", ViewMode::Layers => "layers" },
            "selected_layer": self.job.as_ref().and_then(|job| self.layer_selection.number(job.layers.len())),
            "camera": {"yaw": self.orbit.yaw, "pitch": self.orbit.pitch, "zoom": self.orbit.zoom, "pan_mm": self.orbit.pan},
            "agent_active": self.agent_ipc.as_ref().is_some_and(|ipc| ipc.is_active()),
        })
    }

    pub(super) fn agent_event(&mut self, kind: &str, operation_id: Option<&str>) {
        self.agent_event_sequence = self.agent_event_sequence.saturating_add(1);
        self.agent_events.push_back(json!({
            "sequence": self.agent_event_sequence,
            "kind": kind,
            "operation_id": operation_id,
            "command": operation_id.and_then(|id| self.agent_operations.get(id)).map(|operation| operation.command.clone()),
            "revision": self.revision,
            "completed": operation_id.and_then(|id| self.agent_operations.get(id)).and_then(|operation| operation.completed),
            "total": operation_id.and_then(|id| self.agent_operations.get(id)).and_then(|operation| operation.total),
        }));
        while self.agent_events.len() > 2048 {
            self.agent_events.pop_front();
        }
    }

    fn agent_error(&self, code: &str, message: impl Into<String>) -> ControlError {
        ControlError::new(self.revision, code, message)
    }
}

fn agent_success(revision: u64, result: Value) -> ControlResult {
    ControlResult {
        ok: true,
        revision,
        operation_id: None,
        result,
        state_uri: STATE_URI.into(),
    }
}

fn agent_read_only(command: &str) -> bool {
    matches!(
        command,
        "session.info"
            | "session.capabilities"
            | "project.get_state"
            | "events.read"
            | "operation.status"
            | "operation.wait"
            | "model.list"
            | "supports.list"
            | "scene.bounds"
            | "job.get_state"
            | "job.estimate"
            | "gui.get_state"
            | "gui.screenshot"
    )
}

fn agent_confirmation_required(command: &str) -> bool {
    matches!(
        command,
        "model.delete" | "supports.delete" | "supports.clear"
    )
}

fn required_string<'a>(arguments: &'a Value, name: &str) -> Result<&'a str, ControlError> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ControlError::new(0, "invalid_arguments", format!("{name} is required")))
}

fn required_u64(arguments: &Value, name: &str) -> Result<u64, ControlError> {
    arguments
        .get(name)
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .ok_or_else(|| {
            ControlError::new(
                0,
                "invalid_arguments",
                format!("{name} must be a positive integer"),
            )
        })
}

fn parse_vector(value: &Value) -> Result<[f32; 3], ControlError> {
    let values = value
        .as_array()
        .filter(|values| values.len() == 3)
        .ok_or_else(|| {
            ControlError::new(0, "invalid_arguments", "Expected a three-element vector")
        })?;
    let mut result = [0.0; 3];
    for (index, value) in values.iter().enumerate() {
        result[index] = finite_f32(value.as_f64().ok_or_else(|| {
            ControlError::new(0, "invalid_arguments", "Vector values must be numbers")
        })?)?;
    }
    Ok(result)
}

fn parse_vector2(value: &Value) -> Result<[f32; 2], ControlError> {
    let values = value
        .as_array()
        .filter(|values| values.len() == 2)
        .ok_or_else(|| {
            ControlError::new(0, "invalid_arguments", "Expected a two-element vector")
        })?;
    let mut result = [0.0; 2];
    for (index, value) in values.iter().enumerate() {
        result[index] = finite_f32(value.as_f64().ok_or_else(|| {
            ControlError::new(0, "invalid_arguments", "Vector values must be numbers")
        })?)?;
    }
    Ok(result)
}

fn optional_f32(arguments: &Value, name: &str) -> Result<Option<f32>, ControlError> {
    arguments
        .get(name)
        .map(|value| {
            value
                .as_f64()
                .ok_or_else(|| {
                    ControlError::new(0, "invalid_arguments", format!("{name} must be a number"))
                })
                .and_then(finite_f32)
        })
        .transpose()
}

fn finite_f32(value: f64) -> Result<f32, ControlError> {
    if value.is_finite() && value >= f64::from(f32::MIN) && value <= f64::from(f32::MAX) {
        Ok(value as f32)
    } else {
        Err(ControlError::new(
            0,
            "invalid_arguments",
            "Value must be finite",
        ))
    }
}

fn encode_screenshot(image: &egui::ColorImage, revision: u64) -> Result<Value, ControlError> {
    let [width, height] = image.resolution();
    let mut rgba = Vec::with_capacity(width.saturating_mul(height).saturating_mul(4));
    for pixel in image.pixels() {
        rgba.extend_from_slice(&pixel.to_array());
    }
    let image = image::RgbaImage::from_raw(width as u32, height as u32, rgba).ok_or_else(|| {
        ControlError::new(
            revision,
            "screenshot_failed",
            "Invalid application image dimensions",
        )
    })?;
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut encoded, image::ImageFormat::Png)
        .map_err(|error| ControlError::new(revision, "screenshot_failed", error.to_string()))?;
    let bytes = encoded.into_inner();
    if bytes.len() > 12 * 1024 * 1024 {
        return Err(ControlError::new(
            revision,
            "screenshot_failed",
            "Application screenshot exceeds the size limit",
        ));
    }
    Ok(json!({
        "mime_type": "image/png",
        "base64": base64::engine::general_purpose::STANDARD.encode(bytes),
        "width": width,
        "height": height,
        "revision": revision,
        "scope": "application_window",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_destructive_gui_scene_commands_require_approval() {
        for command in ["model.delete", "supports.delete", "supports.clear"] {
            assert!(agent_confirmation_required(command));
            assert!(!agent_read_only(command));
        }
        for command in [
            "model.transform",
            "project.undo",
            "job.slice",
            "supports.auto",
        ] {
            assert!(!agent_confirmation_required(command));
        }
    }

    #[test]
    fn read_only_sessions_keep_inspection_and_reject_mutations() {
        for command in [
            "session.info",
            "model.list",
            "supports.list",
            "gui.get_state",
            "gui.screenshot",
        ] {
            assert!(agent_read_only(command), "{command}");
        }
        for command in [
            "model.delete",
            "supports.auto",
            "supports.delete",
            "supports.clear",
            "model.transform",
        ] {
            assert!(!agent_read_only(command), "{command}");
        }
    }
}
