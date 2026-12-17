use super::*;
use base64::Engine;
use lumislice_control::{ControlError, ControlResult, IpcResponse, PROTOCOL_VERSION, STATE_URI};
use serde_json::{json, Value};

const AGENT_CONFIRMATION_TTL: Duration = Duration::from_secs(60);
const MAX_AGENT_CONFIRMATIONS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgentApprovalStatus {
    Pending,
    Approved,
    Denied,
}

pub(super) struct AgentApproval {
    pub id: String,
    pub command: String,
    pub status: AgentApprovalStatus,
    arguments: Value,
    fingerprint: String,
    token: String,
    revision: u64,
    expires: Instant,
}

pub(super) struct AgentApprovalQueue {
    entries: VecDeque<AgentApproval>,
    used_tokens: HashSet<String>,
    next_id: u64,
}

impl AgentApprovalQueue {
    pub fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            used_tokens: HashSet::new(),
            next_id: 1,
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.used_tokens.clear();
    }

    pub fn pending(&self) -> impl Iterator<Item = &AgentApproval> {
        self.entries
            .iter()
            .filter(|entry| entry.status == AgentApprovalStatus::Pending)
    }

    pub fn decide(&mut self, confirmation_id: &str, approved: bool) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == confirmation_id)
        {
            entry.status = if approved {
                AgentApprovalStatus::Approved
            } else {
                AgentApprovalStatus::Denied
            };
        }
    }

    fn authorize(
        &mut self,
        command: &str,
        arguments: &mut Value,
        revision: u64,
    ) -> Result<(), ControlError> {
        self.prune();
        let object = arguments.as_object_mut().ok_or_else(|| {
            ControlError::new(revision, "invalid_arguments", "Arguments must be an object")
        })?;
        let token = object
            .remove("confirmation_token")
            .map(|value| {
                value.as_str().map(str::to_owned).ok_or_else(|| {
                    ControlError::new(
                        revision,
                        "invalid_arguments",
                        "confirmation_token must be a string",
                    )
                })
            })
            .transpose()?;
        let fingerprint = confirmation_fingerprint(command, arguments);
        if let Some(token) = token {
            let Some(index) = self.entries.iter().position(|entry| entry.token == token) else {
                let code = if self.used_tokens.contains(&token) {
                    "confirmation_reused"
                } else {
                    "confirmation_mismatch"
                };
                return Err(ControlError::new(
                    revision,
                    code,
                    "GUI confirmation token is unknown, expired, or already used",
                ));
            };
            let entry = &self.entries[index];
            if entry.status == AgentApprovalStatus::Denied {
                return Err(ControlError::new(
                    revision,
                    "confirmation_denied",
                    "The GUI user denied this operation",
                ));
            }
            if entry.status != AgentApprovalStatus::Approved {
                return Err(gui_confirmation_challenge(entry, revision));
            }
            if entry.revision != revision {
                self.entries.remove(index);
                return Err(ControlError::new(
                    revision,
                    "revision_conflict",
                    "The GUI changed after this operation was approved; request fresh approval",
                ));
            }
            if entry.fingerprint != fingerprint {
                return Err(ControlError::new(
                    revision,
                    "confirmation_mismatch",
                    "GUI confirmation is bound to a different operation or arguments",
                ));
            }
            self.entries.remove(index);
            self.used_tokens.insert(token);
            if self.used_tokens.len() > 1024 {
                self.used_tokens.clear();
            }
            return Ok(());
        }

        let index = self
            .entries
            .iter()
            .position(|entry| {
                entry.fingerprint == fingerprint
                    && entry.revision == revision
                    && entry.status != AgentApprovalStatus::Denied
            })
            .unwrap_or_else(|| {
                let id = format!("gui-confirmation-{}", self.next_id);
                self.next_id = self.next_id.saturating_add(1);
                let unique = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                let token = format!("{id}-{}-{unique}", std::process::id());
                self.entries.push_back(AgentApproval {
                    id,
                    command: command.into(),
                    status: AgentApprovalStatus::Pending,
                    arguments: arguments.clone(),
                    fingerprint,
                    token,
                    revision,
                    expires: Instant::now() + AGENT_CONFIRMATION_TTL,
                });
                while self.entries.len() > MAX_AGENT_CONFIRMATIONS {
                    self.entries.pop_front();
                }
                self.entries.len() - 1
            });
        Err(gui_confirmation_challenge(&self.entries[index], revision))
    }

    fn resolve(
        &mut self,
        confirmation_id: &str,
        approved: bool,
        revision: u64,
    ) -> Result<Value, ControlError> {
        self.prune();
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == confirmation_id)
            .ok_or_else(|| {
                ControlError::new(
                    revision,
                    "unknown_confirmation",
                    "Unknown or expired GUI confirmation_id",
                )
            })?;
        if !approved {
            entry.status = AgentApprovalStatus::Denied;
            return Ok(json!({"approved": false}));
        }
        match entry.status {
            AgentApprovalStatus::Pending => Err(ControlError::new(
                revision,
                "gui_approval_pending",
                "Approve or deny this operation in the running MEAIS Lumislice GUI",
            )),
            AgentApprovalStatus::Denied => Err(ControlError::new(
                revision,
                "confirmation_denied",
                "The GUI user denied this operation",
            )),
            AgentApprovalStatus::Approved => Ok(json!({
                "approved": true,
                "confirmation_token": entry.token,
                "expires_in_ms": entry.expires.saturating_duration_since(Instant::now()).as_millis(),
            })),
        }
    }

    fn prune(&mut self) {
        let now = Instant::now();
        self.entries.retain(|entry| entry.expires > now);
    }
}

fn confirmation_fingerprint(command: &str, arguments: &Value) -> String {
    format!(
        "{command}:{}",
        serde_json::to_string(arguments).unwrap_or_default()
    )
}

fn gui_confirmation_challenge(entry: &AgentApproval, revision: u64) -> ControlError {
    let mut error = ControlError::new(
        revision,
        "confirmation_required",
        format!(
            "Approve {} in the running MEAIS Lumislice GUI",
            entry.command
        ),
    );
    error.details = Some(json!({
        "confirmation_id": entry.id,
        "expires_in_ms": entry.expires.saturating_duration_since(Instant::now()).as_millis(),
        "action": entry.command,
        "target": {"command": entry.command, "arguments": entry.arguments},
        "approval_method": "gui",
    }));
    error
}

impl LumisliceApp {
    pub(super) fn poll_agent_ipc(&mut self, ctx: &egui::Context) {
        if self.agent_ipc.as_ref().is_some_and(|ipc| !ipc.is_active()) {
            self.agent_approvals.clear();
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
            self.status = "Agent active".into();
            self.status_is_error = false;
            if request.envelope.command == "gui.screenshot" {
                self.capture_agent_screenshot(ctx, request);
                continue;
            }
            let result = self.execute_agent(request.envelope, request.read_only, ctx);
            let _ = request.response.send(IpcResponse::from_result(result));
        }
    }

    fn execute_agent(
        &mut self,
        mut envelope: lumislice_control::CommandEnvelope,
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
        if envelope.command == "confirmation.resolve" {
            if read_only {
                return Err(self.agent_error("read_only", "This GUI connection is read-only"));
            }
            let confirmation_id = required_string(&envelope.arguments, "confirmation_id")?;
            let approved = envelope
                .arguments
                .get("approved")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            return self
                .agent_approvals
                .resolve(confirmation_id, approved, self.revision)
                .map(|result| agent_success(self.revision, result));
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
        let tool = lumislice_control::gui_tool_specs()
            .into_iter()
            .find(|tool| tool.name == envelope.command);
        if let Some(tool) = &tool {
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
        if tool
            .as_ref()
            .is_some_and(|tool| tool.annotations["destructiveHint"] == true)
        {
            self.agent_approvals.authorize(
                &envelope.command,
                &mut envelope.arguments,
                self.revision,
            )?;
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
                    "approval_method": "gui",
                    "pending_approvals": self.agent_approvals.pending().count(),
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
                }
                match command {
                    "model.lay_on_plate" => self.drop_selected_on_plate(),
                    "model.auto_orient" => self.auto_orient_selected(),
                    _ => self.fit_selected_to_plate(),
                }
                let rotation = (command == "model.auto_orient").then(|| {
                    self.scene
                        .model(id)
                        .map(|model| model.transform.rotation_deg)
                });
                Ok(agent_success(
                    self.revision,
                    json!({"model_id": id, "rotation_deg": rotation}),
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
            "scene.bounds" => Ok(agent_success(self.revision, self.agent_bounds())),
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

    pub(super) fn agent_approval_dialog(&mut self, ctx: &egui::Context) {
        self.agent_approvals.prune();
        let pending: Vec<(String, String)> = self
            .agent_approvals
            .pending()
            .map(|entry| (entry.id.clone(), entry.command.clone()))
            .collect();
        if pending.is_empty() {
            return;
        }
        let mut decision = None;
        egui::Window::new("Agent approval required")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label("A connected AI agent requests these changes.");
                ui.label("After approval, the agent must retry the operation with its token.");
                for (id, command) in pending {
                    ui.horizontal(|ui| {
                        ui.label(command);
                        if ui.button("Approve").clicked() {
                            decision = Some((id.clone(), true));
                        }
                        if ui.button("Deny").clicked() {
                            decision = Some((id, false));
                        }
                    });
                }
            });
        if let Some((id, approved)) = decision {
            self.agent_approvals.decide(&id, approved);
        }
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
            | "scene.bounds"
            | "job.get_state"
            | "job.estimate"
            | "gui.get_state"
            | "gui.screenshot"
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

    fn challenge(queue: &mut AgentApprovalQueue, arguments: &mut Value) -> String {
        let error = queue
            .authorize("model.transform", arguments, 7)
            .unwrap_err();
        assert_eq!(error.code, "confirmation_required");
        assert_eq!(error.details.unwrap()["approval_method"], "gui");
        queue.pending().next().unwrap().id.clone()
    }

    #[test]
    fn gui_approval_is_required_and_token_is_single_use() {
        let mut queue = AgentApprovalQueue::new();
        let mut arguments = json!({"model_id": 1, "position_mm": [1.0, 2.0, 3.0]});
        let id = challenge(&mut queue, &mut arguments);
        assert_eq!(
            queue.resolve(&id, true, 7).unwrap_err().code,
            "gui_approval_pending"
        );

        queue.decide(&id, true);
        let token = queue.resolve(&id, true, 7).unwrap()["confirmation_token"]
            .as_str()
            .unwrap()
            .to_owned();
        arguments["confirmation_token"] = json!(token);
        queue
            .authorize("model.transform", &mut arguments, 7)
            .unwrap();
        assert!(arguments.get("confirmation_token").is_none());
        assert_eq!(queue.pending().count(), 0);

        arguments["confirmation_token"] = json!(token);
        assert_eq!(
            queue
                .authorize("model.transform", &mut arguments, 7)
                .unwrap_err()
                .code,
            "confirmation_reused"
        );
    }

    #[test]
    fn gui_approval_binds_arguments_revision_and_denial() {
        let mut queue = AgentApprovalQueue::new();
        let original = json!({"model_id": 1});
        let mut arguments = original.clone();
        let id = challenge(&mut queue, &mut arguments);
        queue.decide(&id, true);
        let token = queue.resolve(&id, true, 7).unwrap()["confirmation_token"]
            .as_str()
            .unwrap()
            .to_owned();

        let mut changed = json!({"model_id": 2, "confirmation_token": token});
        assert_eq!(
            queue
                .authorize("model.transform", &mut changed, 7)
                .unwrap_err()
                .code,
            "confirmation_mismatch"
        );
        let mut stale = original.clone();
        stale["confirmation_token"] = json!(token);
        assert_eq!(
            queue
                .authorize("model.transform", &mut stale, 8)
                .unwrap_err()
                .code,
            "revision_conflict"
        );

        let mut denied_arguments = original;
        let denied_id = challenge(&mut queue, &mut denied_arguments);
        queue.decide(&denied_id, false);
        assert_eq!(
            queue.resolve(&denied_id, true, 7).unwrap_err().code,
            "confirmation_denied"
        );
    }

    #[test]
    fn read_only_dispatch_matches_tool_annotations() {
        for tool in lumislice_control::gui_tool_specs() {
            assert_eq!(
                agent_read_only(tool.name),
                tool.annotations["readOnlyHint"] == true,
                "read-only mismatch: {}",
                tool.name
            );
            if tool.annotations["destructiveHint"] == true {
                assert!(tool.input_schema["properties"]
                    .get("confirmation_token")
                    .is_some());
            }
        }
    }
}
