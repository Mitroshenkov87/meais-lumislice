use crate::{
    operations::{
        ControlEvent, OperationRegistry, OperationSnapshot, OperationStatus, WorkerOutcome,
    },
    revision_conflict, success, CommandEnvelope, ControlError, ControlResult, PROTOCOL_VERSION,
};
use lumislice_core::{
    OutputFormatCatalog, PrintEstimate, PrintJob, Printer, PrinterDatabase, ResinDatabase,
    ResinProfile,
};
use lumislice_supports::{SupportLevel, SupportStructure};
use lumislice_workflow::{
    engine, orient, output,
    print_settings::PrintSettings,
    project,
    scene::{ArrangeOptions, ModelId, Scene, SupportOrigin, Transform},
};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct HeadlessSession {
    scene: Scene,
    printers: Vec<Printer>,
    selected_printer: usize,
    resins: Vec<ResinProfile>,
    selected_resin: Option<usize>,
    settings: PrintSettings,
    output_catalog: OutputFormatCatalog,
    project_path: Option<PathBuf>,
    dirty: bool,
    job: Option<PrintJob>,
    revision: u64,
    job_revision: u64,
    requests: HashMap<String, (String, ControlResult)>,
    request_order: VecDeque<String>,
    operations: OperationRegistry,
    audit: VecDeque<Value>,
}

impl HeadlessSession {
    pub fn new() -> Result<Self, String> {
        let printers = PrinterDatabase::built_in().map_err(|error| error.to_string())?;
        let selected_printer = printers
            .printers()
            .iter()
            .position(|printer| printer.id == "elegoo-mars-3-pro")
            .unwrap_or(0);
        let printers = printers.printers().to_vec();
        let resins = ResinDatabase::built_in().map_err(|error| error.to_string())?;
        let resins = resins.profiles().to_vec();
        let selected_resin = resins
            .iter()
            .position(|resin| resin.matches_printer(&printers[selected_printer]));
        let settings = PrintSettings::from_profiles(
            &printers[selected_printer],
            selected_resin.map(|index| &resins[index]),
        );
        Ok(Self {
            scene: Scene::default(),
            printers,
            selected_printer,
            resins,
            selected_resin,
            settings,
            output_catalog: OutputFormatCatalog::built_in().map_err(|error| error.to_string())?,
            project_path: None,
            dirty: false,
            job: None,
            revision: 0,
            job_revision: 0,
            requests: HashMap::new(),
            request_order: VecDeque::new(),
            operations: OperationRegistry::new(Duration::from_secs(15 * 60)),
            audit: VecDeque::new(),
        })
    }

    pub fn open_project(path: &Path) -> Result<Self, String> {
        let mut session = Self::new()?;
        let result = session
            .execute(
                "project.open",
                json!({"path": path}),
                None,
                format!("open-{}", path.display()),
            )
            .map_err(|error| error.message)?;
        let _ = result;
        Ok(session)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn call(&mut self, envelope: CommandEnvelope) -> Result<ControlResult, ControlError> {
        if envelope.protocol_version != PROTOCOL_VERSION {
            return Err(ControlError::new(
                self.revision,
                "protocol_version",
                format!("Expected control protocol version {PROTOCOL_VERSION}"),
            ));
        }
        self.execute(
            &envelope.command,
            envelope.arguments,
            envelope.expected_revision,
            envelope.request_id,
        )
    }

    pub fn execute(
        &mut self,
        command: &str,
        arguments: Value,
        expected_revision: Option<u64>,
        request_id: String,
    ) -> Result<ControlResult, ControlError> {
        self.poll_operations();
        if request_id.trim().is_empty() {
            return Err(ControlError::new(
                self.revision,
                "invalid_request",
                "request_id must not be empty",
            ));
        }
        let fingerprint = format!(
            "{command}:{}",
            serde_json::to_string(&arguments).unwrap_or_default()
        );
        if let Some((cached_fingerprint, result)) = self.requests.get(&request_id) {
            if cached_fingerprint != &fingerprint {
                return Err(ControlError::new(
                    self.revision,
                    "idempotency_conflict",
                    "request_id was already used for another operation",
                ));
            }
            return Ok(result.clone());
        }
        if expected_revision.is_some_and(|expected| expected != self.revision) {
            return Err(revision_conflict(self.revision));
        }
        if is_async_operation(command) {
            let result =
                self.start_async(command, arguments, request_id.clone(), fingerprint.clone())?;
            self.cache_request(request_id.clone(), fingerprint, result.clone());
            self.audit(command, &request_id, "started");
            return Ok(result);
        }
        let (result, mutated) = self
            .dispatch(command, arguments)
            .map_err(|error| ControlError::new(self.revision, error_code(&error), error))?;
        if mutated {
            self.record_mutation(command)?;
        }
        let result = success(self.revision, result);
        self.cache_request(request_id.clone(), fingerprint, result.clone());
        self.audit(command, &request_id, "succeeded");
        Ok(result)
    }

    pub fn operation(&self, operation_id: &str) -> Result<OperationSnapshot, ControlError> {
        self.operations.snapshot(operation_id, self.revision)
    }

    pub fn cancel_operation(
        &mut self,
        operation_id: &str,
    ) -> Result<OperationSnapshot, ControlError> {
        self.operations.cancel(operation_id, self.revision)
    }

    pub fn wait_operation(
        &mut self,
        operation_id: &str,
        timeout: Duration,
    ) -> Result<ControlResult, ControlError> {
        let deadline = Instant::now() + timeout;
        loop {
            self.poll_operations();
            let snapshot = self.operations.snapshot(operation_id, self.revision)?;
            if snapshot.status.is_terminal() {
                if let Some(result) = snapshot.result {
                    return Ok(result);
                }
                return Err(snapshot.error.unwrap_or_else(|| {
                    ControlError::new(
                        self.revision,
                        "operation_failed",
                        "Operation finished without a result",
                    )
                }));
            }
            if Instant::now() >= deadline {
                return Err(ControlError::new(
                    self.revision,
                    "wait_timeout",
                    "The operation is still running; retry operation.wait",
                ));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn poll_operations(&mut self) {
        let completed = self.operations.poll(self.revision);
        for completed in completed {
            let id = completed.operation_id.clone();
            if completed.starting_revision != self.revision {
                let error = revision_conflict(self.revision);
                self.operations.finish(
                    &id,
                    OperationStatus::RevisionConflict,
                    None,
                    Some(error),
                    self.revision,
                );
                continue;
            }
            let mut outcome = match completed.outcome {
                Ok(outcome) => outcome,
                Err(error) => {
                    self.operations.finish(
                        &id,
                        OperationStatus::Failed,
                        None,
                        Some(error),
                        self.revision,
                    );
                    continue;
                }
            };
            let applied = outcome.apply.take().map_or(Ok(()), |apply| apply(self));
            if let Err(message) = applied {
                self.operations.finish(
                    &id,
                    OperationStatus::Failed,
                    None,
                    Some(ControlError::new(
                        self.revision,
                        "operation_failed",
                        message,
                    )),
                    self.revision,
                );
                continue;
            }
            if outcome.mutated {
                if let Err(error) = self.record_mutation(&completed.command) {
                    self.operations.finish(
                        &id,
                        OperationStatus::Failed,
                        None,
                        Some(error),
                        self.revision,
                    );
                    continue;
                }
            }
            let result =
                ControlResult::operation(self.revision, id.clone(), outcome.result.clone());
            self.cache_request(completed.request_id, completed.fingerprint, result.clone());
            self.operations.finish(
                &id,
                OperationStatus::Succeeded,
                Some(result),
                None,
                self.revision,
            );
        }
    }

    pub fn events(&self, after: u64, limit: usize) -> (Vec<ControlEvent>, bool, u64) {
        let (events, truncated) = self.operations.events(after, limit);
        (events, truncated, self.operations.latest_sequence())
    }

    pub fn cancel_all(&mut self) {
        self.operations.cancel_all(self.revision);
    }

    fn record_mutation(&mut self, command: &str) -> Result<(), ControlError> {
        self.revision = self.revision.checked_add(1).ok_or_else(|| {
            ControlError::new(
                self.revision,
                "revision_overflow",
                "Session revision overflow",
            )
        })?;
        match command {
            "job.slice" => self.job_revision = self.revision,
            "project.new" | "project.open" => self.dirty = false,
            _ => {
                self.dirty = true;
                if command != "job.export" {
                    self.job = None;
                }
            }
        }
        Ok(())
    }

    fn cache_request(&mut self, request_id: String, fingerprint: String, result: ControlResult) {
        if !self.requests.contains_key(&request_id) {
            self.request_order.push_back(request_id.clone());
        }
        self.requests.insert(request_id, (fingerprint, result));
        while self.request_order.len() > 1024 {
            if let Some(oldest) = self.request_order.pop_front() {
                self.requests.remove(&oldest);
            }
        }
    }

    fn audit(&mut self, command: &str, request_id: &str, outcome: &str) {
        self.audit.push_back(json!({
            "request_id": request_id,
            "operation": command,
            "revision": self.revision,
            "outcome": outcome,
        }));
        while self.audit.len() > 2048 {
            self.audit.pop_front();
        }
    }

    fn start_async(
        &mut self,
        command: &str,
        arguments: Value,
        request_id: String,
        fingerprint: String,
    ) -> Result<ControlResult, ControlError> {
        let timeout = arguments
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .map(Duration::from_millis);
        let starting_revision = self.revision;
        let worker: Box<
            dyn FnOnce(
                    Arc<std::sync::atomic::AtomicBool>,
                    crate::operations::Progress,
                ) -> Result<WorkerOutcome, String>
                + Send,
        > = match command {
            "supports.auto" => {
                let args: AutoSupportsArgs = parse(arguments).map_err(|error| {
                    ControlError::new(self.revision, "invalid_arguments", error)
                })?;
                let level: SupportLevel = args.level.parse::<SupportLevel>().map_err(|error| {
                    ControlError::new(self.revision, "invalid_arguments", error.to_string())
                })?;
                let model = self.scene.model(args.model_id).ok_or_else(|| {
                    ControlError::new(self.revision, "unknown_model", "Unknown model_id")
                })?;
                let mesh = model.world_mesh();
                let mut profile = self.scene.support_profile();
                profile.structure = args
                    .structure
                    .as_deref()
                    .map(parse_structure)
                    .transpose()
                    .map_err(|error| ControlError::new(self.revision, "invalid_arguments", error))?
                    .unwrap_or(profile.structure);
                profile.crosslinks = args.crosslinks.unwrap_or(profile.crosslinks);
                if let Some(spacing) = args.spacing_mm {
                    profile.xy_contact_spacing_mm = spacing;
                }
                profile.validate().map_err(|error| {
                    ControlError::new(self.revision, "invalid_arguments", error.to_string())
                })?;
                let layer_height = self.settings.layer_height_mm;
                let model_id = args.model_id;
                Box::new(move |cancel, progress| {
                    progress.report(0, Some(1));
                    progress.check(&cancel)?;
                    let contacts =
                        engine::automatic_supports_with_profile(&mesh, profile, layer_height)?;
                    progress.check(&cancel)?;
                    let count = contacts.len();
                    progress.report(1, Some(1));
                    Ok(WorkerOutcome {
                        result: json!({"model_id": model_id, "automatic_contacts": count}),
                        mutated: true,
                        apply: Some(Box::new(move |session| {
                            session.scene.set_support_profile(profile);
                            session
                                .scene
                                .regenerate_auto_supports_from_world(model_id, contacts, level);
                            Ok(())
                        })),
                        cleanup: None,
                    })
                })
            }
            "job.slice" => {
                let args: SliceArgs = parse(arguments).map_err(|error| {
                    ControlError::new(self.revision, "invalid_arguments", error)
                })?;
                let models = match args.scope.as_deref() {
                    Some("active") => vec![self
                        .scene
                        .selected_model()
                        .ok_or_else(|| {
                            ControlError::new(self.revision, "no_active_model", "No active model")
                        })?
                        .clone()],
                    None | Some("all") => self.scene.models().to_vec(),
                    _ => {
                        return Err(ControlError::new(
                            self.revision,
                            "invalid_arguments",
                            "scope must be active or all",
                        ))
                    }
                };
                if models.is_empty() {
                    return Err(ControlError::new(
                        self.revision,
                        "empty_scene",
                        "There are no models to slice",
                    ));
                }
                let machine = self.printer().machine_profile();
                let settings = self.settings.clone();
                let options = engine::SliceOptions {
                    support_structure: self.scene.support_profile().structure,
                    crosslinks: self.scene.support_profile().crosslinks,
                    support_parameters: Some(self.scene.support_profile()),
                };
                Box::new(move |cancel, progress| {
                    progress.report(0, None);
                    progress.check(&cancel)?;
                    let job = engine::slice_models_with_options_and_progress(
                        &models,
                        &machine,
                        &settings,
                        options,
                        |completed, total| {
                            progress.report(u64::from(completed), Some(u64::from(total)))
                        },
                    )?;
                    progress.check(&cancel)?;
                    let result = job_state(&job, starting_revision + 1);
                    Ok(WorkerOutcome {
                        result,
                        mutated: true,
                        apply: Some(Box::new(move |session| {
                            session.job = Some(job);
                            Ok(())
                        })),
                        cleanup: None,
                    })
                })
            }
            "job.export" => {
                let args: JobExportArgs = parse(arguments).map_err(|error| {
                    ControlError::new(self.revision, "invalid_arguments", error)
                })?;
                if args
                    .expected_job_revision
                    .is_some_and(|expected| expected != self.job_revision)
                {
                    return Err(revision_conflict(self.revision));
                }
                check_overwrite(&args.path, args.overwrite)
                    .map_err(|error| ControlError::new(self.revision, error_code(&error), error))?;
                let job = self.job.clone().ok_or_else(|| {
                    ControlError::new(self.revision, "missing_job", "Slice a job before exporting")
                })?;
                let format = output::resolve_output_format(
                    &self.output_catalog,
                    self.printer(),
                    args.format.as_deref(),
                )
                .map_err(|error| ControlError::new(self.revision, "invalid_arguments", error))?;
                output::validate_output_format(&self.output_catalog, self.printer(), &format)
                    .map_err(|error| {
                        ControlError::new(self.revision, "invalid_arguments", error)
                    })?;
                let printer = self.printer().clone();
                let path = args.path;
                let extension = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or("out");
                let unique = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                let temporary =
                    path.with_extension(format!("{extension}.{}-{unique}.tmp", std::process::id()));
                let worker_temporary = temporary.clone();
                let apply_temporary = temporary.clone();
                let apply_path = path.clone();
                Box::new(move |cancel, progress| {
                    progress.report(0, Some(1));
                    progress.check(&cancel)?;
                    let bytes = engine::export_with_options(
                        &job,
                        &printer,
                        &worker_temporary,
                        &format,
                        None,
                    )?;
                    progress.check(&cancel)?;
                    let format_name = format.extension().to_owned();
                    progress.report(1, Some(1));
                    Ok(WorkerOutcome {
                        result: json!({"path": path, "format": format_name, "bytes": bytes}),
                        mutated: false,
                        apply: Some(Box::new(move |_session| {
                            std::fs::rename(&apply_temporary, &apply_path)
                                .map_err(|error| error.to_string())?;
                            Ok(())
                        })),
                        cleanup: Some(Box::new(move || {
                            let _ = std::fs::remove_file(temporary);
                        })),
                    })
                })
            }
            _ => {
                return Err(ControlError::new(
                    self.revision,
                    "unknown_operation",
                    format!("Unknown asynchronous command: {command}"),
                ))
            }
        };
        self.operations.start(
            starting_revision,
            command,
            request_id,
            fingerprint,
            timeout,
            worker,
        )
    }

    fn dispatch(&mut self, command: &str, arguments: Value) -> Result<(Value, bool), String> {
        match command {
            "session.info" => Ok((self.session_info(), false)),
            "operation.status" => {
                let args: OperationArgs = parse(arguments)?;
                let operation = self
                    .operation(&args.operation_id)
                    .map_err(|error| format!("{}: {}", error.code, error.message))?;
                Ok((json!({"operation": operation}), false))
            }
            "operation.wait" => {
                let args: OperationWaitArgs = parse(arguments)?;
                let result = self
                    .wait_operation(
                        &args.operation_id,
                        Duration::from_millis(args.timeout_ms.unwrap_or(60_000).min(3_600_000)),
                    )
                    .map_err(|error| format!("{}: {}", error.code, error.message))?;
                Ok((result.result, false))
            }
            "operation.cancel" => {
                let args: OperationArgs = parse(arguments)?;
                let operation = self
                    .cancel_operation(&args.operation_id)
                    .map_err(|error| format!("{}: {}", error.code, error.message))?;
                Ok((json!({"operation": operation}), false))
            }
            "events.read" => {
                let args: EventsArgs = parse(arguments)?;
                let (events, truncated, latest_sequence) = self.events(
                    args.after_sequence.unwrap_or(0),
                    args.limit.unwrap_or(256).clamp(1, 2048),
                );
                Ok((
                    json!({"events": events, "truncated": truncated, "latest_sequence": latest_sequence}),
                    false,
                ))
            }
            "audit.read" => {
                let args: EventsArgs = parse(arguments)?;
                let entries: Vec<_> = self
                    .audit
                    .iter()
                    .rev()
                    .take(args.limit.unwrap_or(256).clamp(1, 2048))
                    .cloned()
                    .collect();
                Ok((json!({"entries": entries}), false))
            }
            "session.capabilities" => Ok((
                json!({
                    "backend": "headless",
                    "protocol_version": PROTOCOL_VERSION,
                    "enabled_formats": output::declared_output_formats(&self.output_catalog, self.printer()).into_iter().map(|choice| choice.suffix).collect::<Vec<_>>(),
                    "operations": crate::tool_specs().into_iter().map(|tool| tool.name).collect::<Vec<_>>(),
                    "unavailable": {
                        "gui_ipc": "phase_3_not_implemented",
                        "printer_send": "not_implemented",
                        "generation": "not_implemented",
                        "custom_profiles": "not_implemented"
                    }
                }),
                false,
            )),
            "project.new" => {
                parse::<Empty>(arguments)?;
                self.scene = Scene::default();
                self.project_path = None;
                self.job = None;
                Ok((self.project_state(), true))
            }
            "project.open" => {
                let args: PathArgs = parse(arguments)?;
                let loaded = project::load(&args.path)?;
                let active = loaded.platforms.active();
                self.scene = active.scene.clone();
                self.settings = active.print_profile.settings().clone();
                if let Some(index) = self
                    .printers
                    .iter()
                    .position(|printer| printer.id == active.printer.id)
                {
                    self.selected_printer = index;
                    self.printers[index] = active.printer.clone();
                } else {
                    self.printers.push(active.printer.clone());
                    self.selected_printer = self.printers.len() - 1;
                }
                self.selected_resin = active
                    .print_profile
                    .resin_id
                    .as_deref()
                    .and_then(|id| self.resins.iter().position(|resin| resin.id == id));
                self.job = active.job.as_deref().cloned();
                self.project_path = Some(args.path);
                Ok((self.project_state(), true))
            }
            "project.save" => {
                parse::<Empty>(arguments)?;
                let path = self
                    .project_path
                    .clone()
                    .ok_or("Use project.save_as before the first save")?;
                self.save_project(&path)?;
                Ok((json!({"path": path}), false))
            }
            "project.save_as" => {
                let args: SaveAsArgs = parse(arguments)?;
                if args.path.exists() && !args.overwrite {
                    return Err("confirmation_required: output exists; retry with overwrite=true after user approval".into());
                }
                self.save_project(&args.path)?;
                self.project_path = Some(args.path.clone());
                Ok((json!({"path": args.path}), false))
            }
            "project.get_state" => Ok((self.project_state(), false)),
            "project.undo" => {
                parse::<Empty>(arguments)?;
                if !self.scene.undo() {
                    return Err("Nothing to undo".into());
                }
                Ok((self.project_state(), true))
            }
            "project.redo" => {
                parse::<Empty>(arguments)?;
                if !self.scene.redo() {
                    return Err("Nothing to redo".into());
                }
                Ok((self.project_state(), true))
            }
            "model.import" => {
                let args: ImportArgs = parse(arguments)?;
                let printer = self.printer().clone();
                let id = engine::load_model_into_scene(&mut self.scene, &printer, args.path)?;
                self.scene.select(id);
                if args.auto_orient {
                    self.scene.auto_orient_selected(Some(
                        self.printer().machine_profile().build_volume_mm(),
                    ))?;
                }
                if args.lay_flat {
                    self.scene.drop_selected_on_plate()?;
                }
                Ok((
                    json!({"model_id": id, "model": model_json(self.scene.model(id).unwrap(), self.printer())}),
                    true,
                ))
            }
            "model.list" => Ok((
                json!({"models": self.scene.models().iter().map(|model| model_json(model, self.printer())).collect::<Vec<_>>()}),
                false,
            )),
            "model.select" => {
                let args: ModelArgs = parse(arguments)?;
                if !self.scene.select(args.model_id) {
                    return Err("Unknown model_id".into());
                }
                Ok((json!({"model_id": args.model_id}), true))
            }
            "model.duplicate" => {
                let args: ModelArgs = parse(arguments)?;
                self.select(args.model_id)?;
                let id = self.scene.duplicate_selected().ok_or("Unknown model_id")?;
                Ok((json!({"model_id": id}), true))
            }
            "model.delete" => {
                let args: ModelArgs = parse(arguments)?;
                self.select(args.model_id)?;
                if !self.scene.remove_selected() {
                    return Err("Unknown model_id".into());
                }
                Ok((json!({"deleted": args.model_id}), true))
            }
            "model.transform" => {
                let args: TransformArgs = parse(arguments)?;
                let model = self.scene.model(args.model_id).ok_or("Unknown model_id")?;
                let mut transform = model.transform;
                if let Some(value) = args.position_mm {
                    transform.position = value;
                }
                if let Some(value) = args.rotation_deg {
                    transform.rotation_deg = value;
                }
                if let Some(value) = args.scale_percent_xyz {
                    transform.scale_percent = value;
                }
                self.scene.set_transform(args.model_id, transform)?;
                Ok((
                    json!({"model_id": args.model_id, "transform": transform_json(transform)}),
                    true,
                ))
            }
            "model.mirror" | "model.rotate_90" => {
                let args: AxisArgs = parse(arguments)?;
                self.select(args.model_id)?;
                let axis = axis(args.axis.as_str())?;
                if command == "model.mirror" {
                    self.scene.mirror_selected(axis)?;
                } else {
                    self.scene.rotate_selected_90(axis)?;
                }
                Ok((json!({"model_id": args.model_id}), true))
            }
            "model.lay_on_plate" => {
                let args: ModelArgs = parse(arguments)?;
                self.select(args.model_id)?;
                self.scene.drop_selected_on_plate()?;
                Ok((json!({"model_id": args.model_id}), true))
            }
            "model.auto_orient" => {
                let args: AutoOrientArgs = parse(arguments)?;
                self.select(args.model_id)?;
                let mut settings = orient::OrientationSettings::default();
                if let Some(objective) = args.objective {
                    settings.objective = serde_json::from_value(Value::String(objective))
                        .map_err(|error| error.to_string())?;
                }
                let orientation = self.scene.auto_orient_selected_with_settings(
                    Some(self.printer().machine_profile().build_volume_mm()),
                    settings,
                )?;
                Ok((
                    json!({"model_id": args.model_id, "rotation_deg": orientation.map(|orientation| orientation.rotation_deg)}),
                    true,
                ))
            }
            "model.fit_to_plate" => {
                let args: ModelArgs = parse(arguments)?;
                self.select(args.model_id)?;
                self.scene
                    .fit_selected_to_plate(self.printer().machine_profile().build_volume_mm())?;
                Ok((json!({"model_id": args.model_id}), true))
            }
            "model.export" => {
                let args: ModelExportArgs = parse(arguments)?;
                check_overwrite(&args.path, args.overwrite)?;
                let model = self.scene.model(args.model_id).ok_or("Unknown model_id")?;
                let mesh = model.world_mesh();
                let bytes = engine::export_prepared_model(&mesh, &args.path)?;
                Ok((json!({"path": args.path, "bytes": bytes}), false))
            }
            "scene.arrange" => {
                let args: ArrangeArgs = parse(arguments)?;
                self.scene.auto_arrange_with_options(
                    self.printer().machine_profile().display_mm.into(),
                    ArrangeOptions {
                        spacing_mm: args.spacing_mm.unwrap_or(2.0),
                        rotation_step_degrees: args.rotation_step_degrees.unwrap_or(90),
                    },
                )?;
                Ok((self.scene_bounds(), true))
            }
            "scene.bounds" => Ok((self.scene_bounds(), false)),
            "settings.get" => Ok((json!({"settings": self.settings}), false)),
            "settings.update" => {
                let args: SettingsArgs = parse(arguments)?;
                args.settings.validate()?;
                self.settings = args.settings;
                Ok((json!({"settings": self.settings}), true))
            }
            "settings.reset" => {
                parse::<Empty>(arguments)?;
                self.reset_settings();
                Ok((json!({"settings": self.settings}), true))
            }
            "printer.list" => {
                let args: PrinterListArgs = parse(arguments)?;
                let printers: Vec<_> = self.printers.iter().filter(|printer| args.vendor.as_ref().is_none_or(|vendor| &printer.vendor == vendor)).map(|printer| json!({"id": printer.id, "vendor": printer.vendor, "model": printer.model})).collect();
                Ok((json!({"printers": printers}), false))
            }
            "printer.get" => Ok((
                json!({"printer": self.printer(), "formats": output::declared_output_formats(&self.output_catalog, self.printer()).into_iter().map(|choice| choice.suffix).collect::<Vec<_>>()}),
                false,
            )),
            "printer.select" => {
                let args: PrinterSelectArgs = parse(arguments)?;
                self.selected_printer = self
                    .printers
                    .iter()
                    .position(|printer| printer.id == args.printer_id)
                    .ok_or("Unknown printer_id")?;
                self.selected_resin = self
                    .resins
                    .iter()
                    .position(|resin| resin.matches_printer(self.printer()));
                self.reset_settings();
                Ok((json!({"printer_id": self.printer().id}), true))
            }
            "resin.list" => {
                parse::<Empty>(arguments)?;
                let resins: Vec<_> = self
                    .resins
                    .iter()
                    .filter(|resin| resin.matches_printer(self.printer()))
                    .map(|resin| resin.id.clone())
                    .collect();
                Ok((json!({"resins": resins}), false))
            }
            "resin.select" => {
                let args: ResinSelectArgs = parse(arguments)?;
                self.selected_resin = Some(
                    self.resins
                        .iter()
                        .position(|resin| resin.id == args.resin_id)
                        .ok_or("Unknown resin_id")?,
                );
                self.reset_settings();
                Ok((json!({"resin_id": args.resin_id}), true))
            }
            "supports.auto" => {
                let args: AutoSupportsArgs = parse(arguments)?;
                let level: SupportLevel = args
                    .level
                    .parse::<SupportLevel>()
                    .map_err(|error| error.to_string())?;
                let model = self.scene.model(args.model_id).ok_or("Unknown model_id")?;
                let mesh = model.world_mesh();
                let mut profile = self.scene.support_profile();
                profile.structure = args
                    .structure
                    .as_deref()
                    .map(parse_structure)
                    .transpose()?
                    .unwrap_or(profile.structure);
                profile.crosslinks = args.crosslinks.unwrap_or(profile.crosslinks);
                if let Some(spacing) = args.spacing_mm {
                    profile.xy_contact_spacing_mm = spacing;
                }
                profile.validate().map_err(|error| error.to_string())?;
                self.scene.set_support_profile(profile);
                let contacts = engine::automatic_supports_with_profile(
                    &mesh,
                    profile,
                    self.settings.layer_height_mm,
                )?;
                let count = contacts.len();
                self.scene
                    .regenerate_auto_supports_from_world(args.model_id, contacts, level);
                Ok((
                    json!({"model_id": args.model_id, "automatic_contacts": count}),
                    true,
                ))
            }
            "supports.list" => {
                let args: ModelArgs = parse(arguments)?;
                let model = self.scene.model(args.model_id).ok_or("Unknown model_id")?;
                Ok((
                    json!({"supports": model.supports.iter().map(|support| json!({"support_id": support.id, "position_mm": support.position, "level": format!("{:?}", support.level).to_lowercase(), "origin": if support.origin == SupportOrigin::Manual {"manual"} else {"auto"}, "parameters": support.parameters, "link_to": support.link_to})).collect::<Vec<_>>()}),
                    false,
                ))
            }
            "supports.add" => {
                let args: SupportAddArgs = parse(arguments)?;
                let model = self.scene.model(args.model_id).ok_or("Unknown model_id")?;
                let local = model.local_point(args.position_mm);
                let level = args
                    .level
                    .as_deref()
                    .unwrap_or("medium")
                    .parse::<SupportLevel>()
                    .map_err(|error| error.to_string())?;
                let id = self
                    .scene
                    .add_support(args.model_id, local, level)
                    .ok_or("Cannot add support")?;
                Ok((json!({"support_id": id}), true))
            }
            "supports.move" => {
                let args: SupportMoveArgs = parse(arguments)?;
                let model = self.scene.model(args.model_id).ok_or("Unknown model_id")?;
                let local = model.local_point(args.position_mm);
                if !self
                    .scene
                    .move_support(args.model_id, args.support_id, local)
                {
                    return Err("Cannot move support".into());
                }
                Ok((json!({"support_id": args.support_id}), true))
            }
            "supports.delete" => {
                let args: SupportDeleteArgs = parse(arguments)?;
                if !self.scene.remove_support(args.model_id, args.support_id) {
                    return Err("Cannot delete support".into());
                }
                Ok((json!({"deleted": args.support_id}), true))
            }
            "supports.clear" => {
                let args: ModelArgs = parse(arguments)?;
                if !self.scene.clear_supports(args.model_id) {
                    return Err("Unknown model_id".into());
                }
                Ok((json!({"model_id": args.model_id}), true))
            }
            "job.slice" => {
                let args: SliceArgs = parse(arguments)?;
                let selected;
                let models = match args.scope.as_deref() {
                    Some("active") => {
                        selected = vec![self
                            .scene
                            .selected_model()
                            .ok_or("No active model")?
                            .clone()];
                        &selected
                    }
                    None | Some("all") => self.scene.models(),
                    _ => return Err("scope must be active or all".into()),
                };
                let options = engine::SliceOptions {
                    support_structure: self.scene.support_profile().structure,
                    crosslinks: self.scene.support_profile().crosslinks,
                    support_parameters: Some(self.scene.support_profile()),
                };
                let job = engine::slice_models_with_options_and_progress(
                    models,
                    &self.printer().machine_profile(),
                    &self.settings,
                    options,
                    |_, _| {},
                )?;
                let result = job_state(&job, self.revision + 1);
                self.job = Some(job);
                Ok((result, true))
            }
            "job.get_state" => Ok((
                self.job.as_ref().map_or(json!({"present": false}), |job| {
                    job_state(job, self.job_revision)
                }),
                false,
            )),
            "job.estimate" => {
                parse::<Empty>(arguments)?;
                let job = self.job.as_ref().ok_or("Slice a job before estimating")?;
                Ok((estimate_json(&PrintEstimate::from_job(job)), false))
            }
            "job.export" => {
                let args: JobExportArgs = parse(arguments)?;
                if args
                    .expected_job_revision
                    .is_some_and(|expected| expected != self.job_revision)
                {
                    return Err("revision_conflict: current sliced job has changed".into());
                }
                check_overwrite(&args.path, args.overwrite)?;
                let job = self.job.as_ref().ok_or("Slice a job before exporting")?;
                let format = output::resolve_output_format(
                    &self.output_catalog,
                    self.printer(),
                    args.format.as_deref(),
                )?;
                output::validate_output_format(&self.output_catalog, self.printer(), &format)?;
                let extension = args
                    .path
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or("out");
                let temporary = args.path.with_extension(format!("{extension}.tmp"));
                let result =
                    engine::export_with_options(job, self.printer(), &temporary, &format, None);
                if let Err(error) = result {
                    let _ = std::fs::remove_file(&temporary);
                    return Err(error);
                }
                std::fs::rename(&temporary, &args.path).map_err(|error| error.to_string())?;
                Ok((
                    json!({"path": args.path, "format": format.extension()}),
                    false,
                ))
            }
            _ => Err(format!("Unknown command: {command}")),
        }
    }

    fn printer(&self) -> &Printer {
        &self.printers[self.selected_printer]
    }
    fn select(&mut self, id: ModelId) -> Result<(), String> {
        if self.scene.select(id) {
            Ok(())
        } else {
            Err("Unknown model_id".into())
        }
    }
    fn reset_settings(&mut self) {
        self.settings = PrintSettings::from_profiles(
            self.printer(),
            self.selected_resin.map(|index| &self.resins[index]),
        );
    }
    fn save_project(&mut self, path: &Path) -> Result<(), String> {
        let profile = self.scene.support_profile();
        project::save(
            path,
            &self.scene,
            self.printer(),
            self.selected_resin
                .map(|index| self.resins[index].id.as_str()),
            &self.settings,
            project::HollowingSettings::default(),
            SupportLevel::Medium,
            profile.structure,
            profile,
            false,
        )?;
        self.dirty = false;
        Ok(())
    }
    fn session_info(&self) -> Value {
        json!({"backend": "headless", "protocol_version": PROTOCOL_VERSION, "revision": self.revision, "job_revision": self.job_revision, "project_path": self.project_path, "dirty": self.dirty})
    }
    fn project_state(&self) -> Value {
        json!({"revision": self.revision, "dirty": self.dirty, "project_path": self.project_path, "selected_model": self.scene.selected(), "models": self.scene.models().iter().map(|model| model_json(model, self.printer())).collect::<Vec<_>>(), "settings": self.settings, "job": self.job.as_ref().map(|job| job_state(job, self.job_revision))})
    }
    fn scene_bounds(&self) -> Value {
        let volume = self.printer().machine_profile().build_volume_mm();
        json!({"models": self.scene.models().iter().map(|model| { let (lo, hi) = model.world_bounds(); json!({"model_id": model.id, "min": lo, "max": hi}) }).collect::<Vec<_>>(), "out_of_bounds": self.scene.out_of_bounds_model_ids(volume)})
    }
}

impl Drop for HeadlessSession {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

fn is_async_operation(command: &str) -> bool {
    matches!(command, "supports.auto" | "job.slice" | "job.export")
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    let mut value = value;
    if let Some(object) = value.as_object_mut() {
        object.remove("expected_revision");
        object.remove("timeout_ms");
    }
    serde_json::from_value(value).map_err(|error| format!("invalid_arguments: {error}"))
}
fn error_code(error: &str) -> &'static str {
    if error.starts_with("invalid_arguments") {
        "invalid_arguments"
    } else if error.starts_with("confirmation_required") {
        "confirmation_required"
    } else if error.starts_with("revision_conflict") {
        "revision_conflict"
    } else if error.starts_with("unknown_operation") {
        "unknown_operation"
    } else if error.starts_with("wait_timeout") {
        "wait_timeout"
    } else if error.starts_with("operation_cancelled") {
        "operation_cancelled"
    } else if error.starts_with("operation_timeout") {
        "operation_timeout"
    } else if error.starts_with("worker_crashed") {
        "worker_crashed"
    } else {
        "operation_failed"
    }
}
fn check_overwrite(path: &Path, overwrite: bool) -> Result<(), String> {
    if path.exists() && !overwrite {
        Err(
            "confirmation_required: output exists; retry with overwrite=true after user approval"
                .into(),
        )
    } else {
        Ok(())
    }
}
fn axis(axis: &str) -> Result<usize, String> {
    match axis {
        "x" => Ok(0),
        "y" => Ok(1),
        "z" => Ok(2),
        _ => Err("axis must be x, y or z".into()),
    }
}
fn parse_structure(value: &str) -> Result<SupportStructure, String> {
    match value {
        "pillars" => Ok(SupportStructure::Pillars),
        "branches" => Ok(SupportStructure::Branches),
        "tree" => Ok(SupportStructure::Tree),
        _ => Err("Unknown support structure".into()),
    }
}
fn transform_json(transform: Transform) -> Value {
    json!({"position_mm": transform.position, "rotation_deg": transform.rotation_deg, "scale_percent_xyz": transform.scale_percent})
}
fn model_json(model: &lumislice_workflow::scene::SceneModel, _printer: &Printer) -> Value {
    let (lo, hi) = model.world_bounds();
    json!({"model_id": model.id, "name": model.name, "triangles": model.mesh.tris.len(), "supports": model.supports.len(), "transform": transform_json(model.transform), "bounds_mm": {"min": lo, "max": hi}})
}
fn estimate_json(estimate: &PrintEstimate) -> Value {
    json!({"print_time_s": estimate.print_time_s, "layer_count": estimate.layer_count, "resin_volume_ml": estimate.resin_volume_ml, "support_volume_ml": estimate.support_volume_ml, "resin_weight_g": estimate.resin_weight_g, "resin_cost": estimate.resin_cost})
}
fn job_state(job: &PrintJob, revision: u64) -> Value {
    json!({"present": true, "job_revision": revision, "machine": job.machine_name, "format_layers": job.layers.len(), "resolution": job.resolution, "first_z_mm": job.layers.first().map(|layer| layer.z_mm), "last_z_mm": job.layers.last().map(|layer| layer.z_mm), "estimate": estimate_json(&PrintEstimate::from_job(job))})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathArgs {
    path: PathBuf,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveAsArgs {
    path: PathBuf,
    #[serde(default)]
    overwrite: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportArgs {
    path: PathBuf,
    #[serde(default)]
    auto_orient: bool,
    #[serde(default)]
    lay_flat: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelArgs {
    model_id: ModelId,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TransformArgs {
    model_id: ModelId,
    position_mm: Option<[f32; 3]>,
    rotation_deg: Option<[f32; 3]>,
    scale_percent_xyz: Option<[f32; 3]>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AxisArgs {
    model_id: ModelId,
    axis: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AutoOrientArgs {
    model_id: ModelId,
    objective: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelExportArgs {
    model_id: ModelId,
    path: PathBuf,
    #[serde(default)]
    overwrite: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArrangeArgs {
    spacing_mm: Option<f32>,
    rotation_step_degrees: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsArgs {
    settings: PrintSettings,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrinterListArgs {
    vendor: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrinterSelectArgs {
    printer_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResinSelectArgs {
    resin_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AutoSupportsArgs {
    model_id: ModelId,
    level: String,
    structure: Option<String>,
    crosslinks: Option<bool>,
    spacing_mm: Option<f32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SupportAddArgs {
    model_id: ModelId,
    position_mm: [f32; 3],
    level: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SupportMoveArgs {
    model_id: ModelId,
    support_id: u64,
    position_mm: [f32; 3],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SupportDeleteArgs {
    model_id: ModelId,
    support_id: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SliceArgs {
    scope: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobExportArgs {
    path: PathBuf,
    format: Option<String>,
    #[serde(default)]
    overwrite: bool,
    expected_job_revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OperationArgs {
    operation_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OperationWaitArgs {
    operation_id: String,
    timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventsArgs {
    after_sequence: Option<u64>,
    limit: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn cube() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/cube.stl")
            .canonicalize()
            .unwrap()
    }

    #[test]
    fn revisions_idempotency_unknown_fields_and_tool_registry_are_enforced() {
        let mut session = HeadlessSession::new().unwrap();
        let imported = session
            .execute(
                "model.import",
                json!({"path": cube()}),
                Some(0),
                "import-1".into(),
            )
            .unwrap();
        assert_eq!(imported.revision, 1);
        let model_id = imported.result["model_id"].as_u64().unwrap();
        let replay = session
            .execute(
                "model.import",
                json!({"path": cube()}),
                None,
                "import-1".into(),
            )
            .unwrap();
        assert_eq!(replay, imported);
        let state = session
            .execute("model.list", json!({}), None, "list-1".into())
            .unwrap();
        assert_eq!(state.result["models"].as_array().unwrap().len(), 1);

        let conflict = session
            .execute(
                "model.transform",
                json!({"model_id": model_id, "position_mm": [1.0, 2.0, 0.0]}),
                Some(99),
                "conflict-1".into(),
            )
            .unwrap_err();
        assert_eq!(conflict.code, "revision_conflict");
        assert_eq!(conflict.revision, 1);

        let invalid = session
            .execute(
                "model.transform",
                json!({"model_id": model_id, "unknown": true}),
                None,
                "invalid-1".into(),
            )
            .unwrap_err();
        assert_eq!(invalid.code, "invalid_arguments");
        let reused = session
            .execute("model.list", json!({}), None, "import-1".into())
            .unwrap_err();
        assert_eq!(reused.code, "idempotency_conflict");

        let names: Vec<_> = crate::tool_specs()
            .into_iter()
            .map(|tool| tool.name)
            .collect();
        let unique: HashSet<_> = names.iter().collect();
        assert_eq!(names.len(), unique.len());
        assert!(names.contains(&"job.export"));
        assert!(names.contains(&"project.save_as"));
    }
}
