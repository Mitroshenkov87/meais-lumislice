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
    scene::{
        Alignment, ArrangeOptions, ArrayOptions, DistributionAxis, ModelId, Scene, SupportOrigin,
        Transform, WorldGeometryEdit,
    },
};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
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
    mesh_analysis: HashMap<ModelId, Value>,
    layer_issues: Option<lumislice_workflow::layer_analysis::LayerIssueReport>,
    custom_printers: Vec<lumislice_workflow::custom_printer::CustomPrinterProfile>,
    custom_printers_path: Option<PathBuf>,
    custom_resins: Vec<lumislice_workflow::custom_resin::CustomResinProfile>,
    custom_resins_path: Option<PathBuf>,
    confirmations: HashMap<String, PendingConfirmation>,
    used_tokens: HashSet<String>,
    next_confirmation: u64,
    generation_requests: HashMap<String, (String, Value)>,
    model_store: crate::models::ModelStore,
}

struct PendingConfirmation {
    digest: String,
    token: String,
    expires: Instant,
}

struct DispatchError {
    code: String,
    message: String,
    details: Option<Value>,
}

impl DispatchError {
    fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }

    fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    fn into_control(self, revision: u64) -> ControlError {
        let mut error = ControlError::new(revision, self.code, self.message);
        error.details = self.details;
        error
    }
}

impl From<String> for DispatchError {
    fn from(message: String) -> Self {
        Self::new(error_code(&message), message)
    }
}

impl From<&str> for DispatchError {
    fn from(message: &str) -> Self {
        Self::from(message.to_owned())
    }
}

impl HeadlessSession {
    pub fn new() -> Result<Self, String> {
        let printers = PrinterDatabase::built_in().map_err(|error| error.to_string())?;
        let selected_printer = printers
            .printers()
            .iter()
            .position(|printer| printer.id == "elegoo-mars-3-pro")
            .unwrap_or(0);
        let mut printers = printers.printers().to_vec();
        let custom_printers_path = lumislice_workflow::custom_printer::profiles_path();
        let custom_printers = match custom_printers_path.as_deref() {
            Some(path) => lumislice_workflow::custom_printer::load(path)?,
            None => Vec::new(),
        };
        for profile in &custom_printers {
            printers.push(profile.printer()?);
        }
        let resins = ResinDatabase::built_in().map_err(|error| error.to_string())?;
        let mut resins = resins.profiles().to_vec();
        let custom_resins_path = lumislice_workflow::custom_resin::profiles_path();
        let custom_resins = match custom_resins_path.as_deref() {
            Some(path) => lumislice_workflow::custom_resin::load(path)?,
            None => Vec::new(),
        };
        for profile in custom_resins.iter().rev() {
            resins.insert(0, profile.resin()?);
        }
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
            mesh_analysis: HashMap::new(),
            layer_issues: None,
            custom_printers,
            custom_printers_path,
            custom_resins,
            custom_resins_path,
            confirmations: HashMap::new(),
            used_tokens: HashSet::new(),
            next_confirmation: 1,
            generation_requests: HashMap::new(),
            model_store: crate::models::ModelStore::discover()?,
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
        if command == "generation.retry" {
            let args: GenerationRetryArgs = parse(arguments)
                .map_err(|error| ControlError::new(self.revision, "invalid_arguments", error))?;
            let (original, original_arguments) = self
                .generation_requests
                .get(&args.operation_id)
                .cloned()
                .ok_or_else(|| {
                    ControlError::new(
                        self.revision,
                        "unknown_operation",
                        "Unknown generation operation_id",
                    )
                })?;
            let result = self.start_async(
                &original,
                original_arguments.clone(),
                request_id.clone(),
                fingerprint.clone(),
            )?;
            if let Some(operation_id) = &result.operation_id {
                self.generation_requests
                    .insert(operation_id.clone(), (original, original_arguments));
            }
            self.cache_request(request_id.clone(), fingerprint, result.clone());
            self.audit(
                command,
                &request_id,
                "started",
                json!({"operation_id": args.operation_id}),
            );
            return Ok(result);
        }
        if is_async_operation(command) {
            let target = audit_target(&arguments);
            let result = self.start_async(
                command,
                arguments.clone(),
                request_id.clone(),
                fingerprint.clone(),
            )?;
            if command == "generation.from_photo" {
                if let Some(operation_id) = &result.operation_id {
                    self.generation_requests
                        .insert(operation_id.clone(), (command.into(), arguments));
                }
            }
            self.cache_request(request_id.clone(), fingerprint, result.clone());
            self.audit(command, &request_id, "started", target);
            return Ok(result);
        }
        let target = audit_target(&arguments);
        let (result, mutated) = match self.dispatch(command, arguments) {
            Ok(result) => result,
            Err(error) => {
                self.audit(command, &request_id, "failed", target);
                return Err(error.into_control(self.revision));
            }
        };
        if mutated {
            self.record_mutation(command)?;
        }
        let result = success(self.revision, result);
        self.cache_request(request_id.clone(), fingerprint, result.clone());
        self.audit(command, &request_id, "succeeded", target);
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

    pub fn resolve_confirmation(
        &mut self,
        confirmation_id: &str,
        approved: bool,
    ) -> Result<Value, ControlError> {
        let confirmation = self.confirmations.get(confirmation_id).ok_or_else(|| {
            ControlError::new(
                self.revision,
                "unknown_confirmation",
                "Unknown or already consumed confirmation_id",
            )
        })?;
        if confirmation.expires <= Instant::now() {
            self.confirmations.remove(confirmation_id);
            return Err(ControlError::new(
                self.revision,
                "confirmation_expired",
                "Confirmation expired; request the action again",
            ));
        }
        if !approved {
            self.confirmations.remove(confirmation_id);
            self.audit("confirmation", confirmation_id, "denied", Value::Null);
            return Ok(json!({"approved": false}));
        }
        let token = confirmation.token.clone();
        self.audit("confirmation", confirmation_id, "approved", Value::Null);
        Ok(json!({"approved": true, "confirmation_token": token, "expires_in_ms": 60_000}))
    }

    fn challenge(&mut self, action: &str, target: Value, summary: String) -> DispatchError {
        let digest = confirmation_digest(action, &target);
        let existing = self.confirmations.iter().find(|(_, confirmation)| {
            confirmation.digest == digest && confirmation.expires > Instant::now()
        });
        let id = if let Some((id, _)) = existing {
            id.clone()
        } else {
            let id = format!("confirmation-{}", self.next_confirmation);
            self.next_confirmation = self.next_confirmation.saturating_add(1);
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let token =
                confirmation_digest(&format!("{id}:{}:{unique}", std::process::id()), &target);
            self.confirmations.insert(
                id.clone(),
                PendingConfirmation {
                    digest,
                    token,
                    expires: Instant::now() + Duration::from_secs(60),
                },
            );
            id
        };
        DispatchError::new("confirmation_required", summary).with_details(json!({
            "confirmation_id": id,
            "expires_in_ms": 60_000,
            "action": action,
            "target": target,
            "approval_method": "lumislice/confirm",
        }))
    }

    fn authorize(
        &mut self,
        action: &str,
        target: Value,
        token: Option<&str>,
        summary: String,
    ) -> Result<(), DispatchError> {
        let Some(token) = token else {
            return Err(self.challenge(action, target, summary));
        };
        if self.used_tokens.contains(token) {
            return Err(DispatchError::new(
                "confirmation_reused",
                "Confirmation token was already used; request fresh approval",
            ));
        }
        let digest = confirmation_digest(action, &target);
        let id = self
            .confirmations
            .iter()
            .find_map(|(id, confirmation)| (confirmation.token == token).then(|| id.clone()));
        let Some(id) = id else {
            return Err(DispatchError::new(
                "confirmation_mismatch",
                "Confirmation token is unknown or does not match this action",
            ));
        };
        let confirmation = self.confirmations.get(&id).unwrap();
        if confirmation.expires <= Instant::now() {
            self.confirmations.remove(&id);
            return Err(DispatchError::new(
                "confirmation_expired",
                "Confirmation expired; request the action again",
            ));
        }
        if confirmation.digest != digest {
            return Err(DispatchError::new(
                "confirmation_mismatch",
                "Confirmation token is bound to a different action or target",
            ));
        }
        self.confirmations.remove(&id);
        self.used_tokens.insert(token.to_owned());
        if self.used_tokens.len() > 1024 {
            self.used_tokens.clear();
        }
        self.audit("confirmation", &id, "consumed", Value::Null);
        Ok(())
    }

    fn authorize_overwrite(
        &mut self,
        path: &Path,
        overwrite: bool,
        token: Option<&str>,
    ) -> Result<(), DispatchError> {
        if !path.exists() {
            return Ok(());
        }
        let canonical = std::fs::canonicalize(path).map_err(|error| error.to_string())?;
        let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs());
        let target = json!({"path": canonical, "bytes": metadata.len(), "modified_s": modified});
        if !overwrite {
            return Err(self.challenge(
                "overwrite",
                target,
                format!("Overwrite existing output {}", canonical.display()),
            ));
        }
        self.authorize(
            "overwrite",
            target,
            token,
            format!("Overwrite existing output {}", canonical.display()),
        )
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
            "job.slice" | "job.inspect_file" | "layer.set_params" | "layer.edit"
            | "layer.import_png" => {
                self.job_revision = self.revision;
                self.dirty = true;
            }
            "project.new" | "project.open" | "project.close" => self.dirty = false,
            _ => {
                self.dirty = true;
                if command != "job.export" {
                    self.job = None;
                    self.layer_issues = None;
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

    fn audit(&mut self, command: &str, request_id: &str, outcome: &str, target: Value) {
        self.audit.push_back(json!({
            "request_id": request_id,
            "operation": command,
            "target": target,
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
                let regions = model.support_regions.clone();
                let machine = self.printer().machine_profile();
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
                        lumislice_workflow::support_regions::automatic_supports_with_regions(
                            &mesh,
                            &regions,
                            profile,
                            &machine,
                            layer_height,
                        )?;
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
                                .regenerate_auto_supports_with_regions_from_world(
                                    model_id, contacts, level,
                                );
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
                let mut settings = self.settings.clone();
                if let Some(slicer) = args.slicer {
                    settings.slicer_backend = slicer;
                }
                let options = engine::SliceOptions {
                    support_structure: self.scene.support_profile().structure,
                    crosslinks: self.scene.support_profile().crosslinks,
                    support_parameters: Some(self.scene.support_profile()),
                };
                Box::new(move |cancel, progress| {
                    progress.report(0, None);
                    progress.check(&cancel)?;
                    let outcome = engine::slice_models_outcome_with_options_and_progress(
                        &models,
                        &machine,
                        &settings,
                        options,
                        |completed, total| {
                            progress.report(u64::from(completed), Some(u64::from(total)))
                        },
                    )?;
                    let job = outcome.job;
                    progress.check(&cancel)?;
                    let mut result = job_state(&job, starting_revision + 1);
                    result["slicer_backend"] = json!(outcome.backend);
                    result["gpu_adapter"] = json!(outcome.gpu_adapter);
                    result["gpu_fallback"] = json!(outcome.gpu_fallback);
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
                self.authorize_overwrite(
                    &args.path,
                    args.overwrite,
                    args.confirmation_token.as_deref(),
                )
                .map_err(|error| error.into_control(self.revision))?;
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
            "model.export" => {
                let args: ModelExportArgs = parse(arguments).map_err(|error| {
                    ControlError::new(self.revision, "invalid_arguments", error)
                })?;
                self.authorize_overwrite(
                    &args.path,
                    args.overwrite,
                    args.confirmation_token.as_deref(),
                )
                .map_err(|error| error.into_control(self.revision))?;
                let mesh = self
                    .scene
                    .model(args.model_id)
                    .ok_or_else(|| {
                        ControlError::new(self.revision, "unknown_model", "Unknown model_id")
                    })?
                    .world_mesh();
                let path = args.path;
                let extension = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or("stl");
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
                    let bytes = lumislice_workflow::mesh_io::save_model_with_format(
                        &mesh,
                        &worker_temporary,
                        &path,
                    )?;
                    progress.check(&cancel)?;
                    progress.report(1, Some(1));
                    Ok(WorkerOutcome {
                        result: json!({"path": path, "bytes": bytes}),
                        mutated: false,
                        apply: Some(Box::new(move |_session| {
                            std::fs::rename(&apply_temporary, &apply_path)
                                .map_err(|error| error.to_string())
                        })),
                        cleanup: Some(Box::new(move || {
                            let _ = std::fs::remove_file(temporary);
                        })),
                    })
                })
            }
            "mesh.outer_wrap" | "mesh.repair" | "mesh.prepare" | "mesh.thickness"
            | "mesh.hollow" | "mesh.auto_drain" | "mesh.add_drain" => {
                let (model_id, mesh, operation) =
                    prepare_mesh_operation(command, arguments, &self.scene).map_err(|error| {
                        ControlError::new(self.revision, "invalid_arguments", error)
                    })?;
                let analysis_command = command.to_owned();
                Box::new(move |cancel, progress| {
                    progress.report(0, Some(1));
                    progress.check(&cancel)?;
                    let execution = execute_mesh_operation(&mesh, operation)?;
                    progress.check(&cancel)?;
                    progress.report(1, Some(1));
                    Ok(WorkerOutcome {
                        result: execution.result,
                        mutated: execution.mesh.is_some(),
                        apply: Some(Box::new(move |session| {
                            if let Some(mesh) = execution.mesh {
                                if !session.scene.replace_mesh(model_id, Arc::new(mesh)) {
                                    return Err("Cannot replace model mesh".into());
                                }
                            }
                            session
                                .mesh_analysis
                                .insert(model_id, json!({analysis_command: execution.report}));
                            Ok(())
                        })),
                        cleanup: None,
                    })
                })
            }
            "calibration.generate" => {
                let args: CalibrationArgs = parse(arguments).map_err(|error| {
                    ControlError::new(self.revision, "invalid_arguments", error)
                })?;
                self.authorize_overwrite(
                    &args.output_dir,
                    args.overwrite,
                    args.confirmation_token.as_deref(),
                )
                .map_err(|error| error.into_control(self.revision))?;
                args.config.validate().map_err(|error| {
                    ControlError::new(self.revision, "invalid_arguments", error)
                })?;
                let printer = self.printer().clone();
                let settings = self.settings.clone();
                Box::new(move |cancel, progress| {
                    progress.report(0, Some(1));
                    progress.check(&cancel)?;
                    let paths = lumislice_workflow::calibration::write(
                        &args.output_dir,
                        &printer,
                        &settings,
                        &args.config,
                    )?;
                    progress.check(&cancel)?;
                    progress.report(1, Some(1));
                    Ok(WorkerOutcome {
                        result: json!({"paths": paths}),
                        mutated: false,
                        apply: None,
                        cleanup: None,
                    })
                })
            }
            "generation.download_model" => {
                let args: GenerationDownloadArgs = parse(arguments).map_err(|error| {
                    ControlError::new(self.revision, "invalid_arguments", error)
                })?;
                let download = self
                    .model_store
                    .download(&args.model_id)
                    .map_err(|error| ControlError::new(self.revision, "unknown_model", error))?;
                let target = download.target();
                self.authorize(
                    "download_generation_model",
                    target,
                    args.confirmation_token.as_deref(),
                    format!("Download and install generation model {}", args.model_id),
                )
                .map_err(|error| error.into_control(self.revision))?;
                Box::new(move |cancel, progress| {
                    let result = download.run(&cancel, |completed, total| {
                        progress.report(completed, total);
                        progress.check(&cancel)
                    })?;
                    Ok(WorkerOutcome {
                        result,
                        mutated: false,
                        apply: None,
                        cleanup: None,
                    })
                })
            }
            "generation.from_photo" => {
                let args: GenerationPhotoArgs = parse(arguments).map_err(|error| {
                    ControlError::new(self.revision, "invalid_arguments", error)
                })?;
                if !matches!(args.backend.as_deref(), None | Some("mock" | "configured")) {
                    return Err(ControlError::new(
                        self.revision,
                        "invalid_arguments",
                        "backend must be mock or configured",
                    ));
                }
                let expected_backend = args.backend.clone();
                let input = std::fs::canonicalize(&args.path).map_err(|error| {
                    ControlError::new(self.revision, "invalid_arguments", error.to_string())
                })?;
                let model = std::fs::canonicalize(&args.model_path).map_err(|error| {
                    ControlError::new(self.revision, "invalid_arguments", error.to_string())
                })?;
                let unique = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                let directory = std::env::temp_dir().join(format!(
                    "lumislice-control-generation-{}-{unique}",
                    std::process::id()
                ));
                std::fs::create_dir_all(&directory).map_err(|error| {
                    ControlError::new(self.revision, "operation_failed", error.to_string())
                })?;
                let output = directory
                    .join("model.stl.partial")
                    .to_string_lossy()
                    .into_owned();
                let job_id = format!("generation-{}-{unique}", std::process::id());
                let run = lumislice_gen_protocol::RunRequest {
                    protocol: lumislice_gen_protocol::PROTOCOL_VERSION,
                    job_id: job_id.clone(),
                    op: lumislice_gen_protocol::Operation::Reconstruct,
                    input: lumislice_gen_protocol::Input {
                        image: input.to_string_lossy().into_owned(),
                    },
                    models: lumislice_gen_protocol::Models {
                        birefnet: None,
                        triposg: Some(model.to_string_lossy().into_owned()),
                    },
                    params: lumislice_gen_protocol::Params {
                        seed: args.seed.unwrap_or(0),
                        mock_delay_ms: args.mock_delay_ms,
                        mock_scenario: args.mock_scenario.unwrap_or_default(),
                        ..lumislice_gen_protocol::Params::default()
                    },
                    output: lumislice_gen_protocol::Output {
                        image: None,
                        mesh: Some(output),
                    },
                };
                let config = generation_sidecar_config().map_err(|error| {
                    ControlError::new(self.revision, "backend_unavailable", error)
                })?;
                Box::new(move |cancel, progress| {
                    let keep = Arc::new(std::sync::atomic::AtomicBool::new(false));
                    let cleanup_directory = directory.clone();
                    let cleanup_flag = Arc::clone(&keep);
                    let result = (|| {
                        let mut sidecar = lumislice_gen::Sidecar::spawn(config)
                            .map_err(|error| error.to_string())?;
                        sidecar
                            .send(&lumislice_gen_protocol::Request::Run(run))
                            .map_err(|error| error.to_string())?;
                        let mut stages = 0_u64;
                        loop {
                            progress.check(&cancel).inspect_err(|_| {
                                let _ = sidecar.cancel_and_wait(&job_id);
                            })?;
                            match sidecar
                                .poll_event(Duration::from_millis(50))
                                .map_err(|error| error.to_string())?
                            {
                                Some(lumislice_gen_protocol::Event::Ready(event)) => {
                                    if expected_backend.as_deref() == Some("mock")
                                        && event.backend != "mock"
                                    {
                                        return Err(
                                            "The installed sidecar is not a mock backend".into()
                                        );
                                    }
                                }
                                Some(lumislice_gen_protocol::Event::Progress(event)) => {
                                    stages = stages.saturating_add(1);
                                    progress.report(
                                        event.completed.unwrap_or(stages),
                                        event.total.or(Some(3)),
                                    );
                                }
                                Some(lumislice_gen_protocol::Event::Done(done)) => {
                                    let artifact = done
                                        .artifacts
                                        .into_iter()
                                        .find(|artifact| {
                                            artifact.kind
                                                == lumislice_gen_protocol::ArtifactKind::Stl
                                        })
                                        .ok_or("Generation returned no STL artifact")?;
                                    sidecar.wait().map_err(|error| error.to_string())?;
                                    keep.store(true, std::sync::atomic::Ordering::Relaxed);
                                    return Ok((artifact, stages));
                                }
                                Some(lumislice_gen_protocol::Event::Error(event)) => {
                                    return Err(event.message)
                                }
                                Some(_) => {}
                                None => {}
                            }
                        }
                    })();
                    let (artifact, stages) = match result {
                        Ok(result) => result,
                        Err(error) => {
                            let _ = std::fs::remove_dir_all(&directory);
                            return Err(error);
                        }
                    };
                    let mut artifact_path = PathBuf::from(&artifact.path);
                    let mut preparation = Value::Null;
                    if let Some(options) = args.prepare {
                        let mesh = lumislice_workflow::mesh_io::load_model(&artifact_path)?;
                        let (mesh, report) = engine::prepare_model(
                            &mesh,
                            lumislice_mesh_ops::PrepOptions {
                                target_height_mm: options.target_height_mm,
                                auto_orient: true,
                                hollow: options.hollow.unwrap_or(false).then(|| {
                                    lumislice_mesh_ops::HollowOptions {
                                        wall_thickness_mm: options.wall_thickness_mm.unwrap_or(2.0),
                                        drain_diameter_mm: options.drain_diameter_mm.unwrap_or(5.0),
                                    }
                                }),
                                ..lumislice_mesh_ops::PrepOptions::default()
                            },
                        )?;
                        artifact_path = directory.join("prepared.stl");
                        engine::export_prepared_model(&mesh, &artifact_path)?;
                        preparation = json!({"scale_factor": report.scale_factor, "drain_count": report.drain_count, "thickness": thickness_json(&report.thickness)});
                    }
                    progress.report(stages.max(1), Some(stages.max(1)));
                    Ok(WorkerOutcome {
                        result: json!({"artifact": artifact, "path": artifact_path, "preparation": preparation}),
                        mutated: false,
                        apply: None,
                        cleanup: Some(Box::new(move || {
                            if !cleanup_flag.load(std::sync::atomic::Ordering::Relaxed) {
                                let _ = std::fs::remove_dir_all(cleanup_directory);
                            }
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

    fn dispatch(
        &mut self,
        command: &str,
        arguments: Value,
    ) -> Result<(Value, bool), DispatchError> {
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
            "generation.status" => {
                let args: OperationArgs = parse(arguments)?;
                let operation = self.operation(&args.operation_id).map_err(|error| format!("{}: {}", error.code, error.message))?;
                Ok((json!({"operation": operation}), false))
            }
            "generation.cancel" => {
                let args: OperationArgs = parse(arguments)?;
                let operation = self.cancel_operation(&args.operation_id).map_err(|error| format!("{}: {}", error.code, error.message))?;
                Ok((json!({"operation": operation}), false))
            }
            "generation.insert_artifact" => {
                let args: GenerationInsertArgs = parse(arguments)?;
                self.dispatch("model.import", json!({"path": args.path, "auto_orient": args.auto_orient.unwrap_or(false), "lay_flat": args.lay_flat.unwrap_or(true)}))
            }
            "generation.from_text" => Err("capability_unavailable: generation_text_v1 requires the configured text-to-image pipeline; no compatible headless runner is installed".into()),
            "generation.list_models" => {
                parse::<Empty>(arguments)?;
                Ok((self.model_store.list()?, false))
            }
            "session.capabilities" => Ok((
                json!({
                    "backend": "headless",
                    "protocol_version": PROTOCOL_VERSION,
                    "enabled_formats": output::declared_output_formats(&self.output_catalog, self.printer()).into_iter().map(|choice| choice.suffix).collect::<Vec<_>>(),
                    "operations": crate::tool_specs().into_iter().map(|tool| tool.name).collect::<Vec<_>>(),
                    "unavailable": {
                        "generation_text": "generation_text_v1_requires_external_pipeline"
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
            "project.close" => {
                let args: CloseArgs = parse(arguments)?;
                if self.dirty {
                    if !args.discard {
                        return Err(self.challenge(
                            "close_project",
                            json!({"project_path": self.project_path}),
                            "Discard unsaved project changes".into(),
                        ));
                    }
                    self.authorize(
                        "close_project",
                        json!({"project_path": self.project_path}),
                        args.confirmation_token.as_deref(),
                        "Discard unsaved project changes".into(),
                    )?;
                }
                self.scene = Scene::default();
                self.project_path = None;
                self.job = None;
                self.mesh_analysis.clear();
                self.layer_issues = None;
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
                let args: SaveArgs = parse(arguments)?;
                let path = self
                    .project_path
                    .clone()
                    .ok_or("Use project.save_as before the first save")?;
                self.authorize_overwrite(
                    &path,
                    args.overwrite,
                    args.confirmation_token.as_deref(),
                )?;
                self.save_project(&path)?;
                Ok((json!({"path": path}), false))
            }
            "project.save_as" => {
                let args: SaveAsArgs = parse(arguments)?;
                self.authorize_overwrite(
                    &args.path,
                    args.overwrite,
                    args.confirmation_token.as_deref(),
                )?;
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
                    settings.objective = objective;
                }
                if let Some(normal) = args.protected_face_normal {
                    settings.protected_face_normal = normal;
                }
                if let Some(weight) = args.support_weight {
                    settings.support_weight = weight;
                }
                if let Some(weight) = args.height_weight {
                    settings.height_weight = weight;
                }
                if let Some(weight) = args.section_weight {
                    settings.section_weight = weight;
                }
                settings.validate()?;
                let orientation = self.scene.auto_orient_selected_with_settings(
                    Some(self.printer().machine_profile().build_volume_mm()),
                    settings,
                )?;
                let estimate = orientation.and_then(|orientation| orientation.support_estimate);
                Ok((
                    json!({
                        "model_id": args.model_id,
                        "rotation_deg": orientation.map(|orientation| orientation.rotation_deg),
                        "height_mm": orientation.map(|orientation| orientation.height_mm),
                        "support_contacts": estimate.map(|estimate| estimate.contact_count),
                        "support_volume_mm3": estimate.map(|estimate| estimate.volume_mm3),
                        "visible_support_contacts": estimate.map(|estimate| estimate.visible_contact_count),
                        "protected_support_contacts": estimate.map(|estimate| estimate.protected_contact_count)
                    }),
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
                self.authorize_overwrite(
                    &args.path,
                    args.overwrite,
                    args.confirmation_token.as_deref(),
                )?;
                let model = self.scene.model(args.model_id).ok_or("Unknown model_id")?;
                let mesh = model.world_mesh();
                let bytes = engine::export_prepared_model(&mesh, &args.path)?;
                Ok((json!({"path": args.path, "bytes": bytes}), false))
            }
            "model.export_batch" => {
                let args: BatchExportArgs = parse(arguments)?;
                if args.collision_policy == lumislice_workflow::mesh_io::BatchCollisionPolicy::Overwrite {
                    self.authorize_overwrite(
                        &args.output_dir,
                        args.overwrite,
                        args.confirmation_token.as_deref(),
                    )?;
                }
                let models = if let Some(ids) = &args.model_ids {
                    ids.iter()
                        .map(|id| self.scene.model(*id).cloned().ok_or("Unknown model_id"))
                        .collect::<Result<Vec<_>, _>>()?
                } else {
                    self.scene.models().to_vec()
                };
                let entries = lumislice_workflow::mesh_io::save_models_batch(
                    &models,
                    &args.output_dir,
                    &args.format,
                    args.collision_policy,
                )?;
                Ok((json!({"exports": entries.iter().map(|entry| json!({"model_id": entry.model_id, "path": entry.path, "bytes": entry.bytes})).collect::<Vec<_>>()}), false))
            }
            "model.array" => {
                let args: ArrayArgs = parse(arguments)?;
                let ids = self.scene.array_models(
                    ArrayOptions {
                        count_x: args.count_x,
                        count_y: args.count_y,
                        gap_x_mm: args.gap_x_mm.unwrap_or(2.0),
                        gap_y_mm: args.gap_y_mm.unwrap_or(2.0),
                    },
                    args.model_ids.as_deref(),
                )?;
                Ok((json!({"model_ids": ids}), true))
            }
            "scene.align" => {
                let args: AlignArgs = parse(arguments)?;
                let moved = self.scene.align_models(args.alignment, args.model_ids.as_deref())?;
                Ok((json!({"moved": moved}), true))
            }
            "scene.distribute" => {
                let args: DistributeArgs = parse(arguments)?;
                let moved = self.scene.distribute_models(args.axis, args.model_ids.as_deref())?;
                Ok((json!({"moved": moved}), true))
            }
            "mesh.add_image_label" => {
                let args: ImageLabelArgs = parse(arguments)?;
                let image = lumislice_workflow::image_labels::ImageLabelOptions::from_path(
                    &args.path,
                    [args.width_mm.unwrap_or(10.0), args.height_mm.unwrap_or(10.0)],
                    args.threshold.unwrap_or(128),
                    args.invert.unwrap_or(false),
                )?;
                let options = lumislice_workflow::labels::LabelOptions {
                    text: String::new(),
                    depth_mm: args.depth_mm.unwrap_or(0.6),
                    mode: args.mode.unwrap_or(lumislice_workflow::labels::LabelMode::Emboss),
                    face: args.face.unwrap_or(lumislice_workflow::labels::LabelFace::Top),
                    offset_mm: args.offset_mm.unwrap_or([0.0; 2]),
                    rotation_deg: args.rotation_deg.unwrap_or(0.0),
                    image: Some(image),
                    ..lumislice_workflow::labels::LabelOptions::default()
                };
                let label_id = self.scene.add_label(args.model_id, options)?;
                Ok((json!({"model_id": args.model_id, "label_id": label_id}), true))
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
            "scene.pack_3d" => {
                let args: Pack3dArgs = parse(arguments)?;
                let report = self.scene.auto_pack_3d(
                    self.printer().machine_profile().display_mm.into(),
                    self.printer().machine_profile().build_height_mm,
                    lumislice_workflow::packing::StackOptions {
                        arrange: ArrangeOptions {
                            spacing_mm: args.spacing_mm.unwrap_or(2.0),
                            rotation_step_degrees: args.rotation_step_degrees.unwrap_or(90),
                        },
                        floor_gap_mm: args.floor_gap_mm.unwrap_or(5.0),
                        spacer_diameter_mm: args.spacer_diameter_mm.unwrap_or(3.0),
                        max_floors: args.max_floors.unwrap_or(4),
                    },
                )?;
                Ok((json!({"packing": report, "bounds": self.scene_bounds()}), true))
            }
            "scene.bounds" => Ok((self.scene_bounds(), false)),
            "mesh.cut" => {
                let args: CutArgs = parse(arguments)?;
                let (edits, preview) = build_cut_edits(&self.scene, &args)?;
                if args.preview {
                    Ok((preview, false))
                } else {
                    let report = self.scene.replace_world_geometry_batch(edits)?;
                    Ok((json!({"report": {"models_removed": report.models_removed, "models_added": report.models_added, "supports_preserved": report.supports_preserved, "supports_removed": report.supports_removed}, "preview": preview}), true))
                }
            }
            "mesh.list_recipe_drains" => {
                let args: ModelArgs = parse(arguments)?;
                let model = self.scene.model(args.model_id).ok_or("Unknown model_id")?;
                let drains = model
                    .hollowing_recipe
                    .as_ref()
                    .map(|recipe| {
                        recipe
                            .drains
                            .iter()
                            .enumerate()
                            .map(|(drain_index, drain)| {
                                json!({"drain_index": drain_index, "center_mm": drain.center_mm, "world_center_mm": model.world_point(drain.center_mm), "direction_xyz": drain.direction_xyz, "diameter_mm": drain.diameter_mm, "length_mm": drain.length_mm})
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                Ok((json!({"model_id": args.model_id, "drains": drains}), false))
            }
            "mesh.add_recipe_drain" => {
                let args: AddDrainArgs = parse(arguments)?;
                let drain = project::DrainRecipe {
                    center_mm: args.center_mm,
                    direction_xyz: args.direction_xyz,
                    diameter_mm: args.diameter_mm,
                    length_mm: args.length_mm,
                };
                let drain_index = self.scene.add_recipe_drain(args.model_id, drain)?;
                Ok((json!({"model_id": args.model_id, "drain_index": drain_index, "drain": drain}), true))
            }
            "mesh.update_recipe_drain" => {
                let args: EditRecipeDrainArgs = parse(arguments)?;
                let drain = project::DrainRecipe {
                    center_mm: args.center_mm,
                    direction_xyz: args.direction_xyz,
                    diameter_mm: args.diameter_mm,
                    length_mm: args.length_mm,
                };
                if !self.scene.update_recipe_drain(args.model_id, args.drain_index, drain)? {
                    return Err("Unknown model_id or drain_index".into());
                }
                Ok((json!({"model_id": args.model_id, "drain_index": args.drain_index, "drain": drain}), true))
            }
            "mesh.delete_recipe_drain" => {
                let args: DeleteRecipeDrainArgs = parse(arguments)?;
                if !self.scene.delete_recipe_drain(args.model_id, args.drain_index)? {
                    return Err("Unknown model_id or drain_index".into());
                }
                Ok((json!({"model_id": args.model_id, "deleted": args.drain_index}), true))
            }
            "mesh.analyze" => {
                let args: ModelArgs = parse(arguments)?;
                let model = self.scene.model(args.model_id).ok_or("Unknown model_id")?;
                let report = mesh_report_json(&engine::analyze_model(&model.mesh));
                self.mesh_analysis.insert(args.model_id, report.clone());
                Ok((json!({"model_id": args.model_id, "report": report}), false))
            }
            "mesh.clear_analysis" => {
                let args: ModelArgs = parse(arguments)?;
                self.mesh_analysis.remove(&args.model_id);
                Ok((json!({"model_id": args.model_id}), false))
            }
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
            "printer.import_from_file" => {
                let args: PathArgs = parse(arguments)?;
                let bytes = std::fs::read(&args.path).map_err(|error| error.to_string())?;
                let machine = lumislice_fileformats::profile::read_machine_profile(&bytes)
                    .map_err(|error| error.to_string())?;
                let printer = printer_from_machine(machine);
                let printer_id = printer.id.clone();
                if let Some(index) = self
                    .printers
                    .iter()
                    .position(|existing| existing.id == printer_id)
                {
                    self.printers[index] = printer;
                    self.selected_printer = index;
                } else {
                    self.printers.push(printer);
                    self.selected_printer = self.printers.len() - 1;
                }
                self.selected_resin = self
                    .resins
                    .iter()
                    .position(|resin| resin.matches_printer(self.printer()));
                self.reset_settings();
                Ok((json!({"printer": self.printer()}), true))
            }
            "printer.save_custom" => {
                let args: PrinterSaveCustomArgs = parse(arguments)?;
                let printer = args.profile.printer()?;
                let replacing = self
                    .custom_printers
                    .iter()
                    .any(|profile| profile.id == args.profile.id);
                if replacing {
                    if !args.overwrite {
                        return Err(self.challenge(
                            "replace_printer_profile",
                            json!({"printer_id": args.profile.id}),
                            "Replace custom printer profile".into(),
                        ));
                    }
                    self.authorize(
                        "replace_printer_profile",
                        json!({"printer_id": args.profile.id}),
                        args.confirmation_token.as_deref(),
                        "Replace custom printer profile".into(),
                    )?;
                }
                if !replacing
                    && self
                        .printers
                        .iter()
                        .any(|existing| existing.id == printer.id)
                {
                    return Err("A built-in printer already uses this ID".into());
                }
                let path = args
                    .store_path
                    .or_else(|| self.custom_printers_path.clone())
                    .ok_or("No custom printer store is available")?;
                if let Some(existing) = self
                    .custom_printers
                    .iter_mut()
                    .find(|profile| profile.id == args.profile.id)
                {
                    *existing = args.profile;
                } else {
                    self.custom_printers.push(args.profile);
                }
                lumislice_workflow::custom_printer::save(&path, &self.custom_printers)?;
                if let Some(index) = self
                    .printers
                    .iter()
                    .position(|existing| existing.id == printer.id)
                {
                    self.printers[index] = printer.clone();
                } else {
                    self.printers.push(printer.clone());
                }
                Ok((json!({"printer": printer, "store_path": path}), true))
            }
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
            "resin.save_custom" => {
                let args: ResinSaveCustomArgs = parse(arguments)?;
                let resin = args.profile.resin()?;
                let replacing = self
                    .custom_resins
                    .iter()
                    .any(|profile| profile.id == args.profile.id);
                if replacing {
                    if !args.overwrite {
                        return Err(self.challenge(
                            "replace_resin_profile",
                            json!({"resin_id": args.profile.id}),
                            "Replace custom resin profile".into(),
                        ));
                    }
                    self.authorize(
                        "replace_resin_profile",
                        json!({"resin_id": args.profile.id}),
                        args.confirmation_token.as_deref(),
                        "Replace custom resin profile".into(),
                    )?;
                }
                let path = args
                    .store_path
                    .or_else(|| self.custom_resins_path.clone())
                    .ok_or("No custom resin store is available")?;
                lumislice_workflow::custom_resin::upsert(&mut self.custom_resins, args.profile)?;
                lumislice_workflow::custom_resin::save(&path, &self.custom_resins)?;
                if let Some(index) = self
                    .resins
                    .iter()
                    .position(|existing| existing.id == resin.id)
                {
                    self.resins[index] = resin.clone();
                } else {
                    self.resins.push(resin.clone());
                }
                Ok((json!({"resin": resin, "store_path": path}), true))
            }
            "resin.delete_custom" => {
                let args: ResinDeleteCustomArgs = parse(arguments)?;
                let index = self
                    .custom_resins
                    .iter()
                    .position(|profile| profile.id == args.resin_id)
                    .ok_or("Unknown custom resin_id")?;
                if !args.confirm {
                    return Err(self.challenge(
                        "delete_resin_profile",
                        json!({"resin_id": args.resin_id}),
                        "Delete custom resin profile".into(),
                    ));
                }
                self.authorize(
                    "delete_resin_profile",
                    json!({"resin_id": args.resin_id}),
                    args.confirmation_token.as_deref(),
                    "Delete custom resin profile".into(),
                )?;
                let path = args
                    .store_path
                    .or_else(|| self.custom_resins_path.clone())
                    .ok_or("No custom resin store is available")?;
                self.custom_resins.remove(index);
                lumislice_workflow::custom_resin::save(&path, &self.custom_resins)?;
                self.resins.retain(|resin| resin.id != args.resin_id);
                if self
                    .selected_resin
                    .is_some_and(|selected| selected >= self.resins.len())
                {
                    self.selected_resin = None;
                }
                self.reset_settings();
                Ok((json!({"deleted": args.resin_id}), true))
            }
            "printer.discover" => {
                let args: DiscoverArgs = parse(arguments)?;
                let printers = lumislice_workflow::network::discover(
                    &args.address,
                    args.port,
                    Duration::from_millis(args.timeout_ms.unwrap_or(1000).min(30_000)),
                )
                .map_err(|error| error.to_string())?;
                let printers: Vec<_> = printers
                    .into_iter()
                    .map(|printer| {
                        json!({
                            "printer_id": printer.descriptor.id,
                            "name": printer.descriptor.name,
                            "protocol": printer.descriptor.protocol,
                            "address": printer.address,
                            "port": printer.port,
                        })
                    })
                    .collect();
                Ok((json!({"printers": printers}), false))
            }
            "printer.network_status" => {
                let args: NetworkArgs = parse(arguments)?;
                let printer = lumislice_workflow::network::connect(
                    lumislice_workflow::network::NetworkPrinterDescriptor::http_json_v1(
                        args.printer_id,
                        args.name,
                    ),
                    args.address,
                    args.port,
                )
                .map_err(|error| error.to_string())?;
                let status = printer.status().map_err(|error| error.to_string())?;
                Ok((json!({"status": status}), false))
            }
            "printer.send" => {
                let args: PrinterSendArgs = parse(arguments)?;
                use sha2::{Digest, Sha256};
                let bytes = std::fs::read(&args.path).map_err(|error| error.to_string())?;
                let actual_hash = format!("{:x}", Sha256::digest(&bytes));
                if actual_hash != args.expected_sha256 {
                    return Err("hash_mismatch: exported file changed; no bytes were sent".into());
                }
                self.authorize(
                    "printer_send",
                    json!({"printer_id": args.printer_id, "address": args.address, "port": args.port, "file_name": args.path.file_name(), "bytes": bytes.len(), "sha256": actual_hash}),
                    args.confirmation_token.as_deref(),
                    "Upload the verified file to the printer".into(),
                )?;
                let printer = lumislice_workflow::network::connect(
                    lumislice_workflow::network::NetworkPrinterDescriptor::http_json_v1(
                        args.printer_id,
                        args.name,
                    ),
                    args.address,
                    args.port,
                )
                .map_err(|error| error.to_string())?;
                let file_name = args
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or("Upload path needs a UTF-8 file name")?;
                let receipt = printer
                    .upload(file_name, &bytes)
                    .map_err(|error| error.to_string())?;
                Ok((
                    json!({"receipt": receipt, "sha256": actual_hash, "bytes": bytes.len()}),
                    false,
                ))
            }
            "supports.get_settings" => {
                parse::<Empty>(arguments)?;
                Ok((json!({"settings": self.scene.support_profile()}), false))
            }
            "supports.set_settings" => {
                let args: SupportSettingsArgs = parse(arguments)?;
                args.settings
                    .validate()
                    .map_err(|error| error.to_string())?;
                self.scene.set_support_profile(args.settings);
                Ok((json!({"settings": self.scene.support_profile()}), true))
            }
            "supports.auto" => {
                let args: AutoSupportsArgs = parse(arguments)?;
                let level: SupportLevel = args
                    .level
                    .parse::<SupportLevel>()
                    .map_err(|error| error.to_string())?;
                let model = self.scene.model(args.model_id).ok_or("Unknown model_id")?;
                let mesh = model.world_mesh();
                let regions = model.support_regions.clone();
                let machine = self.printer().machine_profile();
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
                let contacts = lumislice_workflow::support_regions::automatic_supports_with_regions(
                    &mesh,
                    &regions,
                    profile,
                    &machine,
                    self.settings.layer_height_mm,
                )?;
                let count = contacts.len();
                self.scene
                    .regenerate_auto_supports_with_regions_from_world(args.model_id, contacts, level);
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
            "supports.list_regions" => {
                let args: ModelArgs = parse(arguments)?;
                let model = self.scene.model(args.model_id).ok_or("Unknown model_id")?;
                Ok((json!({"model_id": args.model_id, "regions": model.support_regions}), false))
            }
            "supports.paint_region" => {
                let args: PaintSupportRegionArgs = parse(arguments)?;
                let region_id = self.scene.paint_support_region(
                    args.model_id,
                    args.region,
                    &args.triangles,
                    args.erase,
                )?;
                Ok((json!({"model_id": args.model_id, "region_id": region_id}), true))
            }
            "supports.update_region" => {
                let args: UpdateSupportRegionArgs = parse(arguments)?;
                let region_id = args.region.id;
                if !self.scene.update_support_region(args.model_id, args.region)? {
                    return Err("Unknown model_id or support region ID".into());
                }
                Ok((json!({"model_id": args.model_id, "region_id": region_id}), true))
            }
            "supports.delete_region" => {
                let args: DeleteSupportRegionArgs = parse(arguments)?;
                if !self.scene.delete_support_region(args.model_id, args.region_id)? {
                    return Err("Unknown model_id or support region ID".into());
                }
                Ok((json!({"model_id": args.model_id, "deleted": args.region_id}), true))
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
                let mut settings = self.settings.clone();
                if let Some(slicer) = args.slicer {
                    settings.slicer_backend = slicer;
                }
                let options = engine::SliceOptions {
                    support_structure: self.scene.support_profile().structure,
                    crosslinks: self.scene.support_profile().crosslinks,
                    support_parameters: Some(self.scene.support_profile()),
                };
                let outcome = engine::slice_models_outcome_with_options_and_progress(
                    models,
                    &self.printer().machine_profile(),
                    &settings,
                    options,
                    |_, _| {},
                )?;
                let job = outcome.job;
                let mut result = job_state(&job, self.revision + 1);
                result["slicer_backend"] = json!(outcome.backend);
                result["gpu_adapter"] = json!(outcome.gpu_adapter);
                result["gpu_fallback"] = json!(outcome.gpu_fallback);
                self.job = Some(job);
                Ok((result, true))
            }
            "job.inspect_file" => {
                let args: PathArgs = parse(arguments)?;
                let inspected = lumislice_fileformats::inspect::read_path(&args.path)
                    .map_err(|error| error.to_string())?;
                let state = job_state(&inspected.job, self.revision + 1);
                self.job = Some(inspected.job);
                self.layer_issues = None;
                Ok((
                    json!({"path": args.path, "format": inspected.format, "version": inspected.version, "encrypted": inspected.encrypted, "job": state}),
                    true,
                ))
            }
            "layer.list" => {
                parse::<Empty>(arguments)?;
                let job = self.job.as_ref().ok_or("Slice or inspect a job first")?;
                let layers: Vec<_> = job
                    .layers
                    .iter()
                    .enumerate()
                    .map(|(index, layer)| {
                        json!({
                            "layer": index + 1,
                            "z_mm": layer.z_mm,
                            "width": layer.image.width,
                            "height": layer.image.height,
                            "nonzero_pixels": layer.image.nonzero(),
                        })
                    })
                    .collect();
                Ok((
                    json!({"layers": layers, "job_revision": self.job_revision}),
                    false,
                ))
            }
            "layer.get" | "layer.render" => {
                let args: LayerGetArgs = parse(arguments)?;
                let job = self.job.as_ref().ok_or("Slice or inspect a job first")?;
                let layer = job
                    .layers
                    .get(args.layer.checked_sub(1).ok_or("layer is one-based")? as usize)
                    .ok_or("Layer is out of bounds")?;
                let include_pixels =
                    command == "layer.render" || args.include_pixels.unwrap_or(false);
                Ok((
                    json!({
                        "layer": args.layer,
                        "z_mm": layer.z_mm,
                        "width": layer.image.width,
                        "height": layer.image.height,
                        "params": layer_params_json(&layer.params),
                        "pixels": include_pixels.then(|| layer.image.pixels.to_vec()),
                        "job_revision": self.job_revision,
                    }),
                    false,
                ))
            }
            "layer.get_params" => {
                let args: LayerArgs = parse(arguments)?;
                let job = self.job.as_ref().ok_or("Slice or inspect a job first")?;
                let layer = job
                    .layers
                    .get(args.layer.checked_sub(1).ok_or("layer is one-based")? as usize)
                    .ok_or("Layer is out of bounds")?;
                Ok((
                    json!({"layer": args.layer, "params": layer_params_json(&layer.params), "job_revision": self.job_revision}),
                    false,
                ))
            }
            "layer.set_params" => {
                let args: LayerSetParamsArgs = parse(arguments)?;
                self.check_job_revision(args.expected_job_revision)?;
                let job = self.job.as_mut().ok_or("Slice or inspect a job first")?;
                let layer = job
                    .layers
                    .get_mut(args.layer.checked_sub(1).ok_or("layer is one-based")? as usize)
                    .ok_or("Layer is out of bounds")?;
                if let Some(exposure) = args.exposure_s {
                    if !exposure.is_finite() || exposure <= 0.0 {
                        return Err("exposure_s must be finite and greater than zero".into());
                    }
                    layer.params.exposure_s = exposure;
                }
                if let Some(pwm) = args.light_pwm {
                    if !(1..=255).contains(&pwm) {
                        return Err("light_pwm must be between 1 and 255".into());
                    }
                    layer.params.light_pwm = pwm;
                }
                Ok((
                    json!({"layer": args.layer, "params": layer_params_json(&layer.params), "job_revision": self.revision + 1}),
                    true,
                ))
            }
            "layer.analyze" => {
                let args: LayerAnalyzeArgs = parse(arguments)?;
                let job = self.job.as_ref().ok_or("Slice or inspect a job first")?;
                let report = lumislice_workflow::layer_analysis::analyze_layers(
                    job,
                    lumislice_workflow::layer_analysis::LayerAnalysisOptions {
                        minimum_area_px: args.minimum_area_px.unwrap_or(4),
                        maximum_issues: args.maximum_issues.unwrap_or(10_000),
                    },
                )?;
                self.layer_issues = Some(report.clone());
                Ok((json!({"report": report}), false))
            }
            "layer.list_issues" => {
                parse::<Empty>(arguments)?;
                let report = self.layer_issues.clone().ok_or("Run layer.analyze first")?;
                Ok((json!({"report": report}), false))
            }
            "layer.edit" => {
                let args: LayerEditArgs = parse(arguments)?;
                self.check_job_revision(args.expected_job_revision)?;
                let job = self.job.as_mut().ok_or("Slice or inspect a job first")?;
                edit_layers(job, &args)?;
                self.layer_issues = None;
                Ok((
                    json!({"from_layer": args.from_layer, "to_layer": args.to_layer, "job_revision": self.revision + 1}),
                    true,
                ))
            }
            "layer.import_png" => {
                let args: LayerImportPngArgs = parse(arguments)?;
                self.check_job_revision(args.expected_job_revision)?;
                let job = self.job.as_ref().ok_or("Slice or inspect a job first")?;
                let from = args
                    .from_layer
                    .checked_sub(1)
                    .ok_or("from_layer is one-based")?;
                let to = args
                    .to_layer
                    .checked_sub(1)
                    .ok_or("to_layer is one-based")?;
                let images =
                    lumislice_workflow::layer_io::read_png_range(job, from, to, &args.paths)?;
                let job = self.job.as_mut().unwrap();
                for (layer, image) in (from..=to).zip(images) {
                    job.layers[layer].image = image;
                }
                self.layer_issues = None;
                Ok((
                    json!({"from_layer": args.from_layer, "to_layer": args.to_layer, "job_revision": self.revision + 1}),
                    true,
                ))
            }
            "layer.export_png" => {
                let args: LayerExportPngArgs = parse(arguments)?;
                self.check_job_revision(args.expected_job_revision)?;
                if self.job.is_none() {
                    return Err("Slice or inspect a job first".into());
                }
                let from = args
                    .from_layer
                    .checked_sub(1)
                    .ok_or("from_layer is one-based")?;
                let to = args
                    .to_layer
                    .checked_sub(1)
                    .ok_or("to_layer is one-based")?;
                let existing: Vec<_> = (from..=to)
                    .map(|layer| args.folder.join(format!("layer-{:05}.png", layer + 1)))
                    .filter(|path| path.exists())
                    .collect();
                if !existing.is_empty() {
                    let target = json!({"folder": args.folder, "from_layer": args.from_layer, "to_layer": args.to_layer, "existing": existing});
                    if !args.overwrite {
                        return Err(self.challenge(
                            "overwrite_layers",
                            target,
                            "Overwrite existing layer PNG files".into(),
                        ));
                    }
                    self.authorize(
                        "overwrite_layers",
                        target,
                        args.confirmation_token.as_deref(),
                        "Overwrite existing layer PNG files".into(),
                    )?;
                }
                std::fs::create_dir_all(&args.folder).map_err(|error| error.to_string())?;
                let job = self.job.as_ref().unwrap();
                let paths =
                    lumislice_workflow::layer_io::write_png_range(job, from, to, &args.folder)?;
                Ok((json!({"paths": paths}), false))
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
                self.authorize_overwrite(
                    &args.path,
                    args.overwrite,
                    args.confirmation_token.as_deref(),
                )?;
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
                    return Err(error.into());
                }
                std::fs::rename(&temporary, &args.path).map_err(|error| error.to_string())?;
                Ok((
                    json!({"path": args.path, "format": format.extension()}),
                    false,
                ))
            }
            _ => Err(format!("Unknown command: {command}").into()),
        }
    }

    fn printer(&self) -> &Printer {
        &self.printers[self.selected_printer]
    }

    fn check_job_revision(&self, expected: Option<u64>) -> Result<(), String> {
        if expected.is_some_and(|expected| expected != self.job_revision) {
            Err("revision_conflict: current sliced job has changed".into())
        } else {
            Ok(())
        }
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

fn generation_sidecar_config() -> Result<lumislice_gen::SidecarConfig, String> {
    let mut config = lumislice_gen::SidecarConfig::installed("lumislice-gen")
        .map_err(|error| error.to_string())?;
    if let Some(program) = std::env::var_os("LUMISLICE_GEN_SIDECAR") {
        config.program = program.into();
    } else if !config.program.is_file() {
        if let Some(parent) = config.program.parent().and_then(Path::parent) {
            let candidate = parent.join(format!("lumislice-gen{}", std::env::consts::EXE_SUFFIX));
            if candidate.is_file() {
                config.program = candidate;
            }
        }
    }
    if !config.program.is_file() {
        return Err(format!(
            "Generation sidecar is not installed at {}",
            config.program.display()
        ));
    }
    Ok(config)
}

fn printer_from_machine(machine: lumislice_core::MachineProfile) -> Printer {
    Printer {
        id: "imported-printer".into(),
        vendor: "Imported".into(),
        model: machine.name,
        resolution_x: machine.resolution.0,
        resolution_y: machine.resolution.1,
        display_mm_x: machine.display_mm.0,
        display_mm_y: machine.display_mm.1,
        build_height_mm: machine.build_height_mm,
        mirror: machine.mirror,
        file_format: machine.file_format,
        format_version: machine.format_version,
        encryption_required: machine.encryption_required,
        format_note: "Imported sliced-file machine profile".into(),
        source: "user".into(),
        source_url: None,
        note: None,
        defaults: machine.defaults,
    }
}

fn layer_params_json(params: &lumislice_core::LayerParams) -> Value {
    json!({
        "exposure_s": params.exposure_s,
        "lift_height_mm": params.lift_height_mm,
        "lift_speed_mm_min": params.lift_speed_mm_min,
        "retract_speed_mm_min": params.retract_speed_mm_min,
        "light_off_delay_s": params.light_off_delay_s,
        "rest_before_lift_s": params.rest_before_lift_s,
        "rest_after_lift_s": params.rest_after_lift_s,
        "lift_height_2_mm": params.lift_height_2_mm,
        "lift_speed_2_mm_min": params.lift_speed_2_mm_min,
        "retract_height_2_mm": params.retract_height_2_mm,
        "retract_speed_2_mm_min": params.retract_speed_2_mm_min,
        "light_pwm": params.light_pwm,
    })
}

fn edit_layers(job: &mut PrintJob, args: &LayerEditArgs) -> Result<(), String> {
    if args.from_layer == 0
        || args.from_layer > args.to_layer
        || args.to_layer as usize > job.layers.len()
    {
        return Err("Layer range is out of bounds".into());
    }
    if args.points_xy_px.is_empty() || args.points_xy_px.len() > 1024 {
        return Err("points_xy_px must contain between 1 and 1024 points".into());
    }
    if args.radius_px > 256 {
        return Err("radius_px must not exceed 256".into());
    }
    if !matches!(args.operation.as_str(), "add" | "subtract" | "replace") {
        return Err("operation must be add, subtract or replace".into());
    }
    let gray = args.gray.unwrap_or(255);
    for layer in &job.layers[(args.from_layer - 1) as usize..args.to_layer as usize] {
        if args
            .points_xy_px
            .iter()
            .any(|point| point[0] >= layer.image.width || point[1] >= layer.image.height)
        {
            return Err("Stroke point is outside the layer resolution".into());
        }
    }
    for layer in &mut job.layers[(args.from_layer - 1) as usize..args.to_layer as usize] {
        let width = layer.image.width;
        let height = layer.image.height;
        let pixels = layer.image.pixels.raw_mut();
        for (start, end) in args
            .points_xy_px
            .iter()
            .zip(args.points_xy_px.iter().skip(1))
            .chain(
                (args.points_xy_px.len() == 1)
                    .then(|| (&args.points_xy_px[0], &args.points_xy_px[0])),
            )
        {
            let radius = i64::from(args.radius_px);
            let min_x = (i64::from(start[0].min(end[0])) - radius).max(0) as u32;
            let max_x = (i64::from(start[0].max(end[0])) + radius).min(i64::from(width) - 1) as u32;
            let min_y = (i64::from(start[1].min(end[1])) - radius).max(0) as u32;
            let max_y =
                (i64::from(start[1].max(end[1])) + radius).min(i64::from(height) - 1) as u32;
            for y in min_y..=max_y {
                for x in min_x..=max_x {
                    if point_segment_distance([x, y], *start, *end) > f64::from(args.radius_px) {
                        continue;
                    }
                    let pixel = &mut pixels[(y * width + x) as usize];
                    *pixel = match args.operation.as_str() {
                        "add" => (*pixel).max(gray),
                        "subtract" => pixel.saturating_sub(gray),
                        "replace" => gray,
                        _ => unreachable!(),
                    };
                }
            }
        }
    }
    Ok(())
}

fn point_segment_distance(point: [u32; 2], start: [u32; 2], end: [u32; 2]) -> f64 {
    let p = [f64::from(point[0]), f64::from(point[1])];
    let a = [f64::from(start[0]), f64::from(start[1])];
    let b = [f64::from(end[0]), f64::from(end[1])];
    let ab = [b[0] - a[0], b[1] - a[1]];
    let length_squared = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if length_squared == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / length_squared).clamp(0.0, 1.0)
    };
    let dx = p[0] - (a[0] + t * ab[0]);
    let dy = p[1] - (a[1] + t * ab[1]);
    (dx * dx + dy * dy).sqrt()
}

enum MeshOperation {
    OuterWrap(u32),
    Repair(lumislice_mesh_ops::RepairOptions),
    Prepare(lumislice_mesh_ops::PrepOptions),
    Thickness(lumislice_mesh_ops::ThicknessOptions),
    Hollow(lumislice_mesh_ops::HollowingOptions),
    AutoDrain(f32),
    AddDrain(f32, lumislice_mesh_ops::DirectedDrainHole),
}

struct MeshExecution {
    mesh: Option<lumislice_slice::Mesh>,
    result: Value,
    report: Value,
}

fn prepare_mesh_operation(
    command: &str,
    arguments: Value,
    scene: &Scene,
) -> Result<(ModelId, lumislice_slice::Mesh, MeshOperation), String> {
    let model_id = arguments
        .get("model_id")
        .and_then(Value::as_u64)
        .ok_or("model_id is required")?;
    let mesh = scene
        .model(model_id)
        .ok_or("Unknown model_id")?
        .mesh
        .as_ref()
        .clone();
    let operation = match command {
        "mesh.outer_wrap" => {
            let args: OuterWrapArgs = parse(arguments)?;
            debug_assert_eq!(args.model_id, model_id);
            MeshOperation::OuterWrap(args.resolution.unwrap_or(64))
        }
        "mesh.repair" => {
            let args: MeshRepairArgs = parse(arguments)?;
            debug_assert_eq!(args.model_id, model_id);
            MeshOperation::Repair(lumislice_mesh_ops::RepairOptions {
                weld_tolerance_mm: args.weld_tolerance_mm.unwrap_or(0.00001),
                min_component_triangles: args.min_component_triangles.unwrap_or(1),
            })
        }
        "mesh.prepare" => {
            let args: MeshPrepareArgs = parse(arguments)?;
            debug_assert_eq!(args.model_id, model_id);
            MeshOperation::Prepare(lumislice_mesh_ops::PrepOptions {
                target_height_mm: args.target_height_mm,
                auto_orient: args.auto_orient.unwrap_or(true),
                hollow: args
                    .hollow
                    .unwrap_or(false)
                    .then(|| lumislice_mesh_ops::HollowOptions {
                        wall_thickness_mm: args.wall_thickness_mm.unwrap_or(2.0),
                        drain_diameter_mm: args.drain_diameter_mm.unwrap_or(5.0),
                    }),
                ..lumislice_mesh_ops::PrepOptions::default()
            })
        }
        "mesh.thickness" => {
            let args: MeshThicknessArgs = parse(arguments)?;
            debug_assert_eq!(args.model_id, model_id);
            MeshOperation::Thickness(lumislice_mesh_ops::ThicknessOptions {
                minimum_thickness_mm: args.minimum_thickness_mm.unwrap_or(1.0),
                sample_spacing_mm: args.sample_spacing_mm.unwrap_or(2.0),
                max_samples: args.max_samples.unwrap_or(20_000),
                self_epsilon_mm: args.self_epsilon_mm.unwrap_or(0.0001),
            })
        }
        "mesh.hollow" => {
            let args: HollowArgs = parse(arguments)?;
            debug_assert_eq!(args.model_id, model_id);
            MeshOperation::Hollow(lumislice_mesh_ops::HollowingOptions {
                wall_thickness_mm: args.wall_thickness_mm,
                infill_density_percent: args.infill_density_percent.unwrap_or(0.0),
                infill_pattern: args.infill_pattern.unwrap_or_default(),
                infill_cell_size_mm: args.infill_cell_size_mm.unwrap_or(0.0),
                drain: args.drain.unwrap_or(true),
                drain_hole_diameter_mm: args.drain_diameter_mm.unwrap_or(5.0),
            })
        }
        "mesh.auto_drain" => {
            let args: AutoDrainArgs = parse(arguments)?;
            debug_assert_eq!(args.model_id, model_id);
            MeshOperation::AutoDrain(args.drain_diameter_mm.unwrap_or(5.0))
        }
        "mesh.add_drain" => {
            let args: AddDrainArgs = parse(arguments)?;
            debug_assert_eq!(args.model_id, model_id);
            MeshOperation::AddDrain(
                args.diameter_mm,
                lumislice_mesh_ops::DirectedDrainHole::new(
                    args.center_mm,
                    args.direction_xyz,
                    args.length_mm,
                ),
            )
        }
        _ => return Err(format!("Unknown mesh operation: {command}")),
    };
    Ok((model_id, mesh, operation))
}

fn execute_mesh_operation(
    mesh: &lumislice_slice::Mesh,
    operation: MeshOperation,
) -> Result<MeshExecution, String> {
    let (mesh, result, report) = match operation {
        MeshOperation::OuterWrap(resolution) => {
            let (mesh, report) = lumislice_mesh_ops::outer_wrap(mesh, resolution)
                .map_err(|error| error.to_string())?;
            let value = json!({
                "action": "outer_wrapping",
                "resolution": resolution,
                "before": mesh_report_json(&report.before),
                "after": mesh_report_json(&report.after),
            });
            (Some(mesh), value.clone(), value)
        }
        MeshOperation::Repair(options) => {
            let (mesh, report) = engine::repair_model(mesh, options)?;
            let value = json!({
                "before": mesh_report_json(&report.before),
                "after": mesh_report_json(&report.after),
                "actions": report.actions.iter().map(|action| format!("{action:?}")).collect::<Vec<_>>(),
            });
            (Some(mesh), value.clone(), value)
        }
        MeshOperation::Prepare(options) => {
            let (mesh, report) = engine::prepare_model(mesh, options)?;
            let value = json!({
                "input": mesh_report_json(&report.input),
                "after_bounds": {"min": report.after_bounds.min, "max": report.after_bounds.max},
                "scale_factor": report.scale_factor,
                "drain_count": report.drain_count,
                "enclosed_cavity_count": report.enclosed_cavity_count,
                "thickness": thickness_json(&report.thickness),
            });
            (Some(mesh), value.clone(), value)
        }
        MeshOperation::Thickness(options) => {
            let report = engine::model_thickness(mesh, options)?;
            let value = thickness_json(&report);
            (None, value.clone(), value)
        }
        MeshOperation::Hollow(options) => {
            let mesh = engine::hollow_model_with_options(mesh, options)?;
            let value = json!({"mesh": mesh_report_json(&engine::analyze_model(&mesh))});
            (Some(mesh), value.clone(), value)
        }
        MeshOperation::AutoDrain(diameter) => {
            let (mesh, report) = lumislice_mesh_ops::drain_holes_with_report(mesh, diameter, &[])
                .map_err(|error| error.to_string())?;
            let value = drain_json(&report);
            (Some(mesh), value.clone(), value)
        }
        MeshOperation::AddDrain(diameter, hole) => {
            let mesh = engine::drain_model(mesh, diameter, hole)?;
            let value = json!({"mesh": mesh_report_json(&engine::analyze_model(&mesh))});
            (Some(mesh), value.clone(), value)
        }
    };
    Ok(MeshExecution {
        mesh,
        result,
        report,
    })
}

fn mesh_report_json(report: &lumislice_mesh_ops::MeshReport) -> Value {
    json!({
        "vertex_count": report.vertex_count,
        "triangle_count": report.triangle_count,
        "component_count": report.component_count,
        "boundary_edge_count": report.boundary_edge_count,
        "non_manifold_edge_count": report.non_manifold_edge_count,
        "inconsistent_edge_count": report.inconsistent_edge_count,
        "degenerate_face_count": report.degenerate_face_count,
        "duplicate_face_count": report.duplicate_face_count,
        "self_intersection_count": report.self_intersection_count,
        "non_finite_vertex_count": report.non_finite_vertex_count,
        "signed_volume_mm3": report.signed_volume_mm3,
        "component_volumes_mm3": report.component_volumes_mm3,
        "consistent_normals": report.consistent_normals,
        "bounds": report.bounds.map(|bounds| json!({"min": bounds.min, "max": bounds.max})),
    })
}

fn thickness_json(report: &lumislice_mesh_ops::ThicknessReport) -> Value {
    json!({
        "minimum_mm": report.minimum_mm,
        "p05_mm": report.p05_mm,
        "p50_mm": report.p50_mm,
        "p95_mm": report.p95_mm,
        "sample_count": report.sample_count,
        "unhit_sample_count": report.unhit_sample_count,
        "violation_count": report.violation_count,
        "passes": report.passes(),
        "violations": report.violations.iter().map(|violation| json!({
            "position": violation.position,
            "normal": violation.normal,
            "thickness_mm": violation.thickness_mm,
            "triangle_index": violation.triangle_index,
        })).collect::<Vec<_>>(),
    })
}

fn drain_json(report: &lumislice_mesh_ops::DrainReport) -> Value {
    json!({
        "requested_count": report.requested_count,
        "subtracted_count": report.subtracted_count,
        "cavities_before": report.cavities_before,
        "cavities_after": report.cavities_after,
    })
}

fn build_cut_edits(
    scene: &Scene,
    args: &CutArgs,
) -> Result<(Vec<WorldGeometryEdit>, Value), String> {
    let ids = args
        .model_ids
        .clone()
        .unwrap_or_else(|| scene.selected_ids().iter().copied().collect::<Vec<_>>());
    if ids.is_empty() {
        return Err("Select at least one model to cut".into());
    }
    if args.connector_kind.is_some() && !args.keep_both {
        return Err("Connectors require keeping both cut halves".into());
    }
    let plane = lumislice_mesh_ops::Plane::new(args.plane_point, args.plane_normal);
    let connector_kind = args
        .connector_kind
        .as_deref()
        .map(|kind| match kind {
            "pin" => Ok(lumislice_mesh_ops::ConnectorKind::Pin),
            "dowel" => Ok(lumislice_mesh_ops::ConnectorKind::Dowel),
            "plug" => Ok(lumislice_mesh_ops::ConnectorKind::Plug),
            _ => Err("connector_kind must be pin, dowel or plug".to_owned()),
        })
        .transpose()?;
    let mut edits = Vec::with_capacity(ids.len());
    let mut preview_parts = Vec::new();
    let mut connector_positions = Vec::new();
    for id in ids {
        let model = scene.model(id).ok_or("Unknown model_id")?;
        if model.hidden {
            return Err("Hidden models cannot be cut".into());
        }
        let world_mesh = model.world_mesh();
        let base_name = model.name.clone();
        let mut parts = Vec::new();
        if let Some(kind) = connector_kind {
            let connected = lumislice_mesh_ops::split_with_connectors(
                &world_mesh,
                plane,
                lumislice_mesh_ops::ConnectorOptions {
                    kind,
                    count: args.connector_count.unwrap_or(2),
                    diameter_mm: args.connector_diameter_mm.unwrap_or(3.0),
                    depth_mm: args.connector_depth_mm.unwrap_or(4.0),
                    tolerance_mm: args.connector_tolerance_mm.unwrap_or(0.15),
                },
            )
            .map_err(|error| error.to_string())?;
            connector_positions.push(json!({"model_id": id, "positions_mm": connected.positions}));
            parts.push((format!("{base_name} positive"), connected.positive));
            parts.push((format!("{base_name} negative"), connected.negative));
            for (index, dowel) in connected.dowels.into_iter().enumerate() {
                parts.push((format!("{base_name} dowel {}", index + 1), dowel));
            }
        } else if args.keep_both {
            let split =
                lumislice_mesh_ops::split(&world_mesh, plane).map_err(|error| error.to_string())?;
            parts.push((format!("{base_name} positive"), split.positive));
            parts.push((format!("{base_name} negative"), split.negative));
        } else {
            parts.push((
                format!("{base_name} cut"),
                lumislice_mesh_ops::cut(&world_mesh, plane).map_err(|error| error.to_string())?,
            ));
        }
        preview_parts.extend(parts.iter().map(|(name, mesh)| {
            json!({"source_model_id": id, "name": name, "triangles": mesh.tris.len()})
        }));
        edits.push(WorldGeometryEdit {
            primary: id,
            parts,
            consumed: vec![id],
        });
    }
    Ok((
        edits,
        json!({"parts": preview_parts, "connectors": connector_positions}),
    ))
}

fn is_async_operation(command: &str) -> bool {
    matches!(
        command,
        "supports.auto"
            | "job.slice"
            | "job.export"
            | "model.export"
            | "mesh.outer_wrap"
            | "mesh.repair"
            | "mesh.prepare"
            | "mesh.thickness"
            | "mesh.hollow"
            | "mesh.auto_drain"
            | "mesh.add_drain"
            | "calibration.generate"
            | "generation.from_photo"
            | "generation.download_model"
    )
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    let mut value = value;
    if let Some(object) = value.as_object_mut() {
        object.remove("expected_revision");
        object.remove("timeout_ms");
    }
    serde_json::from_value(value).map_err(|error| format!("invalid_arguments: {error}"))
}
fn audit_target(arguments: &Value) -> Value {
    let Some(object) = arguments.as_object() else {
        return Value::Null;
    };
    let mut target = serde_json::Map::new();
    for key in [
        "path",
        "output_dir",
        "folder",
        "model_id",
        "support_id",
        "printer_id",
        "resin_id",
        "operation_id",
    ] {
        if let Some(value) = object.get(key) {
            target.insert(key.into(), value.clone());
        }
    }
    Value::Object(target)
}

fn confirmation_digest(action: &str, target: &Value) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(action.as_bytes());
    hasher.update([0]);
    hasher.update(target.to_string().as_bytes());
    format!("{:x}", hasher.finalize())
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
    } else if error.starts_with("capability_unavailable") {
        "capability_unavailable"
    } else if error.starts_with("hash_mismatch") {
        "hash_mismatch"
    } else {
        "operation_failed"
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
struct SaveArgs {
    #[serde(default)]
    overwrite: bool,
    confirmation_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveAsArgs {
    path: PathBuf,
    #[serde(default)]
    overwrite: bool,
    confirmation_token: Option<String>,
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
    objective: Option<orient::OrientationObjective>,
    protected_face_normal: Option<[f32; 3]>,
    support_weight: Option<f32>,
    height_weight: Option<f32>,
    section_weight: Option<f32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelExportArgs {
    model_id: ModelId,
    path: PathBuf,
    #[serde(default)]
    overwrite: bool,
    confirmation_token: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArrangeArgs {
    spacing_mm: Option<f32>,
    rotation_step_degrees: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pack3dArgs {
    spacing_mm: Option<f32>,
    rotation_step_degrees: Option<u32>,
    floor_gap_mm: Option<f32>,
    spacer_diameter_mm: Option<f32>,
    max_floors: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageLabelArgs {
    model_id: ModelId,
    path: PathBuf,
    width_mm: Option<f32>,
    height_mm: Option<f32>,
    depth_mm: Option<f32>,
    mode: Option<lumislice_workflow::labels::LabelMode>,
    face: Option<lumislice_workflow::labels::LabelFace>,
    offset_mm: Option<[f32; 2]>,
    rotation_deg: Option<f32>,
    threshold: Option<u8>,
    invert: Option<bool>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchExportArgs {
    output_dir: PathBuf,
    format: String,
    #[serde(default)]
    collision_policy: lumislice_workflow::mesh_io::BatchCollisionPolicy,
    #[serde(default)]
    overwrite: bool,
    confirmation_token: Option<String>,
    model_ids: Option<Vec<ModelId>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArrayArgs {
    model_ids: Option<Vec<ModelId>>,
    count_x: u32,
    count_y: u32,
    gap_x_mm: Option<f32>,
    gap_y_mm: Option<f32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AlignArgs {
    model_ids: Option<Vec<ModelId>>,
    alignment: Alignment,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DistributeArgs {
    model_ids: Option<Vec<ModelId>>,
    axis: DistributionAxis,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CutArgs {
    model_ids: Option<Vec<ModelId>>,
    plane_point: [f32; 3],
    plane_normal: [f32; 3],
    #[serde(default)]
    keep_both: bool,
    #[serde(default)]
    preview: bool,
    connector_kind: Option<String>,
    connector_count: Option<usize>,
    connector_diameter_mm: Option<f32>,
    connector_depth_mm: Option<f32>,
    connector_tolerance_mm: Option<f32>,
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
struct SupportSettingsArgs {
    settings: lumislice_supports::SupportProfile,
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
struct PaintSupportRegionArgs {
    model_id: ModelId,
    region: lumislice_workflow::support_regions::SupportRegion,
    triangles: Vec<u32>,
    #[serde(default)]
    erase: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateSupportRegionArgs {
    model_id: ModelId,
    region: lumislice_workflow::support_regions::SupportRegion,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteSupportRegionArgs {
    model_id: ModelId,
    region_id: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SliceArgs {
    scope: Option<String>,
    slicer: Option<lumislice_slice::SlicerBackend>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobExportArgs {
    path: PathBuf,
    format: Option<String>,
    #[serde(default)]
    overwrite: bool,
    expected_job_revision: Option<u64>,
    confirmation_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OuterWrapArgs {
    model_id: ModelId,
    resolution: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MeshRepairArgs {
    model_id: ModelId,
    weld_tolerance_mm: Option<f32>,
    min_component_triangles: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MeshPrepareArgs {
    model_id: ModelId,
    target_height_mm: f32,
    auto_orient: Option<bool>,
    hollow: Option<bool>,
    wall_thickness_mm: Option<f32>,
    drain_diameter_mm: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MeshThicknessArgs {
    model_id: ModelId,
    minimum_thickness_mm: Option<f32>,
    sample_spacing_mm: Option<f32>,
    max_samples: Option<usize>,
    self_epsilon_mm: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HollowArgs {
    model_id: ModelId,
    wall_thickness_mm: f32,
    infill_density_percent: Option<f32>,
    infill_pattern: Option<lumislice_core::LatticePattern>,
    infill_cell_size_mm: Option<f32>,
    drain: Option<bool>,
    drain_diameter_mm: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AutoDrainArgs {
    model_id: ModelId,
    drain_diameter_mm: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddDrainArgs {
    model_id: ModelId,
    center_mm: [f32; 3],
    direction_xyz: [f32; 3],
    diameter_mm: f32,
    length_mm: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditRecipeDrainArgs {
    model_id: ModelId,
    drain_index: usize,
    center_mm: [f32; 3],
    direction_xyz: [f32; 3],
    diameter_mm: f32,
    length_mm: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteRecipeDrainArgs {
    model_id: ModelId,
    drain_index: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CalibrationArgs {
    output_dir: PathBuf,
    config: lumislice_workflow::calibration::CalibrationConfig,
    #[serde(default)]
    overwrite: bool,
    confirmation_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GenerationPhotoArgs {
    path: PathBuf,
    model_path: PathBuf,
    backend: Option<String>,
    seed: Option<u64>,
    mock_delay_ms: Option<u64>,
    mock_scenario: Option<lumislice_gen_protocol::MockScenario>,
    prepare: Option<GenerationPrepareArgs>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GenerationPrepareArgs {
    target_height_mm: f32,
    hollow: Option<bool>,
    wall_thickness_mm: Option<f32>,
    drain_diameter_mm: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GenerationDownloadArgs {
    model_id: String,
    confirmation_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GenerationRetryArgs {
    operation_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GenerationInsertArgs {
    path: PathBuf,
    auto_orient: Option<bool>,
    lay_flat: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseArgs {
    #[serde(default)]
    discard: bool,
    confirmation_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrinterSaveCustomArgs {
    profile: lumislice_workflow::custom_printer::CustomPrinterProfile,
    #[serde(default)]
    overwrite: bool,
    store_path: Option<PathBuf>,
    confirmation_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResinSaveCustomArgs {
    profile: lumislice_workflow::custom_resin::CustomResinProfile,
    #[serde(default)]
    overwrite: bool,
    store_path: Option<PathBuf>,
    confirmation_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResinDeleteCustomArgs {
    resin_id: String,
    #[serde(default)]
    confirm: bool,
    store_path: Option<PathBuf>,
    confirmation_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscoverArgs {
    address: String,
    port: u16,
    timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NetworkArgs {
    printer_id: String,
    name: String,
    address: String,
    port: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrinterSendArgs {
    printer_id: String,
    name: String,
    address: String,
    port: u16,
    path: PathBuf,
    expected_sha256: String,
    confirmation_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerArgs {
    layer: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerGetArgs {
    layer: u32,
    include_pixels: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerSetParamsArgs {
    layer: u32,
    exposure_s: Option<f32>,
    light_pwm: Option<u16>,
    expected_job_revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerAnalyzeArgs {
    minimum_area_px: Option<u32>,
    maximum_issues: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerEditArgs {
    from_layer: u32,
    to_layer: u32,
    operation: String,
    gray: Option<u8>,
    radius_px: u32,
    points_xy_px: Vec<[u32; 2]>,
    expected_job_revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerImportPngArgs {
    from_layer: usize,
    to_layer: usize,
    paths: Vec<PathBuf>,
    expected_job_revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerExportPngArgs {
    from_layer: usize,
    to_layer: usize,
    folder: PathBuf,
    #[serde(default)]
    overwrite: bool,
    expected_job_revision: Option<u64>,
    confirmation_token: Option<String>,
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

    fn execute(
        session: &mut HeadlessSession,
        command: &str,
        arguments: Value,
        id: &str,
    ) -> ControlResult {
        session
            .execute(command, arguments, None, id.into())
            .unwrap()
    }

    fn wait(session: &mut HeadlessSession, started: &ControlResult) -> ControlResult {
        session
            .wait_operation(
                started.operation_id.as_deref().unwrap(),
                Duration::from_secs(60),
            )
            .unwrap()
    }

    fn small_session() -> (HeadlessSession, u64) {
        let mut session = HeadlessSession::new().unwrap();
        {
            let printer = &mut session.printers[session.selected_printer];
            printer.resolution_x = 64;
            printer.resolution_y = 64;
            printer.display_mm_x = 30.0;
            printer.display_mm_y = 30.0;
            printer.build_height_mm = 20.0;
            printer.file_format = "ctb".into();
            printer.format_version = Some(4);
            printer.encryption_required = Some(false);
        }
        session.settings.layer_height_mm = 0.25;
        session.settings.bottom_layers = 1;
        let imported = execute(
            &mut session,
            "model.import",
            json!({"path": cube()}),
            "small-import",
        );
        (session, imported.result["model_id"].as_u64().unwrap())
    }

    #[test]
    fn support_aware_auto_orient_returns_sampled_support_diagnostics() {
        let mut session = HeadlessSession::new().unwrap();
        let model = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/overhang.stl");
        let imported = execute(
            &mut session,
            "model.import",
            json!({"path": model}),
            "support-aware-import",
        );
        let model_id = imported.result["model_id"].as_u64().unwrap();
        let oriented = execute(
            &mut session,
            "model.auto_orient",
            json!({
                "model_id": model_id,
                "objective": "support_aware",
                "protected_face_normal": [0.0, 0.0, 1.0],
                "support_weight": 1.0,
                "height_weight": 0.05,
                "section_weight": 0.03
            }),
            "support-aware-orient",
        );
        assert!(oriented.result["rotation_deg"].is_array());
        assert!(oriented.result["height_mm"].is_number());
        assert!(oriented.result["support_contacts"].is_number());
        assert!(oriented.result["support_volume_mm3"].is_number());
        assert!(oriented.result["visible_support_contacts"].is_number());
        assert!(oriented.result["protected_support_contacts"].is_number());
    }

    #[test]
    fn model_editing_operations_round_trip_preview_apply_and_batch_export() {
        let (mut session, first) = small_session();
        let second = execute(
            &mut session,
            "model.import",
            json!({"path": cube()}),
            "editing-import-2",
        )
        .result["model_id"]
            .as_u64()
            .unwrap();
        let third = execute(
            &mut session,
            "model.import",
            json!({"path": cube()}),
            "editing-import-3",
        )
        .result["model_id"]
            .as_u64()
            .unwrap();
        for (id, x) in [(second, 35.0), (third, 60.0)] {
            execute(
                &mut session,
                "model.transform",
                json!({"model_id": id, "position_mm": [x, 15.0, 0.0]}),
                &format!("editing-move-{id}"),
            );
        }
        let aligned = execute(
            &mut session,
            "scene.align",
            json!({"model_ids": [first, second, third], "alignment": "left"}),
            "editing-align",
        );
        assert_eq!(aligned.result["moved"].as_u64(), Some(2));
        let distributed = execute(
            &mut session,
            "scene.distribute",
            json!({"model_ids": [first, second, third], "axis": "x"}),
            "editing-distribute",
        );
        assert_eq!(distributed.result["moved"].as_u64(), Some(0));
        let array = execute(
            &mut session,
            "model.array",
            json!({"model_ids": [first], "count_x": 2, "count_y": 2, "gap_x_mm": 2.0, "gap_y_mm": 3.0}),
            "editing-array",
        );
        assert_eq!(array.result["model_ids"].as_array().unwrap().len(), 3);
        assert_eq!(session.scene.models().len(), 6);
        let revision = session.revision;
        let preview = execute(
            &mut session,
            "mesh.cut",
            json!({"model_ids": [first, second], "plane_point": [0.0, 0.0, 5.0], "plane_normal": [0.0, 0.0, 1.0], "keep_both": true, "preview": true, "connector_kind": "pin", "connector_count": 1, "connector_diameter_mm": 2.0}),
            "editing-cut-preview",
        );
        assert_eq!(preview.result["parts"].as_array().unwrap().len(), 4);
        assert_eq!(preview.result["connectors"].as_array().unwrap().len(), 2);
        assert_eq!(session.revision, revision);
        let applied = execute(
            &mut session,
            "mesh.cut",
            json!({"model_ids": [first, second], "plane_point": [0.0, 0.0, 5.0], "plane_normal": [0.0, 0.0, 1.0], "keep_both": true, "connector_kind": "pin", "connector_count": 1, "connector_diameter_mm": 2.0}),
            "editing-cut-apply",
        );
        assert_eq!(applied.result["report"]["models_added"].as_u64(), Some(4));
        assert_eq!(session.scene.models().len(), 8);
        execute(&mut session, "project.undo", json!({}), "editing-cut-undo");
        assert_eq!(session.scene.models().len(), 6);
        let directory = tempfile::tempdir().unwrap();
        let exported = execute(
            &mut session,
            "model.export_batch",
            json!({"output_dir": directory.path(), "format": "obj", "model_ids": [first, second]}),
            "editing-batch-export",
        );
        let files = exported.result["exports"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        for file in files {
            assert!(Path::new(file["path"].as_str().unwrap()).is_file());
            assert!(file["bytes"].as_u64().unwrap() > 0);
        }
    }

    #[test]
    fn async_model_export_to_stl_uses_target_format_for_temporary_file() {
        let (mut session, model_id) = small_session();
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("exported-model.stl");
        let started = execute(
            &mut session,
            "model.export",
            json!({"model_id": model_id, "path": target}),
            "export-model-stl",
        );
        let result = wait(&mut session, &started);
        assert_eq!(result.result["bytes"].as_u64(), Some(84 + 12 * 50));
        let loaded = lumislice_workflow::mesh_io::load_model(&target).unwrap();
        assert_eq!(loaded.tris.len(), 12);
        let (lo, hi) = loaded.bounds();
        assert!(lo.iter().chain(hi.iter()).all(|value| value.is_finite()));
        assert!(hi[2] > lo[2], "exported STL must contain geometry");
        assert!(directory
            .path()
            .read_dir()
            .unwrap()
            .all(|entry| entry.unwrap().path() == target));
    }

    #[test]
    fn image_label_control_applies_persistent_undoable_geometry() {
        let (mut session, model_id) = small_session();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("label.svg");
        std::fs::write(
            &path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><path d="M0 0h4v4H0z"/></svg>"#,
        )
        .unwrap();
        let original = session.scene.model(model_id).unwrap().mesh.tris.clone();
        let result = execute(
            &mut session,
            "mesh.add_image_label",
            json!({"model_id": model_id, "path": path, "width_mm": 4.0, "height_mm": 4.0, "depth_mm": 0.4, "mode": "emboss", "face": "top"}),
            "image-label",
        );
        assert_eq!(result.result["label_id"], 1);
        let model = session.scene.model(model_id).unwrap();
        assert_ne!(model.mesh.tris, original);
        assert_eq!(model.labels[0].display_name(), "label.svg");
        assert!(model.labels[0].options.image.is_some());
        execute(&mut session, "project.undo", json!({}), "image-label-undo");
        assert_eq!(session.scene.model(model_id).unwrap().mesh.tris, original);
        execute(&mut session, "project.redo", json!({}), "image-label-redo");
        assert!(session.scene.model(model_id).unwrap().labels[0]
            .options
            .image
            .is_some());
    }

    #[test]
    fn pack_3d_control_stacks_only_when_flat_nesting_does_not_fit() {
        let (mut session, first) = small_session();
        let second = execute(
            &mut session,
            "model.import",
            json!({"path": cube()}),
            "stack-import",
        )
        .result["model_id"]
            .as_u64()
            .unwrap();
        let printer = &mut session.printers[session.selected_printer];
        printer.display_mm_x = 14.0;
        printer.display_mm_y = 14.0;
        printer.build_height_mm = 30.0;
        let result = execute(
            &mut session,
            "scene.pack_3d",
            json!({"max_floors": 2, "floor_gap_mm": 5.0, "spacer_diameter_mm": 2.0}),
            "stack-pack",
        );
        assert_eq!(result.result["packing"]["floor_count"], 2);
        assert_eq!(result.result["packing"]["spacer_count"], 1);
        assert_eq!(session.scene.models().len(), 3);
        assert!(session.scene.model(first).is_some());
        assert!(session.scene.model(second).is_some());
        execute(&mut session, "project.undo", json!({}), "stack-undo");
        assert_eq!(session.scene.models().len(), 2);
    }

    #[test]
    fn outer_wrap_control_returns_a_watertight_undoable_mesh() {
        let (mut session, model_id) = small_session();
        let original = session.scene.model(model_id).unwrap().mesh.tris.clone();
        let started = execute(
            &mut session,
            "mesh.outer_wrap",
            json!({"model_id": model_id, "resolution": 12}),
            "outer-wrap",
        );
        let result = wait(&mut session, &started);
        assert_eq!(result.result["action"], "outer_wrapping");
        assert_eq!(result.result["after"]["boundary_edge_count"], 0);
        assert_ne!(session.scene.model(model_id).unwrap().mesh.tris, original);
        execute(&mut session, "project.undo", json!({}), "outer-wrap-undo");
        assert_eq!(session.scene.model(model_id).unwrap().mesh.tris, original);
    }

    #[test]
    fn mesh_hollow_defaults_to_zero_infill_and_preserves_explicit_30() {
        let (session, model_id) = small_session();
        let default_options = |args: Value| {
            let (_, _, operation) =
                prepare_mesh_operation("mesh.hollow", args, &session.scene).unwrap();
            match operation {
                MeshOperation::Hollow(options) => options.infill_density_percent,
                _ => panic!("expected hollowing operation"),
            }
        };
        assert_eq!(
            default_options(json!({"model_id": model_id, "wall_thickness_mm": 1.5})),
            0.0
        );
        assert_eq!(
            default_options(
                json!({"model_id": model_id, "wall_thickness_mm": 1.5, "infill_density_percent": 30.0})
            ),
            30.0
        );
    }

    #[test]
    fn timeouts_cancel_each_long_operation_without_applying_results() {
        let (mut session, model_id) = small_session();
        let revision = session.revision;
        let original_triangles = session.scene.model(model_id).unwrap().mesh.tris.len();
        for (index, (command, arguments)) in [
            ("supports.auto", json!({"model_id": model_id, "level": "light", "timeout_ms": 0})),
            ("mesh.repair", json!({"model_id": model_id, "timeout_ms": 0})),
            ("mesh.hollow", json!({"model_id": model_id, "wall_thickness_mm": 1.0, "drain": false, "infill_density_percent": 0.0, "timeout_ms": 0})),
            ("job.slice", json!({"scope": "all", "timeout_ms": 0})),
        ].into_iter().enumerate() {
            let started = execute(&mut session, command, arguments, &format!("timeout-{index}"));
            let error = session.wait_operation(started.operation_id.as_deref().unwrap(), Duration::from_secs(1)).unwrap_err();
            assert_eq!(error.code, "operation_timeout", "{command}");
            assert_eq!(session.revision, revision);
            assert_eq!(session.scene.model(model_id).unwrap().mesh.tris.len(), original_triangles);
            assert!(session.job.is_none());
        }
        let sliced = execute(&mut session, "job.slice", json!({}), "export-test-slice");
        wait(&mut session, &sliced);
        let revision = session.revision;
        let directory = tempfile::tempdir().unwrap();
        for (index, command) in ["model.export", "job.export"].into_iter().enumerate() {
            let path = directory.path().join(format!("cancelled-{index}.ctb"));
            let arguments = if command == "model.export" {
                json!({"model_id": model_id, "path": path, "timeout_ms": 0})
            } else {
                json!({"path": path, "format": "ctb", "timeout_ms": 0})
            };
            let started = execute(
                &mut session,
                command,
                arguments,
                &format!("export-timeout-{index}"),
            );
            let error = session
                .wait_operation(
                    started.operation_id.as_deref().unwrap(),
                    Duration::from_secs(1),
                )
                .unwrap_err();
            assert_eq!(error.code, "operation_timeout");
            assert!(!path.exists());
        }
        std::thread::sleep(Duration::from_millis(20));
        session.poll_operations();
        assert_eq!(session.revision, revision);
    }

    #[test]
    fn layer_edit_and_png_round_trip_preserve_job_geometry() {
        let (mut session, _) = small_session();
        let started = execute(&mut session, "job.slice", json!({}), "layer-slice");
        let sliced = wait(&mut session, &started);
        let job_revision = sliced.result["job_revision"].as_u64().unwrap();
        let directory = tempfile::tempdir().unwrap();
        execute(
            &mut session,
            "layer.export_png",
            json!({"from_layer": 1, "to_layer": 1, "folder": directory.path(), "expected_job_revision": job_revision}),
            "png-export",
        );
        let png = directory.path().join("layer-00001.png");
        assert!(png.is_file());
        let edited = execute(
            &mut session,
            "layer.edit",
            json!({"from_layer": 1, "to_layer": 1, "operation": "replace", "gray": 127, "radius_px": 0, "points_xy_px": [[0, 0]], "expected_job_revision": job_revision}),
            "layer-edit",
        );
        let edited_revision = edited.result["job_revision"].as_u64().unwrap();
        let rendered = execute(
            &mut session,
            "layer.render",
            json!({"layer": 1}),
            "layer-render",
        );
        assert_eq!(rendered.result["pixels"][0], 127);
        execute(
            &mut session,
            "layer.import_png",
            json!({"from_layer": 1, "to_layer": 1, "paths": [png], "expected_job_revision": edited_revision}),
            "png-import",
        );
        let restored = execute(
            &mut session,
            "layer.get",
            json!({"layer": 1, "include_pixels": true}),
            "layer-get",
        );
        assert_ne!(restored.result["pixels"][0], 127);
        execute(
            &mut session,
            "layer.analyze",
            json!({"maximum_issues": 100}),
            "layer-analyze",
        );
        execute(&mut session, "layer.list_issues", json!({}), "layer-issues");
    }

    #[test]
    fn overwrite_confirmation_is_bound_and_single_use() {
        let (mut session, _) = small_session();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("project.lmsproj");
        std::fs::write(&path, b"original").unwrap();
        let error = session
            .execute(
                "project.save_as",
                json!({"path": path}),
                None,
                "save-challenge".into(),
            )
            .unwrap_err();
        assert_eq!(error.code, "confirmation_required");
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        let confirmation_id = error.details.unwrap()["confirmation_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let approval = session
            .resolve_confirmation(&confirmation_id, true)
            .unwrap();
        let token = approval["confirmation_token"].as_str().unwrap();
        execute(
            &mut session,
            "project.save_as",
            json!({"path": path, "overwrite": true, "confirmation_token": token}),
            "save-approved",
        );
        assert!(std::fs::metadata(&path).unwrap().len() > 8);
        let reused = session
            .execute(
                "project.save_as",
                json!({"path": path, "overwrite": true, "confirmation_token": token}),
                None,
                "save-reused".into(),
            )
            .unwrap_err();
        assert_eq!(reused.code, "confirmation_reused");
    }

    #[test]
    fn mock_generation_inserts_cancels_retries_and_reports_unavailable_text() {
        if generation_sidecar_config().is_err() {
            eprintln!("lumislice-gen is not built; skipping sidecar integration");
            return;
        }
        let (mut session, _) = small_session();
        let model = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(model.path(), b"mock model").unwrap();
        let image = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/images/workspace.png");
        let arguments = json!({"path": image, "model_path": model.path(), "backend": "mock", "mock_delay_ms": 5});
        let started = execute(
            &mut session,
            "generation.from_photo",
            arguments,
            "generation-success",
        );
        let generated = wait(&mut session, &started);
        let artifact = generated.result["path"].as_str().unwrap();
        execute(
            &mut session,
            "generation.insert_artifact",
            json!({"path": artifact}),
            "generation-insert",
        );
        assert_eq!(session.scene.models().len(), 1);
        assert!(session.scene.undo());
        assert_eq!(session.scene.models().len(), 0);
        assert!(session.scene.redo());
        assert_eq!(session.scene.models().len(), 1);

        let slow = execute(
            &mut session,
            "generation.from_photo",
            json!({"path": image, "model_path": model.path(), "backend": "mock", "mock_delay_ms": 1000}),
            "generation-slow",
        );
        let operation_id = slow.operation_id.as_deref().unwrap();
        execute(
            &mut session,
            "generation.cancel",
            json!({"operation_id": operation_id}),
            "generation-cancel",
        );
        let cancelled = session
            .wait_operation(operation_id, Duration::from_secs(1))
            .unwrap_err();
        assert_eq!(cancelled.code, "operation_cancelled");
        let retried = execute(
            &mut session,
            "generation.retry",
            json!({"operation_id": operation_id}),
            "generation-retry",
        );
        wait(&mut session, &retried);
        let unavailable = session
            .execute(
                "generation.from_text",
                json!({"prompt": "test", "backend": "mock"}),
                None,
                "generation-text".into(),
            )
            .unwrap_err();
        assert_eq!(unavailable.code, "capability_unavailable");
    }

    #[test]
    fn model_download_requires_a_bound_confirmation_before_starting() {
        let mut session = HeadlessSession::new().unwrap();
        let directory = tempfile::tempdir().unwrap();
        session.model_store = crate::models::ModelStore::with_models(
            directory.path().join("home"),
            directory.path().join("models"),
        );
        let listed = execute(
            &mut session,
            "generation.list_models",
            json!({}),
            "model-list",
        );
        assert!(listed.result["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|model| model["model_id"] == "triposg"));
        let error = session
            .execute(
                "generation.download_model",
                json!({"model_id": "triposg"}),
                None,
                "model-download".into(),
            )
            .unwrap_err();
        assert_eq!(error.code, "confirmation_required");
        let details = error.details.unwrap();
        assert_eq!(details["target"]["model_id"], "triposg");
        assert_eq!(details["target"]["sha256"].as_array().unwrap().len(), 1);
        let confirmation_id = details["confirmation_id"].as_str().unwrap();
        let approval = session.resolve_confirmation(confirmation_id, true).unwrap();
        let mismatch = session
            .execute(
                "generation.download_model",
                json!({"model_id": "birefnet", "confirmation_token": approval["confirmation_token"]}),
                None,
                "model-download-mismatch".into(),
            )
            .unwrap_err();
        assert_eq!(mismatch.code, "confirmation_mismatch");
        let capabilities = execute(
            &mut session,
            "session.capabilities",
            json!({}),
            "model-capabilities",
        );
        assert!(capabilities.result["unavailable"]
            .get("generation_model_catalog")
            .is_none());
    }

    #[test]
    fn support_region_control_round_trip_preserves_ids_presets_and_history() {
        let (mut session, model_id) = small_session();
        let region = lumislice_workflow::support_regions::SupportRegion {
            id: 0,
            name: "Dense base".into(),
            kind: lumislice_workflow::support_regions::SupportRegionKind::Enforcer,
            preset_name: "Heavy".into(),
            profile: lumislice_supports::SupportProfile::load(SupportLevel::Heavy).unwrap(),
            triangles: Vec::new(),
        };
        let painted = execute(
            &mut session,
            "supports.paint_region",
            json!({"model_id": model_id, "region": region, "triangles": [0, 2]}),
            "region-paint",
        );
        let region_id = painted.result["region_id"].as_u64().unwrap();
        assert!(region_id > 0);
        let listed = execute(
            &mut session,
            "supports.list_regions",
            json!({"model_id": model_id}),
            "region-list",
        );
        assert_eq!(listed.result["regions"][0]["triangles"], json!([0, 2]));
        assert_eq!(listed.result["regions"][0]["preset_name"], "Heavy");
        let mut updated: lumislice_workflow::support_regions::SupportRegion =
            serde_json::from_value(listed.result["regions"][0].clone()).unwrap();
        updated.name = "Renamed region".into();
        let erase_region = updated.clone();
        execute(
            &mut session,
            "supports.update_region",
            json!({"model_id": model_id, "region": updated}),
            "region-update",
        );
        execute(
            &mut session,
            "supports.paint_region",
            json!({"model_id": model_id, "region": erase_region, "triangles": [0], "erase": true}),
            "region-erase",
        );
        let listed = execute(
            &mut session,
            "supports.list_regions",
            json!({"model_id": model_id}),
            "region-list-after-erase",
        );
        assert_eq!(listed.result["regions"][0]["name"], "Renamed region");
        assert_eq!(listed.result["regions"][0]["triangles"], json!([2]));
        execute(
            &mut session,
            "supports.delete_region",
            json!({"model_id": model_id, "region_id": region_id}),
            "region-delete",
        );
        execute(&mut session, "project.undo", json!({}), "region-undo");
        assert_eq!(
            session.scene.model(model_id).unwrap().support_regions.len(),
            1
        );
    }

    #[test]
    fn recipe_drain_control_adds_lists_moves_and_deletes() {
        let (mut session, model_id) = small_session();
        let model = session.scene.model(model_id).unwrap();
        let (low, high) = model.preparation_base_mesh.bounds();
        let mut recipe = project::HollowingRecipe::default();
        recipe.settings.drain = false;
        recipe.settings.infill_density_percent = 0.0;
        let mesh =
            engine::evaluate_hollowing_recipe(&model.preparation_base_mesh, &recipe).unwrap();
        assert!(session
            .scene
            .apply_hollowing(model_id, Arc::new(mesh), recipe));
        let drain = json!({
            "model_id": model_id,
            "center_mm": [low[0] + 1.0, (low[1] + high[1]) * 0.5, (low[2] + high[2]) * 0.5],
            "direction_xyz": [1.0, 0.0, 0.0],
            "diameter_mm": 2.0,
            "length_mm": high[0] - low[0] + 2.0
        });
        let added = execute(
            &mut session,
            "mesh.add_recipe_drain",
            drain.clone(),
            "recipe-drain-add",
        );
        assert_eq!(added.result["drain_index"], 0);
        let listed = execute(
            &mut session,
            "mesh.list_recipe_drains",
            json!({"model_id": model_id}),
            "recipe-drain-list",
        );
        assert_eq!(listed.result["drains"].as_array().unwrap().len(), 1);
        let mut moved = drain;
        moved["drain_index"] = json!(0);
        moved["center_mm"][1] = json!((low[1] + high[1]) * 0.5 + 0.25);
        execute(
            &mut session,
            "mesh.update_recipe_drain",
            moved,
            "recipe-drain-update",
        );
        execute(
            &mut session,
            "mesh.delete_recipe_drain",
            json!({"model_id": model_id, "drain_index": 0}),
            "recipe-drain-delete",
        );
        assert!(session
            .scene
            .model(model_id)
            .unwrap()
            .hollowing_recipe
            .as_ref()
            .unwrap()
            .drains
            .is_empty());
        execute(&mut session, "project.undo", json!({}), "recipe-drain-undo");
        assert_eq!(
            session
                .scene
                .model(model_id)
                .unwrap()
                .hollowing_recipe
                .as_ref()
                .unwrap()
                .drains
                .len(),
            1
        );
    }

    #[test]
    fn slice_accepts_a_per_run_slicer_backend_and_reports_execution() {
        let (mut session, _) = small_session();
        let started = execute(
            &mut session,
            "job.slice",
            json!({"scope": "all", "slicer": "cpu"}),
            "cpu-slicer",
        );
        let sliced = wait(&mut session, &started);
        assert_eq!(sliced.result["slicer_backend"], "cpu");
        assert_eq!(sliced.result["gpu_fallback"], serde_json::Value::Null);
        let settings = execute(&mut session, "settings.get", json!({}), "cpu-settings");
        assert_eq!(settings.result["settings"]["slicer_backend"], "auto");
    }

    #[test]
    fn grayscale_gamma_is_reachable_and_validated_through_control() {
        let mut session = HeadlessSession::new().unwrap();
        let current = execute(&mut session, "settings.get", json!({}), "gamma-get");
        assert_eq!(current.result["settings"]["grayscale"]["gamma"], 1.0);
        let mut settings: PrintSettings =
            serde_json::from_value(current.result["settings"].clone()).unwrap();
        settings.grayscale.gamma = 1.8;
        let updated = execute(
            &mut session,
            "settings.update",
            json!({"settings": settings}),
            "gamma-update",
        );
        assert!(
            (updated.result["settings"]["grayscale"]["gamma"]
                .as_f64()
                .unwrap()
                - 1.8)
                .abs()
                < 0.0001
        );
        settings.grayscale.gamma = 0.0;
        let error = session
            .execute(
                "settings.update",
                json!({"settings": settings}),
                None,
                "gamma-invalid".into(),
            )
            .unwrap_err();
        assert_eq!(error.code, "operation_failed");
        let current = execute(
            &mut session,
            "settings.get",
            json!({}),
            "gamma-get-after-error",
        );
        assert!(
            (current.result["settings"]["grayscale"]["gamma"]
                .as_f64()
                .unwrap()
                - 1.8)
                .abs()
                < 0.0001
        );
    }

    #[test]
    fn schema_registry_is_complete_stable_and_backend_scoped() {
        let tools = crate::tool_specs();
        for tool in &tools {
            assert_eq!(tool.input_schema["type"], "object", "{}", tool.name);
            assert_eq!(
                tool.input_schema["additionalProperties"], false,
                "{}",
                tool.name
            );
            assert_eq!(tool.output_schema["type"], "object", "{}", tool.name);
            assert!(
                tool.annotations["readOnlyHint"].is_boolean(),
                "{}",
                tool.name
            );
            assert!(
                tool.annotations["destructiveHint"].is_boolean(),
                "{}",
                tool.name
            );
            for required in tool.input_schema["required"].as_array().unwrap() {
                assert!(
                    tool.input_schema["properties"]
                        .get(required.as_str().unwrap())
                        .is_some(),
                    "{} missing required schema property",
                    tool.name
                );
            }
        }
        let gui = crate::gui_tool_specs();
        for name in [
            "supports.auto",
            "supports.list",
            "supports.delete",
            "supports.clear",
        ] {
            assert!(gui.iter().any(|tool| tool.name == name), "{name}");
        }
        assert!(gui.iter().any(|tool| tool.name == "gui.screenshot"));
        assert!(gui
            .iter()
            .all(|tool| !matches!(tool.name, "printer.send" | "generation.from_photo")));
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
